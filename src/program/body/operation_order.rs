//! L2 operation-order index walker — faithful port of al-sem
//! `src/index/operation-order.ts` (`computeOperationOrder`).
//!
//! Walks the R1a CFN skeleton (`features::PCFNNode`) in run order: conditionLeaves
//! BEFORE body children, except a `repeat`, whose body comes BEFORE its `until`
//! leaves (ENG-446; control-context walks conditions first) — and assigns an
//! `OperationOrder` (`orderId`, `frameId`, `onSuccessPath`, `dominatesSuccessReturn`)
//! to every callsiteId and operationId, plus the routine's `ScopeFrame[]` table.
//!
//! REUSES the shared branch-termination primitives in [`super::control_flow`]
//! (R1b) — does NOT re-derive them.
//!
//! This function is PURE over the CFN skeleton + the lowercased `attributesParsed`
//! names (for the TryFunction guard). The `error-call` source-range post-pass is
//! NOT here — it runs in the emitter layer (Task 3), where op/callsite anchors
//! exist. Never panics.
//!
//! Key rules (ported verbatim — do NOT re-derive or "simplify"):
//!  - `next_order_id` increments PER LEAF (in `assign_leaf`, BEFORE checking which
//!    ids are present). A leaf with BOTH ids clones the SAME `OperationOrder` into
//!    both maps; `exit`/`error` leaves consume an orderId even when not projected →
//!    emitted orderIds may have GAPS + ALIASES.
//!  - `on_success_path` = reachable AND not exclusively on an error-terminating arm.
//!    The check is `term != Error` (NOT `!terminates`): exit-arms ARE on the success
//!    path (exit is a normal return); error-arms are NOT.
//!  - `dominates_success_return` = true ONLY for a reachable root-block direct op
//!    before any normal-return-possible statement. The `"other"`/default wrapper
//!    PROPAGATES the caller's value to children; block/if/case/case-branch/loop/try
//!    + all conditionLeaves + error/exit leaves reset it to false.

use super::control_flow::{
    Termination, arm_termination, else_leaves_routine, flat, has_explicit_else, leaves_routine,
    may_exit, outcomes, own_code, raise_split, terminates,
};
use super::features::{PCFNNode, PCallSite, PFeatures, POperationSite, PathHint};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ============================================================================
// Result types (parity shape)
// ============================================================================

/// The execution-order fact assigned to an op/callsite leaf.
///
/// Serializes to al-sem's `POperationOrder` shape (camelCase, all four fields
/// always present) — `r1a-l2-projection.ts:projectOperationOrder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OperationOrder {
    #[serde(rename = "orderId")]
    pub order_id: u32,
    #[serde(rename = "frameId")]
    pub frame_id: i64,
    #[serde(rename = "onSuccessPath")]
    pub on_success_path: bool,
    #[serde(rename = "dominatesSuccessReturn")]
    pub dominates_success_return: bool,
}

/// A syntactic scope frame in the routine's frame table.
///
/// Branch frames (if-then / if-else / case-branch) ALWAYS carry
/// `branch_always_terminates` AND `branch_may_fall_through` (even when `false`),
/// and `branch_terminates_by` ONLY when they always-terminate. Root / loop / try
/// frames OMIT all three (`None`).
///
/// Serializes to al-sem's `PScopeFrame` shape — `r1a-l2-projection.ts:projectScopeFrame`.
/// CRITICAL: the branch flags use `skip_serializing_if = "Option::is_none"`, NOT
/// `is_false` — branch frames store `Some(false)`, which MUST emit as `false`,
/// while root/loop/try store `None`, which is omitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeFrame {
    #[serde(rename = "frameId")]
    pub frame_id: i64,
    #[serde(rename = "parentFrameId")]
    pub parent_frame_id: i64,
    pub kind: String,
    // Field order MUST match al-sem operation-order.ts key-insertion order:
    // branchAlwaysTerminates (line 67), branchMayFallThrough (68), branchTerminatesBy
    // (70, LAST + conditional). A swap is byte-invisible until a branch frame carries
    // branchTerminatesBy (always-terminating branch with a known `by`).
    #[serde(
        rename = "branchAlwaysTerminates",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch_always_terminates: Option<bool>,
    #[serde(
        rename = "branchMayFallThrough",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch_may_fall_through: Option<bool>,
    #[serde(rename = "branchTerminatesBy", skip_serializing_if = "Option::is_none")]
    pub branch_terminates_by: Option<String>,
    /// ENG-935: the frame of the first arm of this arm's own `if` or `case` (of the first `#if`
    /// group in the parent frame for an arm of an `#if` group). The first arm
    /// itself has none (nor has an arm whose statement gives no other arm a frame).
    /// [`ScopeFrame::is_other_arm_of`] reads it.
    #[serde(rename = "armOf", default, skip_serializing_if = "Option::is_none")]
    pub arm_of: Option<i64>,
    /// ENG-948: how a run goes on inside and after the frame. No output holds it, but two bodies
    /// under one routine id share a frame table only when it is equal too: it holds order ids.
    #[serde(skip)]
    pub flow: Option<FrameFlow>,
}

