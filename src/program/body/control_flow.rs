//! SHARED L2 control-flow primitives — faithful port of the
//! branch-termination logic in al-sem `src/index/control-context.ts`
//! (`Termination`, `terminates`, `joinTermination`, `branchTermination`,
//! `statementTermination`, `elseTermination`, `hasExplicitElse`).
//!
//! These operate over the R1a CFN skeleton (`PCFNNode`) and are reused by R1c
//! (operation-order) — keep them a pure, side-effect-free port.
//!
//! SOUNDNESS INVARIANT (the false-proof direction): `branch_termination` must
//! NEVER return `Fallthrough` for a branch that PROVABLY always terminates.
//! Under-reporting termination would let a continuation be classified at a lower
//! (less restrictive) context than is sound. The safe direction is to report
//! `Exit`/`Error` whenever we can prove the branch always leaves; `Fallthrough`
//! is reserved for branches that genuinely MAY continue. Loops / call / op stay
//! `Fallthrough` (the conservative default), and so does a `case` with no `else`.
//!
//! TWO QUESTIONS (ENG-831): [`branch_termination`] answers "is the statement
//! after this one reached?"; a body that may `break` or `continue` and else
//! raises answers `Error` there. "Does every run into it leave the routine?" is
//! [`leaves_routine`]'s question, and "which of its statements run on the runs
//! that reach a given point?" is [`reaching_stmts`]'s ([`Via`]). Ask the one you
//! mean. The walkers ask [`outcomes`] whether the next statement is reached: it
//! also knows `break` and `continue`, which [`Termination`] has no value for.

use super::features::{FlowFact, PCFNNode};

/// How a branch body terminates with respect to its enclosing routine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Termination {
    /// The branch always returns from the routine (`exit`).
    Exit,
    /// The branch always raises (`error`).
    Error,
    /// Control MAY run off the end of the branch into the continuation.
    Fallthrough,
}

/// True when a termination value means the branch always leaves the routine.
pub fn terminates(t: Termination) -> bool {
    matches!(t, Termination::Exit | Termination::Error)
}

/// Combine the terminations of two always-terminating arms into the kind of the
/// enclosing construct. `exit` dominates `error` (both exit → exit; any
/// exit+error mix → exit; both error → error). Only called when BOTH terminate.
fn join_termination(a: Termination, b: Termination) -> Termination {
    if a == Termination::Exit || b == Termination::Exit {
        Termination::Exit
    } else {
        Termination::Error
    }
}

fn children_of(node: &PCFNNode) -> &[PCFNNode] {
    node.children.as_deref().unwrap_or(&[])
}

fn else_children_of(node: &PCFNNode) -> &[PCFNNode] {
    node.else_children.as_deref().unwrap_or(&[])
}

/// Determine how a branch body (block node or bare statement) terminates.
///
/// RECURSIVE: walks the block's statements; the FIRST statement that always
/// terminates (recursively) makes the whole block terminate that way. If we run
/// off the end without hitting an always-terminating statement, the body falls
/// through.
///
/// "Terminates" means the next statement is never reached. A body that may
/// `break` or `continue` first (`if C then break; Error(..)` in a loop) does
/// not reach it either, so it terminates here; whether every run into it
/// leaves the ROUTINE is [`leaves_routine`] (ENG-831).
pub fn branch_termination(node: &PCFNNode) -> Termination {
    if node.kind == "block" {
        list_termination(children_of(node))
    } else {
        statement_termination(node)
    }
}

/// The first statement of `stmts` that always terminates decides.
fn list_termination(stmts: &[PCFNNode]) -> Termination {
    stmts
        .iter()
        .map(statement_termination)
        .find(|&t| terminates(t))
        .unwrap_or(Termination::Fallthrough)
}

/// A `with` statement: its body runs as one sequence with the code around it.
fn is_with(node: &PCFNNode) -> bool {
    matches!(node.flow.as_deref(), Some(FlowFact::With))
}

