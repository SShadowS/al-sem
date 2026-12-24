//! ENG-177: whether a record variable MAY be loaded where a record operation runs, path by path.
//!
//! d11 (Modify without Get) and d21 (read without load) report an operation on a record that was
//! never loaded before it. Their textual signals (a load operation, a loading call or an
//! assignment from a loaded record anywhere before the operation) say a load happened somewhere
//! earlier, not that it reaches the operation: `A.Get(1); A := N; A.Modify()` and
//! `if B then begin A.Get(1); exit; end; A.Modify()` loaded `A` on no path that reaches the
//! `Modify`. This walk follows the statement tree ([`PCFNNode`]) and answers whether SOME path
//! reaching the operation ends with the record loaded. The detectors stay silent only when both
//! say so, so the walk can only add findings, never drop one.
//!
//! The state per path is one flag per tracked variable: may it be loaded here? Joins are OR (a
//! "may" question); a path that ends (`exit`, a terminating `Error`, `break`, `continue`) joins
//! nothing after it. Variables tracked: the operation's record and every variable a
//! whole-variable assignment copies into a tracked one. At entry a LOCAL record is not loaded;
//! every other variable (a parameter, a global, the implicit `Rec`, an unknown scope) may be,
//! because its state is the caller's or another routine's ("unknown is not no").
//!
//! Effects, wherever they stand on the path (a load later in a loop body reaches the next pass):
//! - a recognised load operation, or `TransferFields` (a well-defined state, as `Copy` and
//!   `Init`), loads its record;
//! - a call may load a record it is handed (`Clear` leaves a well-defined state, as `Init`; a
//!   by-var out parameter leaves the callee's, unknown) unless every binding of it is a resolved
//!   by-value parameter, a record a procedure is called ON (a table procedure runs on the caller's
//!   record; a platform method, `SetRecFilter`, resolves to no routine and loads nothing),
//!   and one a loading call loads;
//! - a whole-variable assignment `A := X` gives `A` the state of `X`; from any other value (a call
//!   result, an expression) `A` may be loaded. A field write or an element write changes nothing.
//!
//! So the one thing that unloads a record is a copy of a record no path has loaded. Anything the
//! walk cannot read answers "may be loaded", and the detectors' textual answer stands: no
//! statement tree, the operation not in it, a load or call on a tracked record the tree does not
//! hold (a `case` pattern: `case true of A.Get(1): ...`), an `asserterror` or `try` statement (an
//! error inside is caught), a pathologically deep tree, a loop that does not settle.

use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::record_state;
use crate::program::body::features::{
    FlowFact, PCFNNode, PCallSite, PCallee, PVarAssignment, PathHint,
};
use crate::program::model::workspace::{ModelRecordOperation, ModelRoutine};

/// Deeper than any real routine; a deeper tree answers "may be loaded".
const MAX_DEPTH: usize = 512;
/// Rounds of a loop's fixed point. The state only grows (OR), so it settles within one round per
/// tracked variable plus one; a loop that has not settled by then answers "may be loaded".
const MAX_LOOP_ROUNDS: usize = 64;

/// One flag per tracked variable (may it be loaded?); `None` when no path reaches the point.
type State = Option<Vec<bool>>;

fn join(a: State, b: &State) -> State {
    match (a, b) {
        (None, b) => b.clone(),
        (a, None) => a,
        (Some(mut a), Some(b)) => {
            for (x, y) in a.iter_mut().zip(b) {
                *x |= *y;
            }
            Some(a)
        }
    }
}