/// ENG-948: how a run goes on from a point in a frame's code to the end of it. Ranges are order
/// ids (first, one past the last); a bare `break` holds none, and its range is empty at its place.
/// `(0, 0)`: there is no such statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameFlow {
    /// A run may go on to what follows the frame.
    pub falls: bool,
    /// The last statement that may `continue` the loop around it.
    pub continues: (u32, u32),
    /// The last statement that may `break` or `continue` it.
    pub leaves_loop: (u32, u32),
    /// On a `repeat`'s frame: its `until`, whose leaves sit in the parent frame.
    pub until: (u32, u32),
}

/// The [`FrameFlow`] of the statements `body`, whose first leaf gets order id `at`.
fn frame_flow(body: &[PCFNNode], mut at: u32) -> FrameFlow {
    let mut flow = FrameFlow {
        falls: true,
        ..Default::default()
    };
    for stmt in flat(body) {
        let range = (at, at + leaf_count(stmt));
        at = range.1;
        let o = outcomes(stmt);
        if o.continues {
            flow.continues = range;
        }
        if o.leaves_loop {
            flow.leaves_loop = range;
        }
        if !o.falls {
            flow.falls = false;
            break;
        }
    }
    flow
}

/// How many order ids the walk gives out below `node` (what [`collect_node`] visits).
fn leaf_count(node: &PCFNNode) -> u32 {
    let sum = |nodes: &[PCFNNode]| nodes.iter().map(leaf_count).sum::<u32>();
    let first = |nodes: &[PCFNNode]| nodes.first().map_or(0, leaf_count);
    let conditions = sum(condition_leaves_of(node));
    match node.kind.as_str() {
        "op" | "call" | "error" | "exit" => conditions + 1,
        "if" => conditions + first(children_of(node)) + first(else_children_of(node)),
        "while" | "for" | "foreach" => conditions + first(children_of(node)),
        "block" | "case-branch" | "try" => sum(children_of(node)),
        _ => conditions + sum(children_of(node)),
    }
}

impl ScopeFrame {
    /// Two arms of ONE `if` or `case`: no run through the statement takes both. Two arms of two
    /// statements in a row are not.
    pub fn is_other_arm_of(&self, other: &ScopeFrame) -> bool {
        self.frame_id != other.frame_id
            && self.arm_of.unwrap_or(self.frame_id) == other.arm_of.unwrap_or(other.frame_id)
    }
}

/// The operation-order maps + frame table for a routine.
pub struct OperationOrderResult {
    pub by_callsite: HashMap<String, OperationOrder>,
    pub by_operation: HashMap<String, OperationOrder>,
    pub scope_frames: Vec<ScopeFrame>,
}

// ============================================================================
// Walker accumulator
// ============================================================================

