//! ENG-830: does every target of a span (each member's call toward the Commit, and the seed's
//! Commit itself) fire ONCE per transaction? Only then is code after a target's first run outside
//! the span, so only then may span coverage and the pending effects read each member up to its
//! target. A span that is not proven `once` reads every member, the seed included, over its
//! WHOLE body ([`whole_but`]): callees and effects at every site but the calls toward the span,
//! and a target record operation's own write and every other callee of its dispatch, the ones
//! after the span member included (`add_dispatch_siblings` with `every_phase`).
//!
//! The proof is POSITIVE: `once` holds only when no clause below fails. Each clause names one
//! way a target may fire again; an unknown answer fails its clause. The one assumption the proof
//! rests on is named in one place, [`TRUST_ENTRY_POINTS_RUN_ONCE`].
//!
//! ENG-852: a target that fires again only through a loop or a second call may be read as if it
//! fired once when a `Commit()` surely runs before each firing ([`commit_before_each`]). Its
//! clauses are then dropped, so the census counts such a span as `once`.
//!
//! `ALSEM_TXSPAN_ONCE=<file>` writes one JSON line per span (the census): its clauses, its roots'
//! kinds, and coverage and pending tables as read narrow and wide.
//!
//! The clauses (each reported when it FAILS):
//! - `member-no-row`, `member-no-tree`, `target-not-in-tree`: the order is not known.
//! - `member-multi-site`: a member calls toward the span at two or more sites.
//! - `site-multi-edge`: one site has two or more edges into the span (a trigger and a subscriber).
//! - `member-unsited`: an edge with no site into the span (an event dispatch from a publisher).
//! - `member-loop`, `seed-commit-loop`: a target under a loop node (structural, conditions
//!   included but not the header of a `for`/`foreach`, no termination pruning).
//! - `edge-kind:<kind>`, `edge-op-unknown`, `edge-bulk-op`, `edge-conditional-dispatch`,
//!   `edge-per-row-trigger`: an edge into the span not proven to fire its target once (an
//!   allow-list of kinds; a record operation the row does not hold; a bulk operation; a
//!   subscriber that may be bound manually; any edge into a trigger that runs once per row).
//! - `root-per-row-trigger`, `seed-per-row-trigger`: a span root, or the seed, is such a trigger.
//! - `caller-outside-graph`: a span routine has a caller in the typed edges (dependency code, a
//!   dispatch the walked graph lacks) that the walk did not follow.
//! - `unknown-code-site`, `unknown-code-reach`, `unknown-code-trigger`: code nobody read may
//!   re-enter the span (a call into it, a callee that reaches it, a record operation whose trigger
//!   code nobody read).
//! - `seed-self-reach`: the seed may reach itself (recursion, direct or through others, the typed
//!   edges included).
//! - `seed-calls-span`: the seed calls a span member.
//! - `seed-order-unknown`: the seed's Commit is not in its tree.
//! - `depth-cap`: the backward walk stopped at `MAX_DEPTH`.
//! - `root:<kind>`: a span root (an entry point), unless [`TRUST_ENTRY_POINTS_RUN_ONCE`].

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use super::*;
use crate::program::body::features::PCFNNode;

/// TRUST (owner question q-20261221T073812-b14a3f33): an entry point of a span (a trigger, a page
/// action, a public procedure, an event a caller outside the model raises) runs once per
/// transaction. Nothing in the model can prove it; with it false no span is `once`.
pub(super) const TRUST_ENTRY_POINTS_RUN_ONCE: bool = true;

// The owner declined the second trust the census priced (same question): code nobody read is
// NOT trusted to stay out of the span, so it fails `unknown-code-*` always.

/// The file to write, or `None` (the census is off).
pub(super) fn target() -> Option<std::path::PathBuf> {
    std::env::var_os("ALSEM_TXSPAN_ONCE").map(std::path::PathBuf::from)
}

/// The per-template part of the proof: clauses over the members, the roots and the walk, and
/// (computed only for a span that is not `once`) the members read over their whole body.
#[derive(Default)]
pub(super) struct OnceTemplate {
    pub clauses: BTreeSet<String>,
    pub root_kinds: BTreeMap<String, usize>,
    /// ENG-852: every member commits before each call toward the seed ([`commit_before_each`]).
    pub callers_commit: bool,
    wide: std::cell::OnceCell<WideOthers>,
}

