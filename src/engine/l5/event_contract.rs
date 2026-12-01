//! ENG-254: the event contract of the workspace's publishers, `alsem events contract`
//! (design `/work/.al-sem/engine-notes/eng254/design.md`, r1-r3 reviewed by Fable).
//!
//! One row per (publisher, raise site): where the event is raised ([`raise_sites`], the one owner
//! of that fact), the conditions around the raise, and the parameters passed. A publisher that no
//! loaded code raises gets one row with no raise site.
//!
//! - **Publishers**: the workspace's own (`Role::Primary`), one per EVENT ID (a publisher declared
//!   in two `#if` arms is two event symbols with one id). The model holds only the dependency code
//!   the workspace demands, so "never raised" would not be honest for a dependency publisher; the
//!   dependency events the workspace raises are counted in the summary instead.
//! - **Conditions**: the enclosing ones from the caller row's site guards (`case` arm values, the
//!   guard text up to 120 characters) and the earlier `if C then exit/Error` from the statement tree
//!   ([`guards_of`]'s `Exit`), merged in source order. `null` with a reason when the tree is missing
//!   or the call is not in it; `[]` only when the walk found the call with nothing around it.
//!   `otherExitsBefore` counts the other leaving statements before the call (by position).
//! - **Parameters**: matched against the publisher arm whose parameter count equals the call's
//!   argument count (arms that agree on (name, type, var) are one answer); for a `var` parameter,
//!   `testedAfterCall` says whether the caller reads the actual after the call (a later condition,
//!   `until` or `exit` value, or the condition of a loop around the call), from the statement tree;
//!   `null` when it cannot tell.
//!
//! [`raise_sites`]: crate::engine::l5::raise_sites::raise_sites
//! [`guards_of`]: crate::engine::l5::literal_reach::guards_of

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::engine::l5::literal_reach::{GuardKind as FlowGuardKind, guards_of};
use crate::engine::l5::raise_sites::{RaiseSite, raise_sites};
use crate::engine::l5::routine_rollup::RoutineNames;
use crate::program::body::features::{FlowExpr, FlowFact, PCFNNode, PCallSite};
use crate::program::body::site_guards::GuardKind as ArmKind;
use crate::program::model::events::EventSymbol;
use crate::program::model::projection::ArmRows;
use crate::program::model::workspace::{Model, ModelParameter, ModelRoutine};

/// One condition around a raise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    /// `then`, `else`, `case-arm`, `case-else`, `while`, `repeat`, `for`, `foreach`, or `exit`
    /// (an earlier `if C then exit;`).
    pub kind: &'static str,
    /// The condition as written (the case scrutinee for an arm).
    pub text: String,
    /// A `case` arm's values.
    pub arm: Option<String>,
    /// 1-based line of the controlling statement.
    pub line: u32,
    /// What the condition must evaluate to for the raise to run: `true` (a then-branch),
    /// `false` (an else-branch, an earlier exit), `None` (case arms, loops).
    pub must_be: Option<bool>,
    /// Source position, for the merge order.
    pos: (u32, u32),
}

/// The conditions of one raise, or why they are unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conditions {
    Known {
        list: Vec<Condition>,
        other_exits_before: usize,
    },
    Unknown(&'static str),
}

/// One parameter of a raise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub type_text: String,
    pub var: bool,
    /// The argument as written.
    pub argument: Option<String>,
    /// `argument_infos`' kind (`identifier`, `quoted_identifier`, `string_literal`, `integer`, …).
    pub argument_kind: Option<String>,
    /// For a `var` parameter: whether the caller reads the actual after the call; `None` when it
    /// cannot tell (or the parameter is not `var`).
    pub tested_after_call: Option<bool>,
}

/// The parameters of one raise, or why they are unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Params {
    Known {
        list: Vec<Param>,
        /// 1-based declaration line of the publisher arm used.
        arm_line: u32,
    },
    Unknown(&'static str),
}

/// One raise site's row.
#[derive(Debug, Clone)]
pub struct SiteRow {
    pub caller_stable_id: String,
    pub caller_display: String,
    pub caller_primary: bool,
    pub file: String,
    /// 1-based.
    pub line: u32,
    pub column: u32,
    pub conditions: Conditions,
    pub params: Params,
}