/// Termination of a single statement (recursive). Returns `Exit`/`Error` only
/// when the statement PROVABLY always leaves the routine; otherwise fallthrough.
fn statement_termination(node: &PCFNNode) -> Termination {
    match node.kind.as_str() {
        "exit" => Termination::Exit,
        "error" | RAISE_AHEAD => Termination::Error,
        "block" => branch_termination(node),
        "if" => {
            // An `if` always terminates only when it has an explicit else AND both
            // arms always terminate (no path can fall through).
            if !has_explicit_else(node) {
                return Termination::Fallthrough;
            }
            let then_body = children_of(node).first();
            let else_body = else_children_of(node).first();
            let (Some(then_body), Some(else_body)) = (then_body, else_body) else {
                return Termination::Fallthrough;
            };
            let then_t = branch_termination(then_body);
            let else_t = branch_termination(else_body);
            if terminates(then_t) && terminates(else_t) {
                join_termination(then_t, else_t)
            } else {
                Termination::Fallthrough
            }
        }
        // ENG-865: a `case` (or a `#if` group kept as one) leaves only when it has an
        // `else` AND every branch leaves; with no `else` it may match nothing.
        "case" if children_of(node).iter().any(PCFNNode::is_case_else) => children_of(node)
            .iter()
            .map(|b| list_termination(children_of(b)))
            .reduce(|a, b| {
                if terminates(a) && terminates(b) {
                    join_termination(a, b)
                } else {
                    Termination::Fallthrough
                }
            })
            .unwrap_or(Termination::Fallthrough),
        "other" if is_with(node) => list_termination(children_of(node)),
        // loops / call / op / other: conservatively fall through.
        _ => Termination::Fallthrough,
    }
}

/// True when SOME path through `node` may return from the routine with `exit`:
/// any `exit` anywhere inside it, at any depth (an `if` arm, a `case` arm, a
/// `#if` arm, a loop body). An `exit` inside a loop leaves the routine, not just
/// the loop, so loops count too.
///
/// This is the "may" counterpart of [`branch_termination`], which answers
/// "always". A construct that only MAY exit still decides whether the code after
/// it runs: `if a then begin if b then exit; end; Insert();` returns before the
/// `Insert` when `a` and `b` hold, so the `Insert` is not on every success path.
/// Over-reporting is the safe direction here: a stray `true` only turns an
/// `unconditional` into a `conditional`, never the reverse.
///
/// Only `exit` counts. An `Error` that may fire ends the routine WITHOUT success,
/// so every successful run still reaches the code after it. (The control
/// context lattice still marks the code after a `case` arm or a two-arm `if`
/// arm that always raises `conditional`, a conservative al-sem rule this
/// function does not change.)
///
/// This is THE one "can this statement return early" rule. Both statement
/// walkers apply it to every statement of a block, whatever its kind:
/// `control_context::walk_block` (the code after it is at least
/// `conditional`) and `operation_order::walk_block` (no later op dominates the
/// success return). A new reader of the question must call it too, never
/// re-derive it from [`branch_termination`]. ("May a run `exit` before this arm's
/// raise?" is another question, which counts only an `exit` some run reaches:
/// [`leaves_routine`], [`raise_split`].)
pub fn may_exit(node: &PCFNNode) -> bool {
    node.kind == "exit"
        || children_of(node).iter().any(may_exit)
        || else_children_of(node).iter().any(may_exit)
}

/// ENG-831: which runs out of an arm reach what a reader asks about, in the loop
/// around the arm (the innermost one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// Only one that falls through: later in the same pass of that loop (or no
    /// loop at all).
    Falls,
    /// One that falls through or `continue`s: a later pass of that loop.
    Continue,
    /// One that falls through, `continue`s or `break`s: after that loop.
    Any,
}