/// Every member but the seed read over its whole body: coverage, pending effects, and each
/// member's pending physical tables (d8 reads those per routine).
#[derive(Default)]
pub(super) struct WideOthers {
    pub complete: bool,
    pub pending: Pending,
    pub by_routine: BTreeMap<String, usize>,
    /// The physical tables another callee of a target's dispatch may leave pending, every phase
    /// (`add_dispatch_siblings`): order-unknown, as the narrow read's siblings are.
    pub siblings: BTreeSet<String>,
}

/// Whether trigger `r` may run more than once in one run of its object: a report, report
/// extension, XmlPort or query trigger but the run-level ones, and a page trigger but `OnInit`,
/// `OnOpenPage` and `OnClosePage` (`commit_between`'s rule: `OnAfterGetRecord` once per row,
/// `OnQueryClosePage` again after it returns false).
fn per_row_trigger(r: &ModelRoutine) -> bool {
    use al_syntax::eq_fold_identifier as eq;
    const ONCE: [&str; 9] = [
        "OnInit",
        "OnOpenPage",
        "OnClosePage",
        "OnInitReport",
        "OnPreReport",
        "OnPostReport",
        "OnInitXmlPort",
        "OnPreXmlPort",
        "OnPostXmlPort",
    ];
    r.kind == "trigger"
        && [
            "Page",
            "PageExtension",
            "Report",
            "ReportExtension",
            "XmlPort",
            "Query",
        ]
        .iter()
        .any(|t| eq(&r.object_type, t))
        && !ONCE.iter().any(|n| eq(&r.name, n))
}

/// Whether some caller of `id` in the typed edges (both halves: dependency code, a dispatch the
/// workspace graph does not carry) is not among its callers in the graph the span walks.
fn caller_outside_graph(id: &str, inputs: &SpanInputs<'_>) -> bool {
    let walked: HashSet<&str> = inputs
        .reverse
        .get(id)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|e| e.from.as_str())
        .collect();
    inputs
        .typed_callers
        .get(id)
        .is_some_and(|c| c.iter().any(|f| !walked.contains(f)))
}

/// ENG-852: a `Commit()` runs on the way to EVERY target, and no target runs between it and a
/// target: whatever ran before it, an earlier pass of a loop included, is committed there.
/// Not so when an Ignore may switch `r`'s commits off, or when `r` asks `IsInWriteTransaction()`:
/// a `Commit()` behind that does not run with only a `Consistent(false)` mark set (ENG-480).
pub(super) fn commit_before_each(
    r: &ModelRoutine,
    before: &Before,
    inputs: &SpanInputs<'_>,
) -> bool {
    !before.all
        && before.committed
        && !before.repeats
        && !inputs
            .ignore
            .is_some_and(|z| z.zone.contains(r.id.as_str()))
        && !r.call_sites.iter().any(|c| c.write_txn_query)
}

fn holds(n: &PCFNNode, id: &str) -> bool {
    n.operation_id.as_deref() == Some(id) || n.callsite_id.as_deref() == Some(id)
}

/// Where `id` sits in `tree`: `None` when no node holds it, else whether a loop node encloses
/// it (its body or its condition; the header of a `for`/`foreach` runs once, so only a loop further
/// out encloses it: ENG-1078). An operation on a call's result or a FieldRef (ENG-479,
/// `<cs>/callresult`) has no node: it sits at its call site, as `sites_before` reads it.
pub(super) fn loop_of(tree: &PCFNNode, id: &str) -> Option<bool> {
    let id = crate::engine::l5::pending_writes::statement_site(id);
    fn go(n: &PCFNNode, id: &str, in_loop: bool) -> Option<bool> {
        if holds(n, id) {
            return Some(in_loop);
        }
        let head = in_loop || matches!(n.kind.as_str(), "while" | "repeat");
        let body = head || matches!(n.kind.as_str(), "for" | "foreach");
        n.condition_leaves
            .iter()
            .flatten()
            .find_map(|k| go(k, id, head))
            .or_else(|| {
                [&n.children, &n.else_children]
                    .into_iter()
                    .flatten()
                    .flatten()
                    .find_map(|k| go(k, id, body))
            })
    }
    go(tree, id, false)
}

