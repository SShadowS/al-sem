//! Constant-argument guards (engine-switch S8, triage D gap 2).
//!
//! A write or `Commit` inside `if Flag then ...` runs only when the
//! caller passes `Flag = true`. A dependency's activation code reaches
//! its cache writes only through a procedure with such a parameter,
//! and every route from a workspace subscriber passes a literal `false`; one
//! other caller there passes `true`, so no per-routine fact can prune the write.
//! The answer depends on the call path, exactly like a `var` record parameter's
//! temp state, and is carried the same way: a capability-cone entry records the
//! parameter values it REQUIRES ([`Req`]), in the frame of the routine whose
//! cone holds it, and each call edge substitutes the caller's argument
//! ([`across_edge`]): a literal that contradicts drops the fact, a literal that
//! agrees drops the requirement, and a forwarded parameter re-anchors it.
//!
//! A requirement is only ever DROPPED when it cannot be tracked, which makes the
//! fact unconditional again: the pre-guard behaviour. Only a literal that
//! contradicts removes a fact.
//!
//! A parameter is USABLE as a guard only when its value is the caller's
//! argument for the whole body: a by-value `Boolean`, never an assignment
//! target, never a loop variable, and never passed to a `var` parameter (or to a callee whose
//! parameters are not known). Guards come from `if` nodes whose
//! `condition_guard` names a usable parameter (`P`, `not P`, `P = false`), from
//! the simple guards among the operands of an `and` chain (they guard the THEN
//! branch) or an `or` chain (their negations guard the ELSE branch,
//! `PCFNNode::junction_guards`), and from the early exit `if <guard> then
//! exit;`, which guards the statements that follow it in the same block.

use al_syntax::IdentifierFoldExt;
use std::collections::HashMap;

use crate::program::body::features::{
    JunctionGuards, PCFNNode, PCallSite, PConditionGuard, ValueFact,
};
use crate::program::model::workspace::ModelRoutine;

/// `(parameter index, required value)` in one routine's frame.
pub(crate) type Req = (u32, bool);

/// Longer requirement lists are dropped (the fact becomes unconditional):
/// keeps the number of distinct cone keys per fact small.
const MAX_REQS: usize = 4;

/// One routine's guard frame.
#[derive(Debug, Default)]
pub(crate) struct FrameGuards {
    /// Usable guard parameters: index set.
    pub usable: Vec<u32>,
    /// Operation id / call-site id -> the requirements that must hold for it to
    /// run. Sites with no requirement are absent.
    pub by_site: HashMap<String, Vec<Req>>,
}

/// Sorted, conflict-free union of two requirement lists. `None` when they
/// require opposite values of one parameter (the site can never run).
pub(crate) fn conjoin(a: &[Req], b: &[Req]) -> Option<Vec<Req>> {
    let mut out: Vec<Req> = a.to_vec();
    for &(i, v) in b {
        match out.iter().find(|(j, _)| *j == i) {
            Some(&(_, w)) if w != v => return None,
            Some(_) => {}
            None => out.push((i, v)),
        }
    }
    out.sort_unstable();
    if out.len() > MAX_REQS {
        out.clear();
    }
    Some(out)
}

/// Whether `r` hands its parameter `p` to a call argument that may write it
/// (`passes_by_value(callsite_id, argument_index)` false there). An argument is `p` when it
/// binds to `p` or when its text is `p`'s name, quoted or not: a name under `with R do` binds to
/// no symbol (it may be R's field), yet it may still be `p` and be written (sol on ENG-30). One
/// rule for every frame that needs a parameter unchanged.
pub(crate) fn passes_param_unsafely(
    r: &ModelRoutine,
    p: &crate::program::model::workspace::ModelParameter,
    passes_by_value: impl Fn(&str, u32) -> bool,
) -> bool {
    let name = p.name.trim().trim_matches('"');
    r.call_sites.iter().any(|cs| {
        cs.argument_bindings.iter().any(|b| {
            b.source_kind == "parameter"
                && b.source_parameter_index == Some(p.index)
                && !passes_by_value(&cs.id, b.parameter_index)
        }) || cs.argument_texts.iter().enumerate().any(|(k, a)| {
            a.trim().trim_matches('"').eq_fold_identifier(name)
                && !passes_by_value(&cs.id, k as u32)
        })
    })
}

/// The loop variables of `for` / `foreach` statements in `node`'s subtree: written by the
/// statement, with no assignment row.
pub(crate) fn loop_vars(node: &PCFNNode, out: &mut Vec<String>) {
    if let Some(ValueFact::LoopVar(v)) = node.value_fact() {
        out.push(v.clone());
    }
    for c in node
        .condition_leaves
        .iter()
        .chain(&node.children)
        .chain(&node.else_children)
        .flatten()
    {
        loop_vars(c, out);
    }
}

