//! D14 — dead routine (unreachable from any entry point). Port of al-sem
//! `src/detectors/d14-dead-routine.ts`.
//!
//! Forward-reachability BFS from `ctx.reachable_roots`, then from every workspace
//! routine d14 skips (`classify_all`, ENG-753), over `graph.edges_by_from`
//! (following `edge.to`). A routine is flagged DEAD when it is:
//!   - primary (`Model::routine_role`; source-only ⇒ always; ENG-728),
//!   - `body_available`,
//!   - NOT in the reachable set,
//!   - access-flaggable (`local`, or `internal` when its app names no
//!     `internalsVisibleTo` friend, ENG-753),
//!   - NOT an `internal` procedure implementing (or maybe implementing) an
//!     interface member (ENG-753),
//!   - NOT on a Test/Tests object,
//!   - NOT on a property-expression host object (Page / PageExtension / Report /
//!     XmlPort / Query — whose call graph the resolver does not fully model),
//!   - NOT itself a reachable root,
//!   - NOT maybe called by an expression outside a routine or by lost code
//!     (`Model::may_have_unseen_caller`, ENG-312), nor by a call al-sem could not
//!     decide (`UndecidedCalls`, ENG-1014).
//!
//! NOTE: al-sem does NOT gate d14 on `parse_incomplete` (unlike d46) — only
//! `roleOf == primary` and `body_available`. Faithfully reproduced here.
//!
//! Within-detector sort by `compareStrings(id)` (byte order); fingerprint computed
//! pre-projection over the internal ids.

use std::collections::{HashSet, VecDeque};

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{IfaceMember, interface_member_test, internal_interface_member};
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, SourceAnchor};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::engine::l5::undecided_calls::UndecidedCalls;
use crate::program::model::role::Role;
use crate::program::model::workspace::{Model, ModelObject, ModelRoutine};

pub(crate) const DETECTOR: &str = "d14-dead-routine";

/// Object types whose call graph the resolver does not fully model — property
/// expressions (`Caption = MyCaption()`, action `OnAction`, layout bindings, …)
/// can reference same-object procedures without forming call edges, so a routine
/// on one of these cannot be proven unreachable. al-sem
/// `OBJECT_TYPES_WITHOUT_FULL_CALL_GRAPH`, plus `ReportExtension` (ENG-753: its
/// `column(X; GetX())` expressions are a report's).
const OBJECT_TYPES_WITHOUT_FULL_CALL_GRAPH: [&str; 6] = [
    "Page",
    "PageExtension",
    "Report",
    "ReportExtension",
    "XmlPort",
    "Query",
];

/// `obj.name.match(/Tests?$/i)` — the name ends in `Test` or `Tests`
/// (case-insensitive), anchored at the end. JS `$` here is end-of-string.
fn ends_with_test_ci(name: &str) -> bool {
    let nb = name.as_bytes();
    // Try "tests" (5) first, then "test" (4) — both are accepted by `/Tests?$/i`.
    for suf in [b"tests".as_slice(), b"test".as_slice()] {
        if nb.len() >= suf.len() && nb[nb.len() - suf.len()..].eq_ignore_ascii_case(suf) {
            return true;
        }
    }
    false
}

/// The forward-reachable set: BFS from `ctx.reachable_roots` over
/// `graph.edges_by_from` (following `edge.to`).
fn compute_reachable_set(ctx: &DetectorContext) -> HashSet<String> {
    let mut reachable: HashSet<String> = ctx.reachable_roots.iter().cloned().collect();
    walk_from(ctx, ctx.reachable_roots.iter().cloned(), &mut reachable);
    reachable
}

/// Adds to `reached` everything the `starts` call, directly or not; a start
/// itself is added only when something walked calls it.
fn walk_from(
    ctx: &DetectorContext,
    starts: impl Iterator<Item = String>,
    reached: &mut HashSet<String>,
) {
    let mut queue: VecDeque<String> = starts.collect();
    while let Some(id) = queue.pop_front() {
        if let Some(edges) = ctx.graph.edges_by_from.get(&id) {
            for e in edges {
                if !reached.contains(&e.to) {
                    reached.insert(e.to.clone());
                    queue.push_back(e.to.clone());
                }
            }
        }
    }
}