/// One publisher and its raise sites.
#[derive(Debug, Clone)]
pub struct PublisherBlock {
    pub event_id: String,
    pub event_name: String,
    pub event_kind: String,
    pub publisher_stable_id: String,
    pub publisher_display: String,
    pub subscribers: usize,
    pub subscribers_conditional: usize,
    pub sites: Vec<SiteRow>,
}

/// The whole report's facts.
#[derive(Debug, Clone, Default)]
pub struct Contract {
    pub publishers: Vec<PublisherBlock>,
    /// Dependency events the workspace raises: (event name, publisher display, workspace raise
    /// sites). Their other raise sites are not loaded.
    pub dependency_events_raised: Vec<(String, String, usize)>,
}

/// The contract of `model`'s workspace publishers. `cone` is the model's exec relation's typed
/// edges; `filter` keeps only events whose name or id it names (case-insensitive name).
#[must_use]
pub fn contract(
    model: &Model,
    cone: &[crate::engine::l4::combined_graph::TypedEdge],
    filter: &[String],
) -> Contract {
    let names = RoutineNames::new(model, &[]);
    let routines = &model.workspace.routines;
    let mut routine_by_id: HashMap<&str, &ModelRoutine> = HashMap::new();
    for r in routines {
        routine_by_id.entry(r.id.as_str()).or_insert(r);
    }
    let arm_rows = ArmRows::build(routines);
    let graph = &model.events.graph;
    let sites = raise_sites(cone, graph, &arm_rows, &routine_by_id);
    let mut sites_by_event: BTreeMap<&str, Vec<&RaiseSite>> = BTreeMap::new();
    for s in &sites {
        sites_by_event.entry(s.event_id).or_default().push(s);
    }
    let wanted = |e: &EventSymbol| {
        filter.is_empty()
            || filter
                .iter()
                .any(|f| f == &e.id || f.eq_ignore_ascii_case(&e.event_name))
    };
    let mut out = Contract::default();
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut dep_raised: BTreeMap<(String, String), usize> = BTreeMap::new();
    for e in &graph.events {
        // One publisher per event id (two `#if` declarations are two symbols, one id).
        let (Some(_), Some(stable)) = (&e.publisher_routine_id, &e.publisher_stable_routine_id)
        else {
            continue;
        };
        if !seen.insert(e.id.as_str()) || !wanted(e) {
            continue;
        }
        let event_sites = sites_by_event
            .get(e.id.as_str())
            .cloned()
            .unwrap_or_default();
        if !names.is_primary(stable) {
            let from_ws = event_sites
                .iter()
                .filter(|s| names.is_primary(&s.caller.stable_routine_id))
                .count();
            if from_ws > 0 {
                *dep_raised
                    .entry((
                        e.event_name.clone(),
                        names.display_with(stable, false).unwrap_or_default(),
                    ))
                    .or_default() += from_ws;
            }
            continue;
        }
        let edges: Vec<_> = graph.edges.iter().filter(|x| x.event_id == e.id).collect();
        let arms: Vec<&ModelRoutine> = e
            .publisher_routine_id
            .as_deref()
            .map(|id| routines.iter().filter(|r| r.id == id).collect())
            .unwrap_or_default();
        let mut block = PublisherBlock {
            event_id: e.id.clone(),
            event_name: e.event_name.clone(),
            event_kind: e.event_kind.clone(),
            publisher_stable_id: stable.clone(),
            publisher_display: names
                .display_with(stable, false)
                .unwrap_or_else(|| stable.clone()),
            subscribers: edges.len(),
            subscribers_conditional: edges.iter().filter(|x| x.conditional).count(),
            sites: Vec::new(),
        };
        for s in event_sites {
            let a = &s.call_site.source_anchor;
            block.sites.push(SiteRow {
                caller_stable_id: s.caller.stable_routine_id.clone(),
                caller_display: names
                    .display_with(&s.caller.stable_routine_id, false)
                    .unwrap_or_else(|| s.caller.stable_routine_id.clone()),
                caller_primary: names.is_primary(&s.caller.stable_routine_id),
                file: a.source_unit_id.to_string(),
                line: a.start_line + 1,
                column: a.start_column + 1,
                conditions: conditions(s.caller, s.call_site),
                params: params(&arms, s.caller, s.call_site),
            });
        }
        out.publishers.push(block);
    }
    out.publishers.sort_by(|a, b| {
        a.publisher_display
            .cmp(&b.publisher_display)
            .then_with(|| a.event_id.cmp(&b.event_id))
    });
    out.dependency_events_raised = dep_raised
        .into_iter()
        .map(|((ev, publ), n)| (ev, publ, n))
        .collect();
    out
}