/// The guard frame of `r`. `passes_by_value(callsite_id, argument_index)` says
/// whether the call passes that argument to a by-value parameter of a known
/// callee. `None` when the routine has no usable guard parameter.
pub(crate) fn frame_guards(
    r: &ModelRoutine,
    passes_by_value: impl Fn(&str, u32) -> bool,
) -> Option<FrameGuards> {
    // ENG-14 (§4.2 D): a body with no control tree is untrusted; its guards (and the
    // `Error` aliases below) would rest on a tree that may have lost an `exit`.
    if r.body_available && r.statement_tree.is_none() {
        return None;
    }
    // A routine opaque to names (a `with`: `if Flag then` may test R's field Flag) has no
    // frame, so no caller's literal decides its rules (sol round 5 on ENG-30).
    if crate::program::body::features::names_opaque(r.statement_tree.as_deref(), r.body_available) {
        return None;
    }
    let mut loops = Vec::new();
    if let Some(tree) = &r.statement_tree {
        loop_vars(tree, &mut loops);
    }
    let mut usable: Vec<(String, u32)> = Vec::new();
    for p in &r.parameters {
        if p.is_var || !p.type_text.trim().eq_fold_identifier("boolean") {
            continue;
        }
        let name = p.name.trim().trim_matches('"');
        if r.var_assignments
            .iter()
            .map(|a| a.lhs_name.trim().trim_matches('"'))
            .chain(loops.iter().map(String::as_str))
            .any(|written| written.eq_fold_identifier(name))
        {
            continue;
        }
        if passes_param_unsafely(r, p, &passes_by_value) {
            continue;
        }
        usable.push((name.fold_identifier(), p.index));
    }
    if usable.is_empty() {
        return None;
    }
    let mut by_site: HashMap<String, Vec<Req>> = HashMap::new();
    if let Some(tree) = &r.statement_tree {
        walk(tree, &[], &usable, &mut by_site);
    }
    alias_error_ops(r, &mut by_site);
    Some(FrameGuards {
        usable: usable.iter().map(|(_, i)| *i).collect(),
        by_site,
    })
}

/// Round-3 m04: an `Error(..)` statement's statement-tree leaf carries its
/// CALL SITE id, while its `error-throw` fact names its `error-call`
/// OPERATION id (`ui_events_error::extract_error`), so a guard recorded for
/// the leaf never reached the fact: `if Shout then Error(..)` stayed an
/// error under `Shout = false`. Give each `error-call` operation the
/// requirements of the call site at the same source start, the pairing
/// `control_context`'s error-call post-pass uses.
pub(crate) fn alias_error_ops<T: Clone>(r: &ModelRoutine, by_site: &mut HashMap<String, T>) {
    for op in r.operation_sites.iter().filter(|o| o.kind == "error-call") {
        if by_site.contains_key(&op.id) {
            continue;
        }
        let a = &op.source_anchor;
        let paired = r.call_sites.iter().find(|cs| {
            cs.source_anchor.start_line == a.start_line
                && cs.source_anchor.start_column == a.start_column
        });
        if let Some(v) = paired.and_then(|cs| by_site.get(&cs.id)).cloned() {
            by_site.insert(op.id.clone(), v);
        }
    }
}

/// ENG-137: what a call site reaches, as every frame reader hands it to [`frame_guards_over`].
pub(crate) enum SiteCallees<'a> {
    /// The routines the site reaches (ids).
    Routines(Vec<&'a str>),
    /// A platform method: the resolver gave the site a `Builtin` edge ([`PlatformSites`]).
    Platform,
    /// No target and no `Builtin` edge: an open interface, an unresolved call, a call whose
    /// edges the reader does not hold. It may write every argument.
    Unknown,
}

impl<'a> SiteCallees<'a> {
    /// The site's class from the reader's targets there and whether the resolver classified
    /// it as a platform method. A site with targets is read by its targets. ENG-1243: an interface call
    /// may have others beside them, which the build chooses; what runs there has the interface's
    /// parameters, `var` included, as the targets here have.
    pub(crate) fn of(targets: Vec<&'a str>, platform: bool) -> Self {
        if !targets.is_empty() {
            Self::Routines(targets)
        } else if platform {
            Self::Platform
        } else {
            Self::Unknown
        }
    }
}

/// ENG-137: the one source of [`SiteCallees::Platform`], kept with the calls
/// ([`crate::program::model::calls::ResolvedCalls::platform_sites`]).
pub(crate) use crate::program::model::calls::PlatformSites;

