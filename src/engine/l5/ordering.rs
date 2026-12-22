//! R4-F Stage-4a — intra-routine happens-before (HB) ordering engine.
//!
//! Byte-parity port of al-sem `src/digest/ordering.ts`.
//!
//! Computes ordering predicates over a pair of `OrderedOp`s from the SAME
//! routine, using the persisted ScopeFrame chain from the snapshot.
//!
//! Cardinal rule: emit an order edge ONLY when order is provable on a resolved
//! path. Absence of an edge means ordering UNKNOWN — never assume.
//!
//! ALL ordering decisions compare integer `orderId` / `frameId` — no string
//! compares (determinism, BINDING).

use crate::program::body::operation_order::ScopeFrame;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// A single operation occurrence enriched with its execution-order data.
/// `frameChain` is root-first, innermost-last.
#[derive(Debug, Clone)]
pub struct OrderedOp {
    pub occurrence_id: String,
    pub order_id: u32,
    pub on_success_path: bool,
    /// Ancestor frame chain (root..innermost) from the snapshot.
    pub frame_chain: Vec<ScopeFrame>,
    /// Precomputed postdominance fact from `OperationOrder.dominatesSuccessReturn`.
    pub dominates_success_return: bool,
}

/// Edge quantifier for a happens-before edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantifier {
    MustAllPaths,
    MaySomePath,
}