/// `stmts` with every bare `begin ... end` and `with` body (ENG-865) opened in place:
/// it runs as one sequence with the statements around it.
pub(crate) fn flat(stmts: &[PCFNNode]) -> Vec<&PCFNNode> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        if (s.kind == "block" || is_with(s)) && s.condition_leaves.is_none() {
            out.extend(flat(children_of(s)));
        } else {
            out.push(s);
        }
    }
    out
}

/// ENG-831: the statements of branch body `node` (a block's, nested blocks
/// opened, or `node` itself) that may run on a run out of it that `via`
/// admits: all of them when it may fall through ([`branch_termination`]); else
/// those up to the last one that may `continue` (`Via::Continue`) or `break`
/// or `continue` (`Via::Any`) the loop around it, in order ([`outcomes`]);
/// `None` when no such run exists.
pub fn reaching_stmts(node: &PCFNNode, via: Via) -> Option<Vec<&PCFNNode>> {
    reaching_in(std::slice::from_ref(node), via)
}

/// [`reaching_stmts`] of the statement list `stmts` (blocks in it opened).
pub fn reaching_in(stmts: &[PCFNNode], via: Via) -> Option<Vec<&PCFNNode>> {
    let mut stmts = flat(stmts);
    let Some(end) = stmts
        .iter()
        .position(|s| terminates(statement_termination(s)))
    else {
        return Some(stmts);
    };
    let k = up_to_last(&stmts[..=end], |o| match via {
        Via::Falls => false,
        Via::Continue => o.continues,
        Via::Any => o.leaves_loop,
    })?;
    stmts.truncate(k);
    Some(stmts)
}

/// How many of the sequence `stmts` run up to and with the last reached one whose
/// outcomes `wanted` accepts; `None` when there is none.
fn up_to_last(stmts: &[&PCFNNode], wanted: impl Fn(Outcomes) -> bool) -> Option<usize> {
    let mut last = None;
    for (j, s) in stmts.iter().enumerate() {
        let o = outcomes(s);
        if wanted(o) {
            last = Some(j + 1);
        }
        if !o.falls {
            break;
        }
    }
    last
}

/// ENG-831: how every run into branch body `node` ends: [`branch_termination`],
/// but `Fallthrough` when some run may `break` or `continue` out of it first
/// ([`reaching_stmts`]): that run leaves the loop, or goes on to its next pass,
/// without leaving the routine. ENG-841: and `Exit`, not `Error`, when some run
/// may `exit` before the raise: every run leaves, not every one by the error. For
/// "is the next statement reached", ask [`branch_termination`].
pub fn leaves_routine(node: &PCFNNode) -> Termination {
    if reaching_stmts(node, Via::Any).is_some() {
        return Termination::Fallthrough;
    }
    match branch_termination(node) {
        Termination::Error if outcomes(node).returns => Termination::Exit,
        t => t,
    }
}

/// [`leaves_routine`] of an `if`'s else-arm; an absent else falls through.
pub fn else_leaves_routine(node: &PCFNNode) -> Termination {
    else_children_of(node)
        .first()
        .map_or(Termination::Fallthrough, leaves_routine)
}

/// ENG-831: the split of a block whose every run raises but one that may
/// `break`, `continue` or (ENG-841) `exit` first ([`raise_split`]).
pub struct RaiseSplit {
    /// The statements up to the last one that may `break` or `continue`; when none
    /// may, up to the last one that may `exit`.
    pub pre: PCFNNode,
    /// The rest: to read as an arm of its own, since after a `break` it may still
    /// `exit` (`ends`).
    pub rest: PCFNNode,
    /// [`leaves_routine`] of `rest`: `Error` when it runs only on the way to the raise.
    pub ends: Termination,
    /// Some run reaches `rest`: the last statement of `pre` may fall through.
    pub reached: bool,
    /// The arm may leave without leaving the routine (`break`, `continue`), but
    /// `rest` never does: `rest` needs a scope frame of its own to say so. When only
    /// an `exit` comes first, the arm's frame already never falls through, and a
    /// second frame would part `rest` from the code before it.
    pub own_frame: bool,
}

