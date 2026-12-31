//! L4 branch-aware control-flow walker (R3a-2 FIX) — faithful port of al-sem's
//! `src/engine/control-flow-walker.ts` (`walkRoutine` / `walkCFG`).
//!
//! Replaces the prior straight-line `walk_flat_param`. The walker does a recursive
//! traversal of the routine's CFN `statement_tree`, maintaining branch-aware
//! per-record-parameter state and JOINING the state-sets at `if`/`case`/loop
//! joins (loops via a BOUNDED fixed-point, max 3, `unknown`-saturating on
//! overshoot). A `Validate`/`Modify`/`Insert`/field-access INSIDE a conditional
//! therefore yields a branch-joined `dirtyAtExit` / `loaded` state — `unknown`
//! when branches disagree — not the `yes`/`no` a straight-line pass produced.
//!
//! Output facts (per record parameter):
//!  - Entry requirements: `requires_loaded_at_entry`, `mutates_before_load`,
//!    `required_fields` (accumulator-style — only grow, never lowered).
//!  - Exit effects: `dirty_at_exit`, `current_loaded_fields_at_exit`.
//!
//! When `statement_tree` is `None` (opaque / TryFunction / bodyless), the walker
//! falls back to a straight-line pass over the flat features — mirroring al-sem's
//! `walkFlat` fallback.

use al_syntax::IdentifierFoldExt;
use std::collections::HashMap;

use super::combined_graph::PrimaryGraph;
use super::effect_lattice::{EffectPresence, join_presence};
use super::event_dispatch::{DispatchKind, ParamDispatch};
use super::summary::{FieldList, RoutineSummary};
use crate::program::body::features::{PAnchor, PCFNNode, PCallSite, PFieldAccess};
use crate::program::model::calls::UpgradedBinding;
use crate::program::model::workspace::{ModelRecordOperation, ModelRoutine};

use super::summary_runner::summaries_census;
use crate::engine::record_state;

// ---------------------------------------------------------------------------
// Lattice element types (mirror control-flow-walker.ts).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loaded {
    Yes,
    No,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dirty {
    Pristine,
    DirtyV,
    Persisted,
    Unknown,
}

/// `LoadedFields` / `PendingNarrow`: a sorted unique field list, or a sentinel.
/// Mirrors al-sem `FieldId[] | "full" | "unknown"` and `... | "none" | "unknown"`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LoadedFields {
    List(Vec<String>),
    Full,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingNarrow {
    List(Vec<String>),
    None,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RequiredFields {
    Set(Vec<String>), // sorted-unique
    Unknown,
}

/// Per-parameter mutable state threaded along control flow.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PerParamState {
    loaded: Loaded,
    dirty: Dirty,
    pending_narrow: PendingNarrow,
    current_loaded_fields: LoadedFields,
    requires_loaded_at_entry: EffectPresence,
    mutates_before_load: EffectPresence,
    required_fields: RequiredFields,
}

impl PerParamState {
    fn initial() -> Self {
        PerParamState {
            loaded: Loaded::No,
            dirty: Dirty::Pristine,
            pending_narrow: PendingNarrow::None,
            current_loaded_fields: LoadedFields::Full,
            requires_loaded_at_entry: EffectPresence::No,
            mutates_before_load: EffectPresence::No,
            required_fields: RequiredFields::Set(Vec::new()),
        }
    }
}

// ----- lattice joins (mirror control-flow-walker.ts) ------------------------

fn join_loaded(a: Loaded, b: Loaded) -> Loaded {
    if a == b { a } else { Loaded::Unknown }
}

fn join_dirty(a: Dirty, b: Dirty) -> Dirty {
    if a == b {
        return a;
    }
    if a == Dirty::DirtyV || b == Dirty::DirtyV {
        return Dirty::DirtyV;
    }
    Dirty::Unknown
}

fn join_pending(a: &PendingNarrow, b: &PendingNarrow) -> PendingNarrow {
    match (a, b) {
        (PendingNarrow::Unknown, _) | (_, PendingNarrow::Unknown) => PendingNarrow::Unknown,
        (PendingNarrow::None, PendingNarrow::None) => PendingNarrow::None,
        (PendingNarrow::None, _) | (_, PendingNarrow::None) => PendingNarrow::Unknown,
        (PendingNarrow::List(la), PendingNarrow::List(lb)) => {
            if la == lb {
                PendingNarrow::List(la.clone())
            } else {
                PendingNarrow::Unknown
            }
        }
    }
}

fn join_loaded_fields(a: &LoadedFields, b: &LoadedFields) -> LoadedFields {
    match (a, b) {
        (LoadedFields::Unknown, _) | (_, LoadedFields::Unknown) => LoadedFields::Unknown,
        (LoadedFields::Full, LoadedFields::Full) => LoadedFields::Full,
        (LoadedFields::Full, _) | (_, LoadedFields::Full) => LoadedFields::Unknown,
        (LoadedFields::List(la), LoadedFields::List(lb)) => {
            if la == lb {
                LoadedFields::List(la.clone())
            } else {
                LoadedFields::Unknown
            }
        }
    }
}

fn join_required_fields(a: &RequiredFields, b: &RequiredFields) -> RequiredFields {
    match (a, b) {
        (RequiredFields::Unknown, _) | (_, RequiredFields::Unknown) => RequiredFields::Unknown,
        (RequiredFields::Set(sa), RequiredFields::Set(sb)) => {
            let mut out: Vec<String> = sa.clone();
            for f in sb {
                if !out.contains(f) {
                    out.push(f.clone());
                }
            }
            out.sort();
            RequiredFields::Set(out)
        }
    }
}

fn join_states(a: &PerParamState, b: &PerParamState) -> PerParamState {
    PerParamState {
        loaded: join_loaded(a.loaded, b.loaded),
        dirty: join_dirty(a.dirty, b.dirty),
        pending_narrow: join_pending(&a.pending_narrow, &b.pending_narrow),
        current_loaded_fields: join_loaded_fields(
            &a.current_loaded_fields,
            &b.current_loaded_fields,
        ),
        requires_loaded_at_entry: join_presence(
            a.requires_loaded_at_entry,
            b.requires_loaded_at_entry,
        ),
        mutates_before_load: join_presence(a.mutates_before_load, b.mutates_before_load),
        required_fields: join_required_fields(&a.required_fields, &b.required_fields),
    }
}

/// Saturate decidable fields to unknown (bounded-loop overshoot / opaque / "other").
/// Accumulated entry-requirement contributions are NOT lowered.
fn saturate_unknown(s: &PerParamState) -> PerParamState {
    PerParamState {
        loaded: Loaded::Unknown,
        dirty: Dirty::Unknown,
        pending_narrow: PendingNarrow::Unknown,
        current_loaded_fields: LoadedFields::Unknown,
        requires_loaded_at_entry: s.requires_loaded_at_entry,
        mutates_before_load: s.mutates_before_load,
        required_fields: RequiredFields::Unknown,
    }
}

// ---------------------------------------------------------------------------
// Walker context + entry point.
// ---------------------------------------------------------------------------

struct ParamCtx<'a> {
    name_lc: &'a str,
    rec_var_id: Option<&'a str>,
}

/// Indexes for O(1) op/call/fa lookup during the walk.
pub struct WalkIndexes<'a> {
    op_by_id: HashMap<&'a str, &'a ModelRecordOperation>,
    call_by_id: HashMap<&'a str, &'a PCallSite>,
    /// Field accesses keyed by `(startLine, startColumn)` — al-sem `indexFieldAccesses`.
    fa_by_pos: HashMap<(u32, u32), Vec<&'a PFieldAccess>>,
}

/// The path-aware facts the walker produces for ONE record parameter.
pub struct PathAwareFacts {
    pub requires_loaded_at_entry: EffectPresence,
    pub mutates_before_load: EffectPresence,
    pub required_loaded_fields_at_entry: FieldList,
    pub dirty_at_exit: EffectPresence,
    pub current_loaded_fields_at_exit: FieldList,
}