/// May the record of `op` be loaded where `op` runs, on some path that reaches it? `true` when
/// the walk cannot tell (see the module doc).
pub(crate) fn record_may_be_loaded_at(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    op: &ModelRecordOperation,
) -> bool {
    let Some(w) = walk_to(routine, ctx, op) else {
        return true;
    };
    if w.gave_up {
        return true;
    }
    // A load or call on a tracked record the tree does not hold: the walk saw only part of the
    // routine (Fable r1: a `case` pattern is no leaf).
    let unseen_op = routine
        .record_operations
        .iter()
        .any(|o| !w.seen.contains(o.id.as_str()) && w.op_effect(o).is_some());
    // sol r1 (2) on ENG-508: a bare call loading the caller's own `Rec` counts here only before `op` (a `case`
    // label call after the write is not in the tree either), and only with no whole assignment of it between
    // the call and `op` (Fable r3: `case true of LoadLater(): ...; end; Rec := N; Modify();` stays reported).
    // Other calls keep master's unordered rule.
    let unseen_call = routine.call_sites.iter().any(|c| {
        !w.seen.contains(c.id.as_str())
            && w.vars.iter().any(|v| {
                let bare_own = super::before_anchor(&c.source_anchor, &op.source_anchor)
                    && !routine.var_assignments.iter().any(|a| {
                        !a.lhs_is_member
                            && a.lhs_name.eq_fold_identifier(v)
                            && super::before_anchor(&c.source_anchor, &a.source_anchor)
                            && super::before_anchor(&a.source_anchor, &op.source_anchor)
                    });
                call_may_load_with(ctx, routine, c, v, bare_own)
            })
    });
    if unseen_op || unseen_call {
        return true;
    }
    // Not reached: the operation is not in the tree, or only on a path that has ended.
    w.at_target.is_none_or(|s| s[0])
}

/// Whether `op` never runs: the walk found it only on paths that have ended (after an `exit`, a
/// terminating `Error`, a constant condition's other branch). Not for an operation the tree does
/// not hold, nor when the walk gave up (sol r2 on ENG-179: an unreachable read was reported).
pub(crate) fn op_never_runs(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    op: &ModelRecordOperation,
) -> bool {
    walk_to(routine, ctx, op)
        .is_some_and(|w| !w.gave_up && w.at_target.is_none() && w.seen.contains(op.id.as_str()))
}

/// The walk over `routine`'s statement tree tracking `op`'s record and every variable copied into
/// it, to `op` (the state where it runs). `None` with no tree.
fn walk_to<'a>(
    routine: &'a ModelRoutine,
    ctx: &'a DetectorContext<'a>,
    op: &'a ModelRecordOperation,
) -> Option<Walk<'a>> {
    routine.statement_tree.as_deref()?;
    let target = op.record_variable_name.fold_identifier();
    // The tracked variables: the target, then (closing over whole-variable copies) every variable
    // copied into a tracked one.
    let mut vars = vec![target];
    let mut i = 0;
    while i < vars.len() {
        for a in &routine.var_assignments {
            if let Some(r) = &a.rhs_identifier
                && a.lhs_name == vars[i]
                && !vars.contains(r)
            {
                vars.push(r.clone());
            }
        }
        i += 1;
    }
    let entry = vars
        .iter()
        .map(|v| {
            // The routine's own declared locals (record rows carry no scope; the variable list
            // does).
            !routine.variables.own().iter().any(|mv| {
                !mv.is_parameter
                    && mv.scope.as_deref() == Some("local")
                    && mv.name.fold_identifier() == *v
            })
        })
        .collect();
    walk(routine, ctx, &op.id, vars, entry)
}

/// ENG-243 (sol r1 (2)): the ids of `routine`'s operations and call sites that no path runs (after an `exit`, a
/// terminating `Error`, a constant condition's other branch), as [`op_never_runs`] answers one operation. Empty
/// with no tree, or when the walk gave up. One walk tracking no variable, so it asks no call summary: the
/// summary's own builder may call it.
pub(crate) fn never_run_ids<'a>(
    routine: &'a ModelRoutine,
    ctx: &'a DetectorContext<'a>,
) -> HashSet<&'a str> {
    let Some(w) = walk(routine, ctx, "", Vec::new(), Vec::new()).filter(|w| !w.gave_up) else {
        return HashSet::new();
    };
    // An operation or call the tree holds no node for (a `case` label) never runs when it lies in a
    // node no path reaches.
    let in_dead = |a: &crate::program::body::features::PAnchor| {
        let at = (a.start_line, a.start_column);
        w.dead_ranges
            .iter()
            .any(|&(sl, sc, el, ec)| (sl, sc) <= at && at < (el, ec))
    };
    let unseen_dead = routine
        .record_operations
        .iter()
        .map(|o| (o.id.as_str(), &o.source_anchor))
        .chain(
            routine
                .call_sites
                .iter()
                .map(|c| (c.id.as_str(), &c.source_anchor)),
        )
        .filter(|(id, a)| !w.seen.contains(id) && in_dead(a))
        .map(|(id, _)| id);
    w.seen
        .difference(&w.live)
        .copied()
        .chain(unseen_dead)
        .collect()
}