/// Per-routine d14 classification — the SINGLE place the dead criteria live
/// ([`classify_all`]).
/// `detect_d14` maps each variant to its stats bucket / finding; the G-7
/// cross-detector helper (`provably_dead_routine_ids`) collects only `Dead`, so
/// both consumers apply EXACTLY the same criteria by construction. Variants are
/// checked in the original detector order (reachable → access → Test object →
/// property-expression host → root) to keep the stats buckets byte-identical.
#[derive(Clone, Copy, PartialEq, Eq)]
enum D14Class {
    /// `!body_available`, or a dependency's routine (ENG-728: the walk never
    /// starts from a dependency's own entry points, so it cannot prove one
    /// dead) — never a candidate (not counted).
    NotCandidate,
    /// In the forward-reachable closure → skip "other".
    Reachable,
    /// Not `local` / app-scoped `internal` → skip "nonLocal".
    NonFlaggableAccess,
    /// ENG-753: an `internal` procedure implementing a member of an interface
    /// its object implements: an app holding the interface may call it, with no
    /// edge in this program → skip "interfaceMember".
    InterfaceMember,
    /// The same when an implemented interface is not in the model, so the
    /// procedure may be a member → skip "interfaceMemberUnknown".
    InterfaceMemberUnknown,
    /// Owning object name matches `/Tests?$/i` → skip "other".
    TestObject,
    /// Owning object's call graph is not fully modeled → skip
    /// "propertyExpressionHost".
    PropertyExpressionHost,
    /// Itself a reachable root → skip "other".
    Root,
    /// ENG-312: an expression outside a routine (a page field's source, a
    /// property value), code the parser lost, or (ENG-1014) a call that could
    /// not be decided may call it → skip "unseenCaller".
    UnseenCaller,
    /// Provably dead per every d14 criterion — d14 emits a finding.
    Dead,
}

fn classify_routine(
    r: &ModelRoutine,
    resolved: &Model,
    reachable: &HashSet<String>,
    ctx: &DetectorContext,
    implements_member: &impl Fn(Option<&ModelObject>, &ModelRoutine) -> IfaceMember,
    undecided: &UndecidedCalls<'_>,
) -> D14Class {
    // roleOf(r) === "primary" (ENG-728): `find_reachable_roots` seeds only
    // primary routines, so a dependency's routine is reached only from the
    // workspace, however much of its app is loaded.
    if resolved.routine_role(r) != Role::Primary || !r.body_available {
        return D14Class::NotCandidate;
    }
    if reachable.contains(&r.id) {
        return D14Class::Reachable;
    }
    // `local` is always flaggable; `internal` only when its app gives no other
    // app internal access (ENG-753: `internalsVisibleTo`, loaded or not).
    // "protected" / default (public) → None entry in access_modifier ⇒ never
    // flaggable. Read the modifier off the routine directly (mirrors al-sem's
    // `r.accessModifier`).
    let access = r.access_modifier.as_deref();
    let access_flaggable = access == Some("local")
        || (access == Some("internal") && !ctx.internal_reachable_externally(r));
    if !access_flaggable {
        return D14Class::NonFlaggableAccess;
    }
    match internal_interface_member(r, ctx, implements_member) {
        IfaceMember::Member => return D14Class::InterfaceMember,
        IfaceMember::Unknown => return D14Class::InterfaceMemberUnknown,
        IfaceMember::No => {}
    }
    if let Some(obj) = ctx.declaring.of(r) {
        if ends_with_test_ci(&obj.name) {
            return D14Class::TestObject;
        }
        if OBJECT_TYPES_WITHOUT_FULL_CALL_GRAPH.contains(&obj.object_type.as_str()) {
            return D14Class::PropertyExpressionHost;
        }
    }
    if ctx.reachable_roots.contains(&r.id) {
        return D14Class::Root;
    }
    if resolved.may_have_unseen_caller(r) || undecided.may_call(r) {
        return D14Class::UnseenCaller;
    }
    D14Class::Dead
}

