//! D43 — event-IsHandled-skip. Port of al-sem
//! `src/detectors/d43-event-ishandled-skip.ts`.
//!
//! Flags a publisher whose `IsHandled` guard lets a subscriber skip the publisher's
//! default write: the caller guards table writes on an `IsHandled` actual, a
//! subscriber of that event sets `IsHandled := true`, but the subscriber does NOT
//! write the guarded table — so the default write is skipped and nothing replaces it.
//! ENG-746: one finding per (call site, subscriber). It names the tables written in the guarded
//! region and by the routines run from there (one call deep; a trigger or a table event's
//! subscriber that a guarded write runs is one too), and counts the tables their deeper calls may
//! write; a subscriber that skips only deeper ones gets a `possible` finding that names no table.
//! That happens when the guarded call only passes the work on (ENG-965).
//!
//! ## Substrate
//! - `enumerate_dispatch_sites` (ported below from al-sem `engine/dispatch-sites.ts`)
//!   walks `ctx.cone` (the relation's Cone payload) for caller→publisher edges, finds the publisher's
//!   `var Boolean` IsHandled formal, binds the caller's actual, and collects post-call
//!   `conditionReferences` guards + the caller's guarded table writes: since ENG-743 only
//!   the writes inside the code a TRUE IsHandled skips (`guarded_region`), never the
//!   caller's whole cone; a guard of another shape skips the site (`unknownGuardShape`).
//!   It follows `direct-call`, `variable-typed-call` and `object-run-resolved`
//!   edges. Admitting `variable-typed-call` (#271: calls through a codeunit,
//!   record or page variable, and `this.`) is a deliberate departure from the
//!   al-sem port, which walked bare calls and object runs only; the al-sem
//!   reference is retired.
//!   The IsHandled binding is unchanged, because argument indices exclude the
//!   receiver. `interface-dispatch` stays out: it is a may-call candidate set.
//! - `classify_subscriber` reads the subscriber's `var_assignments` + `has_branching`
//!   + `statement_tree` (CFN nesting) to decide mustSetTrue / maySetTrue / noSetTrue.
//! - `build_cross_extension_subscribers` (event_flow.rs) populates the finding's
//!   `cross_extension_subscribers`; `event_kind_of` populates `event_kind`.
//!
//! ## Substrate guard
//! If NO routine has any conditionReference AND there is ≥1 event subscriber, al-sem
//! pushes one warning diagnostic and bails with zero findings. The Rust port mirrors
//! the BAIL (the diagnostic is informational only and does not reach the byte-parity
//! surface, so it is dropped — DetectorOutput carries no diagnostics).
//!
//! Within-detector sort by `compareStrings(a.id, b.id)` (byte order). Fingerprint
//! computed PER-FINDING before the sort (al-sem computes it inside the loop).

use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeSet, HashMap, HashSet};

use crate::engine::l4::capability_cone::{CapabilityFact, configured_fact_test};
use crate::engine::l4::combined_graph::TypedEdge;
use crate::engine::l4::cone_derived::{fact_is_known_temp, write_op_bit};
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::event_flow::{event_kind_of, is_handled_re};
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, LooseSubject, SourceAnchor,
};
use crate::program::body::features::{
    JunctionGuards, PAnchor, PCFNNode, PConditionGuard, PConditionReference,
};
use crate::program::model::calls::{CallTarget, ConfiguredSites};
use crate::program::model::workspace::{Model, ModelRoutine};
use crate::program::resolve::edge::SourcePos;

use super::anchor_of;

pub(crate) const DETECTOR: &str = "d43-event-ishandled-skip";

// ===========================================================================
// DispatchSite substrate (port of al-sem engine/dispatch-sites.ts)
// ===========================================================================

/// The caller's actual variable bound to the publisher's IsHandled formal.
struct DispatchSiteHandledActual {
    /// Lowercased identifier name (the conditionReference match key).
    variable_name: String,
}

/// One caller→publisher dispatch site. Mirrors al-sem `DispatchSite`.
struct DispatchSite {
    event_id: String,
    caller_routine: String,
    callsite_id: String,
    raised_at: SourcePos,
    handled_actual: Option<DispatchSiteHandledActual>,
    /// Caller conditionReferences referencing the IsHandled actual AFTER the callsite.
    post_call_guards: Vec<PConditionReference>,
    /// ENG-743: the code a TRUE IsHandled skips ([`guarded_region`]); `None` when a post-call
    /// guard has a shape the region cannot be read from (the site gives no finding).
    region: Option<GuardedRegion>,
    /// ENG-743: the physical tables written inside `region` (the caller's own writes there,
    /// and the transitive writes of the calls made there). Not the caller's whole cone: that
    /// named, per site, mostly tables the guard does not cover.
    guarded_tables_written: Vec<String>,
    /// ENG-762: the same with what a configured dispatch in `region` may write
    /// (`ConeDerivedStore::code_only`'s rule).
    guarded_with_arms: BTreeSet<String>,
    /// ENG-746: the `near` part of `guarded_tables_written`: the caller's own writes in
    /// `region` and the OWN direct writes of each callee called there (one call deep). The
    /// rest are deeper may-writes of the callees' cones.
    guarded_near: BTreeSet<String>,
}

/// ENG-743: the operation and call-site ids inside the code a TRUE IsHandled skips.
#[derive(Default)]
struct GuardedRegion {
    ops: HashSet<String>,
    callsites: HashSet<String>,
}

impl GuardedRegion {
    /// Every operation and call-site id in `node` and below (conditions included: they run).
    fn collect(&mut self, node: &PCFNNode) {
        self.ops.extend(node.operation_id.iter().cloned());
        self.callsites.extend(node.callsite_id.iter().cloned());
        [&node.children, &node.else_children, &node.condition_leaves]
            .into_iter()
            .flatten()
            .flatten()
            .for_each(|c| self.collect(c));
    }
}

/// ENG-743: the code a TRUE IsHandled skips, from the guards' `if` statements in the caller's
/// `statement_tree`, or `None` when any guard has another shape:
/// - `if not IsHandled then S [else A]` -> S;
/// - `if IsHandled then [begin .. ;] exit[(..)] [end] [else S]` (the then-branch's last
///   top-level statement an `exit`) -> the statements after the `if` in each block that
///   holds it, up to the routine body (and S);
/// - `if IsHandled then A else S` -> S;
/// - `if X and not IsHandled then S` reads as `not IsHandled`, `if X or IsHandled then exit`
///   as `IsHandled` (a top-level conjunct or disjunct decides the whole condition).
///
/// `case`, loops, other compound conditions (`IsHandled and X`, `not IsHandled or X`),
/// `IsHandled = true`, or a guard the tree does not show (no tree, an untrusted body) are
/// unknown.
fn guarded_region(
    caller: &ModelRoutine,
    actual: &str,
    guards: &[PConditionReference],
) -> Option<GuardedRegion> {
    let tree = caller.statement_tree.as_deref()?;
    let mut region = GuardedRegion::default();
    for g in guards {
        let at = (
            g.statement_anchor.start_line,
            g.statement_anchor.start_column,
        );
        let mut path = Vec::new();
        let node = find_if(tree, at, &mut path)?;
        let is = |cg: &PConditionGuard, polarity: &str| {
            cg.identifier == actual && cg.polarity == polarity
        };
        // A top-level conjunct `not IsHandled` makes the whole `and` false (the then-branch is
        // skipped); a top-level disjunct `IsHandled` makes the whole `or` true. Any other mix
        // is unknown.
        let polarity = match (node.condition_guard.as_deref(), node.junction_guards()) {
            (Some(cg), _) if cg.identifier == actual => cg.polarity.as_str(),
            (None, Some(JunctionGuards::All(gs))) if gs.iter().any(|g| is(g, "negative")) => {
                "negative"
            }
            (None, Some(JunctionGuards::Any(gs))) if gs.iter().any(|g| is(g, "positive")) => {
                "positive"
            }
            _ => return None,
        };
        match polarity {
            "negative" => node
                .children
                .iter()
                .flatten()
                .for_each(|c| region.collect(c)),
            "positive" => {
                let then_exits = node
                    .children
                    .as_deref()
                    .is_some_and(|c| c.len() == 1 && ends_in_exit(&c[0]));
                if !then_exits && node.else_children.is_none() {
                    return None;
                }
                node.else_children
                    .iter()
                    .flatten()
                    .for_each(|c| region.collect(c));
                if then_exits {
                    // The rest of each enclosing sequence; an `if`'s other branch or a case's
                    // other arm is not "after" it.
                    for (parent, idx) in path {
                        if matches!(parent.kind.as_str(), "block" | "repeat") {
                            parent
                                .children
                                .iter()
                                .flatten()
                                .skip(idx + 1)
                                .for_each(|c| region.collect(c));
                        }
                    }
                }
            }
            _ => return None,
        }
    }
    Some(region)
}