struct OrderWalkResult {
    by_callsite: HashMap<String, OperationOrder>,
    by_operation: HashMap<String, OperationOrder>,
    scope_frames: Vec<ScopeFrame>,
    /// Monotonic orderId counter.
    next_order_id: u32,
    /// Monotonic frameId counter.
    next_frame_id: i64,
    /// Per parent frame, the first arm of its first `#if` group ([`walk_case_node`]).
    first_preproc_arm: HashMap<i64, i64>,
    /// Inside an `asserterror`: whatever ends a frame there, a run may go on after the
    /// `asserterror`. (Between two operations inside it, that says too much: ENG-969.)
    trapped: bool,
}

fn children_of(node: &PCFNNode) -> &[PCFNNode] {
    node.children.as_deref().unwrap_or(&[])
}

fn else_children_of(node: &PCFNNode) -> &[PCFNNode] {
    node.else_children.as_deref().unwrap_or(&[])
}

fn condition_leaves_of(node: &PCFNNode) -> &[PCFNNode] {
    node.condition_leaves.as_deref().unwrap_or(&[])
}

// ============================================================================
// Frame stack helpers
// ============================================================================

/// Branch-termination info for a pushed branch frame.
struct BranchInfo {
    always_terminates: bool,
    by: Option<String>,
    arm_of: Option<i64>,
}

/// The [`BranchInfo`] of an arm whose every run ends as `t` says.
fn branch_info(t: Termination) -> BranchInfo {
    BranchInfo {
        always_terminates: terminates(t),
        by: termination_kind(t),
        arm_of: None,
    }
}

/// Push a new ScopeFrame onto the stack and return its frameId. `body` is the code walked in it
/// next (empty: a run always goes on after the frame).
fn push_frame(
    result: &mut OrderWalkResult,
    parent_frame_id: i64,
    kind: &str,
    branch_info: Option<BranchInfo>,
    body: &[PCFNNode],
) -> i64 {
    let frame_id = result.next_frame_id;
    result.next_frame_id += 1;
    let body: &[PCFNNode] = if result.trapped { &[] } else { body };

    let arm_of = branch_info.as_ref().and_then(|info| info.arm_of);
    let (branch_always_terminates, branch_terminates_by, branch_may_fall_through) =
        match branch_info {
            Some(info) => {
                let by = if info.always_terminates {
                    info.by
                } else {
                    None
                };
                (
                    Some(info.always_terminates),
                    by,
                    Some(!info.always_terminates),
                )
            }
            None => (None, None, None),
        };

    result.scope_frames.push(ScopeFrame {
        frame_id,
        parent_frame_id,
        kind: kind.to_string(),
        branch_always_terminates,
        branch_terminates_by,
        branch_may_fall_through,
        arm_of,
        flow: Some(frame_flow(body, result.next_order_id)),
    });
    frame_id
}

/// [`push_frame`] for the arm with body `body`.
fn push_arm(
    result: &mut OrderWalkResult,
    parent_frame_id: i64,
    kind: &str,
    arm_of: Option<i64>,
    body: &PCFNNode,
) -> i64 {
    let info = BranchInfo {
        arm_of,
        ..branch_info(arm_termination(body))
    };
    push_frame(result, parent_frame_id, kind, Some(info), own_code(body))
}

/// Convert an always-terminating `Termination` to the `branchTerminatesBy` value.
fn termination_kind(t: Termination) -> Option<String> {
    match t {
        Termination::Exit => Some("exit".to_string()),
        Termination::Error => Some("error".to_string()),
        Termination::Fallthrough => None,
    }
}

// ============================================================================
// Leaf assignment
// ============================================================================

/// Assign an OperationOrder to a leaf node (op or call/error/exit leaf).
/// Increments orderId ONCE, then records the entry into the present maps.
fn assign_leaf(
    node: &PCFNNode,
    frame_id: i64,
    on_success_path: bool,
    dominates_success_return: bool,
    result: &mut OrderWalkResult,
) {
    let order_id = result.next_order_id;
    result.next_order_id += 1;
    let order = OperationOrder {
        order_id,
        frame_id,
        on_success_path,
        dominates_success_return,
    };
    if let Some(op_id) = &node.operation_id {
        result.by_operation.insert(op_id.clone(), order);
    }
    if let Some(cs_id) = &node.callsite_id {
        result.by_callsite.insert(cs_id.clone(), order);
    }
}