/// [`frame_guards`] over a call graph: `callees_at(callsite_id)` says what a call site reaches
/// ([`SiteCallees`]). A parameter passed to a call stays usable when every reached callee takes
/// it by value, or when the site is a platform method and the compiler's table says that method
/// takes the argument by value ([`platform_writes`](crate::program::resolve::platform_writes),
/// ENG-135). An `Unknown` site may write it (ENG-137: the table read by name alone took a user
/// `Update(var B)` behind an open interface for the platform's).
pub(crate) fn frame_guards_over<'a>(
    r: &ModelRoutine,
    callees_at: impl Fn(&str) -> SiteCallees<'a>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
) -> Option<FrameGuards> {
    use crate::program::body::features::PCallee;
    let passes_by_value = |cs_id: &str, arg: u32| -> bool {
        let targets = match callees_at(cs_id) {
            SiteCallees::Unknown => return false,
            SiteCallees::Routines(t) => t,
            SiteCallees::Platform => {
                let callee = r
                    .call_sites
                    .iter()
                    .find(|c| c.id == cs_id)
                    .map(|c| match &c.callee {
                        PCallee::Bare { name } => name.as_str(),
                        PCallee::Member { method, .. } => method.as_str(),
                        _ => "",
                    })
                    .unwrap_or_default();
                // The value view (ENG-139): a guard parameter is a by-value Boolean, copied into
                // any non-`var` parameter.
                return !crate::program::resolve::platform_writes::may_write_arg(callee, arg);
            }
        };
        targets.iter().all(|to| {
            routines_by_id
                .get(to)
                .and_then(|callee| callee.parameters.iter().find(|p| p.index == arg))
                .is_some_and(|p| !p.is_var)
        })
    };
    frame_guards(r, passes_by_value)
}

/// The requirement one simple guard states when it holds.
fn guard_req(g: &PConditionGuard, usable: &[(String, u32)]) -> Option<Req> {
    let (_, i) = usable.iter().find(|(n, _)| *n == g.identifier)?;
    Some((*i, g.polarity == "positive"))
}

/// The requirements an `if` node's guard states for its THEN branch
/// (`then`) and for its ELSE branch, which is also what follows an `if …
/// then exit;` (`otherwise`). A simple guard `P` states one each; `A and B`
/// (round-3 m04: `if Shout and (Plums > 4) then Error(..)`) states every
/// usable conjunct for THEN and nothing for ELSE; `A or B` states the
/// negation of every usable disjunct for ELSE and nothing for THEN. An empty
/// list states nothing.
struct BranchReqs {
    then: Vec<Req>,
    otherwise: Vec<Req>,
}

fn branch_reqs(node: &PCFNNode, usable: &[(String, u32)]) -> BranchReqs {
    let mut out = BranchReqs {
        then: Vec::new(),
        otherwise: Vec::new(),
    };
    if node.kind != "if" {
        return out;
    }
    if let Some(g) = &node.condition_guard {
        if let Some((i, v)) = guard_req(g, usable) {
            out.then.push((i, v));
            out.otherwise.push((i, !v));
        }
        return out;
    }
    match node.junction_guards() {
        Some(JunctionGuards::All(gs)) => {
            out.then = gs.iter().filter_map(|g| guard_req(g, usable)).collect();
        }
        Some(JunctionGuards::Any(gs)) => {
            out.otherwise = gs
                .iter()
                .filter_map(|g| guard_req(g, usable))
                .map(|(i, v)| (i, !v))
                .collect();
        }
        None => {}
    }
    out
}

/// Whether a branch is exactly one `exit` (through any `block` wrappers: a
/// branch is built as one block node).
pub(crate) fn is_exit_only(children: Option<&Vec<PCFNNode>>) -> bool {
    match children.map(Vec::as_slice) {
        Some([n]) if n.kind == "exit" => true,
        Some([n]) if n.kind == "block" && n.condition_leaves.is_none() => {
            is_exit_only(n.children.as_ref())
        }
        _ => false,
    }
}

fn record(node: &PCFNNode, reqs: &[Req], by_site: &mut HashMap<String, Vec<Req>>) {
    if reqs.is_empty() {
        return;
    }
    for id in [&node.operation_id, &node.callsite_id]
        .into_iter()
        .flatten()
    {
        by_site.insert(id.clone(), reqs.to_vec());
    }
}

/// Walk one statement list under `reqs`.
fn walk_list(
    nodes: &[PCFNNode],
    reqs: &[Req],
    usable: &[(String, u32)],
    by_site: &mut HashMap<String, Vec<Req>>,
) {
    let mut reqs: Vec<Req> = reqs.to_vec();
    for n in nodes {
        walk(n, &reqs, usable, by_site);
        // `if <guard> then exit;` (no else): what follows runs only when the
        // guard is false.
        if n.kind == "if" && n.else_children.is_none() && is_exit_only(n.children.as_ref()) {
            let otherwise = branch_reqs(n, usable).otherwise;
            if !otherwise.is_empty() {
                match conjoin(&reqs, &otherwise) {
                    Some(r) => reqs = r,
                    None => return, // the rest of the block cannot run
                }
            }
        }
    }
}