/// The `if` node starting at `at`, with the (parent, child index) path down to it through
/// `children`. An `else` branch's parent is an `if`, never a sequence, so it needs no entry.
fn find_if<'a>(
    node: &'a PCFNNode,
    at: (u32, u32),
    path: &mut Vec<(&'a PCFNNode, usize)>,
) -> Option<&'a PCFNNode> {
    if node.kind == "if" && node.source_range.is_some_and(|(l, c, _, _)| (l, c) == at) {
        return Some(node);
    }
    for (i, c) in node.children.iter().flatten().enumerate() {
        path.push((node, i));
        if let Some(n) = find_if(c, at, path) {
            return Some(n);
        }
        path.pop();
    }
    node.else_children
        .iter()
        .flatten()
        .find_map(|c| find_if(c, at, path))
}

/// A branch whose last top-level statement is an unconditional `exit` (through `begin .. end`,
/// never inside a further `if`/`case`/loop). What runs before it runs only on the guard's path.
fn ends_in_exit(node: &PCFNNode) -> bool {
    match node.kind.as_str() {
        "exit" => true,
        "block" => node
            .children
            .as_deref()
            .and_then(|c| c.last())
            .is_some_and(ends_in_exit),
        _ => false,
    }
}

/// Where `row`'s call site or operation `id` starts.
fn site_start(row: &ModelRoutine, id: &str) -> Option<SourcePos> {
    let ops = row.effect_operations().map(|o| (&o.id, &o.source_anchor));
    let calls = row.call_sites.iter().map(|c| (&c.id, &c.source_anchor));
    let sites = row
        .operation_sites
        .iter()
        .map(|s| (&s.id, &s.source_anchor));
    ops.chain(calls)
        .chain(sites)
        .find(|(i, _)| *i == id)
        .map(|(_, a)| a.start())
}

/// A physical (not known-temp) table write fact.
fn is_physical_write(f: &CapabilityFact) -> bool {
    f.resource_kind == "table" && write_op_bit(f.op).is_some() && !fact_is_known_temp(f)
}

/// `/^boolean$/i` — case-insensitive exact "boolean".
fn is_boolean_type(type_text: &str) -> bool {
    type_text.eq_fold_identifier("boolean")
}