// ============================================================================
// Condition leaves
// ============================================================================

/// Walk a node's conditionLeaves in order. They are in expression position →
/// `dominates_success_return = false`.
fn walk_condition_leaves(
    node: &PCFNNode,
    frame_id: i64,
    on_success_path: bool,
    result: &mut OrderWalkResult,
) {
    for leaf in condition_leaves_of(node) {
        collect_node(leaf, frame_id, on_success_path, false, result);
    }
}

// ============================================================================
// Block-level walker (postdominance tracking)
// ============================================================================

/// Walk a "block" node's children in execution order.
///
/// `is_root_block`: true only for the routine's root block — enables
/// `dominates_success_return` tracking. Nested blocks pass false.
fn walk_block(
    node: &PCFNNode,
    frame_id: i64,
    on_success_path: bool,
    is_root_block: bool,
    result: &mut OrderWalkResult,
) {
    let mut reachable = true;
    let mut normal_return_possible_before_here = false;

    let singleton = [node.clone()];
    let stmts: &[PCFNNode] = if node.kind == "block" {
        children_of(node)
    } else {
        &singleton
    };

    for stmt in stmts {
        if !reachable {
            // Everything after an unconditional exit is unreachable.
            collect_node(stmt, frame_id, false, false, result);
            continue;
        }

        // dominatesSuccessReturn for ops DIRECTLY in this root-block statement.
        let stmt_dominates = is_root_block && !normal_return_possible_before_here;

        match stmt.kind.as_str() {
            "error" => {
                walk_condition_leaves(stmt, frame_id, on_success_path, result);
                // Error never dominates a normal return.
                assign_leaf(stmt, frame_id, on_success_path, false, result);
            }
            "exit" => {
                walk_condition_leaves(stmt, frame_id, on_success_path, result);
                // exit IS the return, not an op before it.
                assign_leaf(stmt, frame_id, on_success_path, false, result);
            }
            "if" => {
                walk_if_node(stmt, frame_id, on_success_path, result);
            }
            "case" => {
                walk_case_node(stmt, frame_id, on_success_path, result);
            }
            "while" | "for" | "foreach" | "repeat" => {
                walk_loop_node(stmt, frame_id, on_success_path, result);
            }
            _ => {
                // call / op / other / try — collect at current frame.
                collect_node(stmt, frame_id, on_success_path, stmt_dominates, result);
            }
        }

        // ENG-865: as in `control_context::walk_block`.
        reachable = outcomes(stmt).falls;

        // THE one may-exit rule (engine limits B2, shared with control_context):
        // a statement that MAY `exit` on some path (an `exit` at any depth: an
        // `if` or `case` arm, a `#if` arm, a loop body, a bare block, a `with`
        // body) is a possible normal return, so no later op dominates the
        // success return. Updated AFTER visiting: only LATER root statements see
        // it. (al-sem's `canNormalReturnBeforeAfter` looked only one arm deep
        // and skipped loops, which gave a false COMMIT_DOMINATES_RETURN.)
        if may_exit(stmt) {
            normal_return_possible_before_here = true;
        }
    }
}

// ============================================================================
// If walker
// ============================================================================