/// Walk the routine's body and return path-aware facts for the named record
/// parameter.
///
/// `snapshot` / `final_map` are the JACOBI maps for callee lookup.
/// `body_avail_by_id` maps an internal RoutineId → its `body_available` flag (the
/// `callee.bodyAvailable === false` opaque guard al-sem applies in `applyCall`).
/// `indexes` is the routine's `WalkIndexes` (built once via [`build_indexes`] by
/// the CALLER, hoisted above the per-parameter loop — every parameter's walk over
/// the SAME routine reused the identical op/call/fa index, so building it once per
/// routine instead of once per parameter is behaviour-preserving, not a semantic
/// change).
/// `dispatch` is the routine's event dispatch of this parameter (#107 Design
/// 4), applied to every exit and fallthrough state.
#[allow(clippy::too_many_arguments)]
pub(crate) fn walk_param(
    routine: &ModelRoutine,
    rec_var_name_lc: &str,
    rec_var_id: Option<&str>,
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    graph: &PrimaryGraph,
    body_avail_by_id: &HashMap<String, bool>,
    indexes: &WalkIndexes,
    dispatch: Option<&ParamDispatch>,
) -> PathAwareFacts {
    let param = ParamCtx {
        name_lc: rec_var_name_lc,
        rec_var_id,
    };

    // ENG-14 (§4.2 D): a body with no control tree is untrusted (a parse error or a
    // statement the lowerer could not lower, which may have been an `exit`). A
    // straight-line read of it (`walk_flat`) would claim exit facts; it gets none.
    if routine.body_available && routine.statement_tree.is_none() {
        return PathAwareFacts {
            requires_loaded_at_entry: EffectPresence::Unknown,
            mutates_before_load: EffectPresence::Unknown,
            required_loaded_fields_at_entry: FieldList::Unknown,
            dirty_at_exit: EffectPresence::Unknown,
            current_loaded_fields_at_exit: FieldList::Unknown,
        };
    }

    let mut exit_states: Vec<PerParamState> = Vec::new();
    let mut loop_stack: Vec<LoopFrame> = Vec::new();

    let final_state = if let Some(tree) = &routine.statement_tree {
        // The top-level `Reach` is always `Normal` in valid AL: a bare
        // break/continue outside any loop is a compile error, and a loop
        // node's own Reach never propagates past itself (see `Reach` doc).
        let (state, _reach) = walk_cfg(
            tree,
            PerParamState::initial(),
            &param,
            routine,
            snapshot,
            final_map,
            upgraded_bindings,
            graph,
            body_avail_by_id,
            indexes,
            &mut exit_states,
            &mut loop_stack,
            0,
        );
        state
    } else {
        walk_flat(
            PerParamState::initial(),
            &param,
            routine,
            snapshot,
            final_map,
            upgraded_bindings,
            graph,
            body_avail_by_id,
        )
    };

    // Aggregate exit + fallthrough states, each followed by the event dispatch.
    let mut all_states = exit_states;
    all_states.push(final_state);
    if let Some(pd) = dispatch {
        if !pd.sequences.is_empty() {
            summaries_census::sequences_enumerated(pd.sequences.len());
        }
        let look = CalleeLookup {
            snapshot,
            final_map,
            body_avail_by_id,
        };
        all_states = all_states
            .into_iter()
            .map(|s| apply_dispatch(s, pd, &look))
            .collect();
    }

    let dirty_at_exit = compute_dirty_at_exit(&all_states);
    let current_loaded_fields_at_exit = compute_current_loaded_at_exit(&all_states);

    // Entry-requirement facts: JOIN across all exit + fallthrough states.
    let mut requires = EffectPresence::No;
    let mut mutates = EffectPresence::No;
    let mut required = RequiredFields::Set(Vec::new());
    for s in &all_states {
        requires = join_presence(requires, s.requires_loaded_at_entry);
        mutates = join_presence(mutates, s.mutates_before_load);
        required = join_required_fields(&required, &s.required_fields);
    }

    let required_loaded_fields_at_entry = match required {
        RequiredFields::Unknown => FieldList::Unknown,
        RequiredFields::Set(mut v) => {
            v.sort();
            FieldList::Known(v)
        }
    };

    PathAwareFacts {
        requires_loaded_at_entry: requires,
        mutates_before_load: mutates,
        required_loaded_fields_at_entry,
        dirty_at_exit,
        current_loaded_fields_at_exit,
    }
}

pub fn build_indexes(routine: &ModelRoutine) -> WalkIndexes<'_> {
    let mut op_by_id: HashMap<&str, &ModelRecordOperation> = HashMap::new();
    for op in &routine.record_operations {
        op_by_id.insert(op.id.as_str(), op);
    }
    let mut call_by_id: HashMap<&str, &PCallSite> = HashMap::new();
    for cs in &routine.call_sites {
        call_by_id.insert(cs.id.as_str(), cs);
    }
    let mut fa_by_pos: HashMap<(u32, u32), Vec<&PFieldAccess>> = HashMap::new();
    for fa in &routine.field_accesses {
        fa_by_pos
            .entry((fa.source_anchor.start_line, fa.source_anchor.start_column))
            .or_default()
            .push(fa);
    }
    WalkIndexes {
        op_by_id,
        call_by_id,
        fa_by_pos,
    }
}

// ---------------------------------------------------------------------------
// Recursive walker.
// ---------------------------------------------------------------------------

const LOOP_BOUND: usize = 3;

/// Maximum CFN subtree depth `walk_cfg` will descend into via ordinary recursion
/// (T2.1, stack-overflow hardening — companion to `al_syntax::lower`'s
/// `MAX_LOWER_DEPTH`). `walk_cfg` is a single self-recursive function with no
/// bound of its own; a pathologically deep CFN tree (e.g. a generated deeply
/// nested `if` chain — CFN nodes are `Deserialize`, so this input can arrive
/// from a cache/snapshot, not only from fresh lowering) recurses the native
/// call stack proportionally to input size, and release builds are
/// `panic=abort`. Past this depth, `walk_cfg` degrades to the SAME
/// conservative `saturate_unknown` path used for bounded-loop overshoot —
/// never recurses further.
///
/// **Measured empirically** the same way as `MAX_LOWER_DEPTH` (a synthetic
/// nested-`if` CFN chain walked on a 1 MiB thread — the LSP main thread's
/// real Windows stack size): `walk_cfg`'s own unoptimized-debug frame is
/// heavier than the lowerer's (`walk_cfg` is a single large function with a
/// 12-arm match, each carrying several `PerParamState` clones) — 64 passed,
/// 96 crashed. 32 gives a healthy ~2x margin under the confirmed-safe value,
/// well below the confirmed-failing one. Real AL routines nest nowhere near
/// this deep.
const MAX_CFG_WALK_DEPTH: usize = 32;

/// Whether a CFN subtree can fall through to whatever follows it in its
/// enclosing block (`Normal`), or every path through it ends in an
/// unconditional `break`/`continue` (`Abrupt` — statements after it in the
/// same block are dead for that path). A loop node always ABSORBS an
/// `Abrupt` reach produced by a `break`/`continue` inside its OWN body: code
/// after a `while`/`for`/`repeat` executes normally regardless of breaks
/// inside it, so `walk_cfg` never returns `Reach::Abrupt` for a loop node
/// itself (valid AL also never lets `break`/`continue` escape past its
/// enclosing loop). `exit`/`error`/`try` do NOT participate in this signal —
/// out of scope for T1.1, their pre-existing fallthrough behavior is
/// unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Normal,
    Abrupt,
}

/// Per-loop break/continue state collector. Pushed when entering a
/// `while`/`for`/`foreach`/`repeat` body walk, popped when that arm returns —
/// `break`/`continue` always affect the INNERMOST enclosing loop
/// (`loop_stack.last_mut()`). `break` contributes its at-break state here,
/// folded into the loop's own exit once the bounded fixed-point settles.
/// `continue` contributes here too, folded into the loop-head join for the
/// CURRENT iteration only — `continues` is cleared at the start of each
/// iteration by the loop arm, mirroring `continue` jumping straight to the
/// condition re-check.
#[derive(Debug, Default)]
struct LoopFrame {
    breaks: Vec<PerParamState>,
    continues: Vec<PerParamState>,
}