/// `enumerateDispatchSites` — bridge the event-flow substrate with d43's dispatch-site
/// guard analysis. A port, except that it also follows member calls (#271). ENG-254: the
/// sites themselves come from [`raise_sites`](crate::engine::l5::raise_sites::raise_sites),
/// the one owner of that rule (sorted as before: event id, caller, call site).
fn enumerate_dispatch_sites(
    ctx: &DetectorContext,
    routine_by_id: &HashMap<&str, &ModelRoutine>,
    configured: &ConfiguredSites,
) -> Vec<DispatchSite> {
    let mut out: Vec<DispatchSite> = Vec::new();

    let mut bound = Vec::new();
    for site in crate::engine::l5::raise_sites::raise_sites(
        &ctx.cone,
        &ctx.event_graph,
        &ctx.arm_rows,
        routine_by_id,
    ) {
        let (publisher, call_site) = (site.publisher, site.call_site);

        // Publisher's IsHandled-shaped formal: var Boolean matching IS_HANDLED_RE.
        let mut handled_formal_index: Option<usize> = None;
        for (i, p) in publisher.parameters.iter().enumerate() {
            if !p.is_var {
                continue;
            }
            if !is_boolean_type(&p.type_text) {
                continue;
            }
            if !is_handled_re(&p.name) {
                continue;
            }
            handled_formal_index = Some(i);
            break;
        }

        // Identify the caller's actual bound to the IsHandled formal.
        let mut handled_actual: Option<DispatchSiteHandledActual> = None;
        if let Some(idx) = handled_formal_index {
            // Primary: argumentBindings[idx].sourceVariableName (when sourceKind != unknown).
            let name_from_binding = call_site
                .argument_bindings
                .get(idx)
                .filter(|b| b.source_kind != "unknown")
                .and_then(|b| b.source_variable_name.as_ref())
                .filter(|n| !n.is_empty())
                .cloned();

            // Fallback: argumentTexts[idx], trimmed + lowercased.
            let name_from_text = if name_from_binding.is_none() {
                call_site
                    .argument_texts
                    .get(idx)
                    .map(|t| al_syntax::fold_identifier(t.trim()))
            } else {
                None
            };

            let var_name = name_from_binding.or(name_from_text);
            if let Some(vn) = var_name
                && !vn.is_empty()
            {
                handled_actual = Some(DispatchSiteHandledActual { variable_name: vn });
            }
        }
        bound.push((site, handled_actual));
    }

    // ENG-743: where each caller row re-binds an IsHandled actual: another raise site passing
    // it as its IsHandled actual, an assignment to it, or a call passing it to a formal that
    // is or may be `var`. A guard after that point may read a new value, not this site's.
    let pos = |a: &PAnchor| (a.start_line, a.start_column);
    let row_key = |r: &ModelRoutine| std::ptr::from_ref(r) as usize;
    let mut rebinds: HashMap<(usize, String), Vec<(u32, u32)>> = HashMap::new();
    for (site, ha) in &bound {
        if let Some(ha) = ha {
            let key = (
                row_key(site.caller),
                al_syntax::fold_identifier(&ha.variable_name),
            );
            if !rebinds.contains_key(&key) {
                let mut cuts: Vec<(u32, u32)> = site
                    .caller
                    .var_assignments
                    .iter()
                    .filter(|a| !a.lhs_is_member && a.lhs_name.eq_fold_identifier(&key.1))
                    .map(|a| pos(&a.source_anchor))
                    .collect();
                // A call that may change it: the variable passed where the callee's formal is
                // `var`, or may be (unresolved callee, no such formal, a builtin).
                for cs in &site.caller.call_sites {
                    // ENG-835: `NotKept` gives no callee, so the variable may be changed.
                    let callee = ctx
                        .site_edges
                        .get(site.caller, cs)
                        .edge()
                        .and_then(|e| match &e.target {
                            CallTarget::One(to) => routine_by_id.get(to.as_str()),
                            // No callee: the variable may be changed.
                            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
                        });
                    let passes_maybe_var =
                        (0..cs.argument_texts.len().max(cs.argument_bindings.len()))
                            .filter(|&i| {
                                let by_binding = cs.argument_bindings.get(i).is_some_and(|b| {
                                    b.source_variable_name
                                        .as_deref()
                                        .is_some_and(|n| n.eq_fold_identifier(&key.1))
                                });
                                let by_text = cs
                                    .argument_texts
                                    .get(i)
                                    .is_some_and(|t| t.trim().eq_fold_identifier(&key.1));
                                by_binding || by_text
                            })
                            .any(|i| {
                                callee
                                    .and_then(|r| r.parameters.get(i))
                                    .is_none_or(|p| p.is_var)
                            });
                    if passes_maybe_var {
                        cuts.push(pos(&cs.source_anchor));
                    }
                }
                rebinds.insert(key.clone(), cuts);
            }
            rebinds
                .get_mut(&key)
                .unwrap()
                .push(pos(&site.call_site.source_anchor));
        }
    }

    for (site, handled_actual) in bound {
        let (event_id, caller, call_site) = (site.event_id, site.caller, site.call_site);
        let callsite_id = &call_site.id;

        // Post-call conditionReferences from the CALLER's features, up to the actual's next
        // re-binding.
        let mut post_call_guards: Vec<PConditionReference> = Vec::new();
        if let Some(ha) = &handled_actual {
            let call = pos(&call_site.source_anchor);
            let actual_lower = al_syntax::fold_identifier(&ha.variable_name);
            let next_rebind = rebinds
                .get(&(row_key(caller), actual_lower.clone()))
                .into_iter()
                .flatten()
                .filter(|&&p| p > call)
                .min()
                .copied();
            for cref in &caller.condition_references {
                if cref.identifier != actual_lower {
                    continue;
                }
                let r = pos(&cref.reference_anchor);
                if r <= call || next_rebind.is_some_and(|n| r >= n) {
                    continue;
                }
                post_call_guards.push(cref.clone());
            }
        }

        let region = match &handled_actual {
            Some(ha) if !post_call_guards.is_empty() => guarded_region(
                caller,
                &al_syntax::fold_identifier(&ha.variable_name),
                &post_call_guards,
            ),
            _ => None,
        };

        out.push(DispatchSite {
            event_id: event_id.to_string(),
            caller_routine: caller.id.clone(),
            callsite_id: callsite_id.clone(),
            raised_at: call_site.source_anchor.start(),
            handled_actual,
            post_call_guards,
            region,
            guarded_tables_written: Vec::new(),
            guarded_with_arms: BTreeSet::new(),
            guarded_near: BTreeSet::new(),
        });
    }

    // Guarded writes (ENG-743): the caller's own physical writes inside the region, and the
    // transitive physical writes of every cone edge that leaves the caller from inside it (a
    // call site, or a record operation's trigger), as the cone's fold counts them.
    let callers: HashSet<&str> = out
        .iter()
        .filter(|s| s.region.is_some())
        .map(|s| s.caller_routine.as_str())
        .collect();
    let mut edges_by_from: HashMap<&str, Vec<&TypedEdge>> = HashMap::new();
    if !callers.is_empty() {
        for e in ctx.cone.iter() {
            if e.to.is_some() && callers.contains(e.from.as_str()) {
                edges_by_from.entry(e.from.as_str()).or_default().push(e);
            }
        }
    }
    for site in &mut out {
        let Some(region) = &site.region else {
            continue;
        };
        let inside = |op: &Option<String>, cs: &Option<String>| {
            op.as_ref().is_some_and(|o| region.ops.contains(o))
                || cs.as_ref().is_some_and(|c| region.callsites.contains(c))
        };
        // ENG-762: only a configured dispatch joins this raise and the write or call with one
        // of these ids: no code write of the region.
        let caller = site.caller_routine.as_str();
        let only_an_arm = |op: &Option<String>, cs: &Option<String>| {
            configured.regions.contains_key(caller)
                && [op, cs].into_iter().flatten().any(|id| {
                    routine_by_id
                        .get(caller)
                        .copied()
                        .into_iter()
                        .flat_map(|r| ctx.arm_rows.rows_or(caller, r))
                        .find_map(|r| site_start(r, id))
                        .is_some_and(|at| configured.only_an_arm_joins(caller, at, site.raised_at))
                })
        };
        let mut tables: BTreeSet<String> = BTreeSet::new();
        let mut arms: BTreeSet<String> = BTreeSet::new();
        let mut near: BTreeSet<String> = BTreeSet::new();
        if let Some(summary) = ctx.summaries.get(&site.caller_routine) {
            for f in summary.capability_facts_direct.iter() {
                if is_physical_write(f)
                    && !ctx.fact_fills_buffer(&site.caller_routine, f)
                    && let Some(t) = &f.resource_id
                    && inside(&f.witness_operation_id, &f.witness_callsite_id)
                {
                    if only_an_arm(&f.witness_operation_id, &f.witness_callsite_id) {
                        arms.insert(t.clone());
                    } else {
                        tables.insert(t.clone());
                        near.insert(t.clone());
                    }
                }
            }
        }
        for e in edges_by_from
            .get(site.caller_routine.as_str())
            .into_iter()
            .flatten()
        {
            if inside(&e.operation_id, &e.callsite_id)
                && let Some(to) = &e.to
            {
                let cone = ctx.cone_derived.code_and_arms();
                let fills = ctx.fills_only(to);
                let stored = |t: &String| !fills.contains(t);
                if !only_an_arm(&e.operation_id, &e.callsite_id) {
                    // ENG-746: the callee's own writes are near, but for one in an arm (ENG-762).
                    if let Some(s) = ctx.summaries.get(to) {
                        let in_arm = configured_fact_test(to, configured);
                        near.extend(
                            s.capability_facts_direct
                                .iter()
                                .filter(|f| is_physical_write(f) && !in_arm(f))
                                .filter_map(|f| f.resource_id.clone())
                                .filter(stored),
                        );
                    }
                    let by_code = cone.code.writes_physical_tables_of(to);
                    tables.extend(by_code.into_iter().filter(stored));
                }
                arms.extend(ctx.stored_with_arms(to).physical_writes.into_keys());
            }
        }
        arms.extend(tables.iter().cloned());
        site.guarded_with_arms = arms;
        site.guarded_near = near;
        site.guarded_tables_written = tables.into_iter().collect();
    }

    // Sort: eventId, callerRoutine, callsiteId (compareStrings).
    out.sort_by(|a, b| {
        a.event_id
            .cmp(&b.event_id)
            .then_with(|| a.caller_routine.cmp(&b.caller_routine))
            .then_with(|| a.callsite_id.cmp(&b.callsite_id))
    });

    out
}

// ===========================================================================
// classify_subscriber
// ===========================================================================

// The `MustSetTrue` / `MaySetTrue` / `NoSetTrue` variants share the `SetTrue`
// postfix by design — they mirror al-sem's classification semantics and the
// names are intentional (consistent with the al-sem source).
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetterClassification {
    MustSetTrue,
    MaySetTrue,
    NoSetTrue,
}