/// Why edge `e` (from row `r` into the span) may run its target more than once per run of its
/// site, or `None` when it runs it at most once. An ALLOW-list: only the kinds named here can
/// pass, and an unknown answer (no operation id, an operation the row does not hold) fails.
fn edge_clause(e: &CombinedEdge, r: &ModelRoutine, inputs: &SpanInputs<'_>) -> Option<String> {
    if e.dispatch.as_ref().is_some_and(|d| d.conditional) {
        // A subscriber that may be bound manually runs once per bound instance.
        return Some("edge-conditional-dispatch".to_string());
    }
    if inputs
        .routine_by_id
        .get(e.to.as_str())
        .is_some_and(|t| per_row_trigger(t))
    {
        // Whatever the kind: `Rep.Run()` is a method edge into the same per-row trigger.
        return Some("edge-per-row-trigger".to_string());
    }
    match e.kind.as_str() {
        "direct" | "method" | "interface" | "codeunit-run" | "page-run" | "report-run"
        | "event-dispatch" => None,
        "implicit-trigger" | "table-event" => {
            let Some(op) = e.operation_id.as_deref().or(e.callsite_id.as_deref()) else {
                return Some("edge-op-unknown".to_string());
            };
            if crate::program::model::program_calls::dataset_op_callsite(op).is_some() {
                // An XmlPort import or a request page's save writes one record per row.
                return Some("edge-bulk-op".to_string());
            }
            match r.record_operations.iter().find(|o| o.id == op) {
                None => Some("edge-op-unknown".to_string()),
                Some(o)
                    if o.op.eq_ignore_ascii_case("modifyall")
                        || o.op.eq_ignore_ascii_case("deleteall") =>
                {
                    Some("edge-bulk-op".to_string())
                }
                Some(_) => None,
            }
        }
        // ENG-837: a page run raises its open and its close event once (a subscriber of both is two
        // edges at one site: `site-multi-edge`); every other platform event may be raised again.
        // One page shown by two parts raises both twice, which is not seen here: ENG-867.
        "platform-event"
            if e.event_id
                .as_deref()
                .and_then(crate::program::model::events::PageRunStep::of_event)
                .is_some_and(|s| !s.is_repeated_event()) =>
        {
            None
        }
        k => Some(format!("edge-kind:{k}")),
    }
}

/// The unknown-code clauses of row `r` over its whole body: a call into code nobody read, a
/// callee that reaches such code, and a record operation whose trigger code nobody read.
fn unknown_clauses(r: &ModelRoutine, inputs: &SpanInputs<'_>, out: &mut BTreeSet<String>) {
    if inputs
        .open_ops
        .is_some_and(|open| r.record_operations.iter().any(|o| open.contains(&o.id)))
    {
        out.insert("unknown-code-trigger".to_string());
    }
    let Some(unknown) = inputs.pending.unknown else {
        return;
    };
    if r.call_sites
        .iter()
        .any(|cs| unknown.sites.contains(cs.id.as_str()))
    {
        out.insert("unknown-code-site".to_string());
    }
    if inputs
        .fwd
        .get(r.id.as_str())
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .any(|(_, to)| unknown.reach.contains(to))
    {
        out.insert("unknown-code-reach".to_string());
    }
}

/// Every site of `r` but the `targets` as a `Before` (callees and effects over the whole body;
/// `all` false so the coverage reader still checks each callee). The targets stay out: what a
/// call toward the Commit runs is read at the span member it calls, as in the narrow read.
fn whole_but(r: &ModelRoutine, all: bool, targets: &[&str]) -> Before {
    let mut sites = sites_before(r, &[], true).sites;
    for t in targets {
        sites.remove(*t);
    }
    Before {
        sites,
        all,
        ..Before::default()
    }
}