/// Walk an `if` node. Visits conditionLeaves (in the PARENT frame) first, then
/// each arm body in its own frame. Ops in arms NEVER dominate.
fn walk_if_node(
    node: &PCFNNode,
    frame_id: i64,
    on_success_path: bool,
    result: &mut OrderWalkResult,
) {
    walk_condition_leaves(node, frame_id, on_success_path, result);

    let then_body = children_of(node).first().cloned();
    let else_body = else_children_of(node).first().cloned();

    // ENG-831: the arms' frames and success path ask whether every run into them
    // leaves the routine; the continuation asks only whether it is reached
    // (`walk_block`).
    let then_leaves = then_body
        .as_ref()
        .map(leaves_routine)
        .unwrap_or(Termination::Fallthrough);
    let else_leaves = else_leaves_routine(node);

    // Single-arm error-only guard (no explicit else, then=error): body is
    // error-path (onSuccessPath=false), continuation unchanged.
    if !has_explicit_else(node) && then_leaves == Termination::Error {
        if let Some(then_body) = then_body {
            let then_frame_id = push_arm(result, frame_id, "if-then", None, &then_body);
            collect_node(&then_body, then_frame_id, false, false, result);
        }
        return;
    }

    // then-arm.
    let mut first_arm = None;
    if let Some(then_body) = then_body {
        let then_frame_id = push_arm(result, frame_id, "if-then", None, &then_body);
        first_arm = Some(then_frame_id);
        let then_on_success = if then_leaves != Termination::Error {
            on_success_path
        } else {
            false
        };
        collect_arm(
            &then_body,
            then_frame_id,
            "if-then",
            then_on_success,
            result,
        );
    }

    // else-arm (explicit only).
    if let Some(else_body) = else_body {
        let else_frame_id = push_arm(result, frame_id, "if-else", first_arm, &else_body);
        let else_on_success = if else_leaves != Termination::Error {
            on_success_path
        } else {
            false
        };
        collect_arm(
            &else_body,
            else_frame_id,
            "if-else",
            else_on_success,
            result,
        );
    }
}

// ============================================================================
// Case walker
// ============================================================================

/// Walk a `case` node. conditionLeaves first (in the parent frame), then each
/// branch body in its own frame. Ops in arms NEVER dominate.
fn walk_case_node(
    node: &PCFNNode,
    frame_id: i64,
    on_success_path: bool,
    result: &mut OrderWalkResult,
) {
    walk_condition_leaves(node, frame_id, on_success_path, result);

    // An `#if` group continues the groups before it in this frame, as if all were one statement:
    // the tree holds no symbols, and `#if A` with a later `#if not A` is in no build.
    let earlier = result.first_preproc_arm.get(&frame_id).copied();
    let mut first_arm = earlier.filter(|_| node.is_preproc());
    for branch in children_of(node) {
        let body = children_of(branch).first();
        // ENG-831: whether every run into the arm leaves the routine.
        let term = body.map(leaves_routine).unwrap_or(Termination::Fallthrough);
        let branch_frame_id = match body {
            Some(body) => push_arm(result, frame_id, "case-branch", first_arm, body),
            None => {
                let info = BranchInfo {
                    arm_of: first_arm,
                    ..branch_info(Termination::Fallthrough)
                };
                push_frame(result, frame_id, "case-branch", Some(info), &[])
            }
        };
        first_arm.get_or_insert(branch_frame_id);
        if node.is_preproc() {
            let first = result.first_preproc_arm.entry(frame_id);
            first.or_insert(branch_frame_id);
        }
        let branch_on_success = if term != Termination::Error {
            on_success_path
        } else {
            false
        };
        for child in children_of(branch) {
            collect_arm(
                child,
                branch_frame_id,
                "case-branch",
                branch_on_success,
                result,
            );
        }
    }
}

// ============================================================================
// Loop walker
// ============================================================================