/// The walk over `routine`'s tree from `entry` (one state per tracked variable in `vars`), stopping
/// state at `target_id`. `None` with no tree.
fn walk<'a>(
    routine: &'a ModelRoutine,
    ctx: &'a DetectorContext<'a>,
    target_id: &'a str,
    vars: Vec<String>,
    entry: Vec<bool>,
) -> Option<Walk<'a>> {
    let tree = routine.statement_tree.as_deref()?;
    let mut rows: HashMap<(u32, u32), Vec<&PVarAssignment>> = HashMap::new();
    for a in &routine.var_assignments {
        if vars.contains(&a.lhs_name) {
            let p = (a.source_anchor.start_line, a.source_anchor.start_column);
            rows.entry(p).or_default().push(a);
        }
    }
    let mut w = Walk {
        ctx,
        routine,
        vars,
        target_id,
        ops: routine
            .record_operations
            .iter()
            .map(|o| (o.id.as_str(), o))
            .collect(),
        calls: routine
            .call_sites
            .iter()
            .map(|c| (c.id.as_str(), c))
            .collect(),
        rows,
        at_target: None,
        loops: Vec::new(),
        seen: HashSet::new(),
        live: HashSet::new(),
        dead_ranges: Vec::new(),
        gave_up: false,
        branch: None,
    };
    w.node(tree, Some(entry), 0);
    Some(w)
}

#[derive(Default)]
struct LoopFrame {
    breaks: State,
    continues: State,
}

struct Walk<'a> {
    ctx: &'a DetectorContext<'a>,
    /// The walked routine: a bare call of it may run on its own `Rec` (ENG-508).
    routine: &'a ModelRoutine,
    vars: Vec<String>,
    target_id: &'a str,
    ops: HashMap<&'a str, &'a ModelRecordOperation>,
    calls: HashMap<&'a str, &'a PCallSite>,
    rows: HashMap<(u32, u32), Vec<&'a PVarAssignment>>,
    at_target: State,
    loops: Vec<LoopFrame>,
    /// The operation and call-site ids the walk reached.
    seen: HashSet<&'a str>,
    /// Those of [`Self::seen`] reached on a path that runs (ENG-243, sol r1 (2)).
    live: HashSet<&'a str>,
    /// The source ranges of the nodes no path reaches (sol r2 (4): a `case` label is no node).
    dead_ranges: Vec<(u32, u32, u32, u32)>,
    gave_up: bool,
    /// While a [`PathHint::CondOp`] condition is walked for one branch: `true` for
    /// `then`, `false` for `else`. A leaf missed on that branch loads nothing.
    branch: Option<bool>,
}

impl<'a> Walk<'a> {
    fn index(&self, v: &str) -> Option<usize> {
        self.vars.iter().position(|x| x == v)
    }

    fn seq(&mut self, nodes: Option<&Vec<PCFNNode>>, st: State, depth: usize) -> State {
        self.seq_slice(nodes.map(Vec::as_slice).unwrap_or_default(), st, depth)
    }

    /// The nodes in order; a run of one ternary's leaves (`B ? X : Y`) walks each
    /// alternative from the run's entry state and joins the two, since only one runs (sol r1:
    /// sequencing them let `X`'s load reach `Y`). A ternary whose leaves are not one run (a
    /// nested ternary splits it) gives up: "may be loaded".
    fn seq_slice(&mut self, nodes: &[PCFNNode], mut st: State, depth: usize) -> State {
        let mut i = 0;
        while i < nodes.len() {
            let Some((group, _)) = nodes[i].ternary_arm() else {
                st = self.node(&nodes[i], st, depth + 1);
                i += 1;
                continue;
            };
            let in_group = |n: &PCFNNode| n.ternary_arm().is_some_and(|(g, _)| g == group);
            let end = i + nodes[i..].iter().take_while(|n| in_group(n)).count();
            if nodes[end..].iter().any(in_group) {
                self.gave_up = true;
                return None;
            }
            let mut out = None;
            for side in [true, false] {
                let mut s = st.clone();
                for n in nodes[i..end]
                    .iter()
                    .filter(|n| n.ternary_arm().is_some_and(|(_, then)| then == side))
                {
                    s = self.node(n, s, depth + 1);
                }
                out = join(out, &s);
            }
            st = out;
            i = end;
        }
        st
    }

    fn leaves(&mut self, n: &PCFNNode, st: State, depth: usize) -> State {
        self.seq(n.condition_leaves.as_ref(), st, depth)
    }