/// The conditions around `cs` in `caller` (module doc).
#[must_use]
pub fn conditions(caller: &ModelRoutine, cs: &PCallSite) -> Conditions {
    let Some(tree) = caller.statement_tree.as_deref() else {
        return Conditions::Unknown("the caller has no statement tree");
    };
    let Some(guards) = guards_of(tree, &cs.id) else {
        return Conditions::Unknown("the call is not in the caller's statement tree");
    };
    let a = &cs.source_anchor;
    let mut list: Vec<Condition> = caller
        .site_guards()
        .enclosing(a)
        .into_iter()
        .map(|g| Condition {
            kind: g.kind.role(),
            text: g.text.to_string(),
            arm: g.arm.as_deref().map(str::to_string),
            line: g.line + 1,
            must_be: match g.kind {
                ArmKind::Then => Some(true),
                ArmKind::Else => Some(false),
                _ => None,
            },
            pos: g.from,
        })
        .collect();
    let exits: Vec<&PCFNNode> = guards
        .iter()
        .filter(|(_, k)| matches!(k, FlowGuardKind::Exit))
        .map(|(n, _)| *n)
        .collect();
    for n in &exits {
        let (line, col) = n.source_range.map_or((0, 0), |r| (r.0, r.1));
        list.push(Condition {
            kind: "exit",
            text: match n.flow.as_deref() {
                Some(FlowFact::Cond { text, .. }) => text.to_string(),
                _ => String::new(),
            },
            arm: None,
            line: line + 1,
            must_be: Some(false),
            pos: (line, col),
        });
    }
    list.sort_by_key(|c| c.pos);
    Conditions::Known {
        list,
        other_exits_before: other_exits_before(tree, (a.start_line, a.start_column), &exits),
    }
}

/// The leaving statements (`exit`, `error`; `break`/`continue` only inside a loop that encloses
/// the call) that start before `site` in `tree`, other than those inside a listed earlier exit.
/// By position: it can count a leave in a branch that could not precede the call at run time.
fn other_exits_before(tree: &PCFNNode, site: (u32, u32), listed: &[&PCFNNode]) -> usize {
    fn contains(r: (u32, u32, u32, u32), p: (u32, u32)) -> bool {
        (r.0, r.1) <= p && p <= (r.2, r.3)
    }
    fn walk(
        n: &PCFNNode,
        site: (u32, u32),
        listed: &[(u32, u32, u32, u32)],
        in_enclosing_loop: bool,
        count: &mut usize,
    ) {
        let r = n.source_range;
        let is_loop = matches!(n.kind.as_str(), "while" | "repeat" | "for" | "foreach");
        let encloses = r.is_some_and(|r| contains(r, site));
        let before = r.is_some_and(|r| (r.0, r.1) < site);
        let in_listed = r.is_some_and(|r| listed.iter().any(|l| contains(*l, (r.0, r.1))));
        if before && !in_listed {
            match n.kind.as_str() {
                "exit" | "error" => *count += 1,
                "break" | "continue" if in_enclosing_loop => *count += 1,
                _ => {}
            }
        }
        // A loop that does not enclose the call ends its breaks before the call.
        let inner = if is_loop { encloses } else { in_enclosing_loop };
        for c in n.children.iter().chain(&n.else_children).flatten() {
            walk(c, site, listed, inner, count);
        }
    }
    let listed: Vec<(u32, u32, u32, u32)> = listed.iter().filter_map(|n| n.source_range).collect();
    let mut count = 0;
    walk(tree, site, &listed, false, &mut count);
    count
}