/// A directed happens-before edge between two operation occurrences.
#[derive(Debug, Clone)]
pub struct HBEdge {
    pub from: String,
    pub to: String,
    pub quantifier: Quantifier,
    pub coverage: &'static str, // "resolved" | "partial"
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn is_selector_kind(kind: &str) -> bool {
    kind == "if-then" || kind == "if-else" || kind == "case-branch"
}

/// First index where the two chains diverge (frameIds differ); or the length of
/// the shorter chain if one is a prefix of the other.
fn common_prefix_length(a: &[ScopeFrame], b: &[ScopeFrame]) -> usize {
    let len = a.len().min(b.len());
    for i in 0..len {
        if a[i].frame_id != b[i].frame_id {
            return i;
        }
    }
    len
}

// ---------------------------------------------------------------------------
// Core predicates
// ---------------------------------------------------------------------------

/// `mayCoExecute(a, b)` — can a and b both execute on the same run?
pub fn may_co_execute(a: &OrderedOp, b: &OrderedOp) -> bool {
    let a_chain = &a.frame_chain;
    let b_chain = &b.frame_chain;

    if a.occurrence_id == b.occurrence_id {
        return false;
    }

    let prefix_len = common_prefix_length(a_chain, b_chain);

    // Two roots: two bodies under one routine id (a procedure in both arms of an `#if`). No build
    // has both, and their order ids say nothing about each other.
    if prefix_len == 0 && !a_chain.is_empty() && !b_chain.is_empty() {
        return false;
    }

    // (i) Mutual exclusion: two arms of one `if` or `case` (ENG-935: not of two in a row, but for
    // `#if` groups in a row, whose arms the walker chains: the frames do not hold their symbols, so
    // `#if A` and `#if not A` would pair).
    if let (Some(a_frame), Some(b_frame)) = (a_chain.get(prefix_len), b_chain.get(prefix_len))
        && a_frame.is_other_arm_of(b_frame)
    {
        return false;
    }

    // (ii) The earlier op sits in an arm that always leaves and the later one does not: the run
    // never gets there. The other way round it does: the earlier op ran before the arm was entered.
    let (first, later) = if a.order_id <= b.order_id {
        (a_chain, b_chain)
    } else {
        (b_chain, a_chain)
    };
    let later_ids: std::collections::HashSet<i64> = later.iter().map(|f| f.frame_id).collect();
    !first.iter().any(|f| {
        is_selector_kind(&f.kind)
            && f.branch_may_fall_through == Some(false)
            && !later_ids.contains(&f.frame_id)
    })
}

/// ENG-948: may a run go on from `a` to `b`, later in the source, with no further pass of a loop
/// both sit in? Follows the ways out of each frame around `a`, inside out, up to the one that
/// also holds `b`. A `break` goes on after the loop, a `continue` at the `until` too. Not asked
/// whether any run gets to `b`: dead code has no effects (but for an `until`, ENG-975).
fn goes_on_to(a: &OrderedOp, b: &OrderedOp) -> bool {
    let (mut falls, mut continues, mut leaves_loop) = (true, false, false);
    for (i, frame) in a.frame_chain.iter().enumerate().rev() {
        if b.frame_chain.iter().any(|f| f.frame_id == frame.frame_id) {
            return falls;
        }
        let Some(flow) = frame.flow else {
            continue;
        };
        // An operation in the condition of the last `if .. break` still gets to the `break`; for
        // one in an arm of it, that arm's own frame has said so. (Not for a call in the condition
        // that may be a record operation or a table's procedure: it has arms of its own there.)
        let gets_to = |(first, end): (u32, u32)| {
            let innermost = i + 1 == a.frame_chain.len();
            a.order_id < if innermost { end } else { first }
        };
        if falls {
            continues |= gets_to(flow.continues);
            leaves_loop |= gets_to(flow.leaves_loop);
        }
        falls &= flow.falls;
        if frame.kind == "loop" {
            if (flow.until.0..flow.until.1).contains(&b.order_id) {
                return falls || continues;
            }
            falls |= leaves_loop;
            (continues, leaves_loop) = (false, false);
        }
    }
    true
}

/// `orderedBefore(a, b)`: b may run after a with no further pass of a loop both sit in (ENG-938;
/// pairs across passes are ENG-968's). To ask with [`may_co_execute`], which knows the arms of one
/// statement.
pub fn ordered_before(a: &OrderedOp, b: &OrderedOp) -> bool {
    a.order_id < b.order_id && a.occurrence_id != b.occurrence_id && goes_on_to(a, b)
}

/// ENG-938: in a loop that holds both, `commit` (earlier in the source) sits in an arm or an inner
/// loop that does not hold `sink`, so a pass may get to `sink` without it (`if A then Commit();`)
/// and it does not close a write there. Also said of commits in both arms, which no pass skips, and
/// not asked outside a loop, nor of a request in the `until` (ENG-969).
pub fn pass_may_skip(commit: &OrderedOp, sink: &OrderedOp) -> bool {
    let shared = |f: &ScopeFrame| sink.frame_chain.iter().any(|g| g.frame_id == f.frame_id);
    let frames = &commit.frame_chain;
    frames.iter().any(|f| f.kind == "loop" && shared(f)) && !frames.last().is_some_and(shared)
}

/// `dom(a, b)` — does a dominate b?
pub fn dom(a: &OrderedOp, b: &OrderedOp) -> bool {
    if a.order_id >= b.order_id {
        return false;
    }
    if a.occurrence_id == b.occurrence_id {
        return false;
    }
    let a_chain = &a.frame_chain;
    let b_chain = &b.frame_chain;
    if a_chain.len() > b_chain.len() {
        return false;
    }
    for i in 0..a_chain.len() {
        if a_chain[i].frame_id != b_chain[i].frame_id {
            return false;
        }
    }
    for frame in b_chain.iter().skip(a_chain.len()) {
        let kind = &frame.kind;
        if is_selector_kind(kind) || kind == "loop" {
            return false;
        }
    }
    true
}

/// `dominatesReturn(a)` — uses the precomputed sound postdominance fact.
pub fn dominates_return(a: &OrderedOp) -> bool {
    a.dominates_success_return
}

/// `mayPrecedeSuccessReturn(a)` — can a execute before a successful return?
pub fn may_precede_success_return(a: &OrderedOp) -> bool {
    a.on_success_path
}

/// Compute the HB quantifier for an emitted edge.
pub fn edge_quantifier(a: &OrderedOp, b: &OrderedOp) -> Quantifier {
    if dom(a, b) {
        Quantifier::MustAllPaths
    } else {
        Quantifier::MaySomePath
    }
}

/// The happens-before test on demand (spec §14.3.7): the answer
/// [`build_hb_edges`] gives per group, without materializing its all-pairs edge
/// list. Each group's ops are built once and shared (`Arc`) by its occurrences.
pub struct HbIndex {
    groups: Vec<std::sync::Arc<[OrderedOp]>>,
    /// Every (group, position) of an occurrence id: the edge scan this
    /// replaces matched an edge between ANY two occurrences with those ids.
    positions: std::collections::HashMap<String, Vec<(usize, usize)>>,
}

impl HbIndex {
    pub fn new(groups: Vec<Vec<OrderedOp>>) -> HbIndex {
        let mut positions: std::collections::HashMap<String, Vec<(usize, usize)>> =
            std::collections::HashMap::new();
        for (g, ops) in groups.iter().enumerate() {
            for (p, op) in ops.iter().enumerate() {
                positions
                    .entry(op.occurrence_id.clone())
                    .or_default()
                    .push((g, p));
            }
        }
        HbIndex {
            groups: groups.into_iter().map(Into::into).collect(),
            positions,
        }
    }

    /// Group `g`'s ops, shared.
    pub fn group(&self, g: usize) -> std::sync::Arc<[OrderedOp]> {
        std::sync::Arc::clone(&self.groups[g])
    }