    /// The state where `n`'s condition is true and where it is false. sol r1-r3: a tested
    /// record operation in it ([`PathHint::CondOp`]: `if A.Get(1)`, `while not A.FindFirst or
    /// B`) loads its record only where it found one; where its branch says it found nothing,
    /// the record is as it was before it.
    ///
    /// sol r4: a condition with one value whatever runs (`if A.Get(1) or true`, `while true`)
    /// never takes the other branch: its state is "no path".
    fn cond(&mut self, n: &PCFNNode, st: State, depth: usize) -> (State, State) {
        let (on_true, on_false) = if n.path_hint() != Some(PathHint::CondOp) {
            let st = self.leaves(n, st, depth);
            (st.clone(), st)
        } else {
            let outer = self.branch.replace(true);
            let on_true = self.leaves(n, st.clone(), depth);
            self.branch = Some(false);
            let on_false = self.leaves(n, st, depth);
            self.branch = outer;
            (on_true, on_false)
        };
        match n.const_cond() {
            Some(true) => (on_true, None),
            Some(false) => (None, on_false),
            None => (on_true, on_false),
        }
    }

    /// Code no path reaches loads nothing: its operations and calls count as seen.
    fn mark_seen(&mut self, n: &PCFNNode) {
        self.dead_ranges.extend(n.source_range);
        for id in [&n.operation_id, &n.callsite_id].into_iter().flatten() {
            if let Some(o) = self.ops.get(id.as_str()) {
                self.seen.insert(o.id.as_str());
            }
            if let Some(c) = self.calls.get(id.as_str()) {
                self.seen.insert(c.id.as_str());
            }
        }
        for group in [&n.condition_leaves, &n.children, &n.else_children]
            .into_iter()
            .flatten()
        {
            for c in group {
                self.mark_seen(c);
            }
        }
    }

    fn node(&mut self, n: &PCFNNode, st: State, depth: usize) -> State {
        if st.is_none() {
            self.mark_seen(n);
            return None;
        }
        if self.gave_up {
            return None;
        }
        if depth > MAX_DEPTH {
            self.gave_up = true;
            return None;
        }
        match n.kind.as_str() {
            "block" | "case-branch" => {
                let st = self.leaves(n, st, depth);
                self.seq(n.children.as_ref(), st, depth)
            }
            "if" => {
                let (then_in, else_in) = self.cond(n, st, depth);
                let then = match n.children.as_ref().and_then(|c| c.first()) {
                    Some(b) => self.node(b, then_in, depth + 1),
                    None => then_in,
                };
                let other = match n.else_children.as_ref().and_then(|c| c.first()) {
                    Some(b) => self.node(b, else_in, depth + 1),
                    None => else_in,
                };
                join(then, &other)
            }
            "case" => {
                let st = self.leaves(n, st, depth);
                let mut out = None;
                let mut has_else = false;
                for b in n.children.as_deref().unwrap_or_default() {
                    has_else |= b.is_case_else();
                    let post = self.node(b, st.clone(), depth + 1);
                    out = join(out, &post);
                }
                if !has_else {
                    out = join(out, &st);
                }
                out
            }
            "while" | "for" | "foreach" => self.head_loop(n, st, depth),
            "repeat" => self.tail_loop(n, st, depth),
            "break" | "continue" => {
                let is_break = n.kind == "break";
                match self.loops.last_mut() {
                    Some(f) if is_break => f.breaks = join(f.breaks.take(), &st),
                    Some(f) => f.continues = join(f.continues.take(), &st),
                    // Outside any loop (malformed): the path goes on.
                    None => return st,
                }
                None
            }
            "exit" | "error" => {
                // A terminating `Error(..)` is its own call site: reached, so not "unseen"
                // (Fable r2).
                if let Some(cs) = n.callsite_id.as_deref().and_then(|id| self.calls.get(id)) {
                    self.seen.insert(cs.id.as_str());
                    self.live.insert(cs.id.as_str());
                }
                self.leaves(n, st, depth);
                None
            }
            "try" => st.map(|s| vec![true; s.len()]),
            // An error inside `asserterror` is caught and the routine goes on (Fable r1).
            _ if n.path_hint() == Some(PathHint::AssertError) => st.map(|s| vec![true; s.len()]),
            "op" => {
                let mut st = self.leaves(n, st, depth);
                if let Some(op) = n
                    .operation_id
                    .as_deref()
                    .and_then(|id| self.ops.get(id).copied())
                {
                    self.seen.insert(op.id.as_str());
                    if st.is_some() {
                        self.live.insert(op.id.as_str());
                    }
                    if op.id == self.target_id {
                        self.at_target = join(self.at_target.take(), &st);
                    }
                    // A tested operation on the branch that says it found nothing. Only a
                    // Get/Find's `false` means "nothing loaded"; a false `Insert` means the row
                    // exists, with the record as filled as after a true one (Fable r3: the upsert
                    // `if not A.Insert() then A.Modify()`).
                    let missed = match (self.branch, n.missed_on()) {
                        _ if !record_state::tested_load(&op.op) => false,
                        (Some(then), Some((on_then, on_else))) => {
                            if then {
                                on_then
                            } else {
                                on_else
                            }
                        }
                        _ => false,
                    };
                    if !missed
                        && let Some(i) = self.op_effect(op)
                        && let Some(s) = st.as_mut()
                    {
                        s[i] = true;
                    }
                }
                self.seq(n.children.as_ref(), st, depth)
            }
            "call" => {
                let mut st = self.leaves(n, st, depth);
                if let Some(cs) = n
                    .callsite_id
                    .as_deref()
                    .and_then(|id| self.calls.get(id).copied())
                {
                    self.seen.insert(cs.id.as_str());
                    if let Some(s) = st.as_mut() {
                        self.live.insert(cs.id.as_str());
                        for (i, v) in self.vars.iter().enumerate() {
                            if self.call_may_load(cs, v) {
                                s[i] = true;
                            }
                        }
                    }
                }
                self.seq(n.children.as_ref(), st, depth)
            }
            // `other` (an assignment, `with`, an unknown statement) and any unrecognised kind:
            // its leaves, its own effect, then its children.
            _ => {
                let mut st = self.leaves(n, st, depth);
                if let Some(FlowFact::Assign { target, .. }) = n.flow.as_deref()
                    && let Some((l, c, _, _)) = n.source_range
                    && let Some(s) = st.as_mut()
                {
                    self.assign(s, target.as_deref(), (l, c));
                }
                self.seq(n.children.as_ref(), st, depth)
            }
        }
    }