/// The parameters of `cs`, a raise of the publisher whose rows (`#if` arms) are `arms`.
#[must_use]
pub fn params(arms: &[&ModelRoutine], caller: &ModelRoutine, cs: &PCallSite) -> Params {
    let n = cs.argument_texts.len();
    let fitting: Vec<&&ModelRoutine> = arms.iter().filter(|r| r.parameters.len() == n).collect();
    let Some(first) = fitting.first() else {
        return Params::Unknown("no publisher declaration takes this many arguments");
    };
    let sig = |r: &ModelRoutine| -> Vec<(String, String, bool)> {
        r.parameters
            .iter()
            .map(|p| (p.name.to_lowercase(), p.type_text.to_lowercase(), p.is_var))
            .collect()
    };
    if fitting.iter().any(|r| sig(r) != sig(first)) {
        return Params::Unknown("publisher declared in two #if arms with different parameters");
    }
    let mut ps: Vec<&ModelParameter> = first.parameters.iter().collect();
    ps.sort_by_key(|p| p.index);
    let call_pos = (cs.source_anchor.start_line, cs.source_anchor.start_column);
    let list = ps
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let info = cs.argument_infos.get(i);
            Param {
                name: p.name.clone(),
                type_text: p.type_text.clone(),
                var: p.is_var,
                argument: cs.argument_texts.get(i).map(|t| t.trim().to_string()),
                argument_kind: info.map(|x| x.kind.to_string()),
                tested_after_call: if p.is_var {
                    actual_var(info).and_then(|v| {
                        caller
                            .statement_tree
                            .as_deref()
                            .and_then(|t| tested_after(t, &v, call_pos))
                    })
                } else {
                    None
                },
            }
        })
        .collect();
    Params::Known {
        list,
        arm_line: first.source_anchor.start_line + 1,
    }
}

/// The actual's variable name, folded, when the argument is a plain (quoted or bare) identifier.
fn actual_var(info: Option<&crate::program::body::features::PExpressionInfo>) -> Option<String> {
    let info = info?;
    match &*info.kind {
        "identifier" | "quoted_identifier" => {
            let v = info.value.as_deref().unwrap_or(&info.text);
            Some(al_syntax::fold_identifier(v.trim().trim_matches('"')))
        }
        _ => None,
    }
}

/// How an expression reads `var`.
#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Read {
    No,
    Maybe,
    Yes,
}

fn reads(e: &FlowExpr, var: &str) -> Read {
    match e {
        FlowExpr::Var(v) | FlowExpr::TypeTest { var: v, .. } => {
            if v == var {
                Read::Yes
            } else {
                Read::No
            }
        }
        FlowExpr::Not(x) => reads(x, var),
        FlowExpr::And(a, b) | FlowExpr::Or(a, b) => reads(a, var).max(reads(b, var)),
        FlowExpr::Cmp { lhs, rhs, .. } => reads(lhs, var).max(reads(rhs, var)),
        FlowExpr::In(x, xs) => xs.iter().fold(reads(x, var), |m, y| m.max(reads(y, var))),
        FlowExpr::Unknown => Read::Maybe,
        FlowExpr::Bool(_) | FlowExpr::Label(_) => Read::No,
    }
}

/// Whether `text` names `var` as a word (case-insensitive, quotes ignored), or was cut.
fn text_names(text: &str, var: &str) -> bool {
    if text.ends_with('…') {
        return true;
    }
    let t = al_syntax::fold_identifier(text);
    t.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ' ' || c == '"'))
        .flat_map(|w| w.split('"'))
        .any(|w| w.trim() == var)
}