pub(super) fn template(
    seed: &str,
    visited: &BTreeSet<String>,
    span_roots: &[String],
    truncated: bool,
    inputs: &SpanInputs<'_>,
) -> OnceTemplate {
    let mut out = OnceTemplate::default();
    if truncated {
        out.clauses.insert("depth-cap".to_string());
    }
    // A routine of the span with a caller the walk did not follow (dependency code calling back,
    // a dispatch only the typed edges carry) is no entry point, and that caller may run it again.
    if visited.iter().any(|v| caller_outside_graph(v, inputs)) {
        out.clauses.insert("caller-outside-graph".to_string());
    }
    for root in span_roots {
        let row = inputs.routine_by_id.get(root.as_str());
        let kind = row.map_or("unknown", |r| r.kind.as_str());
        *out.root_kinds.entry(kind.to_string()).or_default() += 1;
        // A trigger that runs once per row (a report dataitem's, run from the UI with no edge
        // into it) is never trusted to run once.
        if row.is_some_and(|r| per_row_trigger(r)) {
            out.clauses.insert("root-per-row-trigger".to_string());
        }
        // The ASSUMPTION "an entry point runs once per transaction" is applied here, and only
        // to a root: a routine with no caller at all in the model's call graphs, the typed
        // edges included (above). A routine the workspace calls is a member, and its callers'
        // sites are judged below (`member-multi-site`, ...).
        if !TRUST_ENTRY_POINTS_RUN_ONCE {
            out.clauses.insert(format!("root:{kind}"));
        }
    }
    for rid in visited.iter().filter(|r| r.as_str() != seed) {
        let Some(r) = inputs.routine_by_id.get(rid.as_str()) else {
            out.clauses.insert("member-no-row".to_string());
            continue;
        };
        let (targets, unsited) = toward_sites(rid, |to| visited.contains(to), inputs.fwd);
        if unsited {
            out.clauses.insert("member-unsited".to_string());
        }
        let distinct: BTreeSet<&str> = targets.iter().copied().collect();
        if distinct.len() < targets.len() {
            out.clauses.insert("site-multi-edge".to_string());
        }
        if distinct.len() > 1 {
            out.clauses.insert("member-multi-site".to_string());
        }
        for row in inputs.arms.rows_or(rid, r) {
            match row.statement_tree.as_deref() {
                None => {
                    out.clauses.insert("member-no-tree".to_string());
                }
                Some(tree) => {
                    for t in &distinct {
                        match loop_of(tree, t) {
                            None => out.clauses.insert("target-not-in-tree".to_string()),
                            Some(true) => out.clauses.insert("member-loop".to_string()),
                            Some(false) => false,
                        };
                    }
                }
            }
            for e in inputs
                .out_edges
                .get(rid.as_str())
                .map_or(&[][..], Vec::as_slice)
            {
                if visited.contains(&e.to)
                    && let Some(c) = edge_clause(e, row, inputs)
                {
                    out.clauses.insert(c);
                }
            }
            unknown_clauses(row, inputs, &mut out.clauses);
        }
    }
    out
}

/// The members but the seed read over their whole body, computed once per template and only
/// for a span that is not `once`.
fn wide_others<'t>(
    t: &'t OnceTemplate,
    seed: &str,
    visited: &[String],
    inputs: &SpanInputs<'_>,
) -> &'t WideOthers {
    t.wide.get_or_init(|| {
        let mut w = WideOthers {
            complete: true,
            ..WideOthers::default()
        };
        let visited_set: BTreeSet<String> = visited.iter().cloned().collect();
        for rid in visited.iter().filter(|r| r.as_str() != seed) {
            let Some(r) = inputs.routine_by_id.get(rid.as_str()) else {
                w.complete &= member_coverage_complete(rid, None, None, None, inputs);
                continue;
            };
            let mut tables: BTreeSet<String> = BTreeSet::new();
            // ENG-762: arm-only writes, listed apart and counted with `tables` (as the narrow read).
            let mut arms: BTreeSet<String> = BTreeSet::new();
            // The targets' callees stay out, as in the narrow read: what a call toward the
            // Commit runs is read at the span member it calls.
            let (targets, _) = toward_sites(rid, |to| visited_set.contains(to), inputs.fwd);
            for row in inputs.arms.rows_or(rid, r) {
                w.complete &= member_coverage_complete(
                    rid,
                    Some(row),
                    Some(&whole_but(row, false, &targets)),
                    None,
                    inputs,
                );
                // A target record operation fires again: its own write in the first firing is
                // pending at the second, whatever phase the span member runs in.
                let written: BTreeSet<&str> = targets
                    .iter()
                    .copied()
                    .filter(|t| row.record_operations.iter().any(|o| o.id == *t))
                    .collect();
                let p = pending_of_written(
                    row,
                    &whole_but(row, true, &targets),
                    &targets,
                    &written,
                    // The wide read reads no commit (`whole_but`, `all`): nothing for a
                    // `[CommitBehavior]` to change (ENG-850).
                    true,
                    inputs.pending,
                );
                tables.extend(p.tables);
                w.pending.events.extend(p.events);
                w.pending.other.extend(p.other);
                arms.extend(p.arm_tables);
                w.pending.by_arm.extend(p.by_arm);
                w.pending.undecided.extend(p.undecided);
            }
            // ... and so is every other callee of its dispatch, the ones after the span member
            // included.
            let mut siblings = Pending::default();
            add_dispatch_siblings(
                rid,
                r,
                &visited_set,
                true,
                inputs,
                &mut siblings,
                &mut w.siblings,
            );
            w.pending.other.extend(siblings.other);
            w.pending.by_arm.extend(siblings.by_arm);
            w.pending.undecided.extend(siblings.undecided);
            w.by_routine
                .insert(rid.clone(), tables.union(&arms).count());
            w.pending.tables.extend(tables);
            w.pending.arm_tables.extend(arms);
        }
        w
    })
}