/// ENG-831: block `node` split as [`RaiseSplit`] says (nested blocks opened).
/// `None` for any other body, or when the rest is empty.
pub fn raise_split(node: &PCFNNode) -> Option<RaiseSplit> {
    if node.kind != "block" || branch_termination(node) != Termination::Error {
        return None;
    }
    let stmts = flat(children_of(node));
    let loop_cut = up_to_last(&stmts, |o| o.leaves_loop);
    let k = loop_cut.or_else(|| up_to_last(&stmts, |o| o.returns))?;
    if k == stmts.len() {
        return None;
    }
    let part = |s: &[&PCFNNode]| plain("block", s.iter().map(|&x| x.clone()).collect(), node);
    let mut pre = part(&stmts[..k]);
    let rest = part(&stmts[k..]);
    let reached = outcomes(stmts[k - 1]).falls;
    // Code no run reaches (ENG-865) pairs with nothing, whatever it holds.
    let ends = if reached {
        leaves_routine(&rest)
    } else {
        Termination::Error
    };
    if reached
        && ends == Termination::Error
        && let Some(last) = pre.children.as_mut().and_then(|c| c.last_mut())
    {
        raise_ahead(last);
    }
    // A raise that is only ahead ([`RAISE_AHEAD`]) is the outer arm's, in its own frame.
    let own_frame = loop_cut.is_some() && (!reached || terminates(arm_termination(&rest)));
    Some(RaiseSplit {
        pre,
        rest,
        ends,
        reached,
        own_frame,
    })
}

/// A node of `kind` with `children` and no facts, at `at`'s source range.
fn plain(kind: &str, children: Vec<PCFNNode>, at: &PCFNNode) -> PCFNNode {
    PCFNNode {
        kind: kind.to_string(),
        operation_id: None,
        callsite_id: None,
        condition_guard: None,
        condition_leaves: None,
        children: Some(children),
        else_children: None,
        rare: None,
        source_range: at.source_range,
        flow: None,
    }
}

/// ENG-841: the kind of the mark [`raise_split`] puts at the end of each arm of
/// `pre`'s last statement: a run that falls out of that arm goes on to the raise.
/// It ends a block as an `error` does, but is no code: it has no ids, no walker
/// orders or collects it, and it never leaves [`RaiseSplit`].
const RAISE_AHEAD: &str = "raise-ahead";

/// Put a [`RAISE_AHEAD`] at the end of each arm of `stmt` (an `if` or a `case`): in
/// `if d then exit else Modify(); Error('x')`, the `Modify` runs only on the way
/// to the raise, and the arms' own rules then say so. A loop is left alone: a
/// later pass of it may still `exit`.
fn raise_ahead(stmt: &mut PCFNNode) {
    let mark = |arm: &mut PCFNNode| {
        let mut stmts: Vec<_> = flat(std::slice::from_ref(arm))
            .into_iter()
            .cloned()
            .collect();
        stmts.push(plain(RAISE_AHEAD, vec![], arm));
        *arm = plain("block", stmts, arm);
    };
    let first = |v: &mut Option<Vec<PCFNNode>>| {
        if let Some(arm) = v.as_mut().and_then(|v| v.first_mut()) {
            mark(arm);
        }
    };
    match stmt.kind.as_str() {
        "if" => {
            first(&mut stmt.children);
            first(&mut stmt.else_children);
        }
        "case" => {
            for branch in stmt.children.iter_mut().flatten() {
                first(&mut branch.children);
            }
        }
        _ => {}
    }
}

/// [`leaves_routine`] of `arm` by its own code alone, without a [`RAISE_AHEAD`]: what
/// its scope frame says about the arm.
pub fn arm_termination(arm: &PCFNNode) -> Termination {
    match children_of(arm).split_last() {
        Some((mark, own)) if mark.kind == RAISE_AHEAD => {
            leaves_routine(&plain("block", own.to_vec(), arm))
        }
        _ => leaves_routine(arm),
    }
}

