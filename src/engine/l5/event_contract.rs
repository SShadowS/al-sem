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
//!   ([`guards_of`]'s `Exit`, its text up to 80 characters), merged in source order. `null` with a reason when the tree is missing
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

use std::collections::{BTreeMap, HashMap, HashSet};

use al_syntax::IdentifierFoldExt;
use serde_json::{Value, json};

use crate::engine::l5::literal_reach::{GuardKind as FlowGuardKind, guards_of};
use crate::engine::l5::raise_sites::{InexactRaise, RaiseSite, inexact_raise_sites, raise_sites};
use crate::engine::l5::routine_rollup::RoutineNames;
use crate::engine::l5::undecided_calls::UndecidedCalls;
use crate::program::body::features::{FlowExpr, FlowFact, PCFNNode, PCallSite};
use crate::program::body::site_guards::GuardKind as ArmKind;
use crate::program::model::events::EventSymbol;
use crate::program::model::projection::ArmRows;
use crate::program::model::workspace::{Model, ModelParameter, ModelRoutine};

/// One condition around a raise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    /// What the condition is to the raise: `then`, `else`, `case-arm`, `case-else`, `loop-entry`
    /// (`while`/`for`/`foreach`), `continuation` (`repeat … until`), or `exit` (an earlier
    /// `if C then exit;`).
    pub kind: &'static str,
    /// The statement it belongs to: `if`, `case`, `while`, `repeat`, `for` or `foreach`.
    pub construct: &'static str,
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
    /// The actual is one of the caller's own parameters (design R1): what a subscriber sets then
    /// flows on to the caller's caller when that parameter is `var`, so `testedAfterCall: false`
    /// does not mean the value is ignored.
    pub caller_parameter: bool,
    /// Whether that caller parameter is `var`; `None` when the actual is not one.
    pub caller_parameter_var: Option<bool>,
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
    /// The caller's app (its GUID).
    pub app: String,
    pub file: String,
    /// 1-based.
    pub line: u32,
    pub column: u32,
    pub conditions: Conditions,
    pub params: Params,
    /// `exact` (a resolved call, [`raise_sites`]'s rule), `ambiguous-overload` (a call the
    /// resolver could not bind to one declaration, with this publisher among its candidates),
    /// `interface-dispatch` (this publisher among the implementations) or `binding-undecided` (a call
    /// that could not be decided and may be one to this publisher: [`UndecidedCalls`], ENG-1014).
    /// r1 P2-3: a publisher with only such rows is not "never raised".
    ///
    /// [`raise_sites`]: crate::engine::l5::raise_sites::raise_sites
    pub resolution: &'static str,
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
    /// The event attribute's `IncludeSender` (its first argument); `None` when the attribute or
    /// argument is missing, conditional (`#if`), or the arms disagree.
    pub include_sender: Option<bool>,
    /// An `[IntegrationEvent]`'s `GlobalVarAccess` (its second argument); `None` otherwise, as
    /// for `include_sender`.
    pub global_var_access: Option<bool>,
    pub sites: Vec<SiteRow>,
}

/// Where the signature of a routine display (`Codeunit "X"::OnY(Record "A (B)")`) starts: the first
/// `(` outside quotes after the first `::` outside quotes (r3 P3-2: a `(` inside a quoted type or
/// object name is not it).
fn signature_start(display: &str) -> Option<usize> {
    let mut quoted = false;
    let mut after_member = false;
    let mut prev = '\0';
    for (i, c) in display.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted && prev == ':' => after_member = true,
            '(' if !quoted && after_member => return Some(i),
            _ => {}
        }
        prev = c;
    }
    None
}