/// `isAssignmentNestedInTree` — true when the assignment's start position lands
/// inside a conditional/loop branch of the routine's `statement_tree`. Faithful
/// port (DFS with conditional-context tracking; start-position equality match).
fn is_assignment_nested_in_tree(assignment_anchor: &PAnchor, tree: Option<&PCFNNode>) -> bool {
    let Some(tree) = tree else {
        return false; // no tree → conservative: NOT nested.
    };
    let target_line = assignment_anchor.start_line;
    let target_col = assignment_anchor.start_column;

    fn is_conditional_kind(kind: &str) -> bool {
        matches!(
            kind,
            "if" | "while" | "repeat" | "for" | "foreach" | "case" | "case-branch"
        )
    }

    fn visit(
        node: &PCFNNode,
        in_conditional: bool,
        target_line: u32,
        target_col: u32,
        result: &mut bool,
    ) {
        if *result {
            return;
        }
        if let Some((sl, sc, _, _)) = node.source_range
            && sl == target_line
            && sc == target_col
        {
            *result = in_conditional;
            return;
        }
        let child_conditional = in_conditional || is_conditional_kind(&node.kind);
        if let Some(children) = &node.children {
            for c in children {
                visit(c, child_conditional, target_line, target_col, result);
                if *result {
                    return;
                }
            }
        }
        if let Some(else_children) = &node.else_children {
            for c in else_children {
                visit(c, true, target_line, target_col, result); // else is always conditional
                if *result {
                    return;
                }
            }
        }
    }

    let mut result = false;
    visit(tree, false, target_line, target_col, &mut result);
    result
}

/// `classifySubscriber` — mustSetTrue / maySetTrue / noSetTrue. Faithful port.
fn classify_subscriber(
    subscriber: &str,
    routine_by_id: &HashMap<&str, &ModelRoutine>,
) -> SetterClassification {
    let Some(r) = routine_by_id.get(subscriber).copied() else {
        return SetterClassification::NoSetTrue;
    };
    let sets: Vec<&crate::program::body::features::PVarAssignment> = r
        .var_assignments
        .iter()
        .filter(|a| is_handled_re(&a.lhs_name) && a.rhs_literal_value.as_deref() == Some("true"))
        .collect();
    if sets.is_empty() {
        return SetterClassification::NoSetTrue;
    }
    // ENG-175 (Fable): a leaf of a conditional expression (`IsHandled := C ? true : false`) sets
    // true only when its branch is chosen, as `if C then IsHandled := true` does.
    if sets.iter().all(|a| a.ternary_leaf) {
        return SetterClassification::MaySetTrue;
    }
    let sets: Vec<_> = sets.into_iter().filter(|a| !a.ternary_leaf).collect();
    // ENG-14 (§4.2 D): a body with no control tree is untrusted (it may have lost a
    // branch or an `exit`), so no setter is proven to run.
    if r.body_available && r.statement_tree.is_none() {
        return SetterClassification::MaySetTrue;
    }
    // hasBranching == false trivially means top-level → mustSetTrue (fast-path).
    if !r.has_branching {
        return SetterClassification::MustSetTrue;
    }
    // A top-level setter guarantees true unless an `exit` before it can leave the
    // routine first: `if not Applies then exit; ... IsHandled := true;` sets it on
    // some paths only (engine-switch S7.4 triage: CDO's eDocs Sending Profile
    // subscriber, reported "confirmed"/"always sets" though it overrides one
    // channel only).
    for setter in &sets {
        let a = &setter.source_anchor;
        if !is_assignment_nested_in_tree(a, r.statement_tree.as_deref())
            && !exit_before(r.statement_tree.as_deref(), (a.start_line, a.start_column))
        {
            return SetterClassification::MustSetTrue;
        }
    }
    SetterClassification::MaySetTrue
}

/// Whether the tree holds an `exit` that starts before `pos` (line, column).
fn exit_before(tree: Option<&PCFNNode>, pos: (u32, u32)) -> bool {
    fn visit(node: &PCFNNode, pos: (u32, u32)) -> bool {
        if node.kind == "exit"
            && let Some((sl, sc, _, _)) = node.source_range
            && (sl, sc) < pos
        {
            return true;
        }
        node.children
            .iter()
            .chain(node.else_children.iter())
            .flatten()
            .any(|c| visit(c, pos))
    }
    tree.is_some_and(|t| visit(t, pos))
}

/// `classifyConfidence` — the confidence ladder. Faithful port.
fn classify_confidence(site: &DispatchSite, setter: SetterClassification) -> &'static str {
    if site.post_call_guards.is_empty() {
        return "possible";
    }
    if setter == SetterClassification::MustSetTrue && site.handled_actual.is_some() {
        return "confirmed";
    }
    if setter == SetterClassification::MaySetTrue {
        return "likely";
    }
    "possible"
}

// ===========================================================================
// detect_d43
// ===========================================================================