/// The statements of `arm` without a [`RAISE_AHEAD`].
pub(crate) fn own_code(arm: &PCFNNode) -> &[PCFNNode] {
    match children_of(arm).split_last() {
        Some((mark, own)) if mark.kind == RAISE_AHEAD => own,
        _ => std::slice::from_ref(arm),
    }
}

/// How control can leave a CFN subtree (ENG-80, spec §4.3). A sequence goes on only
/// through `falls`; `returns` (an `exit`), `raises` and `leaves_loop` (`break`,
/// `continue`, consumed by the innermost loop) end it. Before, a statement that may
/// return early was read as plain fall-through, so `if C then exit; Error('x')` read
/// as "every path raises". ENG-831: `continues` says which of the `leaves_loop`
/// runs `continue` (the rest `break`).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Outcomes {
    pub(crate) falls: bool,
    pub(crate) returns: bool,
    pub(crate) raises: bool,
    pub(crate) leaves_loop: bool,
    pub(crate) continues: bool,
}

impl Outcomes {
    const FALLS: Self = Self {
        falls: true,
        returns: false,
        raises: false,
        leaves_loop: false,
        continues: false,
    };
    fn or(self, o: Self) -> Self {
        Self {
            falls: self.falls || o.falls,
            returns: self.returns || o.returns,
            raises: self.raises || o.raises,
            leaves_loop: self.leaves_loop || o.leaves_loop,
            continues: self.continues || o.continues,
        }
    }
}

fn outcomes_of_list(nodes: &[PCFNNode]) -> Outcomes {
    let mut acc = Outcomes::FALLS;
    for n in nodes {
        if !acc.falls {
            break;
        }
        let o = outcomes(n);
        acc = Outcomes {
            falls: o.falls,
            ..acc.or(Outcomes { falls: false, ..o })
        };
    }
    acc
}

pub(crate) fn outcomes(node: &PCFNNode) -> Outcomes {
    use crate::program::body::features::PathHint;
    let kids = node.children.as_deref().unwrap_or(&[]);
    let only = |f: fn(&mut Outcomes)| {
        let mut o = Outcomes::default();
        f(&mut o);
        o
    };
    match node.kind.as_str() {
        "error" | RAISE_AHEAD => only(|o| o.raises = true),
        "exit" => only(|o| o.returns = true),
        "break" => only(|o| o.leaves_loop = true),
        "continue" => only(|o| {
            o.leaves_loop = true;
            o.continues = true;
        }),
        "block" | "case-branch" => outcomes_of_list(kids),
        "if" => {
            let branch = |b: &[_]| {
                if b.is_empty() {
                    Outcomes::FALLS
                } else {
                    outcomes_of_list(b)
                }
            };
            branch(kids).or(branch(node.else_children.as_deref().unwrap_or(&[])))
        }
        "case" => {
            // A `case` with no `else` branch may match nothing and fall through.
            let all = kids
                .iter()
                .map(outcomes)
                .fold(Outcomes::default(), Outcomes::or);
            if kids.iter().any(|b| b.is_case_else()) {
                all
            } else {
                all.or(Outcomes::FALLS)
            }
        }
        // A `while`/`for`/`foreach` body may not run; the loop takes its body's
        // `break`/`continue`.
        "while" | "for" | "foreach" => Outcomes {
            leaves_loop: false,
            continues: false,
            ..outcomes_of_list(kids).or(Outcomes::FALLS)
        },
        // A `repeat` body runs at least once; a `break`/`continue` ends the loop.
        "repeat" => {
            let o = outcomes_of_list(kids);
            Outcomes {
                falls: o.falls || o.leaves_loop,
                leaves_loop: false,
                continues: false,
                ..o
            }
        }
        "other" if matches!(node.path_hint(), Some(PathHint::AssertError)) => {
            // `asserterror` traps the body's error: control goes on after it. Always, since
            // any call or record operation in the body may raise one (ENG-865).
            Outcomes {
                falls: true,
                raises: false,
                ..outcomes_of_list(kids)
            }
        }
        "other" if is_with(node) => outcomes_of_list(kids),
        // A call, an operation, `try`, anything else: control goes on (conservative).
        _ => Outcomes::FALLS,
    }
}