fn walk(
    node: &PCFNNode,
    reqs: &[Req],
    usable: &[(String, u32)],
    by_site: &mut HashMap<String, Vec<Req>>,
) {
    record(node, reqs, by_site);
    // Calls and ops inside a condition run before the branch is chosen.
    if let Some(leaves) = &node.condition_leaves {
        for l in leaves {
            walk(l, reqs, usable, by_site);
        }
    }
    let br = branch_reqs(node, usable);
    if let Some(children) = &node.children
        && let Some(r) = conjoin(reqs, &br.then)
    {
        walk_list(children, &r, usable, by_site);
    }
    if let Some(children) = &node.else_children
        && let Some(r) = conjoin(reqs, &br.otherwise)
    {
        walk_list(children, &r, usable, by_site);
    }
}

/// Carry a callee-frame requirement list across one call into the caller's
/// frame. `None`: an argument contradicts a requirement, so the fact cannot
/// happen through this call. A requirement whose argument is neither a boolean
/// literal nor a usable caller parameter is dropped (unconditional).
pub(crate) fn across_edge(
    reqs: &[Req],
    cs: &PCallSite,
    caller_frame: Option<&FrameGuards>,
) -> Option<Vec<Req>> {
    let mut out: Vec<Req> = Vec::new();
    for &(i, v) in reqs {
        let text = cs
            .argument_texts
            .get(i as usize)
            .map(|t| t.trim().fold_identifier());
        match text.as_deref() {
            Some("true") | Some("false") => {
                if (text.as_deref() == Some("true")) != v {
                    return None;
                }
            }
            _ => {
                let j = cs
                    .argument_bindings
                    .iter()
                    .find(|b| b.parameter_index == i && b.source_kind == "parameter")
                    .and_then(|b| b.source_parameter_index);
                if let (Some(j), Some(f)) = (j, caller_frame)
                    && f.usable.contains(&j)
                {
                    out = conjoin(&out, &[(j, v)])?;
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "param_guard_eng137_tests.rs"]
mod eng137_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conjoin_merges_and_detects_conflict() {
        assert_eq!(
            conjoin(&[(1, true)], &[(0, false)]),
            Some(vec![(0, false), (1, true)])
        );
        assert_eq!(conjoin(&[(1, true)], &[(1, true)]), Some(vec![(1, true)]));
        assert_eq!(conjoin(&[(1, true)], &[(1, false)]), None);
        let many: Vec<Req> = (0..5).map(|i| (i, true)).collect();
        assert_eq!(conjoin(&many, &[]), Some(vec![]), "over the cap: dropped");
    }

    /// TLS-43 (review r2, Fable): a flag named with a non-ASCII capital is read
    /// by `frame_guards` itself, not only by the literal-value pass that masks it
    /// in prove. `Kept`'s `if Ændret then Mark();` gives the call a requirement;
    /// `Assigned` assigns `Ændret` first, so it is no usable guard. The L2 rows
    /// (guards, assignments) carry the name folded (`ændret`), the parameter its
    /// own spelling.
    ///
    /// Discrimination (2026-11-13): the assignment compare back on
    /// `eq_ignore_ascii_case` fails at "assigned"; the usable name back on
    /// `to_ascii_lowercase` fails at "the guard is read". Restored, it passes.
    #[test]
    fn a_nordic_flag_is_a_guard_until_it_is_assigned() {
        use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;
        let src = "codeunit 50100 G\n{\n    procedure Kept(Ændret: Boolean)\n    begin\n        if Ændret then\n            Mark();\n    end;\n\n    procedure Assigned(Ændret: Boolean)\n    begin\n        Ændret := true;\n        if Ændret then\n            Mark();\n    end;\n\n    local procedure Mark()\n    begin\n    end;\n}\n";
        let m = assemble_and_resolve_inline_program_default(
            &[("src/G.al".to_string(), src.to_string())],
            "11111111-0000-0000-0000-000000004343",
        );
        let r = |n: &str| {
            m.workspace
                .routines
                .iter()
                .find(|r| r.name == n)
                .unwrap_or_else(|| panic!("precondition: {n} is in the model"))
        };
        let kept = frame_guards(r("Kept"), |_, _| true);
        assert!(
            kept.as_ref().is_some_and(|f| !f.by_site.is_empty()),
            "the guard is read: {:?}",
            kept.map(|f| (f.usable, f.by_site))
        );
        let assigned = frame_guards(r("Assigned"), |_, _| true);
        assert!(
            assigned.as_ref().is_none_or(|f| f.usable.is_empty()),
            "assigned: {:?}",
            assigned.map(|f| f.usable)
        );
    }
}