/// Walk a loop node. conditionLeaves walk in the PARENT frame; the loop frame and
/// the body take the orderIds in run order: `while`/`for`/`foreach` number the
/// condition first, `repeat` numbers its body first and its `until` leaves after
/// it (ENG-446). Ops in loop bodies NEVER dominate.
fn walk_loop_node(
    node: &PCFNNode,
    frame_id: i64,
    on_success_path: bool,
    result: &mut OrderWalkResult,
) {
    if node.kind != "repeat" {
        walk_condition_leaves(node, frame_id, on_success_path, result);
    }

    let body = children_of(node);
    let body = match node.kind.as_str() {
        "repeat" => body,
        _ => &body[..body.len().min(1)],
    };
    let loop_frame_id = push_frame(result, frame_id, "loop", None, body);
    let loop_frame = result.scope_frames.len() - 1;

    if node.kind == "repeat" {
        // repeat body = flat children. Walk via a synthetic block that carries the
        // body children but NO conditionLeaves of its own (walked below, in the
        // parent frame) → the synthetic block does NOT push its own frame and does
        // NOT process the repeat's conditionLeaves.
        let synthetic = PCFNNode {
            kind: "block".to_string(),
            operation_id: None,
            callsite_id: None,
            condition_guard: None,
            condition_leaves: None,
            children: node.children.clone(),
            else_children: None,
            rare: None,
            source_range: None,
            flow: None,
        };
        walk_block(&synthetic, loop_frame_id, on_success_path, false, result);
        // The `until` runs after the body. Its leaves sit in the parent frame; `until` says that
        // they belong to this loop.
        let first = result.next_order_id;
        walk_condition_leaves(node, frame_id, on_success_path, result);
        if let Some(flow) = &mut result.scope_frames[loop_frame].flow {
            flow.until = (first, result.next_order_id);
        }
        return;
    }

    // while/for/foreach: single block child wraps the body.
    if let Some(body) = body.first() {
        collect_node(body, loop_frame_id, on_success_path, false, result);
    }
}

// ============================================================================
// Node collector
// ============================================================================

/// Collect branch body `body` in frame `frame_id` (of kind `kind`); ENG-831: what
/// runs only on the way to its raise, after the last `break`/`continue`/`exit`
/// ([`raise_split`]), is off the success path. After a `break`/`continue` it is
/// in a child frame of the same kind that always terminates, so no reader pairs
/// it with what runs after the arm (`ordering::may_co_execute`); after an `exit`
/// alone the arm's own frame says that (`own_frame`).
fn collect_arm(
    body: &PCFNNode,
    frame_id: i64,
    kind: &str,
    on_success_path: bool,
    result: &mut OrderWalkResult,
) {
    match raise_split(body) {
        Some(s) => {
            collect_node(&s.pre, frame_id, on_success_path, false, result);
            let rest_frame_id = if s.own_frame {
                let info = branch_info(s.ends);
                push_frame(result, frame_id, kind, Some(info), own_code(&s.rest))
            } else {
                frame_id
            };
            // After a `break` the rest may still `exit` before the raise.
            let rest_on_success = on_success_path && s.reached && s.ends != Termination::Error;
            collect_arm(&s.rest, rest_frame_id, kind, rest_on_success, result);
        }
        None => collect_node(body, frame_id, on_success_path, false, result),
    }
}

/// Collect all ids in a node tree at the given frame + success state.
///
/// `dominates_success_return`: only true for ops the caller proved are direct
/// root-block children before any normal-return. The `"other"`/default wrapper
/// PROPAGATES this value to its children; everything else resets it to false.
fn collect_node(
    node: &PCFNNode,
    frame_id: i64,
    on_success_path: bool,
    dominates_success_return: bool,
    result: &mut OrderWalkResult,
) {
    match node.kind.as_str() {
        "block" => {
            walk_block(node, frame_id, on_success_path, false, result);
        }
        "if" => {
            walk_if_node(node, frame_id, on_success_path, result);
        }
        "case" => {
            walk_case_node(node, frame_id, on_success_path, result);
        }
        "case-branch" => {
            for child in children_of(node) {
                collect_node(child, frame_id, on_success_path, false, result);
            }
        }
        "while" | "for" | "foreach" | "repeat" => {
            walk_loop_node(node, frame_id, on_success_path, result);
        }
        "try" => {
            let try_frame_id = push_frame(result, frame_id, "try", None, &[]);
            for child in children_of(node) {
                collect_node(child, try_frame_id, on_success_path, false, result);
            }
        }
        "op" => {
            walk_condition_leaves(node, frame_id, on_success_path, result);
            assign_leaf(
                node,
                frame_id,
                on_success_path,
                dominates_success_return,
                result,
            );
        }
        "call" => {
            walk_condition_leaves(node, frame_id, on_success_path, result);
            assign_leaf(
                node,
                frame_id,
                on_success_path,
                dominates_success_return,
                result,
            );
        }
        "error" => {
            walk_condition_leaves(node, frame_id, on_success_path, result);
            // Error never dominates a normal return.
            assign_leaf(node, frame_id, on_success_path, false, result);
        }
        "exit" => {
            walk_condition_leaves(node, frame_id, on_success_path, result);
            assign_leaf(node, frame_id, on_success_path, false, result);
        }
        _ => {
            // "other" — apply condition leaves, recurse into children, PROPAGATING
            // dominates_success_return (do NOT reset it for "other").
            walk_condition_leaves(node, frame_id, on_success_path, result);
            let outside = result.trapped;
            result.trapped |= node.path_hint() == Some(PathHint::AssertError);
            for child in children_of(node) {
                collect_node(
                    child,
                    frame_id,
                    on_success_path,
                    dominates_success_return,
                    result,
                );
            }
            result.trapped = outside;
        }
    }
}