pub fn detect_d43(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<crate::engine::l5::registry::DetectorOutput, crate::engine::l5::registry::DetectorError>
{
    use crate::engine::l5::registry::{
        CONFIGURED_COVER, CONFIGURED_ONLY, DetectorOutput, DetectorStats,
    };

    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    let mut skipped_no_guard = 0u64;
    let mut skipped_unknown_guard_shape = 0u64;
    let mut skipped_no_setter = 0u64;
    let mut skipped_configured_only = 0u64;
    let mut skipped_configured_cover = 0u64;

    // Substrate guard: no conditionReference anywhere AND ≥1 event subscriber → bail.
    let saw_any_condition_ref = ws
        .routines
        .iter()
        .any(|r| !r.condition_references.is_empty());
    let event_subscriber_count = ws
        .routines
        .iter()
        .filter(|r| r.kind == "event-subscriber")
        .count();
    if !saw_any_condition_ref && event_subscriber_count > 0 {
        // al-sem pushes a warning diagnostic + bails (mirrors index.ts ctx.diagnostics.push).
        // This diagnostic propagates to RunOutput.diagnostics and thence to the JSON envelope.
        return Ok(DetectorOutput {
            findings: Vec::new(),
            stats: DetectorStats::new(DETECTOR, 0, 0),
            diagnostics: vec![crate::engine::l5::registry::Diagnostic {
                severity: "warning".to_string(),
                stage: "detect".to_string(),
                message: format!(
                    "{}: conditionReferences substrate empty; dispatch-site detection limited",
                    DETECTOR
                ),
            }],
            d1_cohort_index: None,
        });
    }

    // eventKind per internal eventId.
    let mut event_kind_by_id: HashMap<&str, &'static str> = HashMap::new();
    for ev in &ctx.event_graph.events {
        event_kind_by_id.insert(ev.id.as_str(), event_kind_of(&ev.event_kind));
    }

    // Cross-extension subscriber lookup per event — shared, built once in ctx.
    let cross_ext_by_event = &ctx.cross_extension_subscribers;

    let sites = enumerate_dispatch_sites(ctx, &ctx.routine_by_id, &resolved.calls.configured);
    for site in &sites {
        if site.post_call_guards.is_empty() {
            skipped_no_guard += 1;
            continue;
        }
        if site.region.is_none() {
            skipped_unknown_guard_shape += 1;
            continue;
        }
        if site.guarded_with_arms.is_empty() {
            skipped_no_guard += 1;
            continue;
        }
        let subs = ctx
            .event_flow_indexes
            .subscribers_by_event
            .get(&site.event_id)
            .cloned()
            .unwrap_or_default();

        // Setters: subs classified as must/maySetTrue.
        let mut setters: Vec<(String, SetterClassification)> = Vec::new();
        for sub in &subs {
            let c = classify_subscriber(sub, &ctx.routine_by_id);
            if c != SetterClassification::NoSetTrue {
                setters.push((sub.clone(), c));
            }
        }
        if setters.is_empty() {
            skipped_no_setter += 1;
            continue;
        }

        // ENG-762: findings of this site dropped because the guarded write, or the setter's
        // own write, runs only through a configured dispatch.
        let (mut arm_only, mut arm_cover) = (false, false);

        // Coverage candidates: subs writing ≥1 guarded table. ENG-762: "no other writers" needs
        // a write NOT to happen, so both sides count the arms (else its severity would rise).
        let mut coverage_candidates_count = 0usize;
        for sub in &subs {
            let Some(r) = ctx.routine_by_id.get(sub.as_str()).copied() else {
                continue;
            };
            let Some(summary) = ctx.summaries.get(&r.id) else {
                continue;
            };
            if ctx
                .stored_with_arms(&summary.routine_id)
                .physical_writes
                .keys()
                .any(|t| site.guarded_with_arms.contains(t))
            {
                coverage_candidates_count += 1;
            }
        }

        for (setter, classification) in &setters {
            candidates += 1;
            let Some(r) = ctx.routine_by_id.get(setter.as_str()).copied() else {
                continue;
            };
            let Some(summary) = ctx.summaries.get(&r.id) else {
                continue;
            };
            // ENG-762: "the setter does not write it" counts the setter's arms.
            let cone = ctx.cone_derived.code_and_arms();
            let fills = ctx.fills_only(&summary.routine_id);
            let mut setter_code = cone.code.writes_physical_tables_of(&summary.routine_id);
            setter_code.retain(|t| !fills.contains(t));
            let setter_writes = ctx.stored_with_arms(&summary.routine_id).physical_writes;
            // ENG-746: the near tables it does not write are named, the deep ones counted.
            let (missing_near, missing_deep): (Vec<&String>, Vec<&String>) = site
                .guarded_tables_written
                .iter()
                .filter(|t| !setter_writes.contains_key(*t))
                .partition(|t| site.guarded_near.contains(*t));
            arm_cover |= site
                .guarded_tables_written
                .iter()
                .any(|t| setter_writes.contains_key(t) && !setter_code.contains(t));
            arm_only |= site.guarded_with_arms.iter().any(|t| {
                !site.guarded_tables_written.contains(t) && !setter_writes.contains_key(t)
            });
            if missing_near.is_empty() && missing_deep.is_empty() {
                continue;
            }
            let coverage_status = if coverage_candidates_count > 0 {
                "candidate-coverage"
            } else {
                "no-other-writers"
            };
            let severity_base = if coverage_status == "candidate-coverage" {
                "medium"
            } else {
                "high"
            };
            // Only deep may-writes skipped: possible.
            let confidence_level = if missing_near.is_empty() {
                "possible"
            } else {
                classify_confidence(site, *classification)
            };
            let severity = if confidence_level == "possible" {
                match severity_base {
                    "high" => "medium",
                    "medium" => "low",
                    other => other,
                }
            } else {
                severity_base
            };

            let caller = ctx.routine_by_id.get(site.caller_routine.as_str()).copied();

            let deep = match missing_deep.len() {
                0 => String::new(),
                n => format!(
                    "{n} table{} that deeper calls may write",
                    if n == 1 { "" } else { "s" }
                ),
            };
            let near = missing_near
                .iter()
                .map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let not_written = match (near.is_empty(), deep.is_empty()) {
                (true, _) => deep,
                (false, true) => near,
                (false, false) => format!("{near} (and {deep})"),
            };
            let root_cause_key = format!(
                "d43/{}|{}|{}|{}",
                site.event_id, site.caller_routine, site.callsite_id, setter
            );

            // Evidence step 1: dispatch site (caller anchor, fallback to subscriber anchor).
            let guard_via = site
                .handled_actual
                .as_ref()
                .map(|h| h.variable_name.clone())
                .unwrap_or_else(|| "IsHandled".to_string());
            let step1_anchor: SourceAnchor = match caller {
                Some(c) => anchor_of(&c.source_anchor, c),
                None => anchor_of(&r.source_anchor, r),
            };
            let step1 = EvidenceStep {
                routine_id: site.caller_routine.clone(),
                operation_id: None,
                callsite_id: Some(site.callsite_id.clone()),
                loop_id: None,
                source_anchor: step1_anchor,
                note: format!(
                    "dispatch site for {}; guard via {}",
                    site.event_id, guard_via
                ),
            };
            // Evidence step 2: subscriber.
            let setter_note = if *classification == SetterClassification::MustSetTrue {
                "always"
            } else {
                "may"
            };
            let step2 = EvidenceStep {
                routine_id: setter.clone(),
                operation_id: None,
                callsite_id: None,
                loop_id: None,
                source_anchor: anchor_of(&r.source_anchor, r),
                note: format!("subscriber {setter_note} set IsHandled := true"),
            };

            let cross_ext = cross_ext_by_event
                .get(&site.event_id)
                .filter(|v| !v.is_empty())
                .cloned();

            let mut finding = Finding {
                    id: root_cause_key.clone(),
                    root_cause_key: root_cause_key.clone(),
                    detector: DETECTOR.to_string(),
                    title: "Event subscriber sets IsHandled but does not perform the publisher's default write".into(),
                    root_cause: format!(
                        "Caller {} guards table writes on IsHandled; subscriber {} sets it true but doesn't write {}. coverage={}",
                        site.caller_routine, setter, not_written, coverage_status
                    ),
                    severity: severity.to_string(),
                    confidence: FindingConfidence {
                        level: confidence_level.to_string(),
                        capped_by: None,
                        evidence: Vec::new(),
                    },
                    primary_location: anchor_of(&r.source_anchor, r),
                    evidence_path: vec![step1, step2],
                    additional_paths: None,
                    affected_objects: Vec::new(),
                    affected_tables: missing_near.iter().map(|t| t.as_str().into()).collect(),
                    fix_options: vec![FixOption {
                        description: "Either perform the missing write in the subscriber, or stop setting IsHandled := true.".into(),
                        safety: "high".into(),
                    }],
                    provenance: vec![Evidence {
                        source: "tree-sitter",
                        note: None,
                    }],
                    actionable_anchor: None,
                    fingerprint: None,
                    event_kind: event_kind_by_id.get(site.event_id.as_str()).map(|s| s.to_string()),
                    cross_extension_subscribers: cross_ext,
                    cohort_contexts: None,
                    // #252: the event and the dispatching caller's OBJECT; the caller routine,
                    // its call site and the setter drop, so a move inside the caller's object
                    // keeps it (FR3). ENG-746: the tables are a derived set, not `own_table`.
                    loose_subject: Some(LooseSubject {
                        object_id: None,
                        key: format!(
                            "d43/{}|{}",
                            site.event_id,
                            caller.map_or("?", |c| c.object_id.as_str())
                        ),
                        own_table: false,
                    }),
                };
            finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
            findings.push(finding);
        }
        skipped_configured_only += u64::from(arm_only);
        skipped_configured_cover += u64::from(arm_cover);
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    stats.add_skip("other", skipped_no_guard + skipped_no_setter);
    stats.add_skip("unknownGuardShape", skipped_unknown_guard_shape);
    stats.add_skip(CONFIGURED_ONLY, skipped_configured_only);
    stats.add_skip(CONFIGURED_COVER, skipped_configured_cover);
    Ok(DetectorOutput::no_diag(findings, stats))
}

#[cfg(test)]
mod eng14_tests {
    use super::*;

    /// ENG-14 (§4.2 D, A6): a subscriber whose body has no control tree is untrusted
    /// (the assembly drops the tree of a parse-incomplete routine or one with a
    /// statement the lowerer could not lower), so its `IsHandled := true` is not proven
    /// to run. Precondition stated by hand: `body_available`, no tree, and
    /// `has_branching: false`, which the fast path read as "top-level, must set".
    /// Break: drop the untrusted check (the fast path answers `MustSetTrue`).
    #[test]
    fn an_untrusted_subscriber_only_may_set_is_handled() {
        let mut r = crate::engine::l5::test_support::routine("sub", "procedure");
        assert!(r.body_available && r.statement_tree.is_none() && !r.has_branching);
        r.var_assignments
            .push(crate::program::body::features::PVarAssignment {
                lhs_name: "IsHandled".to_string(),
                rhs_literal_value: Some("true".to_string()),
                source_anchor: crate::engine::l5::test_support::dummy_anchor(),
                rhs_identifier: None,
                rhs_member: None,
                lhs_is_member: false,
                lhs_text: "IsHandled".to_string(),
                rhs_text: None,
                ternary_leaf: false,
                rhs_string_literal: None,
            });
        let by_id: HashMap<&str, &ModelRoutine> = HashMap::from([("sub", &r)]);
        assert_eq!(
            classify_subscriber("sub", &by_id),
            SetterClassification::MaySetTrue
        );
    }

    /// ENG-175 (Fable): `IsHandled := C ? true : false` gives a `true` row only as one leaf of a
    /// conditional expression, so it may set true, as the `if` form does; a plain top-level
    /// setter in the same routine shape must. The routine has no branching and a trusted body
    /// (no tree to read), so only the leaf flag can tell the two apart.
    ///
    /// Discrimination (2026-11-23): `classify_subscriber` ignoring `ternary_leaf` answers
    /// MustSetTrue for the leaf row: fails; restored, passes.
    #[test]
    fn a_ternary_leaf_setter_only_may_set_is_handled() {
        let setter = |ternary_leaf| {
            let mut r = crate::engine::l5::test_support::routine("sub", "procedure");
            r.body_available = false;
            assert!(!r.has_branching, "precondition: the fast path applies");
            r.var_assignments
                .push(crate::program::body::features::PVarAssignment {
                    lhs_name: "IsHandled".to_string(),
                    rhs_literal_value: Some("true".to_string()),
                    source_anchor: crate::engine::l5::test_support::dummy_anchor(),
                    rhs_identifier: None,
                    rhs_member: None,
                    lhs_is_member: false,
                    lhs_text: "IsHandled".to_string(),
                    rhs_text: None,
                    ternary_leaf,
                    rhs_string_literal: None,
                });
            let by_id: HashMap<&str, &ModelRoutine> = HashMap::from([("sub", &r)]);
            classify_subscriber("sub", &by_id)
        };
        assert_eq!(
            setter(false),
            SetterClassification::MustSetTrue,
            "precondition"
        );
        assert_eq!(setter(true), SetterClassification::MaySetTrue);
    }
}

/// ENG-743: d43 names only the tables written in the code a TRUE IsHandled skips. Each caller
/// writes tables outside its guard too (the measured flood's shape: a large cone, a narrow
/// guard), and each subscriber only sets `IsHandled := true` (the test-mock shape).
///
/// Discrimination (2026-12-19): the old whole-cone rule (`guarded_tables_written =
/// writes_physical_tables_of(caller)`) fails rows 1-3 (Post1 {50100,50101,50102} vs {50101};
/// Post2 {50100..50103} vs {50101,50102}; Post3 {50100,50103} vs {50103}); restored, they pass.
/// Treating a guard with no simple `condition_guard` as the exit shape fails row 4 (Post4
/// {50101} vs {}); restored, it passes. (Row 4 was then `IsHandled or Flag`; it is now
/// `(IsHandled = true) or Flag`, since a top-level disjunct `IsHandled` is read.)
/// Reading `and` with `not IsHandled` as unknown fails row 5 ({} vs {50101}) and row 4's count
/// (2 vs 1); reading `or` with `IsHandled` as unknown fails row 6 the same way; restored, they
/// pass. Counting every later reference as a guard (no re-binding cut) fails row 7 (onbefore7
/// {50101,50102} vs {50101}); restored, it passes. Ignoring a call that passes the actual to
/// a `var` formal fails row 8 (Post8 {50101} vs {}); restored, it passes. (The row 5/6
/// counts "2 vs 1" above were taken before row 10 existed; today they read 3 vs 2.)
/// The old exactly-one-exit rule fails row 9 (Post9 {} vs {50101}) and row 4's count (3 vs 2);
/// accepting an exit nested in a further `if` fails row 10 (Post10 {50101} vs {}) and row 4's
/// count (1 vs 2); restored, they pass.
#[cfg(test)]
mod eng743_tests {
    use super::*;
    use crate::engine::l5::registry::substrate;
    use std::collections::BTreeSet;

    const SRC: &str = r#"
table 50100 "T A" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
table 50101 "T B" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
table 50102 "T C" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
table 50103 "T D" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }

codeunit 50100 Pub
{
    procedure Post1()
    var
        IsHandled: Boolean;
        A: Record "T A";
        C: Record "T C";
    begin
        A.Insert();
        OnBefore1(IsHandled);
        if not IsHandled then
            PasswordProtect();
        C.Insert();
    end;

    procedure Post2(Flag: Boolean)
    var
        IsHandled: Boolean;
        A: Record "T A";
        B: Record "T B";
        D: Record "T D";
    begin
        A.Insert();
        OnBefore2(IsHandled);
        if Flag then begin
            if IsHandled then
                exit;
            B.Insert();
        end else
            D.Insert();
        WriteC();
    end;

    procedure Post3()
    var
        IsHandled: Boolean;
        A: Record "T A";
        D: Record "T D";
    begin
        OnBefore3(IsHandled);
        if IsHandled then
            A.Modify()
        else
            D.Insert();
    end;

    procedure Post4(Flag: Boolean)
    var
        IsHandled: Boolean;
        B: Record "T B";
    begin
        OnBefore4(IsHandled);
        if (IsHandled = true) or Flag then
            exit;
        B.Insert();
    end;

    procedure Post5(Flag: Boolean)
    var
        IsHandled: Boolean;
        B: Record "T B";
        C: Record "T C";
    begin
        OnBefore5(IsHandled);
        if Flag and not IsHandled then
            B.Insert();
        C.Insert();
    end;

    procedure Post6(Flag: Boolean)
    var
        IsHandled: Boolean;
        A: Record "T A";
        B: Record "T B";
    begin
        A.Insert();
        OnBefore6(IsHandled);
        if Flag or IsHandled then
            exit;
        B.Insert();
    end;

    procedure Post7()
    var
        IsHandled: Boolean;
        B: Record "T B";
        C: Record "T C";
    begin
        OnBefore7(IsHandled);
        if not IsHandled then
            B.Insert();
        IsHandled := false;
        OnBefore8(IsHandled);
        if IsHandled then
            exit;
        C.Insert();
    end;

    procedure Post8()
    var
        IsHandled: Boolean;
        B: Record "T B";
    begin
        OnBefore9(IsHandled);
        Helper(IsHandled);
        if not IsHandled then
            B.Insert();
    end;

    local procedure Helper(var IsHandled: Boolean)
    begin
    end;

    procedure Post9()
    var
        IsHandled: Boolean;
        Flag: Boolean;
        A: Record "T A";
        B: Record "T B";
    begin
        OnBefore10(IsHandled);
        if IsHandled then begin
            Flag := true;
            A.Modify();
            exit;
        end;
        B.Insert();
    end;

    procedure Post10(Flag: Boolean)
    var
        IsHandled: Boolean;
        B: Record "T B";
    begin
        OnBefore11(IsHandled);
        if IsHandled then begin
            if Flag then
                exit;
        end;
        B.Insert();
    end;

    local procedure PasswordProtect()
    var
        B: Record "T B";
    begin
        B.Insert();
    end;

    local procedure WriteC()
    var
        C: Record "T C";
    begin
        C.Insert();
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore1(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore2(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore3(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore4(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore5(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore6(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore7(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore8(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore9(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore10(var IsHandled: Boolean)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnBefore11(var IsHandled: Boolean)
    begin
    end;
}

codeunit 50101 Mock
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore1', '', false, false)]
    local procedure M1(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore2', '', false, false)]
    local procedure M2(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore3', '', false, false)]
    local procedure M3(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore4', '', false, false)]
    local procedure M4(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore5', '', false, false)]
    local procedure M5(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore6', '', false, false)]
    local procedure M6(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore7', '', false, false)]
    local procedure M7(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore8', '', false, false)]
    local procedure M8(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore9', '', false, false)]
    local procedure M9(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore10', '', false, false)]
    local procedure M10(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBefore11', '', false, false)]
    local procedure M11(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;
}
"#;

    /// d43's findings and its `unknownGuardShape` count on [`SRC`].
    fn run() -> (Model, Vec<Finding>, u64) {
        let m = crate::engine::l5::test_support::inline_model(&[("src/T.al", SRC)]);
        let (findings, unknown) = {
            let owned =
                crate::engine::l5::detector_context::build_detector_context(&m, substrate::ALL);
            let out = detect_d43(&m, &owned.ctx()).expect("d43 runs");
            let unknown = out
                .stats
                .skipped
                .get("unknownGuardShape")
                .copied()
                .unwrap_or(0);
            (out.findings, unknown)
        };
        (m, findings, unknown)
    }

    /// The table numbers `caller`'s findings name (`affected_tables`).
    fn tables_for(m: &Model, findings: &[Finding], caller: &str) -> BTreeSet<String> {
        tables_for_event(m, findings, caller, "")
    }

    /// [`tables_for`], of the findings whose key holds `event` (the event id's last part).
    fn tables_for_event(
        m: &Model,
        findings: &[Finding],
        caller: &str,
        event: &str,
    ) -> BTreeSet<String> {
        let id = &m
            .workspace
            .routines
            .iter()
            .find(|r| r.name == caller)
            .expect("caller")
            .id;
        findings
            .iter()
            .filter(|f| f.root_cause_key.contains(&format!("|{id}|")))
            .filter(|f| f.root_cause_key.contains(&format!("/event/{event}")))
            .flat_map(|f| f.affected_tables.iter())
            .map(|t| t.rsplit('/').next().unwrap().to_string())
            .collect()
    }

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// Row 1, `if not IsHandled then PasswordProtect();` (CreateDocuments:390's shape): only
    /// PasswordProtect's table, not the caller's writes before the call or after the `if`.
    #[test]
    fn a_negative_guard_names_only_its_branchs_tables() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post1"), set(&["50101"]));
    }

    /// Row 2, `if IsHandled then exit;` inside an `if Flag then begin .. end else ..`: the
    /// statements after it in its block and after the outer `if` (a call), not the writes
    /// before the call nor the outer `else` branch.
    #[test]
    fn an_exit_guard_names_only_the_writes_after_it() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post2"), set(&["50101", "50102"]));
    }

    /// Row 3, `if IsHandled then A.Modify() else D.Insert()`: the `else` branch only.
    #[test]
    fn a_positive_guard_with_else_names_only_the_else_tables() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post3"), set(&["50103"]));
    }

    /// Row 4, `if (IsHandled = true) or Flag then exit;`: no operand is a guard the tree reads,
    /// so the region is unknown: no finding, and the site is counted (with row 10's: 2).
    #[test]
    fn an_unreadable_guard_gives_no_finding_and_is_counted() {
        let (m, f, unknown) = run();
        assert_eq!(tables_for(&m, &f, "Post4"), BTreeSet::new());
        assert_eq!(unknown, 2);
    }

    /// Row 5, `if Flag and not IsHandled then B.Insert();`: a true IsHandled makes the `and`
    /// false, so the then-branch is skipped; the write after the `if` is not.
    #[test]
    fn a_conjunct_not_is_handled_names_the_then_branch() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post5"), set(&["50101"]));
    }

    /// Row 6, `if Flag or IsHandled then exit;`: a true IsHandled makes the `or` true, so the
    /// rest is skipped; the write before the call is not.
    #[test]
    fn a_disjunct_is_handled_with_exit_names_the_rest() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post6"), set(&["50101"]));
    }

    /// Row 7, one variable for two events, re-bound by `IsHandled := false` before the second
    /// raise: the second event's `if IsHandled then exit; C.Insert();` is not the first
    /// site's guard, so the first site names only its own branch.
    #[test]
    fn a_rebound_actual_ends_the_first_sites_guards() {
        let (m, f, _) = run();
        assert_eq!(
            tables_for_event(&m, &f, "Post7", "onbefore7"),
            set(&["50101"])
        );
        assert_eq!(
            tables_for_event(&m, &f, "Post7", "onbefore8"),
            set(&["50102"])
        );
    }

    /// Row 8, `OnBefore9(IsHandled); Helper(IsHandled); if not IsHandled then B.Insert();`:
    /// `Helper` takes it as `var` and may change it, so the `if` is not the raise's guard and
    /// no guard is left: no finding.
    #[test]
    fn a_var_argument_pass_ends_the_sites_guards() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post8"), BTreeSet::new());
    }

    /// Row 9, `if IsHandled then begin Flag := true; A.Modify(); exit; end; B.Insert();` (a
    /// common BC shape): the then-branch ends in `exit`, so the rest is skipped;
    /// `A.Modify()` runs only when IsHandled is true, so it is not.
    #[test]
    fn a_then_branch_ending_in_exit_names_the_rest() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post9"), set(&["50101"]));
    }

    /// Row 10, `if IsHandled then begin if Flag then exit; end; B.Insert();`: the exit is
    /// nested in a further `if`, so a true IsHandled may still reach `B.Insert()`: an unknown
    /// shape, no finding (row 4's test counts it).
    #[test]
    fn a_nested_exit_is_an_unknown_shape() {
        let (m, f, _) = run();
        assert_eq!(tables_for(&m, &f, "Post10"), BTreeSet::new());
    }
}

/// ENG-746: one finding per (call site, subscriber). The guard skips `A.Insert(); Mid();`;
/// `Mid` writes "N B" itself and calls `Deep`, which writes "N B", "N C" and "N D". So "N A" (the
/// region's own) and "N B" (the callee's own) are near, "N C" and "N D" are deep. S1 writes
/// nothing, S2 writes the near tables only, S3 all four; each sets `IsHandled := true`.
///
/// Breaks (2026-12-21), each red on its row, green when reverted: 1, one finding per missed
/// table; 2, the deep tables in `affected_tables`; 3, `continue` when no near table is missed;
/// 4, the callee's own writes left out of `near`.
#[cfg(test)]
mod eng746_tests {
    use super::*;
    use crate::engine::l5::registry::substrate;

    const SRC: &str = r#"
table 50110 "N A" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
table 50111 "N B" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
table 50112 "N C" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
table 50113 "N D" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }

codeunit 50110 Pub
{
    procedure Post()
    var
        IsHandled: Boolean;
        A: Record "N A";
    begin
        OnBeforePost(IsHandled);
        if not IsHandled then begin
            A.Insert();
            Mid();
        end;
    end;

    local procedure Mid()
    var
        B: Record "N B";
        C: Record "N C";
        TempD: Record "N D" temporary;
    begin
        B.Insert();
        if C.FindFirst() then;
        TempD.Insert();
        Deep();
    end;

    local procedure Deep()
    var
        B: Record "N B";
        C: Record "N C";
        D: Record "N D";
    begin
        B.Insert();
        C.Insert();
        D.Insert();
    end;

    [IntegrationEvent(false, false)]
    procedure OnBeforePost(var IsHandled: Boolean)
    begin
    end;
}

codeunit 50111 Subs
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBeforePost', '', false, false)]
    local procedure S1(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBeforePost', '', false, false)]
    local procedure S2(var IsHandled: Boolean)
    var
        A: Record "N A";
        B: Record "N B";
    begin
        A.Insert();
        B.Insert();
        IsHandled := true;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBeforePost', '', false, false)]
    local procedure S3(var IsHandled: Boolean)
    var
        A: Record "N A";
        B: Record "N B";
        C: Record "N C";
        D: Record "N D";
    begin
        A.Insert();
        B.Insert();
        C.Insert();
        D.Insert();
        IsHandled := true;
    end;
}
"#;

    /// d43's findings on [`SRC`], by the setter's routine name.
    fn by_setter() -> HashMap<String, Vec<Finding>> {
        by_setter_of(&crate::engine::l5::test_support::inline_model(&[(
            "src/T.al", SRC,
        )]))
    }

    fn by_setter_of(m: &Model) -> HashMap<String, Vec<Finding>> {
        let owned = crate::engine::l5::detector_context::build_detector_context(m, substrate::ALL);
        let out = detect_d43(m, &owned.ctx()).expect("d43 runs");
        let mut by: HashMap<String, Vec<Finding>> = HashMap::new();
        for f in out.findings {
            let name = m
                .workspace
                .routines
                .iter()
                .find(|r| r.id == f.evidence_path[1].routine_id)
                .expect("setter")
                .name
                .clone();
            by.entry(name).or_default().push(f);
        }
        by
    }

    /// Table numbers a finding names.
    fn named(f: &Finding) -> Vec<String> {
        f.affected_tables
            .iter()
            .map(|t| t.rsplit('/').next().unwrap().to_string())
            .collect()
    }

    /// Row 1: S1 misses four tables and gets one finding; S3 misses none and gets none.
    #[test]
    fn one_finding_per_site_and_subscriber() {
        let by = by_setter();
        assert_eq!(by.get("S1").map(Vec::len), Some(1), "{by:?}");
        assert_eq!(by.get("S2").map(Vec::len), Some(1), "{by:?}");
        assert!(!by.contains_key("S3"), "{by:?}");
    }

    /// Row 2: the near tables are named, the deep ones counted in the root cause. "N B" is both
    /// and counts as near; `Mid` only reads "N C" and writes "N D" only in a temporary record, so
    /// both stay deep (break: the callee's `is_physical_write` filter dropped -> they are named).
    #[test]
    fn near_tables_are_named_and_deep_ones_counted() {
        let by = by_setter();
        let f = &by["S1"][0];
        assert_eq!(named(f), ["50110", "50111"]);
        assert!(
            f.root_cause
                .contains("(and 2 tables that deeper calls may write)"),
            "{}",
            f.root_cause
        );
        assert_eq!(f.confidence.level, "confirmed");
        assert_eq!(f.severity, "medium");
    }

    /// Row 3: S2 writes every near table but not the deep ones: it still fires, `possible` and
    /// one severity step lower than S1, naming no table (break: the step dropped -> `medium`).
    #[test]
    fn a_deep_only_skip_fires_as_possible_naming_no_table() {
        let by = by_setter();
        let f = &by.get("S2").expect("S2 fires")[0];
        assert!(named(f).is_empty(), "{:?}", named(f));
        assert_eq!(f.confidence.level, "possible");
        assert_eq!(f.severity, "low");
        assert!(
            f.root_cause
                .contains("doesn't write 2 tables that deeper calls may write"),
            "{}",
            f.root_cause
        );
    }

    /// Row 4: `Mid`'s own write of "N B" is near (one call deep), so it is named.
    #[test]
    fn a_callees_own_write_is_near() {
        let by = by_setter();
        assert!(named(&by["S1"][0]).contains(&"50111".to_string()));
    }

    /// ENG-762: the guarded code calls the workflow dispatcher, which writes "N A" itself only in
    /// an arm, and by code only through `Deep`: a deep table, so `possible` and not named
    /// (break: `!in_arm(f)` dropped from `near` -> it is named).
    #[test]
    fn a_callees_write_in_a_configured_arm_is_not_near() {
        let src = r#"
table 50110 "N A" { fields { field(1; "No."; Code[20]) { } } keys { key(PK; "No.") { } } }
table 50127 "Workflow Step Instance" { fields { field(1; ID; Guid) { } } }
table 50128 "Workflow Response" { fields { field(1; "Function Name"; Code[128]) { } } }

codeunit 50129 "Workflow Response Handling"
{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
        A: Record "N A";
    begin
        case WorkflowResponse."Function Name" of
            PostCode():
                A.Insert();
        end;
        Deep();
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;

    local procedure Deep()
    var
        A: Record "N A";
    begin
        A.Insert();
    end;
}

codeunit 50110 Pub
{
    procedure Post()
    var
        IsHandled: Boolean;
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        OnBeforePost(IsHandled);
        if not IsHandled then
            Handling.ExecuteResponse(V, StepInstance, V);
    end;

    [IntegrationEvent(false, false)]
    procedure OnBeforePost(var IsHandled: Boolean)
    begin
    end;
}

codeunit 50111 Subs
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Pub, 'OnBeforePost', '', false, false)]
    local procedure S1(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;
}
"#;
        // The dispatcher is Base App's: its app id is part of the catalog entry.
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("src/T.al".to_string(), src.to_string())],
            "437dbf0e-84ff-417a-965d-ed2bb9650972",
        );
        assert_eq!(
            m.calls.configured.sites.len(),
            1,
            "precondition: one dispatcher"
        );
        let by = by_setter_of(&m);
        let f = &by.get("S1").expect("S1 fires")[0];
        assert!(named(f).is_empty(), "{:?}", named(f));
        assert_eq!(f.confidence.level, "possible");
    }
}