/// The publisher arms' event attribute argument `ix` (0: IncludeSender, 1: GlobalVarAccess, the
/// latter for `IntegrationEvent` only), when every arm states the same value.
fn event_flag(arms: &[&ModelRoutine], ix: usize) -> Option<bool> {
    let mut out: Option<bool> = None;
    for r in arms {
        let a = r.attributes_parsed.iter().find(|a| {
            ["IntegrationEvent", "BusinessEvent", "InternalEvent"]
                .iter()
                .any(|n| a.name.eq_fold_identifier(n))
        })?;
        if !a.in_every_build() || (ix == 1 && !a.name.eq_fold_identifier("IntegrationEvent")) {
            return None;
        }
        let t = a.args.get(ix)?.text.trim();
        let v = if t.eq_fold_identifier("true") {
            true
        } else if t.eq_fold_identifier("false") {
            false
        } else {
            return None;
        };
        if out.is_some_and(|o| o != v) {
            return None;
        }
        out = Some(v);
    }
    out
}

/// The whole report's facts.
#[derive(Debug, Clone, Default)]
pub struct Contract {
    pub publishers: Vec<PublisherBlock>,
    /// Dependency events the workspace raises: (event name, publisher display, workspace raise
    /// sites). Their other raise sites are not loaded.
    pub dependency_events_raised: Vec<(String, String, usize)>,
    /// Calls that may raise an event (ambiguous overload, interface dispatch) whose caller row or
    /// call site this model does not hold (r3 P3-3): counted in the summary, not dropped silently.
    pub inexact_unplaced: usize,
    /// ENG-835: the model keeps no dependency caller's calls (a cut cross-app model), so the
    /// ambiguous-overload calls dependency code makes are not read (`raise_sites`).
    pub dependency_raisers_unread: bool,
    /// ENG-593: a parse error lost code, which may raise any of the events.
    pub code_lost: bool,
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
                .any(|f| f == &e.id || f.eq_fold_identifier(&e.event_name))
    };
    // Indexes built once (r2 P2-1: the per-publisher loop scanned every edge, symbol, routine,
    // call and cone edge for each publisher).
    let mut edges_by_event: HashMap<&str, Vec<&crate::program::model::events::EventEdge>> =
        HashMap::new();
    for x in &graph.edges {
        edges_by_event
            .entry(x.event_id.as_str())
            .or_default()
            .push(x);
    }
    let mut arm_ids_by_event: HashMap<&str, std::collections::BTreeSet<&str>> = HashMap::new();
    for x in &graph.events {
        if let Some(id) = x.publisher_routine_id.as_deref() {
            arm_ids_by_event
                .entry(x.id.as_str())
                .or_default()
                .insert(id);
        }
    }
    let mut rows_by_id: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
    for r in routines {
        rows_by_id.entry(r.id.as_str()).or_default().push(r);
    }
    // The calls that may raise an event without being bound to its publisher alone: the second
    // half of `raise_sites`' fact (ENG-255 reads it there too).
    let (inexact, inexact_unplaced) =
        inexact_raise_sites(cone, &model.calls, graph, &arm_rows, &routine_by_id);
    let mut inexact_by_event: HashMap<&str, Vec<&InexactRaise>> = HashMap::new();
    for x in &inexact {
        inexact_by_event.entry(x.event_id).or_default().push(x);
    }
    let undecided = UndecidedCalls::of(model);
    let no_ids = std::collections::BTreeSet::new();
    let mut out = Contract {
        inexact_unplaced,
        dependency_raisers_unread: model.calls.is_cut(),
        code_lost: !graph.lost_code.files.is_empty(),
        ..Contract::default()
    };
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
                        // r1 P3-8: the stable id, never `""`, when there is no display.
                        names
                            .display_with(stable, false)
                            .unwrap_or_else(|| stable.clone()),
                    ))
                    .or_default() += from_ws;
            }
            continue;
        }
        let edges: &[&crate::program::model::events::EventEdge] =
            edges_by_event.get(e.id.as_str()).map_or(&[], Vec::as_slice);
        // Every symbol of this event id (r1 P1-1): `#if` arms that differ in a parameter type, `var`
        // or count have their own routine ids under the one event id.
        let arm_ids = arm_ids_by_event.get(e.id.as_str()).unwrap_or(&no_ids);
        let arms: Vec<&ModelRoutine> = arm_ids
            .iter()
            .flat_map(|id| rows_by_id.get(id).into_iter().flatten().copied())
            .collect();
        let mut display = names
            .display_with(stable, false)
            .unwrap_or_else(|| stable.clone());
        // r2 P3-3: declarations with different signatures share the block, so it is named without
        // the first one's signature (`OnX`, not `OnX(Integer)`).
        if arm_ids.len() > 1
            && let Some(i) = signature_start(&display)
        {
            display.truncate(i);
        }
        let mut block = PublisherBlock {
            event_id: e.id.clone(),
            event_name: e.event_name.clone(),
            event_kind: e.event_kind.clone(),
            publisher_stable_id: stable.clone(),
            publisher_display: display,
            subscribers: edges.len(),
            subscribers_conditional: edges.iter().filter(|x| x.conditional).count(),
            include_sender: event_flag(&arms, 0),
            global_var_access: event_flag(&arms, 1),
            sites: Vec::new(),
        };
        let mut listed: HashSet<&str> = (event_sites.iter())
            .map(|s| s.call_site.id.as_str())
            .collect();
        for s in event_sites {
            let a = &s.call_site.source_anchor;
            block.sites.push(SiteRow {
                caller_stable_id: s.caller.stable_routine_id.clone(),
                caller_display: names
                    .display_with(&s.caller.stable_routine_id, false)
                    .unwrap_or_else(|| s.caller.stable_routine_id.clone()),
                caller_primary: names.is_primary(&s.caller.stable_routine_id),
                app: s.caller.app_guid.clone(),
                file: a.source_unit_id.to_string(),
                line: a.start_line + 1,
                column: a.start_column + 1,
                conditions: conditions(s.caller, s.call_site),
                params: params(&arms, Some(s.publisher), s.caller, s.call_site),
                resolution: "exact",
            });
        }
        // The raises the resolver could not bind to this publisher alone (r1 P2-3), each a row
        // whose parameters are not guessed: an ambiguous call with one of its declarations among
        // the candidates (two `#if` arms of one arity, overloads), and an interface dispatch with
        // it among the implementations. ENG-1014: and a call that could not be decided, which has no
        // candidates, when it may be one to a declaration of this publisher.
        let inexact = (inexact_by_event.get(e.id.as_str()).into_iter().flatten())
            .map(|x| (x.caller, x.call_site, x.resolution));
        let not_decided = (arms.iter().flat_map(|arm| undecided.to(arm)))
            .map(|(caller, cs)| (caller, cs, "binding-undecided"));
        for (caller, cs, resolution) in inexact.chain(not_decided) {
            if !listed.insert(cs.id.as_str()) {
                continue;
            }
            let a = &cs.source_anchor;
            block.sites.push(SiteRow {
                caller_stable_id: caller.stable_routine_id.clone(),
                caller_display: names
                    .display_with(&caller.stable_routine_id, false)
                    .unwrap_or_else(|| caller.stable_routine_id.clone()),
                caller_primary: names.is_primary(&caller.stable_routine_id),
                app: caller.app_guid.clone(),
                file: a.source_unit_id.to_string(),
                line: a.start_line + 1,
                column: a.start_column + 1,
                conditions: conditions(caller, cs),
                params: Params::Unknown(match resolution {
                    "interface-dispatch" => {
                        "an interface dispatch: this publisher is one of its implementations"
                    }
                    "binding-undecided" => {
                        "a call that could not be decided: it may not be one to this publisher"
                    }
                    _ => "an ambiguous call: the resolver could not bind it to one declaration",
                }),
                resolution,
            });
        }
        // Rows in source order (r1 P3-3), not by internal id.
        block
            .sites
            .sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
        // ENG-1186: code that two copies of an object share has a row in each, but is one call.
        block.sites.dedup_by(|b, a| {
            !a.file.is_empty() && (&a.file, a.line, a.column) == (&b.file, b.line, b.column)
        });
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
            construct: g.kind.construct(),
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
            construct: "if",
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
pub fn params(
    arms: &[&ModelRoutine],
    bound: Option<&ModelRoutine>,
    caller: &ModelRoutine,
    cs: &PCallSite,
) -> Params {
    let n = cs.argument_texts.len();
    let of_count = |r: &&&ModelRoutine| r.parameters.len() == n;
    // r2 P3-4: an exact raise names the declaration the resolver bound (by its id); its rows
    // (`#if` arms of that one id) decide, when one takes this many arguments. Otherwise every
    // declaration of the event of that count.
    let bound_rows: Vec<&&ModelRoutine> = bound.map_or_else(Vec::new, |b| {
        arms.iter()
            .filter(|r| r.id == b.id)
            .filter(of_count)
            .collect()
    });
    // r3 P3-4: a bound declaration that takes another number of arguments is not overruled by the
    // count rule: the answer is unknown, never another declaration's parameters.
    if let Some(b) = bound
        && bound_rows.is_empty()
        && arms.iter().any(|r| r.id == b.id)
    {
        return Params::Unknown("the declaration the call binds takes another number of arguments");
    }
    let fitting: Vec<&&ModelRoutine> = if bound_rows.is_empty() {
        arms.iter().filter(of_count).collect()
    } else {
        bound_rows
    };
    let Some(first) = fitting.first() else {
        return Params::Unknown("no publisher declaration takes this many arguments");
    };
    let sig = |r: &ModelRoutine| -> Vec<(String, String, bool)> {
        r.parameters
            .iter()
            .map(|p| {
                (
                    al_syntax::fold_identifier(&p.name),
                    al_syntax::fold_identifier(&p.type_text),
                    p.is_var,
                )
            })
            .collect()
    };
    if fitting.iter().any(|r| sig(r) != sig(first)) {
        return Params::Unknown(
            "two declarations of the publisher (#if arms or overloads) take these arguments with different parameters",
        );
    }
    let mut ps: Vec<&ModelParameter> = first.parameters.iter().collect();
    ps.sort_by_key(|p| p.index);
    let call_pos = (cs.source_anchor.start_line, cs.source_anchor.start_column);
    let list = ps
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let info = cs.argument_infos.get(i);
            // AL forbids a local of a parameter's name, so a name match is the parameter.
            let caller_param = actual_var(info).and_then(|v| {
                caller
                    .parameters
                    .iter()
                    .find(|q| al_syntax::fold_identifier(&q.name) == v)
            });
            Param {
                caller_parameter: caller_param.is_some(),
                caller_parameter_var: caller_param.map(|q| q.is_var),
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
            Some(al_syntax::fold_identifier(&unquote(v.trim())))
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

/// `"A ""B"""` -> `A "B"`; a name with no surrounding quotes as it is.
fn unquote(s: &str) -> String {
    match s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => s.to_string(),
    }
}

/// Whether `text` names the folded name `var` as a token, or was cut. A token is a quoted name
/// whole (`""` inside it is one quote) or a bare word (letters, digits, `_`); every other
/// character, whitespace and operators included, ends a bare word (ENG-254 r1 P1-2: `H xor S`,
/// `Check(not H)` and `"Is-Handled"` name their variable).
fn text_names(text: &str, var: &str) -> bool {
    if text.ends_with('…') {
        return true;
    }
    let mut tokens: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    let mut word = String::new();
    while let Some(c) = chars.next() {
        if c == '"' {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            let mut q = String::new();
            while let Some(d) = chars.next() {
                if d == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        q.push('"');
                        continue;
                    }
                    break;
                }
                q.push(d);
            }
            tokens.push(q);
        } else if c == '\'' {
            // r2 P3-5: a string literal names no variable; skip it whole (`''` is one quote), so a
            // `"` inside it does not open a quoted name.
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            while let Some(d) = chars.next() {
                if d == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                        continue;
                    }
                    break;
                }
            }
        } else if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else if !word.is_empty() {
            tokens.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens.iter().any(|t| al_syntax::fold_identifier(t) == var)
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
    let mut may = 0usize;
    for p in &c.publishers {
        let publisher = json!({
            "event": p.event_name,
            "eventId": p.event_id,
            "kind": p.event_kind,
            "routine": p.publisher_display,
            "stableId": p.publisher_stable_id,
            "subscribers": p.subscribers,
            "subscribersConditional": p.subscribers_conditional,
            "includeSender": p.include_sender,
            "globalVarAccess": p.global_var_access,
        });
        if p.sites.is_empty() {
            never += 1;
            rows.push(json!({ "publisher": publisher, "raiseSite": Value::Null }));
        }
        for s in &p.sites {
            sites += 1;
            may += usize::from(s.resolution != "exact");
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
                                    "construct": c.construct,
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
                                    "callerParameter": p.caller_parameter,
                                    "callerParameterVar": p.caller_parameter_var,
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
                    "app": s.app,
                    "anchor": { "file": s.file, "line": s.line, "column": s.column },
                    "resolution": s.resolution,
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
    let undecided =
        (c.publishers.iter().flat_map(|p| &p.sites)).any(|s| s.resolution == "binding-undecided");
    json!({
        "summary": {
            "publishers": c.publishers.len(),
            "raiseSites": sites,
            "mayRaiseSites": may,
            "mayRaisesWithoutCallerRow": c.inexact_unplaced,
            "dependencyMayRaisesRead": !c.dependency_raisers_unread,
            // Unknown beside lost code.
            "neverRaised": (!c.code_lost).then_some(never),
            "dependencyEventsRaised": c.dependency_events_raised.iter().map(|(e, p, n)| json!({
                "event": e, "publisher": p, "workspaceRaiseSites": n,
                "note": "its other raise sites are not loaded",
            })).collect::<Vec<_>>(),
        },
        "assumptions": [
            if undecided {
                "raise sites are resolved calls, plus calls that may bind the publisher (resolution ambiguous-overload or interface-dispatch), plus calls that could not be decided and may be one to the publisher by name, number of arguments and object (resolution binding-undecided)"
            } else {
                "raise sites are resolved calls, plus calls that may bind the publisher (resolution ambiguous-overload or interface-dispatch); a call the resolver could not resolve at all names no publisher and is not a row"
            },
            "conditions are as written, not evaluated",
            "otherExitsBefore counts by position",
            "a publisher is keyed by eventId: one with several declarations (#if arms, overloads) is one block, its stableId the first declaration's",
            "testedAfterCall true does not check that the actual is not reassigned between the call and the test",
            "testedAfterCall reads by position: a test later in the text counts (also one in the other branch of an if), and a loop around the call counts only its own condition",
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
                "{} ({}, {subs}): {}\n",
                p.publisher_display,
                p.event_kind,
                if c.code_lost {
                    "no raise found; the code lost to a parse error may raise it"
                } else {
                    "never raised in the loaded code"
                }
            ));
            continue;
        }
        // r3 P3-5: the may-raise rows are not counted as raises in the header.
        let may = p.sites.iter().filter(|s| s.resolution != "exact").count();
        let exact = p.sites.len() - may;
        let may_text = if may == 0 {
            String::new()
        } else {
            format!(
                "{}{may} call{} that may raise it",
                if exact == 0 { "" } else { "; " },
                if may == 1 { "" } else { "s" }
            )
        };
        let raised = if exact == 0 {
            String::new()
        } else {
            format!(
                "raised at {exact} site{}",
                if exact == 1 { "" } else { "s" }
            )
        };
        out.push_str(&format!(
            "{} ({}, {subs}): {raised}{may_text}\n",
            p.publisher_display, p.event_kind
        ));
        for s in &p.sites {
            out.push_str(&format!(
                "  {}  {}:{}{}\n",
                s.caller_display,
                s.file,
                s.line,
                match s.resolution {
                    "exact" => "",
                    "binding-undecided" => "  (may raise it: a call that could not be decided)",
                    _ => "  (may raise it: an ambiguous call or an interface dispatch)",
                }
            ));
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
                                if c.kind == "exit" {
                                    // r1 P3-7: "exit C" read as "exit when C".
                                    format!("not (if {} then exit) (line {})", c.text, c.line)
                                } else {
                                    format!("{} {}{arm} (line {}{must})", c.kind, c.text, c.line)
                                }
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
                            let from_caller = match p.caller_parameter_var {
                                Some(true) => ", the caller's own var parameter",
                                Some(false) => ", the caller's own parameter",
                                None => "",
                            };
                            format!(
                                "{} = {} ({}{}{tested}{from_caller})",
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
    if c.inexact_unplaced > 0 {
        out.push_str(&format!(
            "{} call(s) that may raise an event have no caller row in this model and are not listed\n",
            c.inexact_unplaced
        ));
    }
    if c.dependency_raisers_unread {
        out.push_str(
            "calls in dependency code that may raise an event (ambiguous overloads) are not read in this model\n",
        );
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

    fn block() -> PCFNNode {
        PCFNNode {
            kind: "block".to_string(),
            operation_id: None,
            callsite_id: None,
            condition_guard: None,
            condition_leaves: None,
            children: Some(Vec::new()),
            else_children: None,
            rare: None,
            source_range: None,
            flow: None,
        }
    }

    /// R5: a tree that does not hold the call gives `Unknown`, never `[]`. Red proof (ENG-254
    /// notes): that arm returning `Known { list: [] }` -> this fails.
    #[test]
    fn conditions_call_not_in_tree_is_unknown() {
        let mut r = routine("R", "procedure");
        r.statement_tree = Some(std::sync::Arc::new(block()));
        let cs = call_site("R/cs0", "OnX", Vec::new());
        assert_eq!(
            conditions(&r, &cs),
            Conditions::Unknown("the call is not in the caller's statement tree")
        );
    }

    fn param(index: u32, name: &str) -> ModelParameter {
        ModelParameter {
            index,
            name: name.to_string(),
            type_text: "Integer".to_string(),
            is_var: false,
            is_record: false,
            table_name: None,
            declared_temporary: false,
            copied: Default::default(),
        }
    }

    /// R7: the parameters come from the arm whose count equals the call's argument count; no arm
    /// of that count is `Unknown` with its reason. Red proof (ENG-254 notes): `fitting` taking
    /// every arm -> the two-argument call reads the one-parameter arm (`["A"]`).
    #[test]
    fn params_by_argument_count() {
        let mut one = routine("P", "event-publisher");
        one.parameters = vec![param(0, "A")];
        let mut two = routine("P", "event-publisher");
        two.parameters = vec![param(0, "A"), param(1, "B")];
        let caller = routine("C", "procedure");
        let mut cs = call_site("C/cs0", "P", Vec::new());
        cs.argument_texts = vec!["1".into(), "2".into()];
        match params(&[&one, &two], None, &caller, &cs) {
            Params::Known { list, .. } => assert_eq!(
                list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                ["A", "B"]
            ),
            other => panic!("{other:?}"),
        }
        cs.argument_texts.push("3".into());
        assert_eq!(
            params(&[&one, &two], None, &caller, &cs),
            Params::Unknown("no publisher declaration takes this many arguments")
        );
    }

    /// r2 P3-4: two overloads of one event of the same count (two routine ids) are told apart by
    /// the declaration the resolver bound; with no bound declaration they are unknown. Red proof
    /// (ENG-254 notes): `bound` ignored -> the bound call reads Unknown.
    #[test]
    fn params_follow_the_bound_declaration() {
        let mut x = routine("PX", "event-publisher");
        x.parameters = vec![param(0, "A")];
        let mut y = routine("PY", "event-publisher");
        y.parameters = vec![param(0, "B")];
        let caller = routine("C", "procedure");
        let mut cs = call_site("C/cs0", "P", Vec::new());
        cs.argument_texts = vec!["1".into()];
        match params(&[&x, &y], Some(&y), &caller, &cs) {
            Params::Known { list, .. } => assert_eq!(list[0].name, "B"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            params(&[&x, &y], None, &caller, &cs),
            Params::Unknown(_)
        ));
    }

    fn attr(
        name: &str,
        args: &[&str],
        conditional: bool,
    ) -> crate::program::attributes::AttributeInfo {
        crate::program::attributes::AttributeInfo {
            name: name.to_string(),
            args: args
                .iter()
                .map(|t| crate::program::attributes::AttributeArg {
                    kind: "boolean".to_string(),
                    text: (*t).to_string(),
                    value: Some((*t).to_string()),
                    qualifier: None,
                    member: None,
                })
                .collect(),
            raw: String::new(),
            conditional,
            another_declaration_lacks: false,
        }
    }

    /// `text_names` tokens (r1 P1-2, r2 P3-5): a bare word next to a keyword or punctuation, a
    /// quoted name whole (`""` one quote), and nothing inside a string literal. Red proof (ENG-254
    /// notes): the string-literal branch dropped -> `'say "' + H` misses `h`.
    #[test]
    fn text_names_tokens() {
        assert!(text_names("H xor Skip", "h"));
        assert!(text_names("Check(not H)", "h"));
        assert!(text_names("Check(\"Is-Handled\")", "is-handled"));
        assert!(text_names("\"A \"\"B\"\"\" = 1", "a \"b\""));
        assert!(!text_names("Other xor Skip", "h"));
        assert!(
            !text_names("Check('H')", "h"),
            "a string literal names nothing"
        );
        assert!(text_names("Check('say \"' + H)", "h"));
    }

    /// `event_flag`'s null rules (r2 P2-2): a conditional attribute, arms that disagree, and
    /// `GlobalVarAccess` asked of a non-integration event are `None`; agreeing arms are the value.
    /// Red proofs (ENG-254 notes): the `conditional` check dropped -> the conditional arm reads
    /// `Some`; the disagreement check dropped -> the last arm's value.
    #[test]
    fn event_flag_null_rules() {
        let with = |name: &str, args: &[&str], cond: bool| {
            let mut r = routine("P", "event-publisher");
            r.attributes_parsed = vec![attr(name, args, cond)];
            r
        };
        let a = with("IntegrationEvent", &["true", "false"], false);
        let b = with("IntegrationEvent", &["true", "false"], false);
        assert_eq!(event_flag(&[&a, &b], 0), Some(true));
        assert_eq!(event_flag(&[&a, &b], 1), Some(false));
        let c = with("IntegrationEvent", &["false", "false"], false);
        assert_eq!(event_flag(&[&a, &c], 0), None, "arms disagree");
        let d = with("IntegrationEvent", &["true", "false"], true);
        assert_eq!(event_flag(&[&d], 0), None, "conditional attribute");
        let e = with("BusinessEvent", &["true", "false"], false);
        assert_eq!(event_flag(&[&e], 0), Some(true));
        assert_eq!(
            event_flag(&[&e], 1),
            None,
            "GlobalVarAccess is an integration event's"
        );
        let mut f = with("IntegrationEvent", &["true", "false"], false);
        f.attributes_parsed[0].another_declaration_lacks = true;
        assert_eq!(event_flag(&[&f], 0), None, "another declaration lacks it");
    }

    /// r3 P3-2: the signature starts at the first `(` outside quotes after the member `::`.
    #[test]
    fn signature_start_skips_quoted_parens() {
        let d = "Codeunit \"EC (Pub)\"::OnX(Record \"G/L Account (Analysis View)\")";
        assert_eq!(
            &d[..signature_start(d).unwrap()],
            "Codeunit \"EC (Pub)\"::OnX"
        );
        assert_eq!(signature_start("Codeunit \"EC\"::OnX"), None);
        // A `::` and a `(` inside a quoted object name are not the member and the signature.
        let q = "Codeunit \"A::B (x)\"::OnY(Integer)";
        assert_eq!(
            &q[..signature_start(q).unwrap()],
            "Codeunit \"A::B (x)\"::OnY"
        );
    }

    /// r3 P3-4: a call bound to a declaration of another count is unknown, never another
    /// declaration's parameters. Red proof (ENG-254 notes): the early return dropped -> the
    /// one-argument call reads `Y`'s parameter.
    #[test]
    fn params_bound_to_another_count_is_unknown() {
        let mut x = routine("PX", "event-publisher");
        x.parameters = vec![param(0, "A"), param(1, "B")];
        let mut y = routine("PY", "event-publisher");
        y.parameters = vec![param(0, "C")];
        let caller = routine("C", "procedure");
        let mut cs = call_site("C/cs0", "P", Vec::new());
        cs.argument_texts = vec!["1".into()];
        assert_eq!(
            params(&[&x, &y], Some(&x), &caller, &cs),
            Params::Unknown("the declaration the call binds takes another number of arguments")
        );
    }
}