    /// Is there a happens-before edge `from → to`? [`build_hb_edges`] emits,
    /// for positions `i < j`, `a → b` when `OB(a,b) && MC(a,b)`, else `b → a`
    /// when `OB(b,a) && MC(b,a)`. [`ordered_before`] is asymmetric (it needs
    /// `a.order_id < b.order_id`), so for `i > j` that `else if` guard holds
    /// whenever `OB(x,y)` does: the edge `x → y` exists exactly when `x` and
    /// `y` share a group and `OB(x,y) && MC(x,y)`.
    pub fn has_edge(&self, from: &str, to: &str) -> bool {
        let (Some(fs), Some(ts)) = (self.positions.get(from), self.positions.get(to)) else {
            return false;
        };
        fs.iter().any(|&(gf, pf)| {
            ts.iter().any(|&(gt, pt)| {
                let ops = &self.groups[gf];
                gf == gt
                    && pf != pt
                    && ordered_before(&ops[pf], &ops[pt])
                    && may_co_execute(&ops[pf], &ops[pt])
            })
        })
    }
}

/// Build the full list of happens-before edges among a set of `OrderedOp`s.
/// The ordering engine asks [`HbIndex`] instead; this is its test oracle (O1).
pub fn build_hb_edges(ops: &[OrderedOp]) -> Vec<HBEdge> {
    let mut edges: Vec<HBEdge> = Vec::new();
    for i in 0..ops.len() {
        for j in (i + 1)..ops.len() {
            let a = &ops[i];
            let b = &ops[j];
            if ordered_before(a, b) && may_co_execute(a, b) {
                edges.push(HBEdge {
                    from: a.occurrence_id.clone(),
                    to: b.occurrence_id.clone(),
                    quantifier: edge_quantifier(a, b),
                    coverage: "resolved",
                });
            } else if ordered_before(b, a) && may_co_execute(b, a) {
                edges.push(HBEdge {
                    from: b.occurrence_id.clone(),
                    to: a.occurrence_id.clone(),
                    quantifier: edge_quantifier(b, a),
                    coverage: "resolved",
                });
            }
        }
    }
    edges
}

// ===========================================================================
// Native oracles — 4a HB predicates on hand-built OrderedOps.
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(id: i64, parent: i64, kind: &str, fall_through: Option<bool>) -> ScopeFrame {
        ScopeFrame {
            frame_id: id,
            parent_frame_id: parent,
            kind: kind.to_string(),
            branch_always_terminates: None,
            branch_may_fall_through: fall_through,
            branch_terminates_by: None,
            arm_of: None,
            flow: None,
        }
    }

    fn else_of(first_arm: i64, f: ScopeFrame) -> ScopeFrame {
        ScopeFrame {
            arm_of: Some(first_arm),
            ..f
        }
    }

    fn root_frame() -> ScopeFrame {
        frame(0, -1, "root", None)
    }

    fn op(id: &str, order: u32, frames: Vec<ScopeFrame>) -> OrderedOp {
        OrderedOp {
            occurrence_id: id.to_string(),
            order_id: order,
            on_success_path: true,
            frame_chain: frames,
            dominates_success_return: false,
        }
    }

    #[test]
    fn dom_top_level_sequential() {
        // Both at root block, a before b → dom holds.
        let a = op("a", 1, vec![root_frame()]);
        let b = op("b", 2, vec![root_frame()]);
        assert!(dom(&a, &b));
        assert_eq!(edge_quantifier(&a, &b), Quantifier::MustAllPaths);
    }

    #[test]
    fn dom_false_when_b_inside_conditional() {
        // a at root; b inside an if-then beyond a's depth → NOT dominated.
        let a = op("a", 1, vec![root_frame()]);
        let b = op(
            "b",
            2,
            vec![root_frame(), frame(1, 0, "if-then", Some(true))],
        );
        assert!(!dom(&a, &b));
        // But it IS ordered + co-executable → may edge.
        assert!(ordered_before(&a, &b));
        assert!(may_co_execute(&a, &b));
        assert_eq!(edge_quantifier(&a, &b), Quantifier::MaySomePath);
    }

    #[test]
    fn may_co_execute_false_selector_divergence() {
        // a in if-then branch, b in if-else branch of the SAME selector → mutually exclusive.
        let a = op(
            "a",
            2,
            vec![root_frame(), frame(1, 0, "if-then", Some(true))],
        );
        let b = op(
            "b",
            3,
            vec![root_frame(), else_of(1, frame(2, 0, "if-else", Some(true)))],
        );
        assert!(!may_co_execute(&a, &b));
    }