// ============================================================================
// Public entry point (pure: skeleton + attrs → maps + frames)
// ============================================================================

/// Walk a routine's CFN skeleton in execution order, assigning an
/// `OperationOrder` to every callsiteId and operationId, plus the routine's
/// `ScopeFrame[]`.
///
/// PURE over the CFN skeleton + the lowercased `attributes_parsed_names_lc`.
///
/// Root frame: TryFunction → empty (no frames). `statement_tree` None → no root
/// frame. A present-but-empty tree → the root frame STILL exists.
pub fn compute_operation_order(
    statement_tree: Option<&PCFNNode>,
    attributes_parsed_names_lc: &[String],
) -> OperationOrderResult {
    let mut result = OrderWalkResult {
        by_callsite: HashMap::new(),
        by_operation: HashMap::new(),
        scope_frames: Vec::new(),
        next_order_id: 0,
        next_frame_id: 0,
        first_preproc_arm: HashMap::new(),
        trapped: false,
    };

    // TryFunction routines: empty maps + NO frames.
    let is_try_function = attributes_parsed_names_lc
        .iter()
        .any(|n| n == "tryfunction");
    if is_try_function {
        return OperationOrderResult {
            by_callsite: result.by_callsite,
            by_operation: result.by_operation,
            scope_frames: result.scope_frames,
        };
    }

    let Some(tree) = statement_tree else {
        return OperationOrderResult {
            by_callsite: result.by_callsite,
            by_operation: result.by_operation,
            scope_frames: result.scope_frames,
        };
    };

    // Push the root frame (parentFrameId = -1, kind "block").
    let code = std::slice::from_ref(tree);
    let root_frame_id = push_frame(&mut result, -1, "block", None, code);

    // Root is always a "block" node; isRootBlock = true enables dominance tracking.
    walk_block(tree, root_frame_id, true, true, &mut result);
    debug_assert_eq!(result.next_order_id, leaf_count(tree), "FrameFlow's ranges");

    OperationOrderResult {
        by_callsite: result.by_callsite,
        by_operation: result.by_operation,
        scope_frames: result.scope_frames,
    }
}

// ============================================================================
// Emitter entry point (apply to a built `PFeatures`, in place)
// ============================================================================