    /// The tracked variable a record operation loads: a recognised load, or `TransferFields` (a
    /// well-defined state, as `Copy` and `Init`).
    fn op_effect(&self, op: &ModelRecordOperation) -> Option<usize> {
        record_state::walk_loads(&op.op)
            .then(|| self.index(&op.record_variable_name.fold_identifier()))
            .flatten()
    }

    /// [`call_may_load`] with this walk's context.
    fn call_may_load(&self, cs: &PCallSite, v: &str) -> bool {
        call_may_load(self.ctx, self.routine, cs, v)
    }

    /// The assignment at `pos` (one row per value it may take: ENG-175's conditional leaves).
    fn assign(&self, s: &mut [bool], target: Option<&str>, pos: (u32, u32)) {
        let Some(rows) = self.rows.get(&pos) else {
            return;
        };
        let before = s.to_vec();
        for (i, v) in self.vars.iter().enumerate() {
            let mine: Vec<_> = rows.iter().filter(|a| a.lhs_name == *v).collect();
            // A whole-variable copy takes its value's state; any other value of a whole-variable
            // target is one the walk cannot see (may be loaded). A field or element write: none.
            let copies = mine.iter().filter_map(|a| a.rhs_identifier.as_deref());
            let mut copied = false;
            let mut loaded = false;
            for r in copies {
                copied = true;
                loaded |= self.index(r).is_none_or(|j| before[j]);
            }
            let opaque =
                target == Some(v.as_str()) && mine.iter().any(|a| a.rhs_identifier.is_none());
            if copied || opaque {
                s[i] = loaded || opaque;
            }
        }
    }