/// The else-arm termination of an `if` node, accounting for an IMPLICIT (absent)
/// else — which always falls through into the continuation.
pub fn else_termination(node: &PCFNNode) -> Termination {
    match else_children_of(node).first() {
        Some(else_body) => branch_termination(else_body),
        None => Termination::Fallthrough,
    }
}

/// True when the `if` has an explicit else-branch in the source
/// (`elseChildren.length > 0`).
pub fn has_explicit_else(node: &PCFNNode) -> bool {
    !else_children_of(node).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(kind: &str, children: Vec<PCFNNode>) -> PCFNNode {
        PCFNNode {
            kind: kind.to_string(),
            operation_id: None,
            callsite_id: None,
            condition_guard: None,
            condition_leaves: None,
            children: (!children.is_empty()).then_some(children),
            else_children: None,
            rare: None,
            source_range: None,
            flow: None,
        }
    }

    /// ENG-831: `op; <leave>; op2; Error` where `<leave>` may `break` or `continue` (through an
    /// `if`, a `case` arm, a nested block): the next statement is never reached
    /// (`branch_termination` stays Error), but not every run leaves the routine
    /// (`leaves_routine` Fallthrough), and what runs on that way out is `op; <leave>`, not
    /// `op2`. A leave inside an inner loop, after the raise, or after an inner raise (dead) is
    /// none. Only a `continue` reaches a later pass (`Via::Continue`), and neither reaches the
    /// rest of the pass (`Via::Falls`). Breaks: `reaching_stmts` ignores `leaves_loop` -> the
    /// leave cases fail; keeps scanning past a statement that does not fall through -> the `if
    /// c then break else Error` case fails; `Via::Continue` takes `leaves_loop` -> the break
    /// cases fail; `flat` keeps blocks -> the nested-block case fails; `reached` always true
    /// -> the unreached case fails.
    #[test]
    fn a_raise_after_a_break_or_continue_leaves_the_loop_not_the_routine() {
        let block = |v: Vec<PCFNNode>| n("block", v);
        let err = || n("error", vec![]);
        let op = |id: &str| {
            let mut o = n("op", vec![]);
            o.operation_id = Some(id.to_string());
            o
        };
        let ids = |s: Option<Vec<&PCFNNode>>| {
            s.map(|s| s.iter().map(|x| x.operation_id.clone()).collect::<Vec<_>>())
        };
        fn any(a: &PCFNNode) -> Option<Vec<&PCFNNode>> {
            reaching_stmts(a, Via::Any)
        }
        for leave in ["break", "continue"] {
            let in_if = n("if", vec![block(vec![n(leave, vec![])])]);
            let in_case = n(
                "case",
                vec![n("case-branch", vec![block(vec![n(leave, vec![])])])],
            );
            let nested = block(vec![in_if.clone()]);
            for (what, l) in [("if", in_if.clone()), ("case", in_case), ("block", nested)] {
                let arm = block(vec![op("a"), l, op("b"), err()]);
                assert_eq!(
                    branch_termination(&arm),
                    Termination::Error,
                    "{leave} {what}"
                );
                assert_eq!(
                    leaves_routine(&arm),
                    Termination::Fallthrough,
                    "{leave} {what}"
                );
                let got = ids(any(&arm));
                assert_eq!(got, Some(vec![Some("a".into()), None]), "{leave} {what}");
                // Only a `continue` reaches a later pass; neither the rest of this one.
                let cont = reaching_stmts(&arm, Via::Continue).is_some();
                assert_eq!(cont, leave == "continue", "{leave} {what}");
                assert_eq!(reaching_stmts(&arm, Via::Falls), None, "{leave} {what}");
            }
            let inner = n("while", vec![block(vec![in_if.clone()])]);
            let dead = n(
                "if",
                vec![block(vec![n("error", vec![]), n(leave, vec![])])],
            );
            for (what, arm) in [
                ("an inner loop", block(vec![inner, err()])),
                ("after the raise", block(vec![err(), in_if.clone()])),
                ("after an inner raise", block(vec![dead, err()])),
            ] {
                assert_eq!(any(&arm), None, "{leave} in {what}");
                assert_eq!(
                    leaves_routine(&arm),
                    Termination::Error,
                    "{leave} in {what}"
                );
            }
        }
        // `if c then break else Error; b; if d then continue; Error`: nothing after the first
        // statement runs on a non-raising run (it leaves the loop or raises), so only it reaches.
        let mut first = n("if", vec![block(vec![n("break", vec![])])]);
        first.else_children = Some(vec![block(vec![err()])]);
        let cont = n("if", vec![block(vec![n("continue", vec![])])]);
        let arm = block(vec![first, op("b"), cont, err()]);
        assert_eq!(any(&arm).map(|s| s.len()), Some(1));
        // ... and the rest is reached by no run (sol r2 P2).
        assert!(!raise_split(&arm).expect("split").reached);
        // sol r2 P1: `a; begin if c then break; u; Error end`: the inner block is opened, so
        // `u` runs only on the way to the raise.
        let leave = n("if", vec![block(vec![n("break", vec![])])]);
        let arm = block(vec![op("a"), block(vec![leave, op("u"), err()])]);
        assert_eq!(ids(any(&arm)), Some(vec![Some("a".into()), None]));
        let s = raise_split(&arm).expect("split");
        assert!(s.reached);
        let rest: Vec<_> = children_of(&s.rest)
            .iter()
            .map(|x| x.kind.as_str())
            .collect();
        assert_eq!(rest, ["op", "error"]);
        // ENG-841: `a; if c then exit; b; Error`: every run leaves the routine, one of them
        // without raising, and only `b; Error` is the way to the raise. An `exit` in an inner
        // loop leaves the routine too; one after a raise is none. With a `break` after the
        // `exit`, the split comes after the `break`. Breaks: `leaves_routine` ignores `returns`
        // -> Error; `raise_split` ignores it -> no split.
        let exit_if = || n("if", vec![block(vec![n("exit", vec![])])]);
        let in_loop = n("while", vec![block(vec![exit_if()])]);
        for (what, e) in [("if", exit_if()), ("inner loop", in_loop)] {
            let arm = block(vec![op("a"), e, op("b"), err()]);
            assert_eq!(branch_termination(&arm), Termination::Error, "{what}");
            assert_eq!(leaves_routine(&arm), Termination::Exit, "{what}");
            let s = raise_split(&arm).expect("split");
            assert!(s.reached, "{what}");
            assert_eq!(children_of(&s.pre).len(), 2, "{what}");
            assert_eq!(children_of(&s.rest).len(), 2, "{what}");
        }
        let dead = block(vec![err(), exit_if()]);
        assert_eq!(leaves_routine(&dead), Termination::Error);
        assert!(raise_split(&dead).is_none());
        let brk = n("if", vec![block(vec![n("break", vec![])])]);
        let arm = block(vec![exit_if(), op("a"), brk, op("b"), err()]);
        assert_eq!(leaves_routine(&arm), Termination::Fallthrough);
        assert_eq!(children_of(&raise_split(&arm).expect("split").pre).len(), 3);
        // An arm with no raise reaches whole, an empty one too, on every run.
        for via in [Via::Falls, Via::Continue, Via::Any] {
            let one = block(vec![op("a")]);
            assert_eq!(ids(reaching_stmts(&one, via)), Some(vec![Some("a".into())]));
            assert_eq!(ids(reaching_stmts(&block(vec![]), via)), Some(vec![]));
        }
    }
}