/// Apply L2 operation-order to a routine's already-built `PFeatures`, IN PLACE.
///
/// This is the emitter-facing glue (`l2_workspace.rs` → `aldump --l2`):
///   1. run [`compute_operation_order`] over the CFN skeleton + the lowercased
///      `attributesParsed` names (the TryFunction guard),
///   2. apply the `error-call` source-range post-pass (mirrors al-sem
///      `routine-indexer.ts:370-381` + R1b's controlContext post-pass): an
///      `error-call` op is NOT registered in `by_operation` (its CFN leaf carries
///      the paired callsite id), so for each `error-call` op lacking an order, find
///      the callsite whose `sourceAnchor.{startLine,startColumn}` matches and COPY
///      its full `OperationOrder` verbatim — allocate NO new orderId, infer NO
///      frame, recompute nothing,
///   3. write `order` onto every callsite/op that has an entry (sites with no entry
///      keep `None` → the field is ABSENT in JSON),
///   4. set the routine's `scope_frames` (PRESENT — carrying the root frame — when
///      a body tree exists, EMPTY for TryFunction / no body).
///
/// `attr_names_lc` are the lowercased `attributesParsed` names.
pub fn apply_operation_order(features: &mut PFeatures, attr_names_lc: &[String]) {
    let order = compute_operation_order(features.statement_tree.as_ref(), attr_names_lc);

    // error-call source-range post-pass (over the op/callsite RECORDS, which carry
    // source_anchor — the CFN skeleton dropped anchors). COPY the paired callsite's
    // full order verbatim into the error-call op.
    let mut by_operation = order.by_operation;
    for op in &features.operation_sites {
        if op.kind == "error-call" && !by_operation.contains_key(&op.id) {
            let r = &op.source_anchor;
            if let Some(paired) = features.call_sites.iter().find(|cs| {
                cs.source_anchor.start_line == r.start_line
                    && cs.source_anchor.start_column == r.start_column
            }) && let Some(ord) = order.by_callsite.get(&paired.id).copied()
            {
                by_operation.insert(op.id.clone(), ord);
            }
        }
    }

    // Populate `order` on each record (absent when no entry).
    for cs in &mut features.call_sites {
        cs.order = order.by_callsite.get(&cs.id).copied().map(Box::new);
    }
    for op in &mut features.operation_sites {
        op.order = by_operation.get(&op.id).copied();
    }

    // Set the frame table (present-with-root when a body tree exists, empty otherwise).
    features.scope_frames = order.scope_frames;
}

// ============================================================================
// Full-routine driver (with the error-call source-range post-pass)
// ============================================================================

/// The full operation-order analysis of a single named routine, including the
/// error-call source-range post-pass folded into `by_operation`. This mirrors the
/// emitter (Task 3) glue and is the test-facing entry point — `compute_operation_order`
/// itself stays pure.
pub struct RoutineOperationOrder {
    pub by_callsite: HashMap<String, OperationOrder>,
    /// Post-pass applied: error-call ops inherit their paired callsite's order.
    pub by_operation: HashMap<String, OperationOrder>,
    pub scope_frames: Vec<ScopeFrame>,
    pub call_sites: Vec<PCallSite>,
    pub operation_sites: Vec<POperationSite>,
}

/// Drive the full L2 operation-order computation for the named routine in a
/// single-file source: parse → R1a body walk → CFN skeleton → `compute_operation_order`
/// → error-call source-range post-pass. Returns `None` when the routine isn't found.
pub fn analyze_named_routine_order(
    source: &str,
    routine_name: &str,
    app_guid: &str,
    source_unit_id: &str,
) -> Option<RoutineOperationOrder> {
    let (features, _parameters, attr_names_lc) =
        crate::program::body::l2_workspace::ir_features_for_named_routine(
            source,
            routine_name,
            app_guid,
            source_unit_id,
        )?;

    let order = compute_operation_order(features.statement_tree.as_ref(), &attr_names_lc);

    // error-call post-pass (mirrors the controlContext post-pass): error-call ops
    // are NOT registered in by_operation (their CFN leaf carries the paired
    // callsite id). For each error-call op with no order, COPY the full order of
    // the callsite whose source anchor (startLine/startColumn) matches.
    let mut by_operation = order.by_operation;
    for op in &features.operation_sites {
        if op.kind == "error-call" && !by_operation.contains_key(&op.id) {
            let r = &op.source_anchor;
            if let Some(paired) = features.call_sites.iter().find(|cs| {
                cs.source_anchor.start_line == r.start_line
                    && cs.source_anchor.start_column == r.start_column
            }) && let Some(ord) = order.by_callsite.get(&paired.id).copied()
            {
                by_operation.insert(op.id.clone(), ord);
            }
        }
    }

    Some(RoutineOperationOrder {
        by_callsite: order.by_callsite,
        by_operation,
        scope_frames: order.scope_frames,
        call_sites: features.call_sites,
        operation_sites: features.operation_sites,
    })
}