/// Every routine's class, in `routines` order.
///
/// ENG-753, one rule: a workspace routine d14 skips (it may be called in a way
/// the graph does not show) also starts the walk, so what it calls is not dead
/// either. The skip and the start are one classification: a new skip reason is
/// a start by itself. `NotCandidate` is the exception: a routine without a body
/// calls nothing, and a dependency can call into the workspace only through
/// public procedures, triggers, subscribers (all roots) and interface members
/// (starts already).
///
/// The starts are walked after the roots, and only a `Dead` routine they reach
/// changes class, so every skip keeps its own bucket.
fn classify_all(resolved: &Model, ctx: &DetectorContext) -> Vec<D14Class> {
    let routines = &resolved.workspace.routines;
    let implements_member = interface_member_test(&resolved.workspace);
    let undecided = UndecidedCalls::of(resolved);
    let mut reached = compute_reachable_set(ctx);
    let mut classes: Vec<D14Class> = routines
        .iter()
        .map(|r| classify_routine(r, resolved, &reached, ctx, &implements_member, &undecided))
        .collect();
    let starts = routines
        .iter()
        .zip(&classes)
        .filter(|(_, c)| {
            // `Reachable`: already walked.
            !matches!(
                c,
                D14Class::NotCandidate | D14Class::Dead | D14Class::Reachable
            )
        })
        .map(|(r, _)| r.id.clone());
    walk_from(ctx, starts, &mut reached);
    for (r, c) in routines.iter().zip(&mut classes) {
        if *c == D14Class::Dead && reached.contains(&r.id) {
            *c = D14Class::Reachable;
        }
    }
    classes
}

/// G-7 (docs/engine-gaps.md): the set of routine ids d14 would flag DEAD —
/// EXACTLY its emission criteria, via the shared `classify_all`. Other
/// detectors consult this to DOWN-CONFIDENCE (never suppress) findings rooted
/// only in provably-dead routines. The signal is deliberately strong: a routine
/// is in this set only when it is unreachable from the entry points (triggers,
/// event subscribers, every procedure another app may call) and from every
/// workspace routine d14 skips, is `local`/app-scoped-`internal`, and sits on an object whose call
/// graph the resolver fully models.
pub(crate) fn provably_dead_routine_ids(
    resolved: &Model,
    ctx: &DetectorContext,
) -> HashSet<String> {
    resolved
        .workspace
        .routines
        .iter()
        .zip(classify_all(resolved, ctx))
        .filter(|(_, c)| *c == D14Class::Dead)
        .map(|(r, _)| r.id.clone())
        .collect()
}