    /// ENG-935: `if A then a; if B then b else c;`: with A and B true, a and b both run.
    #[test]
    fn two_statements_in_a_row_are_not_exclusive() {
        let arm = |id| vec![root_frame(), frame(id, 0, "if-then", Some(true))];
        let (a, b) = (op("a", 1, arm(1)), op("b", 2, arm(2)));
        let or_else = else_of(2, frame(3, 0, "if-else", Some(true)));
        let c = op("c", 3, vec![root_frame(), or_else]);
        assert!(may_co_execute(&a, &b) && may_co_execute(&a, &c));
        assert!(!may_co_execute(&b, &c));
    }

    /// ENG-909: hand-stated, the shifted frame tables of two bodies under one id.
    #[test]
    fn ops_of_two_bodies_under_one_id_never_pair() {
        let a = op("a", 0, vec![root_frame()]);
        let other = |frames| op("b", 1, frames);
        let root = || frame(2, -1, "root", None);
        assert!(!may_co_execute(&a, &other(vec![root()])));
        let arm = frame(3, 2, "if-then", Some(false));
        assert!(!may_co_execute(&a, &other(vec![root(), arm.clone()])));
        assert!(!may_co_execute(&other(vec![root(), arm]), &a));
        assert!(may_co_execute(&a, &other(vec![root_frame()])), "one body");
        assert!(
            may_co_execute(&a, &other(Vec::new())),
            "a call site without frames"
        );
    }

    #[test]
    fn may_co_execute_false_non_fallthrough() {
        // a inside a non-fallthrough if-then (exits), b at ambient → cannot co-execute.
        let a = op(
            "a",
            2,
            vec![root_frame(), frame(1, 0, "if-then", Some(false))],
        );
        let b = op("b", 3, vec![root_frame()]);
        assert!(!may_co_execute(&a, &b));
        assert!(!may_co_execute(&b, &a), "the argument order says nothing");
    }

    /// ENG-909: `a; if B then begin b; exit; end;`: with B true both run.
    #[test]
    fn what_runs_before_an_arm_that_leaves_runs_with_what_is_in_it() {
        let leaving = vec![root_frame(), frame(1, 0, "if-then", Some(false))];
        let a = op("a", 1, vec![root_frame()]);
        let b = op("b", 2, leaving);
        assert!(may_co_execute(&a, &b));
        assert!(may_co_execute(&b, &a), "the argument order says nothing");
        let hb = HbIndex::new(vec![vec![a, b]]);
        assert!(hb.has_edge("a", "b"));
    }

    #[test]
    fn ordered_before_in_one_pass_of_a_loop() {
        let loop_frame = frame(1, 0, "loop", None);
        let a = op("a", 2, vec![root_frame(), loop_frame.clone()]);
        let b = op("b", 3, vec![root_frame(), loop_frame]);
        assert!(ordered_before(&a, &b));
        assert!(!ordered_before(&b, &a));
    }

    #[test]
    fn dom_false_loop_beyond_depth() {
        let a = op("a", 1, vec![root_frame()]);
        let b = op("b", 2, vec![root_frame(), frame(1, 0, "loop", None)]);
        assert!(!dom(&a, &b));
    }

    /// O1 (b), spec §14.3.7: the on-demand test on hand-built ops. Group G1:
    /// `a` and `b` in the two arms of one `if` (order 1, 2), `c` after it (3);
    /// group G2: `d` (2, between `a` and `c`).
    #[test]
    fn o1_on_demand_happens_before_on_hand_built_ops() {
        let a = op(
            "a",
            1,
            vec![root_frame(), frame(1, 0, "if-then", Some(true))],
        );
        let b = op(
            "b",
            2,
            vec![root_frame(), else_of(1, frame(2, 0, "if-else", Some(true)))],
        );
        let c = op("c", 3, vec![root_frame()]);
        let d = op("d", 2, vec![root_frame()]);
        assert!(!may_co_execute(&a, &b), "precondition: exclusive arms");
        let hb = HbIndex::new(vec![vec![a, b, c], vec![d]]);
        assert!(hb.has_edge("a", "c") && hb.has_edge("b", "c"));
        assert!(!hb.has_edge("a", "b"), "the two arms never co-execute");
        assert!(!hb.has_edge("a", "d"), "no edge between groups");
    }

    #[test]
    fn build_hb_edges_orders_pairs() {
        let a = op("a", 1, vec![root_frame()]);
        let b = op("b", 2, vec![root_frame()]);
        let edges = build_hb_edges(&[a, b]);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].from, "a");
        assert_eq!(edges[0].to, "b");
        assert_eq!(edges[0].quantifier, Quantifier::MustAllPaths);
    }
}