/// Whether `seed` may reach itself, through the walked graph's forward edges and the typed
/// edges (dependency code calling back included). A walk too large to finish says yes.
fn self_reach(seed: &str, inputs: &SpanInputs<'_>) -> bool {
    if let Some(&v) = inputs.self_reach.borrow().get(seed) {
        return v;
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    queue.push_back(seed);
    let mut found = false;
    'walk: while let Some(id) = queue.pop_front() {
        let walked = inputs.fwd.get(id).map_or(&[][..], Vec::as_slice);
        let typed = inputs.typed_callees.get(id).map_or(&[][..], Vec::as_slice);
        for to in walked
            .iter()
            .map(|(_, to)| *to)
            .chain(typed.iter().copied())
        {
            if to == seed {
                found = true;
                break 'walk;
            }
            if seen.insert(to) {
                if seen.len() > 200_000 {
                    found = true;
                    break 'walk;
                }
                queue.push_back(to);
            }
        }
    }
    inputs
        .self_reach
        .borrow_mut()
        .insert(seed.to_string(), found);
    found
}

/// One span's verdict: the clauses that fail, and the whole span read wide (every member and
/// the seed over the whole body), which the span reads when any clause fails.
pub(super) struct Judged {
    pub clauses: BTreeSet<String>,
    pub wide_complete: bool,
    pub wide: Pending,
    /// Each member's (not the seed's) pending physical tables read wide.
    pub wide_by_routine: BTreeMap<String, usize>,
    /// [`WideOthers::siblings`].
    pub wide_siblings: BTreeSet<String>,
}

impl Judged {
    pub(super) fn once(&self) -> bool {
        self.clauses.is_empty()
    }
}

/// Judge the span of `seed`'s Commit (or checked run) `at` over the template `t`.
pub(super) fn judge(
    t: &OnceTemplate,
    seed: &ModelRoutine,
    at: &str,
    before: &Before,
    visited: &[String],
    inputs: &SpanInputs<'_>,
) -> Judged {
    let mut clauses = t.clauses.clone();
    if before.all {
        clauses.insert("seed-order-unknown".to_string());
    }
    if seed
        .statement_tree
        .as_deref()
        .and_then(|tree| loop_of(tree, at))
        .unwrap_or(false)
    {
        clauses.insert("seed-commit-loop".to_string());
    }
    if self_reach(&seed.id, inputs) {
        clauses.insert("seed-self-reach".to_string());
    }
    if per_row_trigger(seed) {
        clauses.insert("seed-per-row-trigger".to_string());
    }
    let members: BTreeSet<&str> = visited
        .iter()
        .map(String::as_str)
        .filter(|v| *v != seed.id)
        .collect();
    let (to_span, _) = toward_sites(&seed.id, |to| members.contains(to), inputs.fwd);
    if !to_span.is_empty() {
        clauses.insert("seed-calls-span".to_string());
    }
    for e in inputs
        .out_edges
        .get(seed.id.as_str())
        .map_or(&[][..], Vec::as_slice)
    {
        if members.contains(e.to.as_str())
            && let Some(c) = edge_clause(e, seed, inputs)
        {
            clauses.insert(c);
        }
    }
    unknown_clauses(seed, inputs, &mut clauses);
    // ENG-852: a target may fire again, but a Commit surely ran since its last firing: one of the
    // seed's own, or one of its callers' where they are the only way in. Any other clause keeps
    // the wide read.
    let seed_commits = commit_before_each(seed, before, inputs);
    if clauses.iter().all(|c| match c.as_str() {
        "member-loop" | "member-multi-site" => seed_commits || t.callers_commit,
        "seed-commit-loop" => seed_commits,
        _ => false,
    }) {
        clauses.clear();
    }
    if !clauses.is_empty() {
        let o = wide_others(t, &seed.id, visited, inputs);
        let wide_complete = o.complete
            && member_coverage_complete(
                &seed.id,
                Some(seed),
                Some(&whole_but(seed, false, &[at])),
                None,
                inputs,
            );
        let mut wide = o.pending.clone();
        let own = pending_of(seed, &whole_but(seed, true, &[at]), &[at], inputs.pending);
        let wide_by_routine = o.by_routine.clone();
        wide.tables.extend(own.tables);
        wide.events.extend(own.events);
        wide.other.extend(own.other);
        wide.arm_tables.extend(own.arm_tables);
        wide.by_arm.extend(own.by_arm);
        wide.undecided.extend(own.undecided);
        return Judged {
            clauses,
            wide_complete,
            wide,
            wide_by_routine,
            wide_siblings: o.siblings.clone(),
        };
    }
    Judged {
        clauses,
        wide_complete: true,
        wide: Pending::default(),
        wide_by_routine: BTreeMap::new(),
        wide_siblings: BTreeSet::new(),
    }
}