pub fn detect_d14(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_other = 0u64;
    let mut skipped_non_local = 0u64;
    let mut skipped_property_expression_host = 0u64;
    let mut skipped_interface_member = 0u64;
    let mut skipped_interface_member_unknown = 0u64;
    let mut skipped_unseen_caller = 0u64;

    for (r, class) in ws.routines.iter().zip(classify_all(resolved, ctx)) {
        match class {
            D14Class::NotCandidate => continue,
            D14Class::Reachable | D14Class::TestObject | D14Class::Root => {
                candidates_considered += 1;
                skipped_other += 1;
                continue;
            }
            D14Class::NonFlaggableAccess => {
                candidates_considered += 1;
                skipped_non_local += 1;
                continue;
            }
            D14Class::PropertyExpressionHost => {
                candidates_considered += 1;
                skipped_property_expression_host += 1;
                continue;
            }
            D14Class::InterfaceMember => {
                candidates_considered += 1;
                skipped_interface_member += 1;
                continue;
            }
            D14Class::InterfaceMemberUnknown => {
                candidates_considered += 1;
                skipped_interface_member_unknown += 1;
                continue;
            }
            D14Class::UnseenCaller => {
                candidates_considered += 1;
                skipped_unseen_caller += 1;
                continue;
            }
            D14Class::Dead => {
                candidates_considered += 1;
            }
        }

        let access = r.access_modifier.as_deref();
        let obj = ctx.declaring.of(r);
        let access_note = if access == Some("internal") {
            " No `internalsVisibleTo` entry in the app's app.json lets another app call it."
        } else {
            ""
        };
        let obj_name = obj.map(|o| o.name.as_str()).unwrap_or(r.object_id.as_str());

        let id = format!("d14/{}", r.id);
        let root_cause_key = id.clone();
        let primary_location = anchor_from(&r.source_anchor, &r.id);

        let evidence_path = vec![EvidenceStep {
            routine_id: r.id.clone(),
            operation_id: None,
            callsite_id: None,
            loop_id: None,
            source_anchor: anchor_from(&r.source_anchor, &r.id),
            note: format!("{} (no inbound edges from entry-point closure)", r.name),
        }];

        let mut finding = Finding {
            id,
            root_cause_key,
            detector: DETECTOR.to_string(),
            title: "Routine is unreachable from any entry point".into(),
            root_cause: format!(
                "{} on {} is not called from any page action, trigger, OnRun, web service, \
                 or event subscriber in this app \u{2014} appears to be dead code.{}",
                r.name, obj_name, access_note
            ),
            severity: "info".to_string(),
            confidence: to_confidence(&[], "possible"),
            primary_location,
            evidence_path,
            additional_paths: None,
            affected_objects: vec![r.object_id.as_str().into()],
            affected_tables: Vec::new(),
            fix_options: vec![FixOption {
                description: "Remove the routine if truly unused, or wire it up to an entry \
                              point if intended to be invoked."
                    .into(),
                safety: "low".into(),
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

    let (mut findings, collapsed_arms) = one_finding_per_arm_claim(findings, fp_index);
    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("sameArmClaim", collapsed_arms);
    stats.add_skip("other", skipped_other);
    stats.add_skip("nonLocal", skipped_non_local);
    stats.add_skip("propertyExpressionHost", skipped_property_expression_host);
    stats.add_skip("interfaceMember", skipped_interface_member);
    stats.add_skip("interfaceMemberUnknown", skipped_interface_member_unknown);
    stats.add_skip("unseenCaller", skipped_unseen_caller);
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}

/// ENG-27: `#if` / `#else` arms of one procedure with the same signature are
/// one routine id, so the model holds a row per arm and the loop above made a
/// finding per row with the same id. Arms whose findings say the same thing
/// (title, severity, root cause) are one finding, kept at the first arm in
/// source order. Arms that say different things (one `local`, one `internal`)
/// are each kept, as `<id>@arm<n>` by their order among the rows: never a line,
/// which would move the fingerprint whenever code above moves (ENG-28).
/// Returns the findings and how many rows were folded into another.
fn one_finding_per_arm_claim(
    findings: Vec<Finding>,
    fp_index: &crate::engine::l5::fingerprint::FingerprintIndex<'_>,
) -> (Vec<Finding>, u64) {
    let mut groups: std::collections::BTreeMap<String, Vec<Finding>> =
        std::collections::BTreeMap::new();
    for f in findings {
        groups.entry(f.id.clone()).or_default().push(f);
    }
    let mut out = Vec::new();
    let mut collapsed = 0u64;
    for (_, mut arms) in groups {
        if arms.len() == 1 {
            out.extend(arms);
            continue;
        }
        arms.sort_by(|a, b| {
            let (a, b) = (&a.primary_location, &b.primary_location);
            (&a.source_unit_id, a.start_line, a.start_column).cmp(&(
                &b.source_unit_id,
                b.start_line,
                b.start_column,
            ))
        });
        let first = &arms[0];
        let same = arms.iter().all(|f| {
            f.title == first.title
                && f.severity == first.severity
                && f.root_cause == first.root_cause
        });
        if same {
            collapsed += arms.len() as u64 - 1;
            arms.truncate(1);
            out.extend(arms);
            continue;
        }
        for (n, mut f) in arms.into_iter().enumerate() {
            f.id = format!("{}@arm{}", f.id, n + 1);
            f.root_cause_key = f.id.clone();
            f.fingerprint = Some(fp_index.fingerprint_of(&f));
            out.push(f);
        }
    }
    (out, collapsed)
}

/// Build a `SourceAnchor` from a `PAnchor` with the routine's own id as the
/// enclosing routine. Hash fields default to `None`.
fn anchor_from(a: &crate::program::body::features::PAnchor, routine_id: &str) -> SourceAnchor {
    SourceAnchor {
        source_unit_id: a.source_unit_id.to_string(),
        start_line: a.start_line,
        start_column: a.start_column,
        end_line: a.end_line,
        end_column: a.end_column,
        enclosing_routine_id: routine_id.to_string(),
        syntax_kind: a.syntax_kind.to_string(),
        normalized_text_hash: None,
        leading_context_hash: None,
        trailing_context_hash: None,
    }
}