#[allow(clippy::too_many_arguments)]
fn walk_cfg(
    node: &PCFNNode,
    pre: PerParamState,
    param: &ParamCtx,
    routine: &ModelRoutine,
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    graph: &PrimaryGraph,
    body_avail_by_id: &HashMap<String, bool>,
    idx: &WalkIndexes,
    exit_states: &mut Vec<PerParamState>,
    loop_stack: &mut Vec<LoopFrame>,
    depth: usize,
) -> (PerParamState, Reach) {
    // Depth-budget check (T2.1, stack-overflow hardening): a pathologically deep
    // CFN subtree (generated or hostile input, never a real AL routine) must fail
    // closed here rather than keep recursing toward a native stack overflow —
    // see `MAX_CFG_WALK_DEPTH`'s doc. Degrades exactly like bounded-loop
    // overshoot: conservative `saturate_unknown`, normal (non-abrupt) reach.
    if depth > MAX_CFG_WALK_DEPTH {
        return (saturate_unknown(&pre), Reach::Normal);
    }
    match node.kind.as_str() {
        "block" => {
            // Interleave field-access events with child CFN nodes by source position.
            let empty: Vec<PCFNNode> = Vec::new();
            let children = node.children.as_ref().unwrap_or(&empty);
            let fas = collect_field_accesses_in_block(node, children, param, idx);

            enum Ev<'a> {
                Child(&'a PCFNNode, u32, u32),
                Fa(&'a PFieldAccess, u32, u32),
            }
            let mut events: Vec<Ev> = Vec::new();
            for c in children {
                let (l, col) = node_start_pos(c, idx);
                events.push(Ev::Child(c, l, col));
            }
            for fa in &fas {
                events.push(Ev::Fa(
                    fa,
                    fa.source_anchor.start_line,
                    fa.source_anchor.start_column,
                ));
            }
            events.sort_by(|a, b| {
                let (la, ca) = match a {
                    Ev::Child(_, l, c) | Ev::Fa(_, l, c) => (*l, *c),
                };
                let (lb, cb) = match b {
                    Ev::Child(_, l, c) | Ev::Fa(_, l, c) => (*l, *c),
                };
                la.cmp(&lb).then_with(|| ca.cmp(&cb))
            });

            let mut state = pre;
            let mut reach = Reach::Normal;
            for e in events {
                match e {
                    Ev::Child(c, _, _) => {
                        let (post, r) = walk_cfg(
                            c,
                            state,
                            param,
                            routine,
                            snapshot,
                            final_map,
                            upgraded_bindings,
                            graph,
                            body_avail_by_id,
                            idx,
                            exit_states,
                            loop_stack,
                            depth + 1,
                        );
                        state = post;
                        reach = r;
                        if reach == Reach::Abrupt {
                            // Everything after this position in the block is
                            // dead for this path (unconditional break/continue).
                            break;
                        }
                    }
                    Ev::Fa(fa, _, _) => {
                        state = apply_field_read(state, fa, param);
                    }
                }
            }
            (state, reach)
        }
        "if" => {
            let pre_branch = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            let then_branch = node.children.as_ref().and_then(|c| c.first());
            let else_branch = node.else_children.as_ref().and_then(|c| c.first());
            let (then_state, then_reach) = match then_branch {
                Some(b) => walk_cfg(
                    b,
                    pre_branch.clone(),
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth + 1,
                ),
                None => (pre_branch.clone(), Reach::Normal),
            };
            let (else_state, else_reach) = match else_branch {
                Some(b) => walk_cfg(
                    b,
                    pre_branch.clone(),
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth + 1,
                ),
                None => (pre_branch, Reach::Normal), // missing else = no-match path = preBranch.
            };
            // A branch that ends in an unconditional break/continue (Abrupt)
            // never falls through into the continuation — its state was
            // already recorded into loop_stack at the break/continue leaf, so
            // it must NOT be joined into the if-statement's own fallthrough.
            match (then_reach, else_reach) {
                (Reach::Normal, Reach::Normal) => {
                    (join_states(&then_state, &else_state), Reach::Normal)
                }
                (Reach::Normal, Reach::Abrupt) => (then_state, Reach::Normal),
                (Reach::Abrupt, Reach::Normal) => (else_state, Reach::Normal),
                (Reach::Abrupt, Reach::Abrupt) => {
                    (join_states(&then_state, &else_state), Reach::Abrupt)
                }
            }
        }
        "case" => {
            let pre_branch = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            let empty: Vec<PCFNNode> = Vec::new();
            let branches = node.children.as_ref().unwrap_or(&empty);
            let mut has_else = false;
            let mut acc: Option<PerParamState> = None;
            for c in branches {
                if c.is_case_else() {
                    has_else = true;
                }
                let (post, reach) = walk_cfg(
                    c,
                    pre_branch.clone(),
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth + 1,
                );
                // Abrupt branches contribute nothing to the case's own
                // fallthrough join — already recorded via loop_stack.
                if reach == Reach::Normal {
                    acc = Some(match acc {
                        None => post,
                        Some(a) => join_states(&a, &post),
                    });
                }
            }
            match acc {
                None => {
                    if has_else {
                        // Exhaustive AND every branch abrupt: no path falls
                        // through past the case statement.
                        (pre_branch, Reach::Abrupt)
                    } else {
                        // No branch had normal reach, but an absent else
                        // means the implicit no-match path always falls
                        // through normally.
                        (pre_branch, Reach::Normal)
                    }
                }
                Some(a) => {
                    if has_else {
                        (a, Reach::Normal)
                    } else {
                        (join_states(&a, &pre_branch), Reach::Normal)
                    }
                }
            }
        }
        "case-branch" => {
            let empty: Vec<PCFNNode> = Vec::new();
            let mut state = pre;
            let mut reach = Reach::Normal;
            for c in node.children.as_ref().unwrap_or(&empty) {
                if reach == Reach::Abrupt {
                    break;
                }
                let (post, r) = walk_cfg(
                    c,
                    state,
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth + 1,
                );
                state = post;
                reach = r;
            }
            (state, reach)
        }
        "while" | "for" | "foreach" => {
            // Bounded fixed-point (max LOOP_BOUND); saturate decidable fields on overshoot.
            let body_node = node.children.as_ref().and_then(|c| c.first());
            let pre_cond = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            let Some(body_node) = body_node else {
                return (pre_cond, Reach::Normal);
            };
            loop_stack.push(LoopFrame::default());
            let mut body_pre = pre_cond;
            let mut fixpoint_state: Option<PerParamState> = None;
            for _ in 0..LOOP_BOUND {
                loop_stack
                    .last_mut()
                    .expect("just pushed")
                    .continues
                    .clear();
                let (body_post_raw, body_reach) = walk_cfg(
                    body_node,
                    body_pre.clone(),
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth + 1,
                );
                let body_post = fold_continue_states(
                    body_reach,
                    body_post_raw,
                    &body_pre,
                    &loop_stack.last().expect("just pushed").continues,
                );
                // A `while` condition runs before every pass, the header of a `for`/`foreach` once
                // (ENG-1078).
                let each_pass = if node.kind == "while" {
                    node.condition_leaves.as_deref()
                } else {
                    None
                };
                let next_iter_pre = apply_condition_leaves(
                    body_post,
                    each_pass,
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth,
                );
                let joined = join_states(&body_pre, &next_iter_pre);
                if joined == body_pre {
                    fixpoint_state = Some(joined);
                    break;
                }
                body_pre = joined;
            }
            let exit_state = fixpoint_state.unwrap_or_else(|| saturate_unknown(&body_pre));
            let frame = loop_stack.pop().expect("pushed at loop entry");
            let mut final_exit = exit_state;
            for b in &frame.breaks {
                final_exit = join_states(&final_exit, b);
            }
            (final_exit, Reach::Normal)
        }
        "repeat" => {
            let has_body = node.children.as_ref().is_some_and(|c| !c.is_empty());
            if !has_body {
                return (
                    apply_condition_leaves(
                        pre,
                        node.condition_leaves.as_deref(),
                        param,
                        routine,
                        snapshot,
                        final_map,
                        upgraded_bindings,
                        graph,
                        body_avail_by_id,
                        idx,
                        exit_states,
                        loop_stack,
                        depth,
                    ),
                    Reach::Normal,
                );
            }
            // `repeat` bodies are FLAT children (ir_walk.rs Repeat lowering) —
            // unlike while/for/foreach's single wrapped block child. Wrap them
            // in a SYNTHETIC "block" node (source_range: None, so it
            // reconstructs its own range purely from the body's leaves — NOT
            // the repeat statement's full range, which would also cover the
            // `until` condition) to reuse the "block" arm's sequential /
            // field-interleave / dead-code-cutoff logic verbatim. Mirrors the
            // same synthetic-block pattern control_context.rs::walk_loop_node
            // and operation_order.rs::walk_loop_node already use for this
            // exact flat-children shape.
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
            loop_stack.push(LoopFrame::default());
            let mut body_pre = pre;
            let mut fixpoint_state: Option<PerParamState> = None;
            for _ in 0..LOOP_BOUND {
                loop_stack
                    .last_mut()
                    .expect("just pushed")
                    .continues
                    .clear();
                let (body_post_raw, body_reach) = walk_cfg(
                    &synthetic,
                    body_pre.clone(),
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth + 1,
                );
                let body_post = fold_continue_states(
                    body_reach,
                    body_post_raw,
                    &body_pre,
                    &loop_stack.last().expect("just pushed").continues,
                );
                let after_cond = apply_condition_leaves(
                    body_post,
                    node.condition_leaves.as_deref(),
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth,
                );
                let joined = join_states(&body_pre, &after_cond);
                if joined == body_pre {
                    fixpoint_state = Some(joined);
                    break;
                }
                body_pre = joined;
            }
            let exit_state = fixpoint_state.unwrap_or_else(|| saturate_unknown(&body_pre));
            let frame = loop_stack.pop().expect("pushed at loop entry");
            let mut final_exit = exit_state;
            for b in &frame.breaks {
                final_exit = join_states(&final_exit, b);
            }
            (final_exit, Reach::Normal)
        }
        "break" => {
            // No enclosing loop is unreachable in valid AL (the compiler
            // rejects a bare break outside a loop) — fail soft to a no-op
            // rather than panic on malformed/recovered input.
            if let Some(frame) = loop_stack.last_mut() {
                frame.breaks.push(pre.clone());
            }
            (pre, Reach::Abrupt)
        }
        "continue" => {
            // Same fail-soft guard as "break" above.
            if let Some(frame) = loop_stack.last_mut() {
                frame.continues.push(pre.clone());
            }
            (pre, Reach::Abrupt)
        }
        "exit" => {
            // `exit(Expr)` evaluates Expr (calls included) before it leaves, so
            // its leaves apply first, exactly like `error` below.
            let post = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            exit_states.push(post.clone());
            // Known over-approximation: `exit` ends the path, but returning
            // `Normal` lets this post-exit state also flow into the code after the
            // enclosing join, as an infeasible extra path. Safe for soundness: an
            // extra path is only ever JOINED in, and joins only widen facts (entry
            // requirements accumulate, exit facts drift to Unknown/DirtyV), so no
            // real effect is hidden. The cost is precision: that path can add a
            // requirement no real path has (`if C then exit else Rec.Get(..);`
            // then a read of `Rec`).
            (post, Reach::Normal)
        }
        "error" => {
            let post = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            exit_states.push(post.clone());
            (post, Reach::Normal)
        }
        "op" => {
            let pre_op = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            let op = node
                .operation_id
                .as_deref()
                .and_then(|id| idx.op_by_id.get(id));
            let state = match op {
                Some(op) => apply_op(pre_op, op, param),
                None => pre_op,
            };
            (state, Reach::Normal)
        }
        "call" => {
            let pre_call = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            let cs = node
                .callsite_id
                .as_deref()
                .and_then(|id| idx.call_by_id.get(id));
            let state = match cs {
                Some(cs) => apply_call(
                    pre_call,
                    cs,
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                ),
                None => pre_call,
            };
            (state, Reach::Normal)
        }
        "try" => {
            let sat = saturate_unknown(&pre);
            exit_states.push(sat.clone());
            (sat, Reach::Normal)
        }
        _ => {
            // "other" (and any unrecognised kind).
            let mut state = apply_condition_leaves(
                pre,
                node.condition_leaves.as_deref(),
                param,
                routine,
                snapshot,
                final_map,
                upgraded_bindings,
                graph,
                body_avail_by_id,
                idx,
                exit_states,
                loop_stack,
                depth,
            );
            let empty: Vec<PCFNNode> = Vec::new();
            let mut reach = Reach::Normal;
            for c in node.children.as_ref().unwrap_or(&empty) {
                if reach == Reach::Abrupt {
                    break;
                }
                let (post, r) = walk_cfg(
                    c,
                    state,
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                    idx,
                    exit_states,
                    loop_stack,
                    depth + 1,
                );
                state = post;
                reach = r;
            }
            (state, reach)
        }
    }
}

/// Fold a loop iteration's `continue` contributions into its post-body state.
/// `continue` jumps straight to the loop's condition re-check — the SAME
/// place a normal (non-abrupt) body completion joins from — so a `continue`'s
/// at-continue state is just another candidate for "what state enters the
/// condition check", alongside the body's own normal-completion state (when
/// it has one). If the body itself is `Abrupt` (e.g. every path breaks or
/// continues) and there were zero continues recorded, there is no live state
/// for this iteration; fall back to the incoming pre-state as a conservative
/// no-op (the surrounding fixed-point join stabilizes on it).
fn fold_continue_states(
    body_reach: Reach,
    body_post_raw: PerParamState,
    body_pre: &PerParamState,
    continues: &[PerParamState],
) -> PerParamState {
    let mut merged = (body_reach == Reach::Normal).then_some(body_post_raw);
    for c in continues {
        merged = Some(match merged {
            None => c.clone(),
            Some(m) => join_states(&m, c),
        });
    }
    merged.unwrap_or_else(|| body_pre.clone())
}

#[allow(clippy::too_many_arguments)]
fn apply_condition_leaves(
    pre: PerParamState,
    leaves: Option<&[PCFNNode]>,
    param: &ParamCtx,
    routine: &ModelRoutine,
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    graph: &PrimaryGraph,
    body_avail_by_id: &HashMap<String, bool>,
    idx: &WalkIndexes,
    exit_states: &mut Vec<PerParamState>,
    loop_stack: &mut Vec<LoopFrame>,
    depth: usize,
) -> PerParamState {
    let Some(leaves) = leaves else {
        return pre;
    };
    let mut state = pre;
    for leaf in leaves {
        let (post, _reach) = walk_cfg(
            leaf,
            state,
            param,
            routine,
            snapshot,
            final_map,
            upgraded_bindings,
            graph,
            body_avail_by_id,
            idx,
            exit_states,
            loop_stack,
            depth + 1,
        );
        state = post;
    }
    state
}

// ---------------------------------------------------------------------------
// Op + call + field-read application.
// ---------------------------------------------------------------------------

fn op_affects_param(op: &ModelRecordOperation, param: &ParamCtx) -> bool {
    if let (Some(pid), Some(oid)) = (param.rec_var_id, op.record_variable_id.as_deref())
        && pid == oid
    {
        return true;
    }
    op.record_variable_name.fold_identifier() == param.name_lc
}

fn apply_op(state: PerParamState, op: &ModelRecordOperation, param: &ParamCtx) -> PerParamState {
    if !op_affects_param(op, param) {
        return state;
    }
    let role = record_state::l4_role(&op.op);
    let mut out = state;
    match role {
        "loadsFromDb" => {
            out.loaded = Loaded::Yes;
            out.current_loaded_fields = match &out.pending_narrow {
                PendingNarrow::Unknown => LoadedFields::Unknown,
                PendingNarrow::None => LoadedFields::Full,
                PendingNarrow::List(l) => {
                    let mut v = l.clone();
                    v.sort();
                    LoadedFields::List(v)
                }
            };
            out.pending_narrow = PendingNarrow::None;
            out.dirty = Dirty::Pristine;
        }
        "initialises" => {
            out.loaded = Loaded::Yes;
            out.current_loaded_fields = LoadedFields::Full;
            out.pending_narrow = PendingNarrow::None;
            out.dirty = Dirty::Pristine;
        }
        "copiesInto" => {
            out.loaded = Loaded::Yes;
            out.dirty = Dirty::Pristine;
        }
        "persistsCurrent" => {
            if out.loaded != Loaded::Yes {
                out.requires_loaded_at_entry = EffectPresence::Yes;
                out.mutates_before_load = EffectPresence::Yes;
            }
            out.dirty = Dirty::Persisted;
        }
        "validates" => {
            if out.loaded != Loaded::Yes {
                out.requires_loaded_at_entry = EffectPresence::Yes;
                out.mutates_before_load = EffectPresence::Yes;
            }
            if out.dirty == Dirty::Pristine || out.dirty == Dirty::Unknown {
                out.dirty = Dirty::DirtyV;
            }
        }
        "setBasedWrite" | "resetsFilter" => {
            if role == "resetsFilter" {
                out.pending_narrow = PendingNarrow::None;
            }
            // setBasedWrite: no dirty change.
        }
        "neutral" => {
            if op.op == "SetLoadFields" {
                let mut fields: Vec<String> = dedup_sorted(op.field_arguments.as_deref());
                fields.sort();
                // `SetLoadFields()` clears the list: the next load takes every field.
                out.pending_narrow = if fields.is_empty() {
                    PendingNarrow::None
                } else {
                    PendingNarrow::List(fields)
                };
            } else if op.op == "AddLoadFields" {
                let additions = op.field_arguments.clone().unwrap_or_default();
                match &out.pending_narrow {
                    PendingNarrow::Unknown => {}
                    PendingNarrow::None => {
                        out.pending_narrow = PendingNarrow::List(dedup_sorted(Some(&additions)));
                    }
                    PendingNarrow::List(existing) => {
                        let mut merged = existing.clone();
                        for a in &additions {
                            if !merged.contains(a) {
                                merged.push(a.clone());
                            }
                        }
                        merged.sort();
                        out.pending_narrow = PendingNarrow::List(merged);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn dedup_sorted(v: Option<&[String]>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in v.unwrap_or(&[]) {
        if !out.contains(f) {
            out.push(f.clone());
        }
    }
    out.sort();
    out
}

#[allow(clippy::too_many_arguments)]
fn apply_call(
    state: PerParamState,
    cs: &PCallSite,
    param: &ParamCtx,
    routine: &ModelRoutine,
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    graph: &PrimaryGraph,
    body_avail_by_id: &HashMap<String, bool>,
) -> PerParamState {
    // The site's callee and bindings, both from one row (`site_pick`, #160 step
    // 11b §4.6: a collided id's site reads its LAST owning row).
    let pick =
        crate::program::model::projection::site_pick(graph, &routine.id, &cs.id, upgraded_bindings);
    // Find the binding that forwards THIS param to the callee (resolved only).
    let upgraded = pick.bindings;
    let binding_idx = cs.argument_bindings.iter().enumerate().find(|(i, b)| {
        let resolution = upgraded
            .and_then(|ub| ub.get(*i))
            .map(|ub| ub.binding_resolution.as_str())
            .unwrap_or("unresolved-callee");
        if resolution != "resolved" {
            return false;
        }
        let by_id = param
            .rec_var_id
            .zip(b.source_record_variable_id.as_deref())
            .map(|(p, s)| p == s)
            .unwrap_or(false);
        let by_name = b
            .source_variable_name
            .as_deref()
            .map(|n| n.fold_identifier() == param.name_lc)
            .unwrap_or(false);
        by_id || by_name
    });

    let Some((binding_idx, binding)) = binding_idx else {
        return state;
    };
    let upgraded_b = upgraded.and_then(|ub| ub.get(binding_idx));

    let caller_is_var = binding.caller_source_parameter_is_var == Some(true);
    let callee_is_var = upgraded_b
        .map(|ub| ub.callee_parameter_is_var)
        .unwrap_or(false);

    // Resolve the callee summary.
    let callee_id = pick.callee;
    let look = CalleeLookup {
        snapshot,
        final_map,
        body_avail_by_id,
    };
    apply_callee_role(
        state,
        callee_id,
        binding.parameter_index,
        caller_is_var,
        callee_is_var,
        false,
        &look,
    )
}

/// The read-only callee lookups of the walker's call transfer.
pub(crate) struct CalleeLookup<'a> {
    pub snapshot: &'a HashMap<String, RoutineSummary>,
    pub final_map: &'a HashMap<String, RoutineSummary>,
    pub body_avail_by_id: &'a HashMap<String, bool>,
}

/// The transfer of a callee with no visible role: entry requirements join
/// `unknown` when not loaded yet; for `var`/`var` the record state is lost.
///
/// In an event `dispatch` the required entry fields become `unknown` too when
/// not loaded yet, so EVERY path fact of the publisher is `unknown` (Design 4;
/// without it they stay `Known([])`, a claim that an unseen subscriber needs no
/// field). Call sites keep the plain opaque transfer.
fn opaque_transfer(
    state: PerParamState,
    caller_is_var: bool,
    callee_is_var: bool,
    dispatch: bool,
) -> PerParamState {
    let mut out = state;
    if out.loaded != Loaded::Yes {
        out.requires_loaded_at_entry =
            join_presence(out.requires_loaded_at_entry, EffectPresence::Unknown);
        out.mutates_before_load = join_presence(out.mutates_before_load, EffectPresence::Unknown);
        if dispatch {
            out.required_fields = RequiredFields::Unknown;
        }
    }
    if caller_is_var && callee_is_var {
        out.loaded = Loaded::Unknown;
        out.dirty = Dirty::Unknown;
        out.pending_narrow = PendingNarrow::Unknown;
        out.current_loaded_fields = LoadedFields::Unknown;
    }
    out
}

/// The transfer of one call to `callee_id` that passes this parameter as the
/// callee's parameter `callee_param_index`. `dispatch`: the callee is an event
/// subscriber run by the publisher's dispatch ([`opaque_transfer`]).
fn apply_callee_role(
    state: PerParamState,
    callee_id: Option<&str>,
    callee_param_index: u32,
    caller_is_var: bool,
    callee_is_var: bool,
    dispatch: bool,
    look: &CalleeLookup,
) -> PerParamState {
    // Opaque callee: undefined edge OR bodyAvailable == false (FIX 2 — al-sem
    // control-flow-walker.ts:957). Join "unknown" for entry-req; lose state if var/var.
    let Some(callee_id) = callee_id else {
        return opaque_transfer(state, caller_is_var, callee_is_var, dispatch);
    };
    if !look
        .body_avail_by_id
        .get(callee_id)
        .copied()
        .unwrap_or(false)
    {
        return opaque_transfer(state, caller_is_var, callee_is_var, dispatch);
    }

    let callee_role = look
        .snapshot
        .get(callee_id)
        .or_else(|| look.final_map.get(callee_id))
        .and_then(|s| {
            s.parameter_roles
                .iter()
                .find(|r| r.parameter_index == callee_param_index)
        });
    let Some(cr) = callee_role else {
        // Callee body available but no role for this param — treat as opaque-ish.
        return opaque_transfer(state, caller_is_var, callee_is_var, dispatch);
    };

    let mut out = state;

    // c1a — entry requirements compose regardless of var-ness, only when not loaded yet.
    if out.loaded != Loaded::Yes {
        out.requires_loaded_at_entry =
            join_presence(out.requires_loaded_at_entry, cr.requires_loaded_at_entry);
        out.mutates_before_load = join_presence(out.mutates_before_load, cr.mutates_before_load);
        if let RequiredFields::Set(set) = &mut out.required_fields {
            match &cr.required_loaded_fields_at_entry {
                FieldList::Unknown => {
                    out.required_fields = RequiredFields::Unknown;
                }
                FieldList::Known(fields) => {
                    for f in fields {
                        if !set.contains(f) {
                            set.push(f.clone());
                        }
                    }
                    set.sort();
                }
                FieldList::Full => {}
            }
        }
    }

    // The loaded state composes whenever the CALLEE side is var: a `var` callee
    // loads this routine's own record variable, whether that is a `var` parameter
    // or a by-value copy (`F(P: Record) { Loader(P); Reader(P) }` reads a loaded
    // `P`). Only the EXIT effects below need the caller side var too, because
    // only then do they reach the caller's caller.
    if callee_is_var {
        if cr.puts_in_loaded_state() {
            out.loaded = Loaded::Yes;
            out.current_loaded_fields = field_list_to_loaded(&cr.current_loaded_fields_at_exit);
            out.pending_narrow = PendingNarrow::None;
        } else if cr.loads_from_db_param == EffectPresence::Unknown
            || cr.initialises_param == EffectPresence::Unknown
            || cr.copies_into_param == EffectPresence::Unknown
        {
            out.loaded = Loaded::Unknown;
            out.current_loaded_fields = LoadedFields::Unknown;
            out.pending_narrow = PendingNarrow::Unknown;
        }
    }

    // c1b — exit effects compose only when BOTH caller-source and callee-param are var.
    if caller_is_var && callee_is_var {
        if cr.persists_current_record == EffectPresence::Yes && out.dirty == Dirty::Pristine {
            out.dirty = Dirty::Persisted;
        }
        if (cr.validates_param == EffectPresence::Yes
            || cr.copies_into_param == EffectPresence::Yes)
            && (out.dirty == Dirty::Pristine || out.dirty == Dirty::Unknown)
        {
            out.dirty = Dirty::DirtyV;
        }
        if cr.resets_filters_on_param == EffectPresence::Yes {
            out.pending_narrow = PendingNarrow::None;
        }
        if (cr.persists_current_record == EffectPresence::Unknown
            || cr.validates_param == EffectPresence::Unknown
            || cr.copies_into_param == EffectPresence::Unknown)
            && (out.dirty == Dirty::Pristine || out.dirty == Dirty::Persisted)
        {
            out.dirty = Dirty::Unknown;
        }
        // The callee leaves the record dirty on at least one exit path, whatever
        // it got (its walk starts Pristine, so some exit path ends DirtyV). The
        // rules above miss it when the callee also persists on
        // another path: `Persisted` then blocks the `validates` rule.
        if cr.dirty_at_exit == EffectPresence::Yes {
            out.dirty = Dirty::DirtyV;
        }
    }

    out
}

/// An event publisher's dispatch of one parameter (#107 Design 4). Unseen, or
/// any isolated (path-opaque) binding: one opaque transfer. Otherwise the join
/// over every run [`super::event_dispatch::dispatch_sequences`] lists
/// (`pd.sequences`), each run the
/// subscribers' transfers in order, with no join inside a run. Every opaque
/// transfer here is a dispatch one ([`opaque_transfer`]), including a visible
/// subscriber with no body or no role.
fn apply_dispatch(state: PerParamState, pd: &ParamDispatch, look: &CalleeLookup) -> PerParamState {
    let bindings = match &pd.kind {
        DispatchKind::Unseen { .. } => {
            return opaque_transfer(state, pd.caller_is_var, true, true);
        }
        DispatchKind::Exact(b) if b.iter().any(|b| b.path_opaque) => {
            let callee_is_var = b.iter().any(|b| b.callee_is_var);
            return opaque_transfer(state, pd.caller_is_var, callee_is_var, true);
        }
        DispatchKind::Exact(b) => b,
    };
    let mut joined: Option<PerParamState> = None;
    for run in &pd.sequences {
        let s = run.iter().fold(state.clone(), |s, &i| {
            let b = &bindings[i];
            apply_callee_role(
                s,
                Some(&b.subscriber),
                b.q,
                pd.caller_is_var,
                b.callee_is_var,
                true,
                look,
            )
        });
        joined = Some(match joined {
            Some(j) => join_states(&j, &s),
            None => s,
        });
    }
    joined.unwrap_or(state)
}

fn field_list_to_loaded(fl: &FieldList) -> LoadedFields {
    match fl {
        FieldList::Unknown => LoadedFields::Unknown,
        FieldList::Full => LoadedFields::Full,
        FieldList::Known(v) => LoadedFields::List(v.clone()),
    }
}

fn apply_field_read(state: PerParamState, fa: &PFieldAccess, param: &ParamCtx) -> PerParamState {
    if fa.record_variable_name.fold_identifier() != param.name_lc {
        return state;
    }
    if state.loaded == Loaded::Yes {
        return state;
    }
    let mut out = state;
    out.requires_loaded_at_entry = EffectPresence::Yes;
    if let RequiredFields::Set(set) = &mut out.required_fields
        && !set.contains(&fa.field_name)
    {
        set.push(fa.field_name.clone());
    }
    out
}

// ---------------------------------------------------------------------------
// Field-access block attribution (mirror collectFieldAccessesInBlock).
// ---------------------------------------------------------------------------

/// Compute a CFN node's start position. For op/call leaves it is the referenced
/// op/callsite anchor; for composite nodes it is the MIN start of any leaf
/// (op/call/conditionLeaf) reachable within the subtree. Used to order block
/// events. al-sem reads `node.sourceAnchor.range.start*`; the L2 projection drops
/// it, so we reconstruct it from the leaf anchors the node references.
fn node_start_pos(node: &PCFNNode, idx: &WalkIndexes) -> (u32, u32) {
    // Prefer the TRUE node range (carried from L2); fall back to leaf anchors.
    if let Some((sl, sc, _, _)) = node.source_range {
        return (sl, sc);
    }
    let mut best: Option<(u32, u32)> = None;
    fn consider(best: &mut Option<(u32, u32)>, a: &PAnchor) {
        let p = (a.start_line, a.start_column);
        match best {
            Some(cur) if *cur <= p => {}
            _ => *best = Some(p),
        }
    }
    fn walk(node: &PCFNNode, idx: &WalkIndexes, best: &mut Option<(u32, u32)>) {
        if let Some(op_id) = &node.operation_id
            && let Some(op) = idx.op_by_id.get(op_id.as_str())
        {
            consider(best, &op.source_anchor);
        }
        if let Some(cs_id) = &node.callsite_id
            && let Some(cs) = idx.call_by_id.get(cs_id.as_str())
        {
            consider(best, &cs.source_anchor);
        }
        if let Some(leaves) = &node.condition_leaves {
            for l in leaves {
                walk(l, idx, best);
            }
        }
        if let Some(children) = &node.children {
            for c in children {
                walk(c, idx, best);
            }
        }
        if let Some(children) = &node.else_children {
            for c in children {
                walk(c, idx, best);
            }
        }
    }
    walk(node, idx, &mut best);
    best.unwrap_or((u32::MAX, u32::MAX))
}

/// Compute a CFN node's (start, end) range from the min/max leaf anchors in its
/// subtree. Mirrors al-sem's `node.sourceAnchor.range` for the FA-in-block test.
fn node_range(node: &PCFNNode, idx: &WalkIndexes) -> Option<(u32, u32, u32, u32)> {
    // Prefer the TRUE node range (carried from L2 — covers conditions/branches the
    // leaf anchors miss, so condition-only field reads attribute to NO block,
    // matching al-sem). Fall back to leaf reconstruction for synthetic nodes.
    if node.source_range.is_some() {
        return node.source_range;
    }
    let mut min: Option<(u32, u32)> = None;
    let mut max: Option<(u32, u32)> = None;
    fn consider(min: &mut Option<(u32, u32)>, max: &mut Option<(u32, u32)>, a: &PAnchor) {
        let s = (a.start_line, a.start_column);
        let e = (a.end_line, a.end_column);
        match min {
            Some(cur) if *cur <= s => {}
            _ => *min = Some(s),
        }
        match max {
            Some(cur) if *cur >= e => {}
            _ => *max = Some(e),
        }
    }
    fn walk(
        node: &PCFNNode,
        idx: &WalkIndexes,
        min: &mut Option<(u32, u32)>,
        max: &mut Option<(u32, u32)>,
    ) {
        if let Some(op_id) = &node.operation_id
            && let Some(op) = idx.op_by_id.get(op_id.as_str())
        {
            consider(min, max, &op.source_anchor);
        }
        if let Some(cs_id) = &node.callsite_id
            && let Some(cs) = idx.call_by_id.get(cs_id.as_str())
        {
            consider(min, max, &cs.source_anchor);
        }
        for group in [&node.condition_leaves, &node.children, &node.else_children]
            .into_iter()
            .flatten()
        {
            for c in group {
                walk(c, idx, min, max);
            }
        }
    }
    walk(node, idx, &mut min, &mut max);
    match (min, max) {
        (Some((sl, sc)), Some((el, ec))) => Some((sl, sc, el, ec)),
        _ => None,
    }
}

fn child_recurses_into_fas(c: &PCFNNode) -> bool {
    match c.kind.as_str() {
        "op" | "call" | "exit" | "error" => false,
        "other" => c.children.as_ref().map(|v| !v.is_empty()).unwrap_or(false),
        _ => true, // block / if / case / case-branch / while / repeat / for / foreach / try
    }
}

fn falls_in_range(fa_line: u32, fa_col: u32, sl: u32, sc: u32, el: u32, ec: u32) -> bool {
    if fa_line < sl || fa_line > el {
        return false;
    }
    if fa_line == sl && fa_col < sc {
        return false;
    }
    if fa_line == el && fa_col > ec {
        return false;
    }
    true
}

/// Collect field accesses on `param` inside this block's range but NOT inside any
/// recursive child's range. Mirrors al-sem `collectFieldAccessesInBlock`.
fn collect_field_accesses_in_block<'a>(
    block: &PCFNNode,
    children: &[PCFNNode],
    param: &ParamCtx,
    idx: &'a WalkIndexes,
) -> Vec<&'a PFieldAccess> {
    let mut result: Vec<&PFieldAccess> = Vec::new();
    // The block's own range = the union of its children's leaf ranges (al-sem reads
    // the block sourceAnchor; we reconstruct from leaves). If the block has no
    // positioned leaves, it covers nothing — but then it also has no FAs to attribute.
    let block_range = node_range(block, idx);
    // ENG-80: a zero-width range (the synthetic may-raise nodes after an unproven
    // `Error`) covers no source, so it holds no field access and shadows none.
    let empty = |r: &(u32, u32, u32, u32)| (r.0, r.1) == (r.2, r.3);
    if block_range.as_ref().is_some_and(empty) {
        return result;
    }

    // Precompute recursive children's ranges once.
    let recursive_ranges: Vec<(u32, u32, u32, u32)> = children
        .iter()
        .filter(|c| child_recurses_into_fas(c))
        .filter_map(|c| node_range(c, idx))
        .filter(|r| !empty(r))
        .collect();

    for fa in &param_field_accesses(idx, param) {
        let fr = &fa.source_anchor;
        // Must lie inside the block range (when known).
        if let Some((sl, sc, el, ec)) = block_range
            && !falls_in_range(fr.start_line, fr.start_column, sl, sc, el, ec)
        {
            continue;
        }
        // Must NOT lie inside any recursive child range.
        let in_recursive_child = recursive_ranges.iter().any(|(sl, sc, el, ec)| {
            falls_in_range(fr.start_line, fr.start_column, *sl, *sc, *el, *ec)
        });
        if in_recursive_child {
            continue;
        }
        result.push(fa);
    }
    result
}

/// All field accesses on `param` (used by the block-attribution scan).
fn param_field_accesses<'a>(idx: &'a WalkIndexes, param: &ParamCtx) -> Vec<&'a PFieldAccess> {
    // R3b nondeterminism audit: `fa_by_pos` is a `HashMap<(line,col), …>`, so
    // `.values()` yields a hash-random order. The downstream consumer
    // (`collect_field_accesses_in_block`) interleaves these with child CFN nodes
    // and SORTS by (line, col) with a STABLE sort — so two field accesses sharing
    // the exact same start position would retain this hash-random relative order,
    // a latent incremental nondeterminism. Iterate the position keys in sorted
    // order so the pre-sort input order is canonical. Output-neutral for the R3a
    // goldens (distinct FAs never share an identical start position there); the
    // canonical order only ever differs from hash order on an exact-position tie.
    let mut keys: Vec<&(u32, u32)> = idx.fa_by_pos.keys().collect();
    keys.sort_unstable();
    let mut out: Vec<&PFieldAccess> = Vec::new();
    for key in keys {
        if let Some(list) = idx.fa_by_pos.get(key) {
            for fa in list {
                if fa.record_variable_name.fold_identifier() == param.name_lc {
                    out.push(fa);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Exit-fact aggregation.
// ---------------------------------------------------------------------------

fn compute_dirty_at_exit(states: &[PerParamState]) -> EffectPresence {
    let mut any_unknown = false;
    for s in states {
        match s.dirty {
            Dirty::DirtyV => return EffectPresence::Yes,
            Dirty::Unknown => any_unknown = true,
            _ => {}
        }
    }
    if any_unknown {
        EffectPresence::Unknown
    } else {
        EffectPresence::No
    }
}

fn compute_current_loaded_at_exit(states: &[PerParamState]) -> FieldList {
    let mut acc: Option<LoadedFields> = None;
    for s in states {
        acc = Some(match acc {
            None => s.current_loaded_fields.clone(),
            Some(a) => join_loaded_fields(&a, &s.current_loaded_fields),
        });
    }
    loaded_to_field_list(&acc.unwrap_or(LoadedFields::Unknown))
}

fn loaded_to_field_list(lf: &LoadedFields) -> FieldList {
    match lf {
        LoadedFields::Unknown => FieldList::Unknown,
        LoadedFields::Full => FieldList::Full,
        LoadedFields::List(v) => FieldList::Known(v.clone()),
    }
}

// ---------------------------------------------------------------------------
// Straight-line fallback (no statement_tree). Mirrors walkFlat.
// ---------------------------------------------------------------------------

enum FlatEvent<'a> {
    Op(&'a ModelRecordOperation, u32, u32),
    Field(&'a PFieldAccess, u32, u32),
    Call(&'a PCallSite, u32, u32),
}

#[allow(clippy::too_many_arguments)]
fn walk_flat(
    pre: PerParamState,
    param: &ParamCtx,
    routine: &ModelRoutine,
    snapshot: &HashMap<String, RoutineSummary>,
    final_map: &HashMap<String, RoutineSummary>,
    upgraded_bindings: &HashMap<String, Vec<UpgradedBinding>>,
    graph: &PrimaryGraph,
    body_avail_by_id: &HashMap<String, bool>,
) -> PerParamState {
    let mut events: Vec<FlatEvent> = Vec::new();
    for op in &routine.record_operations {
        if !op_affects_param(op, param) {
            continue;
        }
        events.push(FlatEvent::Op(
            op,
            op.source_anchor.start_line,
            op.source_anchor.start_column,
        ));
    }
    for fa in &routine.field_accesses {
        if fa.record_variable_name.fold_identifier() != param.name_lc {
            continue;
        }
        events.push(FlatEvent::Field(
            fa,
            fa.source_anchor.start_line,
            fa.source_anchor.start_column,
        ));
    }
    for cs in &routine.call_sites {
        let upgraded = upgraded_bindings.get(&cs.id);
        for (i, b) in cs.argument_bindings.iter().enumerate() {
            let resolution = upgraded
                .and_then(|ub| ub.get(i))
                .map(|ub| ub.binding_resolution.as_str())
                .unwrap_or("unresolved-callee");
            if resolution != "resolved" {
                continue;
            }
            let by_id = param
                .rec_var_id
                .zip(b.source_record_variable_id.as_deref())
                .map(|(p, s)| p == s)
                .unwrap_or(false);
            let by_name = b
                .source_variable_name
                .as_deref()
                .map(|n| n.fold_identifier() == param.name_lc)
                .unwrap_or(false);
            if !by_id && !by_name {
                continue;
            }
            events.push(FlatEvent::Call(
                cs,
                cs.source_anchor.start_line,
                cs.source_anchor.start_column,
            ));
            break;
        }
    }
    events.sort_by(|a, b| {
        let (la, ca) = match a {
            FlatEvent::Op(_, l, c) | FlatEvent::Field(_, l, c) | FlatEvent::Call(_, l, c) => {
                (*l, *c)
            }
        };
        let (lb, cb) = match b {
            FlatEvent::Op(_, l, c) | FlatEvent::Field(_, l, c) | FlatEvent::Call(_, l, c) => {
                (*l, *c)
            }
        };
        la.cmp(&lb).then_with(|| ca.cmp(&cb))
    });

    let mut state = pre;
    for e in events {
        match e {
            FlatEvent::Op(op, _, _) => state = apply_op(state, op, param),
            FlatEvent::Field(fa, _, _) => state = apply_field_read(state, fa, param),
            FlatEvent::Call(cs, _, _) => {
                state = apply_call(
                    state,
                    cs,
                    param,
                    routine,
                    snapshot,
                    final_map,
                    upgraded_bindings,
                    graph,
                    body_avail_by_id,
                );
            }
        }
    }
    state
}

// ---------------------------------------------------------------------------
// Tests (T2.1: stack-overflow hardening).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::model::workspace::RoutineVariables;

    /// A throwaway anchor (positions are irrelevant to this depth-budget test).
    fn dummy_anchor() -> PAnchor {
        PAnchor {
            source_unit_id: "ws:test".into(),
            start_line: 0,
            start_column: 0,
            end_line: 0,
            end_column: 0,
            syntax_kind: "test".into(),
        }
    }

    /// A minimal `ModelRoutine` — only `statement_tree` matters for the `walk_cfg`
    /// depth-budget test; everything else is empty/defaulted (mirrors
    /// `engine::l5::test_support::routine`, which is private to `l5`).
    fn minimal_routine(statement_tree: Option<PCFNNode>) -> ModelRoutine {
        ModelRoutine {
            id: "r".to_string(),
            stable_routine_id: "stable::r".to_string(),
            object_id: "app/Codeunit/1".to_string(),
            object_type: "Codeunit".to_string(),
            name: "r".to_string(),
            kind: "procedure".to_string(),
            attributes_parsed: Vec::new(),
            app_guid: "app".to_string(),
            object_number: 1,
            normalized_signature_hash: String::new(),
            body_available: true,
            parse_incomplete: false,
            record_variables: Vec::new(),
            record_operations: Vec::new(),
            field_accesses: Vec::new(),
            implicit_field_accesses: Vec::new(),
            variables: RoutineVariables::default(),
            parameters: Vec::new(),
            access: Default::default(),
            return_type: None,
            call_sites: Vec::new(),
            operation_sites: Vec::new(),
            statement_tree: statement_tree.map(std::sync::Arc::new),
            loops: Vec::new(),
            file: None,
            site_exprs: Default::default(),
            source_anchor: dummy_anchor(),
            declaration_start_line: 0,
            identifier_references: Vec::new(),
            unreachable_statements: Vec::new(),
            has_branching: false,
            var_assignments: Vec::new(),
            condition_references: Vec::new(),
            enclosing_member: None,
            member_detail: None,
            originating_object: None,
            enclosing_member_range: None,
            entry_temp_guard_receiver: None,
            table_event_exits: Default::default(),
            varying_line: None,
            declarations_vary: false,
            object_copy: 0,
            names_vary: None,
            recordref_bindings: Vec::new(),
            field_ref_operations: Vec::new(),
            rules: None,
            rule_drafts: None,
            card_text: None,
            site_guards: None,
            loop_row_work: Box::default(),
            names_opaque: false,
        }
    }

    /// A synthetic `if` CFN node with no condition/op/callsite content — just
    /// enough structure to recurse. `child` becomes its (sole) `then` branch.
    fn if_node(child: Option<PCFNNode>) -> PCFNNode {
        PCFNNode {
            kind: "if".to_string(),
            operation_id: None,
            callsite_id: None,
            condition_guard: None,
            condition_leaves: None,
            children: child.map(|c| vec![c]),
            else_children: None,
            rare: None,
            source_range: None,
            flow: None,
        }
    }

    fn deeply_nested_if_chain(depth: usize) -> PCFNNode {
        let mut node = if_node(None);
        for _ in 0..depth {
            node = if_node(Some(node));
        }
        node
    }

    const SMALL_STACK: usize = 1024 * 1024;

    #[test]
    fn deeply_nested_if_chain_degrades_instead_of_overflowing_small_stack() {
        // T2.1 red fixture: `walk_cfg` recurses once per nested `if`. Without
        // MAX_CFG_WALK_DEPTH this overflows ANY finite native stack. Run on a
        // thread sized to the LSP's real main-thread stack on Windows (~1 MiB
        // — see `al_sem::big_stack`'s doc) so a regression
        // reproduces the actual crash this hardens against.
        // 2,000, not 50k: `PCFNNode.children: Option<Vec<PCFNNode>>` has
        // auto-generated recursive Drop glue, so an extremely deep chain would
        // overflow on DROP alone (on ANY stack) regardless of `walk_cfg`'s own
        // budget — 2,000 is still a wide multiple of any plausible depth cap
        // (proving the budget engages well before the fixture's true depth)
        // while staying safely within normal Drop recursion limits.
        let tree = deeply_nested_if_chain(2_000);
        let routine = minimal_routine(Some(tree));
        let snapshot: HashMap<String, RoutineSummary> = HashMap::new();
        let final_map: HashMap<String, RoutineSummary> = HashMap::new();
        let upgraded_bindings: HashMap<String, Vec<UpgradedBinding>> = HashMap::new();
        let graph = PrimaryGraph {
            nodes: Vec::new(),
            edges_by_from: HashMap::new(),
            edges_from_order: Vec::new(),
            uncertainty_edges: Vec::new(),
            collided_site_callee: HashMap::new(),
        };
        let body_avail_by_id: HashMap<String, bool> = HashMap::new();
        let indexes = build_indexes(&routine);

        // Scoped thread (not `Builder::spawn`): the deeply-nested `PCFNNode` chain
        // must be BUILT and DROPPED on this (outer) thread's normal stack.
        // `PCFNNode.children: Option<Vec<PCFNNode>>` is a genuinely recursive
        // structure — its auto-generated Drop glue recurses once per nesting
        // level exactly like `walk_cfg` does, so moving ownership into the
        // small-stack thread would overflow on DROP even with a correct
        // depth budget, testing the wrong thing. Borrowing `&routine` instead
        // keeps ownership (and therefore the eventual drop) on this thread.
        let _facts = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(SMALL_STACK)
                .spawn_scoped(scope, || {
                    walk_param(
                        &routine,
                        "rec",
                        None,
                        &snapshot,
                        &final_map,
                        &upgraded_bindings,
                        &graph,
                        &body_avail_by_id,
                        &indexes,
                        None,
                    )
                })
                .expect("spawn small-stack worker")
                .join()
                .expect("walk_cfg must not crash the thread")
        });
        // No panic/abort is the assertion itself; the facts are uninteresting
        // for pathological input (everything degrades to Unknown/saturated).
    }

    /// ENG-14 (§4.2 D, A6): a body with no control tree is untrusted (the assembly
    /// drops the tree of a parse-incomplete routine or one with a statement the
    /// lowerer could not lower). The straight-line fallback would claim `dirty_at_exit:
    /// No` for it; every path fact is Unknown instead. Precondition stated by hand:
    /// `body_available` and no tree. Break: drop the early return in `walk_param`
    /// (the facts come from `walk_flat`: `No`).
    #[test]
    fn an_untrusted_body_claims_no_path_fact() {
        let routine = minimal_routine(None);
        assert!(routine.body_available && routine.statement_tree.is_none());
        let graph = PrimaryGraph {
            nodes: Vec::new(),
            edges_by_from: HashMap::new(),
            edges_from_order: Vec::new(),
            uncertainty_edges: Vec::new(),
            collided_site_callee: HashMap::new(),
        };
        let facts = walk_param(
            &routine,
            "rec",
            None,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            &graph,
            &HashMap::new(),
            &build_indexes(&routine),
            None,
        );
        assert_eq!(facts.dirty_at_exit, EffectPresence::Unknown);
        assert_eq!(facts.requires_loaded_at_entry, EffectPresence::Unknown);
        assert_eq!(facts.mutates_before_load, EffectPresence::Unknown);
    }

    /// The record-parameter facts of each routine named in `names`, from production assembly.
    fn walked(src: &str, names: &[&str]) -> Vec<PathAwareFacts> {
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("B4.al".to_string(), src.to_string())],
            "e8000000-0000-4000-8000-000000000084",
        );
        let graph = PrimaryGraph {
            nodes: Vec::new(),
            edges_by_from: HashMap::new(),
            edges_from_order: Vec::new(),
            uncertainty_edges: Vec::new(),
            collided_site_callee: HashMap::new(),
        };
        names
            .iter()
            .map(|name| {
                let r = m
                    .workspace
                    .routines
                    .iter()
                    .find(|r| r.name == *name)
                    .unwrap_or_else(|| panic!("a routine {name}"));
                walk_param(
                    r,
                    "rec",
                    None,
                    &HashMap::new(),
                    &HashMap::new(),
                    &HashMap::new(),
                    &graph,
                    &HashMap::new(),
                    &build_indexes(r),
                    None,
                )
            })
            .collect()
    }

    /// ENG-80 B4 (spec §4.1): `Get; Validate; Error(ErrInfo); Modify` on a record parameter. The
    /// `Error` may go on (a collectible error under `ErrorBehavior::Collect`), so the routine may
    /// leave with the record modified and not written: `dirty_at_exit` Yes, from the raise's own
    /// exit state. Break: build the unproven `Error` as a plain call (no may-raise node), and the
    /// only exit is after `Modify`: `No`. A certain raise (`Error('x')`) keeps its state too.
    #[test]
    fn eng80_b4_a_may_raise_error_keeps_its_exit_state() {
        let src = r#"table 50390 "Eng80 B4 T"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
}

codeunit 50390 "Eng80 B4"
{
    procedure Unproven(var Rec: Record "Eng80 B4 T")
    var
        EI: ErrorInfo;
    begin
        Rec.Get('1');
        Rec.Validate(Name, 'x');
        Error(EI);
        Rec.Modify();
    end;

    procedure Proven(var Rec: Record "Eng80 B4 T")
    begin
        Rec.Get('1');
        Rec.Validate(Name, 'x');
        Error('x');
        Rec.Modify();
    end;
}
"#;
        let f = walked(src, &["Unproven", "Proven"]);
        assert_eq!(f[0].dirty_at_exit, EffectPresence::Yes, "Unproven");
        assert_eq!(f[1].dirty_at_exit, EffectPresence::Yes, "Proven");
    }

    /// ENG-1078: the header of a `for`/`foreach` runs once, before the first pass, so its `Find`
    /// does not load over what the body changes: the record leaves changed and not written. A
    /// `while` condition runs after every pass and loads over it. Break: `each_pass` for every
    /// kind.
    #[test]
    fn a_for_header_does_not_load_over_what_its_body_changes() {
        let src = r#"table 50391 "Loop Head T"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
}

codeunit 50391 "Loop Head"
{
    procedure ForTo(var Rec: Record "Loop Head T")
    var
        I: Integer;
    begin
        for I := 1 to Num(Rec.Find()) do
            Rec.Validate(Name, 'x');
    end;

    procedure ForeachIn(var Rec: Record "Loop Head T")
    var
        T: Text;
    begin
        foreach T in Texts(Rec.Find()) do
            Rec.Validate(Name, 'x');
    end;

    procedure WhileDo(var Rec: Record "Loop Head T")
    begin
        while Num(Rec.Find()) < 3 do
            Rec.Validate(Name, 'x');
    end;

    local procedure Num(Done: Boolean): Integer
    begin
    end;

    local procedure Texts(Done: Boolean): List of [Text]
    begin
    end;
}
"#;
        let f = walked(src, &["ForTo", "ForeachIn", "WhileDo"]);
        assert_ne!(f[0].dirty_at_exit, EffectPresence::No, "ForTo");
        assert_ne!(f[1].dirty_at_exit, EffectPresence::No, "ForeachIn");
        assert_eq!(f[2].dirty_at_exit, EffectPresence::No, "WhileDo");
    }

    /// ENG-80 (spec §4.1): the may-raise nodes after an unproven `Error` take a zero-width range
    /// at the call's end. The containment test is inclusive, so without the explicit skip a field
    /// access starting exactly there would be claimed by the may-raise branch and taken from the
    /// enclosing block. Hand-stated (no valid source puts an access at a call's end): a block
    /// holding only the may-raise `case`, and one access at that point. Break: drop the empty-range
    /// skip in `collect_field_accesses_in_block`.
    #[test]
    fn eng80_zero_width_may_raise_nodes_hold_no_field_access() {
        let node = |kind: &str, range, children| {
            let mut n = crate::program::body::ir_walk::cfn_node(kind);
            n.source_range = range;
            n.children = children;
            n
        };
        let at = Some((2, 10, 2, 10));
        let inner = node("block", at, Some(vec![node("error", None, None)]));
        let raise = node(
            "case",
            at,
            Some(vec![node("case-branch", at, Some(vec![inner.clone()]))]),
        );
        let block = node("block", Some((1, 0, 3, 0)), Some(vec![raise]));
        let mut r = minimal_routine(Some(block.clone()));
        r.field_accesses = vec![PFieldAccess {
            record_variable_name: "Rec".to_string(),
            field_name: "Name".to_string(),
            source_anchor: PAnchor {
                start_line: 2,
                start_column: 10,
                end_line: 2,
                end_column: 14,
                ..dummy_anchor()
            },
            access: Default::default(),
            raises: None,
        }];
        let idx = build_indexes(&r);
        let param = ParamCtx {
            name_lc: "rec",
            rec_var_id: None,
        };
        let outer = collect_field_accesses_in_block(
            &block,
            block.children.as_deref().unwrap(),
            &param,
            &idx,
        );
        assert_eq!(outer.len(), 1, "the access stays with the enclosing block");
        assert!(
            collect_field_accesses_in_block(
                &inner,
                inner.children.as_deref().unwrap(),
                &param,
                &idx
            )
            .is_empty(),
            "the zero-width block claims no access"
        );
    }
}