/// The census line of one judged span: `coverage` and `tables` as the span reports them (its
/// code-written tables; ENG-762's arm-only ones are apart), `narrow_*` as it would read each
/// member only up to its target.
pub(super) fn line(
    t: &OnceTemplate,
    j: &Judged,
    seed: &ModelRoutine,
    at: &str,
    members: usize,
    (narrow_coverage, narrow_tables): (bool, usize),
    (coverage, tables): (bool, usize),
) -> serde_json::Value {
    serde_json::json!({
        "seed": seed.id,
        "at": at,
        "members": members,
        "once": j.once(),
        "clauses": j.clauses,
        "rootKinds": t.root_kinds,
        "coverageNarrow": narrow_coverage,
        "coverage": coverage,
        "pendingTablesNarrow": narrow_tables,
        "pendingTables": tables,
    })
}

/// Append `lines` to `path` (one JSON object per line).
pub(super) fn write(path: &std::path::Path, lines: &[serde_json::Value]) {
    use std::io::Write as _;
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        eprintln!("[txspan-once] cannot open {}", path.display());
        return;
    };
    for l in lines {
        let _ = writeln!(f, "{l}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ENG-1078: a `for`/`foreach` header is under the loop around it, not under its own.
    #[test]
    fn loop_of_reads_a_for_header_outside_its_loop() {
        let tree: PCFNNode = serde_json::from_value(serde_json::json!({"kind": "block", "children": [
            {"kind": "for", "conditionLeaves": [{"kind": "call", "callsiteId": "bound"}],
             "children": [{"kind": "block", "children": [
                {"kind": "call", "callsiteId": "body"},
                {"kind": "foreach", "conditionLeaves": [{"kind": "call", "callsiteId": "inner-list"}],
                 "children": [{"kind": "call", "callsiteId": "inner-body"}]}]}]},
            {"kind": "foreach", "conditionLeaves": [{"kind": "call", "callsiteId": "list"}]},
            {"kind": "repeat", "conditionLeaves": [{"kind": "call", "callsiteId": "until"}]},
        ]}))
        .expect("a tree");
        let got = ["bound", "body", "inner-list", "inner-body", "list", "until"]
            .map(|id| loop_of(&tree, id));
        assert_eq!(got, [false, true, true, true, false, true].map(Some));
    }

    /// A target in a loop's body or its condition is under the loop; one in an `if` arm next
    /// to a loop is not; one no node holds is `None`.
    #[test]
    fn loop_of_reads_the_tree_structurally() {
        let tree: PCFNNode = serde_json::from_value(serde_json::json!({"kind": "block", "children": [
            {"kind": "call", "callsiteId": "straight"},
            {"kind": "while", "conditionLeaves": [{"kind": "call", "callsiteId": "cond"}],
             "children": [{"kind": "if", "children": [{"kind": "call", "callsiteId": "body"}]}]},
            {"kind": "if", "children": [{"kind": "call", "callsiteId": "arm"}],
             "elseChildren": [{"kind": "repeat", "children": [{"kind": "op", "operationId": "rep"}]}]},
        ]}))
        .expect("a tree");
        let got: Vec<Option<bool>> = ["straight", "cond", "body", "arm", "rep", "absent"]
            .iter()
            .map(|id| loop_of(&tree, id))
            .collect();
        assert_eq!(
            got,
            [
                Some(false),
                Some(true),
                Some(true),
                Some(false),
                Some(true),
                None
            ]
        );
    }
}