    /// `while`, `for`, `foreach`: the condition at the head, then the body, to a fixed point. The
    /// header of a `for`/`foreach` runs once, before the first pass (ENG-1078).
    fn head_loop(&mut self, n: &PCFNNode, pre: State, depth: usize) -> State {
        let each_pass = n.kind == "while";
        let pre = if each_pass {
            pre
        } else {
            self.leaves(n, pre, depth)
        };
        self.loops.push(LoopFrame::default());
        let mut head = pre.clone();
        let mut settled = false;
        for _ in 0..MAX_LOOP_ROUNDS {
            let start = if each_pass {
                self.cond(n, head.clone(), depth).0
            } else {
                head.clone()
            };
            let body = self.seq(n.children.as_ref(), start, depth);
            let continues = self.loops.last_mut().and_then(|f| f.continues.take());
            let next = join(join(pre.clone(), &body), &continues);
            if next == head {
                settled = true;
                break;
            }
            head = next;
        }
        let frame = self.loops.pop().unwrap_or_default();
        if !settled {
            self.gave_up = true;
            return None;
        }
        // A `while` ends where its condition is false.
        let out = if each_pass {
            self.cond(n, head, depth).1
        } else {
            head
        };
        join(out, &frame.breaks)
    }

    /// `repeat`: the body, then the condition, to a fixed point.
    fn tail_loop(&mut self, n: &PCFNNode, pre: State, depth: usize) -> State {
        self.loops.push(LoopFrame::default());
        let mut head = pre.clone();
        let mut after = None;
        let mut settled = false;
        for _ in 0..MAX_LOOP_ROUNDS {
            let body = self.seq(n.children.as_ref(), head.clone(), depth);
            let continues = self.loops.last_mut().and_then(|f| f.continues.take());
            // `until` true ends the loop, false goes round again.
            let (done, again) = self.cond(n, join(body, &continues), depth);
            after = done;
            let next = join(pre.clone(), &again);
            if next == head {
                settled = true;
                break;
            }
            head = next;
        }
        let frame = self.loops.pop().unwrap_or_default();
        if !settled {
            self.gave_up = true;
            return None;
        }
        join(after, &frame.breaks)
    }
}

/// Whether the call may leave the record `v` (lowercased) loaded: it loads it
/// (`GetBySystemId` on it, a by-var loader, a table procedure that loads its `Rec`), runs on it
/// (a procedure, a resolved routine, called ON the record: a table procedure works on the
/// caller's record, Fable r1; never a platform method, Fable r2), or is handed it other than by
/// a resolved by-value parameter (`Clear` leaves a well-defined state, as `Init`; a by-var out
/// parameter, `GetCriterion(Edited)`, the callee's, unknown). Shared with the object-wide
/// global rule ([`super::record_loaded::GlobalLoads`], ENG-179). A bare call of a table routine
/// `routine` to a table procedure runs on its own `Rec`, as `Rec.Proc()` does (ENG-508), and loads it only when
/// the procedure's summary loads its `Rec` (`call_site_loads`' bare tier; sol r1 (1): `NoLoad()` is no reload).
pub(crate) fn call_may_load(
    ctx: &DetectorContext,
    routine: &ModelRoutine,
    cs: &PCallSite,
    v: &str,
) -> bool {
    call_may_load_with(ctx, routine, cs, v, true)
}

/// [`call_may_load`], with ENG-508's bare tier (a bare call loading the caller's own `Rec`) counted only when
/// `bare_own` holds.
fn call_may_load_with(
    ctx: &DetectorContext,
    routine: &ModelRoutine,
    cs: &PCallSite,
    v: &str,
    bare_own: bool,
) -> bool {
    let named = |t: &str| {
        crate::record_ops::receiver_key_text(t)
            .trim_matches('"')
            .fold_identifier()
            == v
    };
    // A procedure (a resolved routine) called ON the record; a platform method such as
    // `SetRecFilter` resolves to no routine and loads nothing (Fable r2). In dependency code a
    // call with no edge may be either: `call_site_loads` below says so (ENG-184 (a)).
    if let PCallee::Member { receiver, .. } = &cs.callee
        && named(receiver)
        && ctx.site_edges.get(routine, cs).edge().is_some()
    {
        return true;
    }
    if cs.argument_texts.iter().any(|a| named(a)) {
        let upgraded = ctx.upgraded_bindings_by_callsite().get(&cs.id);
        let mut bound = false;
        for (i, b) in cs.argument_bindings.iter().enumerate() {
            if b.source_variable_name.as_deref() != Some(v) {
                continue;
            }
            bound = true;
            match upgraded.and_then(|u| u.get(i)) {
                Some(up) if up.binding_resolution == "resolved" && !up.callee_parameter_is_var => {}
                _ => return true,
            }
        }
        if !bound {
            return true;
        }
    }
    super::call_site_loads_with(ctx, routine, cs, v, bare_own)
}