/// Whether the caller reads `var` after the call at `call` (module doc), from `tree`.
fn tested_after(tree: &PCFNNode, var: &str, call: (u32, u32)) -> Option<bool> {
    fn contains(r: (u32, u32, u32, u32), p: (u32, u32)) -> bool {
        (r.0, r.1) <= p && p <= (r.2, r.3)
    }
    fn walk(n: &PCFNNode, var: &str, call: (u32, u32), best: &mut Read) {
        let r = n.source_range;
        let after = r.is_some_and(|r| (r.0, r.1) > call);
        // A loop around the call tests its condition again after the call.
        let around =
            r.is_some_and(|r| contains(r, call)) && matches!(n.kind.as_str(), "while" | "repeat");
        if after || around {
            let read = match n.flow.as_deref() {
                Some(FlowFact::Cond { expr, text }) | Some(FlowFact::ExitValue { expr, text }) => {
                    match reads(expr, var) {
                        Read::Maybe if !text_names(text, var) => Read::No,
                        x => x,
                    }
                }
                Some(FlowFact::Loop {
                    until: Some(expr),
                    text,
                }) => match reads(expr, var) {
                    Read::Maybe if !text_names(text, var) => Read::No,
                    x => x,
                },
                _ => Read::No,
            };
            *best = (*best).max(read);
        }
        for c in n.children.iter().chain(&n.else_children).flatten() {
            walk(c, var, call, best);
        }
    }
    let mut best = Read::No;
    walk(tree, var, call, &mut best);
    match best {
        Read::Yes => Some(true),
        Read::Maybe => None,
        Read::No => Some(false),
    }
}

/// The JSON document (rows), the summary and the assumptions.
#[must_use]
pub fn to_json(c: &Contract) -> Value {
    let mut rows = Vec::new();
    let mut never = 0usize;
    let mut sites = 0usize;
    for p in &c.publishers {
        let publisher = json!({
            "event": p.event_name,
            "eventId": p.event_id,
            "kind": p.event_kind,
            "routine": p.publisher_display,
            "stableId": p.publisher_stable_id,
            "subscribers": p.subscribers,
            "subscribersConditional": p.subscribers_conditional,
        });
        if p.sites.is_empty() {
            never += 1;
            rows.push(json!({ "publisher": publisher, "raiseSite": Value::Null }));
        }
        for s in &p.sites {
            sites += 1;
            let (conds, conds_unknown, other) = match &s.conditions {
                Conditions::Known {
                    list,
                    other_exits_before,
                } => (
                    Value::Array(
                        list.iter()
                            .map(|c| {
                                json!({
                                    "kind": c.kind,
                                    "text": c.text,
                                    "arm": c.arm,
                                    "line": c.line,
                                    "mustBe": c.must_be,
                                })
                            })
                            .collect(),
                    ),
                    Value::Null,
                    json!(other_exits_before),
                ),
                Conditions::Unknown(why) => (Value::Null, json!(why), Value::Null),
            };
            let (params, params_unknown, arm_line) = match &s.params {
                Params::Known { list, arm_line } => (
                    Value::Array(
                        list.iter()
                            .map(|p| {
                                json!({
                                    "name": p.name,
                                    "type": p.type_text,
                                    "var": p.var,
                                    "argument": p.argument,
                                    "argumentKind": p.argument_kind,
                                    "testedAfterCall": if p.var { json!(p.tested_after_call) } else { Value::Null },
                                })
                            })
                            .collect(),
                    ),
                    Value::Null,
                    json!(arm_line),
                ),
                Params::Unknown(why) => (Value::Null, json!(why), Value::Null),
            };
            rows.push(json!({
                "publisher": publisher,
                "raiseSite": {
                    "routine": s.caller_display,
                    "stableId": s.caller_stable_id,
                    "primary": s.caller_primary,
                    "anchor": { "file": s.file, "line": s.line, "column": s.column },
                    "conditions": conds,
                    "conditionsUnknown": conds_unknown,
                    "otherExitsBefore": other,
                    "parameters": params,
                    "parametersUnknown": params_unknown,
                    "publisherArmLine": arm_line,
                },
            }));
        }
    }
    json!({
        "summary": {
            "publishers": c.publishers.len(),
            "raiseSites": sites,
            "neverRaised": never,
            "dependencyEventsRaised": c.dependency_events_raised.iter().map(|(e, p, n)| json!({
                "event": e, "publisher": p, "workspaceRaiseSites": n,
                "note": "its other raise sites are not loaded",
            })).collect::<Vec<_>>(),
        },
        "assumptions": [
            "raise sites are exact, resolved calls (interface dispatch and unresolved calls are not raises)",
            "conditions are as written, not evaluated",
            "otherExitsBefore counts by position",
            "testedAfterCall true does not check that the actual is not reassigned between the call and the test",
        ],
        "rows": rows,
    })
}

/// The human text, per publisher.
#[must_use]
pub fn to_human(c: &Contract) -> String {
    let mut out = String::new();
    for p in &c.publishers {
        let subs = format!(
            "{} subscriber{}",
            p.subscribers,
            if p.subscribers == 1 { "" } else { "s" }
        );
        if p.sites.is_empty() {
            out.push_str(&format!(
                "{} ({}, {subs}): never raised in the loaded code\n",
                p.publisher_display, p.event_kind
            ));
            continue;
        }
        out.push_str(&format!(
            "{} ({}, {subs}): raised at {} site{}\n",
            p.publisher_display,
            p.event_kind,
            p.sites.len(),
            if p.sites.len() == 1 { "" } else { "s" }
        ));
        for s in &p.sites {
            out.push_str(&format!("  {}  {}:{}\n", s.caller_display, s.file, s.line));
            match &s.conditions {
                Conditions::Unknown(why) => out.push_str(&format!("    when: unknown ({why})\n")),
                Conditions::Known {
                    list,
                    other_exits_before,
                } => {
                    if list.is_empty() {
                        out.push_str("    when: always (no condition around it)\n");
                    } else {
                        let parts: Vec<String> = list
                            .iter()
                            .map(|c| {
                                let must = match c.must_be {
                                    Some(true) => ", must be true",
                                    Some(false) => ", must be false",
                                    None => "",
                                };
                                let arm = c
                                    .arm
                                    .as_deref()
                                    .map_or(String::new(), |a| format!(" in {a}"));
                                format!("{} {}{arm} (line {}{must})", c.kind, c.text, c.line)
                            })
                            .collect();
                        out.push_str(&format!("    when: {}\n", parts.join("; ")));
                    }
                    if *other_exits_before > 0 {
                        out.push_str(&format!(
                            "    +{other_exits_before} other exit(s) before it, not shown\n"
                        ));
                    }
                }
            }
            match &s.params {
                Params::Unknown(why) => out.push_str(&format!("    passes: unknown ({why})\n")),
                Params::Known { list, .. } => {
                    let parts: Vec<String> = list
                        .iter()
                        .map(|p| {
                            let tested = match (p.var, p.tested_after_call) {
                                (true, Some(true)) => ", tested after the call",
                                (true, Some(false)) => ", not tested after the call",
                                (true, None) => ", tested after the call: unknown",
                                _ => "",
                            };
                            format!(
                                "{} = {} ({}{}{tested})",
                                p.name,
                                p.argument.as_deref().unwrap_or("?"),
                                if p.var { "var, " } else { "" },
                                p.argument_kind.as_deref().unwrap_or("?")
                            )
                        })
                        .collect();
                    out.push_str(&format!(
                        "    passes: {}\n",
                        if parts.is_empty() {
                            "nothing".to_string()
                        } else {
                            parts.join(", ")
                        }
                    ));
                }
            }
        }
    }
    for (e, publ, n) in &c.dependency_events_raised {
        out.push_str(&format!(
            "dependency event {e} ({publ}): raised at {n} workspace site(s); its other raise sites are not loaded\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::test_support::{call_site, routine};

    /// R5: a caller with no statement tree gives `Unknown` with its reason, never `[]` (an
    /// unconditional raise). Red proof (ENG-254 notes): the no-tree arm returning
    /// `Known { list: [] }` -> this fails.
    #[test]
    fn conditions_unknown_is_not_none() {
        let mut r = routine("R", "procedure");
        r.statement_tree = None;
        let cs = call_site("R/cs0", "OnX", Vec::new());
        assert_eq!(
            conditions(&r, &cs),
            Conditions::Unknown("the caller has no statement tree")
        );
    }
}
