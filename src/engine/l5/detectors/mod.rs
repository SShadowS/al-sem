//! The ported L5 detectors. Each module ports one al-sem detector; the registered
//! list grows as each wave lands. Currently: d4 (R4-0), d5/d10/d11/d18/d21/d36 (R4-A),
//! d22/d33 (R4-B), d7/d12/d38 (R4-C), d8/d9/d34/d35 (R4-D), d32 (reverse-call-graph wave),
//! d50 (R4-H checked-run-implicit-commit), d52/d54/d55/d56/d57/d58/d59/d60
//! (BCQuality wave, bulk-write-param-no-temp-guard /
//! publish-in-tryfunction-cone / event-publish-in-loop /
//! clone-before-write-in-loop / singleinstance-growing-state /
//! query-filter-after-open / integrationevent-var-boolean-guard /
//! upgrade-loop-should-be-datatransfer), d61/d62/d63/d64 (BCQuality wave, OPT-IN,
//! ishandled-bypasses-critical-write / telemetry-before-success /
//! html-concat-injection / api-page-write-surface), d65 (intent evidence,
//! OPT-IN, guard-bypass), d68/d69 (ENG-719, OPT-IN, existence-check-reads-row /
//! findfirst-before-next-loop), d70 (ENG-718, OPT-IN, hard-coded-object-id), d66
//! (ENG-741, OPT-IN, hard-coded-related-value).

pub mod d1;
pub mod d10;
pub mod d11;
pub mod d12;
pub mod d13;
pub mod d14;
pub mod d16;
pub mod d17;
pub mod d18;
pub mod d19;
pub mod d2;
pub mod d20;
pub mod d21;
pub mod d22;
pub mod d29;
pub mod d3;
pub mod d32;
pub mod d33;
pub mod d34;
pub mod d35;
pub mod d36;
pub mod d37;
pub mod d38;
pub mod d39;
mod d39_persist;
pub mod d4;
pub mod d40;
pub mod d41;
pub mod d42;
pub mod d43;
pub mod d44;
pub mod d45;
pub mod d46;
pub mod d47;
pub mod d48;
pub mod d49;
pub mod d5;
pub mod d50;
pub mod d51;
pub mod d52;
pub mod d54;
pub mod d55;
pub mod d56;
pub mod d57;
pub mod d58;
pub mod d59;
pub mod d60;
pub mod d61;
pub mod d62;
pub mod d63;
pub mod d64;
pub mod d65;
pub mod d66;
pub mod d68;
pub mod d69;
pub mod d7;
pub mod d70;
pub mod d8;
pub mod d9;
pub(crate) mod may_load;
pub(crate) mod record_loaded;
mod validate_writes;

use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use crate::engine::l4::field_touches::field_key;
use crate::engine::l5::detector_context::{DetectorContext, SiteEdge};
use crate::engine::l5::finding::{LooseSubject, SourceAnchor};
use crate::engine::l5::registry::{Concern, Detector, substrate};
use crate::program::body::features::{
    FlowFact, NAMESPACE_END, PAnchor, PCFNNode, PCallArgumentBinding, PCallSite, PCallee,
    PExpressionInfo, PathHint, namespaced_key,
};
use crate::program::model::calls::CallTarget;
use crate::program::model::symbol_table::SymbolTable;
use crate::program::model::workspace::{
    Model, ModelEntities, ModelObject, ModelRecordOperation, ModelRecordVariable, ModelRoutine,
    ModelTable, VarScope,
};

/// `beforeAnchor(a, b)` — true iff `a` is strictly before `b` by source position.
/// Port of al-sem `src/engine/source-anchor.ts:beforeAnchor`.
/// Strict less-than: same position is NOT "before".
pub(crate) fn before_anchor(a: &PAnchor, b: &PAnchor) -> bool {
    if a.start_line != b.start_line {
        return a.start_line < b.start_line;
    }
    a.start_column < b.start_column
}

/// One step down the `statement_tree` toward a leaf: the parent node, its kind,
/// the arm taken (0 = condition / plain sequence, 1 = `if` then or first `case`
/// branch, 2 = `if` else or second `case` branch, ...) and the child index.
type ArmStep<'a> = (*const PCFNNode, &'a str, usize, usize);

/// The steps from `node` down to the op/call leaf with id `target`.
fn arm_path<'a>(node: &'a PCFNNode, target: &str, path: &mut Vec<ArmStep<'a>>) -> bool {
    if node.operation_id.as_deref() == Some(target) || node.callsite_id.as_deref() == Some(target) {
        return true;
    }
    let kind = node.kind.as_str();
    let lists = [
        (node.condition_leaves.as_deref(), false),
        (node.children.as_deref(), true),
        (node.else_children.as_deref(), false),
    ];
    for (li, (list, is_children)) in lists.into_iter().enumerate() {
        for (ci, child) in list.into_iter().flatten().enumerate() {
            let arm = match (kind, li, is_children) {
                ("if", 1, _) => 1,
                ("if", 2, _) => 2,
                ("case", _, true) => ci + 1,
                _ => 0,
            };
            path.push((node as *const PCFNNode, kind, arm, ci + li * 100_000));
            if arm_path(child, target, path) {
                return true;
            }
            path.pop();
        }
    }
    false
}

/// True when the leaves `a` and `b` (op or call-site ids) sit in different arms of
/// the same `if` / `case`, with no loop around that branch: on any one run of
/// the routine at most one of them executes, so `b` can never follow `a`.
/// Unknown leaves (no tree, id not found) are not exclusive.
pub(crate) fn branch_exclusive(tree: Option<&PCFNNode>, a: &str, b: &str) -> bool {
    let Some(tree) = tree else {
        return false;
    };
    let (mut pa, mut pb) = (Vec::new(), Vec::new());
    if !arm_path(tree, a, &mut pa) || !arm_path(tree, b, &mut pb) {
        return false;
    }
    let mut in_loop = false;
    for (sa, sb) in pa.iter().zip(&pb) {
        if sa.0 != sb.0 {
            return false;
        }
        if sa.2 != sb.2 {
            return !in_loop && sa.2 != 0 && sb.2 != 0 && matches!(sa.1, "if" | "case");
        }
        if sa.3 != sb.3 {
            return false;
        }
        in_loop |= matches!(sa.1, "while" | "for" | "foreach" | "repeat");
    }
    false
}

/// A point in a routine where a record variable is put in a loaded state.
pub(crate) struct LoadPoint<'a> {
    pub anchor: &'a PAnchor,
    pub record_variable_id: Option<&'a str>,
    /// The op id or call-site id: its leaf in the routine's `statement_tree`.
    pub node_id: &'a str,
    /// `false` (ENG-906): a call that may take the variable `var` and load it, the engine cannot tell.
    /// Such a point may take a claim away, never carry one: [`load_point_after`], which
    /// keeps findings, skips it.
    pub proven: bool,
}

impl LoadPoint<'_> {
    /// Same variable as a binding source: by id when both sides carry one; the
    /// name already matched through the bucket key.
    pub fn is_variable(&self, source_id: Option<&str>) -> bool {
        match (source_id, self.record_variable_id) {
            (Some(sid), Some(oid)) => oid == sid,
            _ => true,
        }
    }
}

/// Whether the resolver classified the call as a platform method. Its answer also holds for
/// dependency code whose edges the model does not keep.
pub(crate) fn is_platform_call(ctx: &DetectorContext, cs: &PCallSite) -> bool {
    ctx.site_edges.calls().platform_sites.contains(&cs.id)
}

/// The variable an argument's text spells, as [`field_key`] gives it: `g` for `this.G`, `"G"`,
/// `(G)` and `G[1]`. Any other text gives a key that is no variable's.
fn argument_variable(text: &str) -> String {
    let text = crate::record_ops::receiver_key_text(text);
    let mut quoted = false;
    let index = text.find(|c: char| {
        quoted ^= c == '"';
        c == '[' && !quoted
    });
    field_key(&text[..index.unwrap_or(text.len())])
}

/// Every point in `routine` where a record variable becomes loaded, keyed by the
/// lowercased variable name: its own load / init / copy-into ops (their L4 roles,
/// `record_state::l4_role`), and every call that hands the variable `var` to a
/// helper whose parameter role [`puts_in_loaded_state`]. The role fact is composed
/// through var-to-var forwarding by L4, so a helper two levels down counts too.
/// One definition of "loaded", shared by d39 (dirt reset after a call) and d40
/// (loaded before a call).
///
/// ENG-906: a call that may take the variable `var` gives a point that is not
/// [`LoadPoint::proven`] when the engine cannot tell whether it loads it: the model does not
/// keep the caller's edges ([`SiteEdge::NotKept`]), the call has no target and is no platform
/// method (every call into a dependency under `--single-app`), it may run one of several
/// procedures (an interface), the callee has no body, was read only in part or assigns the
/// parameter as a whole (`R := Cached`), or its role is itself `Unknown` (it hands the record on
/// to a callee without a body). So does an argument that spells the variable another way
/// ([`argument_variable`]): its binding names none. A callee that hands the record on to a call
/// with no target has the role `No`, which is wrong: L4 skips such a call (ENG-967).
///
/// [`puts_in_loaded_state`]: crate::engine::l4::summary::RecordRoleSummary::puts_in_loaded_state
pub(crate) fn record_load_points<'a>(
    routine: &'a ModelRoutine,
    ctx: &DetectorContext,
) -> HashMap<String, Vec<LoadPoint<'a>>> {
    let mut out: HashMap<String, Vec<LoadPoint<'a>>> = HashMap::new();
    for op in &routine.record_operations {
        if !matches!(
            crate::engine::record_state::l4_role(&op.op),
            "loadsFromDb" | "initialises" | "copiesInto"
        ) {
            continue;
        }
        // The op's name keeps its quotes, a binding's has none.
        out.entry(field_key(&op.record_variable_name))
            .or_default()
            .push(LoadPoint {
                anchor: &op.source_anchor,
                node_id: &op.id,
                record_variable_id: op.record_variable_id.as_deref(),
                proven: true,
            });
    }
    for cs in &routine.call_sites {
        if is_platform_call(ctx, cs) {
            continue;
        }
        let to = ctx.site_edges.get(routine, cs).edge();
        let to = to.and_then(|e| match &e.target {
            CallTarget::One(to) => Some(to.as_str()),
            // `SiteEdges` holds edges with one target only.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        });
        let roles = to.and_then(|to| ctx.parameter_roles_by_routine.get(to));
        let callee = to.and_then(|to| ctx.routine_by_id.get(to));
        let upgraded = ctx.upgraded_bindings_by_callsite().get(&cs.id);
        for (i, b) in cs.argument_bindings.iter().enumerate() {
            // In a routine with a `with` no name is known: its readers ask `names_opaque`.
            let spelled = || {
                let text = cs.argument_texts.get(b.parameter_index as usize)?;
                let name = argument_variable(text);
                // `this.G` is the object's `G`, not a parameter or local of that name.
                let of_object = text
                    .trim_start_matches(['(', ' '])
                    .get(..5)
                    .is_some_and(|t| t.eq_fold_identifier("this."));
                let hidden = of_object
                    && routine.record_variables.iter().any(|v| {
                        v.scope != Some(VarScope::Global)
                            && !v.is_implicit_rec
                            && v.name.eq_fold_identifier(&name)
                    });
                (!routine.names_opaque && !hidden).then_some(name)
            };
            let Some(name) = b.source_variable_name.clone().or_else(spelled) else {
                continue;
            };
            let resolved = upgraded
                .and_then(|u| u.get(i))
                .filter(|u| u.binding_resolution == "resolved")
                .map(|u| u.callee_parameter_is_var);
            // An interface call has no resolved binding, but its implementers share the
            // signature. `None`: how the callee takes the argument is not known.
            let parameter =
                callee.and_then(|c| c.parameters.iter().find(|p| p.index == b.parameter_index));
            if resolved.or(parameter.map(|p| p.is_var)) == Some(false) {
                continue;
            }
            // Without a body the role says `No` for "not seen": no answer.
            let role = roles
                .filter(|_| resolved.is_some() && callee.is_some_and(|c| c.body_available))
                .and_then(|r| r.iter().find(|r| r.parameter_index == b.parameter_index));
            let proven =
                b.source_variable_name.is_some() && role.is_some_and(|r| r.puts_in_loaded_state());
            // The role knows record operations only: not `R := Cached`, nor what the engine
            // could not read of the callee.
            let not_in_role = || {
                callee.is_some_and(|c| {
                    c.parse_incomplete
                        || c.names_opaque
                        || c.var_assignments.iter().any(|a| {
                            !a.lhs_is_member
                                && parameter.is_some_and(|p| a.lhs_name.eq_fold_identifier(&p.name))
                        })
                })
            };
            if proven
                || role.is_none_or(|r| r.load_not_known() || r.puts_in_loaded_state())
                || not_in_role()
            {
                out.entry(name).or_default().push(LoadPoint {
                    anchor: &cs.source_anchor,
                    node_id: &cs.id,
                    record_variable_id: b.source_record_variable_id.as_deref(),
                    proven,
                });
            }
        }
    }
    out
}

/// [`record_load_points`] built at most once per routine for one detector run
/// (d37, d39). Keyed by the routine's address, not its id: ids can collide.
#[derive(Default)]
pub(crate) struct LoadPointCache<'a>(
    HashMap<*const ModelRoutine, HashMap<String, Vec<LoadPoint<'a>>>>,
);

impl<'a> LoadPointCache<'a> {
    pub fn get(
        &mut self,
        routine: &'a ModelRoutine,
        ctx: &DetectorContext,
    ) -> &HashMap<String, Vec<LoadPoint<'a>>> {
        self.0
            .entry(std::ptr::from_ref(routine))
            .or_insert_with(|| record_load_points(routine, ctx))
    }
}

/// Is record variable `var_lc` (lowercased; `var_id` narrows by id when both
/// sides carry one) put in a loaded state after `anchor`, the node `node_id`,
/// in source order? A point in the other arm of a branch holding the node
/// ([`branch_exclusive`]) does not count. The one "reset after" check of d39
/// (dirt reset after a call) and d37 (#299, receiver reset after a `Validate`).
/// Only a proven point counts: here a load keeps a finding (ENG-906).
/// Limit: source order, so a reload earlier in a loop body that runs again
/// after the node is not seen.
pub(crate) fn load_point_after(
    points: &HashMap<String, Vec<LoadPoint<'_>>>,
    tree: Option<&PCFNNode>,
    var_lc: &str,
    var_id: Option<&str>,
    anchor: &PAnchor,
    node_id: &str,
) -> bool {
    points.get(var_lc).is_some_and(|pts| {
        pts.iter().any(|p| {
            p.proven
                && before_anchor(anchor, p.anchor)
                && p.is_variable(var_id)
                && !branch_exclusive(tree, node_id, p.node_id)
        })
    })
}

/// A set of abstract path states (a bitset) for [`walk_paths`].
pub(crate) type PathStates = u8;

/// One question asked of every path through a routine's `statement_tree`
/// (#343). The walk carries a set of states along each path; the question
/// says how a leaf changes them and what an exit with them means.
pub(crate) trait PathQuestion {
    /// An `op` / `call` / `error` leaf, after its argument leaves.
    fn leaf(&mut self, leaf: &PCFNNode, s: PathStates) -> PathStates;
    /// An assignment statement, after the calls in its two sides (ENG-727).
    fn assign(&mut self, _statement: &PCFNNode, s: PathStates) -> PathStates {
        s
    }
    /// Entry to an `if` arm that runs only when call `cs_id` returned `value`.
    fn arm(&mut self, _cs_id: &str, _value: bool, s: PathStates) -> PathStates {
        s
    }
    /// A routine exit: an `exit` (with its literal Boolean value, if any) or
    /// the end of the body (`None`).
    fn exit(&mut self, value: Option<bool>, s: PathStates);
    /// A node the walk cannot see through (`try`, a stray `break`, too deep).
    fn opaque(&mut self);
}

/// Walks every path of `tree` from its entry with the states `init`, and
/// reports the end of the body as an exit. An `error` leaf ends its path with
/// no exit. A loop runs to a fixpoint (its body may run zero or more times;
/// `repeat` at least once); a `while` condition runs on every pass, a `for` /
/// `foreach` header once before the loop; `break` joins the loop's exit,
/// `continue` its head. A leaf from one alternative of a ternary
/// ([`PathHint::MayRun`]) may or may not run. Fails closed: `try`, an
/// `asserterror` statement (its error is caught, the path goes on), a stray
/// `break` / `continue` and a tree deeper than [`MAX_PATH_DEPTH`] call
/// [`PathQuestion::opaque`].
pub(crate) fn walk_paths(tree: &PCFNNode, init: PathStates, q: &mut dyn PathQuestion) {
    let mut loops = Vec::new();
    let end = walk_path_node(tree, init, q, &mut loops, 0);
    if end != 0 {
        q.exit(None, end);
    }
}

const MAX_PATH_DEPTH: usize = 256;

/// Per enclosing loop: the states seen at a `break` and at a `continue`.
type LoopJoins = Vec<(PathStates, PathStates)>;

fn walk_path_list(
    list: Option<&[PCFNNode]>,
    mut s: PathStates,
    q: &mut dyn PathQuestion,
    loops: &mut LoopJoins,
    depth: usize,
) -> PathStates {
    for c in list.into_iter().flatten() {
        s = walk_path_node(c, s, q, loops, depth + 1);
    }
    s
}

fn walk_path_node(
    n: &PCFNNode,
    s: PathStates,
    q: &mut dyn PathQuestion,
    loops: &mut LoopJoins,
    depth: usize,
) -> PathStates {
    if s == 0 {
        return 0;
    }
    if depth > MAX_PATH_DEPTH {
        q.opaque();
        return s;
    }
    match n.path_hint() {
        Some(PathHint::MayRun) => s | walk_path_kind(n, s, q, loops, depth),
        Some(PathHint::AssertError) => {
            q.opaque();
            s
        }
        _ => walk_path_kind(n, s, q, loops, depth),
    }
}

fn walk_path_kind(
    n: &PCFNNode,
    s: PathStates,
    q: &mut dyn PathQuestion,
    loops: &mut LoopJoins,
    depth: usize,
) -> PathStates {
    let leaves = n.condition_leaves.as_deref();
    let kids = n.children.as_deref();
    match n.kind.as_str() {
        "op" | "call" | "error" => {
            let s = walk_path_list(leaves, s, q, loops, depth);
            let s = q.leaf(n, s);
            if n.kind == "error" { 0 } else { s }
        }
        "if" => {
            let s = walk_path_list(leaves, s, q, loops, depth);
            let cond_call = match n.path_hint() {
                Some(PathHint::CondCall { negated }) => leaves
                    .and_then(|l| l.last())
                    .and_then(|l| l.callsite_id.as_deref())
                    .map(|cs| (cs, negated)),
                _ => None,
            };
            let (then_in, else_in) = match cond_call {
                Some((cs, negated)) => (q.arm(cs, !negated, s), q.arm(cs, negated, s)),
                None => (s, s),
            };
            let t = walk_path_list(kids, then_in, q, loops, depth);
            let e = match n.else_children.as_deref() {
                Some(e) => walk_path_list(Some(e), else_in, q, loops, depth),
                None => else_in,
            };
            t | e
        }
        "case" => {
            let s = walk_path_list(leaves, s, q, loops, depth);
            let (mut out, mut has_else) = (0, false);
            for br in kids.into_iter().flatten() {
                has_else |= br.is_case_else();
                out |= walk_path_node(br, s, q, loops, depth + 1);
            }
            if has_else { out } else { out | s }
        }
        "while" | "for" | "foreach" => {
            // A `for` / `foreach` header runs once; a `while` condition every pass.
            let once = n.kind != "while";
            let mut head = if once {
                walk_path_list(leaves, s, q, loops, depth)
            } else {
                s
            };
            loop {
                let c = if once {
                    head
                } else {
                    walk_path_list(leaves, head, q, loops, depth)
                };
                loops.push((0, 0));
                let b = walk_path_list(kids, c, q, loops, depth);
                let (brk, cont) = loops.pop().unwrap_or_default();
                let next = head | b | cont;
                if next == head {
                    return c | brk;
                }
                head = next;
            }
        }
        "repeat" => {
            let mut head = s;
            loop {
                loops.push((0, 0));
                let b = walk_path_list(kids, head, q, loops, depth);
                let (brk, cont) = loops.pop().unwrap_or_default();
                let c = walk_path_list(leaves, b | cont, q, loops, depth);
                let next = head | c;
                if next == head {
                    return c | brk;
                }
                head = next;
            }
        }
        "exit" => {
            let s = walk_path_list(leaves, s, q, loops, depth);
            if s != 0 {
                let value = match n.path_hint() {
                    Some(PathHint::Exit(v)) => Some(v),
                    _ => None,
                };
                q.exit(value, s);
            }
            0
        }
        "break" | "continue" => {
            match loops.last_mut() {
                Some(l) if n.kind == "break" => l.0 |= s,
                Some(l) => l.1 |= s,
                None => q.opaque(),
            }
            0
        }
        "try" => {
            q.opaque();
            s
        }
        // block, other, case-branch, and any kind not named above.
        _ => {
            let s = walk_path_list(leaves, s, q, loops, depth);
            if matches!(n.flow.as_deref(), Some(FlowFact::Assign { .. })) {
                return q.assign(n, s);
            }
            walk_path_list(kids, s, q, loops, depth)
        }
    }
}

/// Whether every caller of `routine` is visible, so a detector that hands a
/// finding up to the callers ("the owner decides") will actually judge them:
/// either the routine has a resolved workspace caller, or it cannot be called
/// from outside (`local`; `internal` when its app gives no other app internal
/// access and no interface can dispatch to it — the same facts d14 uses). A
/// public routine with no workspace caller has its owner outside the workspace,
/// so the finding must stay on the routine itself. So must one an expression
/// outside a routine may call (ENG-312): no detector judges that caller.
pub(crate) fn owner_is_judged(
    routine: &ModelRoutine,
    resolved: &Model,
    ctx: &DetectorContext,
    implements_member: &impl Fn(Option<&ModelObject>, &ModelRoutine) -> IfaceMember,
) -> bool {
    if resolved.may_have_unseen_caller(routine) {
        return false;
    }
    let access = routine.widest_access();
    let closed = access == Some("local")
        || (access == Some("internal")
            && !ctx.internal_reachable_externally(routine)
            && internal_interface_member(routine, ctx, implements_member) == IfaceMember::No);
    closed
        || !crate::engine::l5::reverse_call_graph::callers_of(&ctx.reverse_call_graph, &routine.id)
            .is_empty()
}

/// ENG-753: whether an app holding an interface may call this `internal`
/// routine through it, with no edge in this program. A `local` routine is never
/// an interface member.
pub(crate) fn internal_interface_member(
    r: &ModelRoutine,
    ctx: &DetectorContext,
    implements_member: &impl Fn(Option<&ModelObject>, &ModelRoutine) -> IfaceMember,
) -> IfaceMember {
    if r.widest_access() == Some("internal") {
        implements_member(ctx.declaring.of(r), r)
    } else {
        IfaceMember::No
    }
}

/// ENG-151: whether a routine implements an interface member: its object
/// implements an interface that is, or extends (transitively, ENG-142's
/// `interface_bases`), one declaring a member of the routine's name (the
/// model keeps no arity for a source interface's members: ENG-768). alc makes an
/// implementer keep the member's signature (AL0582 when a
/// member is missing). Read by d19 (an implementer's unused parameters are not
/// the author's to drop) and d14 (ENG-753: another app holding the interface may
/// call it). The test does not read the routine's kind or access: each caller
/// does.
/// An interface not in the model leaves its members unknown
/// ([`IfaceMember::Unknown`]); the caller skips only a method that could be a
/// member then (review, sol: not a `local` one). Interfaces are matched by
/// name, as the model's `implements_interfaces` lists them, unescaped as the
/// object names are (`"I""Foo"` names `I"Foo`). The routine's object is the
/// copy that DECLARES it (`DeclaringObjects::of`), so whole-object `#if` arms
/// do not borrow each other's `implements` (review, sol).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IfaceMember {
    /// An interface the object implements (or one of its bases) declares it.
    Member,
    /// None declares it, but one of them is not in the model.
    Unknown,
    /// None declares it, and all of them are in the model (or none at all).
    No,
}

pub(crate) fn interface_member_test(
    ws: &ModelEntities,
) -> impl Fn(Option<&ModelObject>, &ModelRoutine) -> IfaceMember + '_ {
    interface_member_among(ws, |_| true)
}

/// [`interface_member_test`], where only the members of the interfaces `counts` names make a
/// [`IfaceMember::Member`]. Two interfaces of one name are not told apart: one of them is enough.
fn interface_member_among(
    ws: &ModelEntities,
    counts: impl Fn(&ModelObject) -> bool,
) -> impl Fn(Option<&ModelObject>, &ModelRoutine) -> IfaceMember + '_ {
    // Object, member and routine names are logical already; `implements` and
    // `extends` entries are reference text as written (quoted, escaped), so
    // only they are unquoted and unescaped (review, Fable: unescaping a
    // logical `A""B` twice lost the match).
    let fold = |s: &str| al_syntax::fold_identifier(s);
    let fold_ref = |s: &str| {
        al_syntax::fold_identifier(&crate::program::body::scope::unescape_al_identifier(
            s.trim().trim_matches('"'),
        ))
    };
    let objects: HashMap<&str, &ModelObject> =
        ws.objects.iter().map(|o| (o.id.as_str(), o)).collect();
    let mut bases: HashMap<String, Vec<String>> = HashMap::new();
    let mut counted: HashSet<String> = HashSet::new();
    for o in ws.objects.iter().filter(|o| o.object_type == "Interface") {
        if counts(o) {
            counted.insert(fold(&o.name));
        }
        bases
            .entry(fold(&o.name))
            .or_default()
            .extend(o.interface_bases.iter().map(|b| fold_ref(b)));
    }
    // A source interface's members are `interface_members`, ALL of them: not
    // `declaration_only_routines`, which the cross-app model cuts to the demanded
    // population, and a dependency interface's bodyless members are never
    // demanded (ENG-151's CDO measurement: System Application's "Email
    // Connector" read as memberless). A symbol-only interface has its members as
    // routines. Names only: a same-named method of another arity (an overload)
    // is skipped too, the safe side.
    let mut members: HashMap<String, HashSet<String>> = HashMap::new();
    for o in ws.objects.iter().filter(|o| o.object_type == "Interface") {
        members
            .entry(fold(&o.name))
            .or_default()
            .extend(o.interface_members.iter().map(|m| fold(m)));
    }
    for r in &ws.routines {
        if let Some(o) = objects.get(r.object_id.as_str())
            && o.object_type == "Interface"
        {
            members
                .entry(fold(&o.name))
                .or_default()
                .insert(fold(&r.name));
        }
    }
    move |object: Option<&ModelObject>, r: &ModelRoutine| {
        let Some(impls) = object.and_then(|o| o.implements_interfaces.as_ref()) else {
            return IfaceMember::No;
        };
        let key = fold(&r.name);
        let mut unknown = false;
        let mut seen: HashSet<String> = HashSet::new();
        let mut stack: Vec<String> = impls.iter().map(|i| fold_ref(i)).collect();
        while let Some(i) = stack.pop() {
            if !seen.insert(i.clone()) {
                continue;
            }
            let Some(more) = bases.get(&i) else {
                unknown = true; // not in the model: its members are unknown
                continue;
            };
            if counted.contains(&i) && members.get(&i).is_some_and(|m| m.contains(&key)) {
                return IfaceMember::Member;
            }
            stack.extend(more.iter().cloned());
        }
        if unknown {
            IfaceMember::Unknown
        } else {
            IfaceMember::No
        }
    }
}

/// ENG-835: whether code in another app may run routine `r` (of declaring `object`), so a cut
/// model's missing dependency callers matter for it: any trigger (of an object or an extension,
/// field triggers, actions, `OnRun`, install and upgrade triggers), an event subscriber, a member
/// of an interface its object implements (an enum extension's value names such an object), or a
/// routine the engine cannot place (no declaring object, an interface not in the model). A
/// procedure only the workspace can name is not: no dependency names workspace code. Explain's
/// `dependency-callers-not-read` gap and impact's callers read it.
pub(crate) fn dependency_may_run_test(
    ws: &ModelEntities,
) -> impl Fn(Option<&ModelObject>, &ModelRoutine) -> bool + '_ {
    dependency_may_run_by(interface_member_test(ws))
}

/// ENG-1073: [`dependency_may_run_test`], less the members that only the workspace's own interfaces
/// (`own`) declare: a dependency is compiled before them and cannot hold one.
pub(crate) fn dependency_may_run_but_by_own_interfaces(
    ws: &ModelEntities,
    own: impl Fn(&ModelObject) -> bool,
) -> impl Fn(Option<&ModelObject>, &ModelRoutine) -> bool + '_ {
    dependency_may_run_by(interface_member_among(ws, move |o| !own(o)))
}

fn dependency_may_run_by(
    member: impl Fn(Option<&ModelObject>, &ModelRoutine) -> IfaceMember,
) -> impl Fn(Option<&ModelObject>, &ModelRoutine) -> bool {
    move |object: Option<&ModelObject>, r: &ModelRoutine| {
        r.kind == "trigger"
            || r.kind == "event-subscriber"
            || crate::program::attributes::find_attribute(&r.attributes_parsed, "EventSubscriber")
                .is_some()
            || object.is_none()
            || (r.widest_access() != Some("local") && member(object, r) != IfaceMember::No)
    }
}

/// G-12/G-15: the table's PRIMARY KEY (first key) field NAMES, lowercased.
/// The PK is always loaded regardless of `SetLoadFields`, so PK accesses never
/// need load coverage (d3) and PK entry-requirements never force a wider
/// narrow (d42). An empty/missing first key excludes nothing — when the PK
/// cannot be determined the detectors keep firing.
///
/// The set only ever EXCLUDES (a member here is one a detector stays quiet
/// about), so it holds exactly the members known to be primary-key fields:
/// each resolved member, a system field (`SystemId`) by its display name
/// included (Fable r1 on ENG-217: it was looked up among declared fields
/// only, so a key with one read as shorter). A member that did not resolve
/// (ENG-217, `ModelKey::fields` `None`) is not known to be one, so it is left
/// out and the detectors keep firing on it (sol r1). A reader that needs the
/// WHOLE key (the PK's only field) uses `ModelKey::resolved`.
pub(crate) fn primary_key_field_names_lc(table: &ModelTable) -> HashSet<String> {
    table
        .keys
        .first()
        .map(|k| {
            k.fields
                .iter()
                .flatten()
                .filter_map(|fid| table.field_name(fid).map(normalize_load_field_arg))
                .collect()
        })
        .unwrap_or_default()
}

/// Detector-audit class E (Gap-Y): the table's FLOWFIELD / FLOWFILTER field
/// NAMES, lowercased. These are NOT physical columns — `SetLoadFields` /
/// `AddLoadFields` ignore them (a FlowField is materialised by `CalcFields`,
/// not a SQL load), so a callee that reads a FlowField does NOT force a wider
/// narrow on the forwarded record (d42): adding it to `SetLoadFields` would be
/// a no-op. Used to drop FlowField/FlowFilter entries from d42's required set.
/// An unresolved table excludes nothing — the detector keeps firing.
pub(crate) fn flow_field_names_lc(table: &ModelTable) -> HashSet<String> {
    table
        .fields
        .iter()
        .filter(|f| f.field_class == "FlowField" || f.field_class == "FlowFilter")
        .map(|f| normalize_load_field_arg(&f.name))
        .collect()
}

/// Normalize a `SetLoadFields` / `AddLoadFields` field argument (or any raw
/// field-name token) for matching against field-access names: trim, strip ONE
/// pair of surrounding quotes (the L2 body walk keeps the raw `"Unit Price"`
/// argument text, while field accesses are recorded unquoted), `""` read as
/// `"`, case folded: the one field-name reading,
/// [`crate::engine::l4::field_touches::field_key`] (ENG-645, ENG-750).
/// (G-12 refinement 4; shared with d42's G-15 PK exclusion and its narrow check.)
pub(crate) fn normalize_load_field_arg(raw: &str) -> String {
    crate::engine::l4::field_touches::field_key(raw)
}

/// G-9: page triggers in which the platform has already loaded the implicit
/// `Rec` before the trigger body runs (docs/engine-gaps.md G-9).
/// G-14: extended with the field-level lookup triggers `OnLookup` /
/// `OnAssistEdit` — the platform loads `Rec` before those too, and a
/// `Validate` inside `OnLookup` is persisted by the page framework.
/// ENG-179 (sol r1): the page's record-change triggers `OnModifyRecord`,
/// `OnInsertRecord` and `OnDeleteRecord` run on the page's current record, and
/// the platform then modifies, inserts or deletes it (when they return true).
const PAGE_TRIGGERS_REC_LOADED: &[&str] = &[
    "OnValidate",
    "OnAction",
    "OnAfterGetRecord",
    "OnDrillDown",
    "OnAfterGetCurrRecord",
    "OnLookup",
    "OnAssistEdit",
    "OnModifyRecord",
    "OnInsertRecord",
    "OnDeleteRecord",
];

/// Detector-audit class B: the table-LEVEL triggers. The AL platform loads the
/// implicit `Rec` before each of these runs AND auto-persists it afterwards:
/// `OnInsert`/`OnModify`/`OnRename` end in the platform writing `Rec` to the
/// table; `OnDelete` ends in the platform deleting it (so "validate without
/// persist" is moot there). EXACT names, matched case-insensitively, only
/// meaningful for `Table`/`TableExtension` objects.
const TABLE_TRIGGERS_REC_AUTO_PERSIST: &[&str] = &["OnInsert", "OnModify", "OnDelete", "OnRename"];

/// G-9 suppression signal (exact, structural): true iff `routine` is a page
/// trigger (`OnValidate` / `OnAction` / `OnAfterGetRecord` / `OnDrillDown` /
/// `OnAfterGetCurrRecord` / `OnLookup` / `OnAssistEdit`, and since ENG-179
/// `OnModifyRecord` / `OnInsertRecord` / `OnDeleteRecord`: d3, d11, d21 and d37
/// all read this) or a table field `OnValidate` trigger or a
/// table-LEVEL `OnInsert`/`OnModify`/`OnDelete`/`OnRename` trigger
/// (detector-audit class B), AND the op's receiver is the trigger's implicit
/// current record `Rec`. In all of these the AL platform loaded `Rec` before
/// the trigger ran, so "never loaded" / "never persisted" detectors
/// (d11/d21/d37) must not fire on it (the table-level triggers also
/// auto-persist; d39's rule for who persists `Rec` is
/// [`implicit_rec_persisted_by_owner`]). When unsure (any other
/// kind / object type / trigger name / receiver) returns `false` — the
/// detectors keep firing. d11 and d37 also skip the receiver `Rec` of EVERY
/// Table / TableExtension routine (#299): see [`is_table_receiver_rec`],
/// [`table_rec_persisted_by_owner`] and [`receiver_reset_after`].
pub(crate) fn is_platform_loaded_trigger_rec(
    routine: &ModelRoutine,
    record_variable_name: &str,
) -> bool {
    // ENG-246: the implicit record by its row, never the text `Rec` (a declared `Rec` is another record).
    if !names_implicit_rec(routine, record_variable_name) {
        return false;
    }
    if routine.kind != "trigger" {
        return false;
    }
    match routine.object_type.as_str() {
        "Page" | "PageExtension" => PAGE_TRIGGERS_REC_LOADED
            .iter()
            .any(|t| routine.name.eq_fold_identifier(t)),
        // A `trigger OnValidate` in a table object is always a FIELD trigger;
        // the table-LEVEL triggers (OnInsert/OnModify/OnDelete/OnRename) run
        // with `Rec` platform-loaded too (class B).
        "Table" | "TableExtension" => {
            routine.name.eq_fold_identifier("OnValidate")
                || TABLE_TRIGGERS_REC_AUTO_PERSIST
                    .iter()
                    .any(|t| routine.name.eq_fold_identifier(t))
        }
        _ => false,
    }
}

/// ENG-246: whether `name` (a record operation's, an argument's, a receiver's) names the routine's implicit record:
/// the row of that name is the one `ir_record_variables` seeded (the model's `is_implicit_rec`). That row is `Rec`
/// unless a parameter, named return value, local or global named `Rec` shadows it; then it has a reserved name, the bare operations
/// carry that name, and `Rec` names the declared variable (alc compiles a `Rec` of any type in a table, a page or a
/// codeunit; BC 28.4 binds bare fields and record methods to the implicit record: tests/bc-probes/eng246-bare-rec).
/// A reader that means "the implicit record" asks this, never the text `Rec`.
pub(crate) fn names_implicit_rec(routine: &ModelRoutine, name: &str) -> bool {
    routine
        .record_variables
        .iter()
        .any(|rv| rv.is_implicit_rec && rv.name.eq_fold_identifier(name))
}

/// Page / pageext triggers after which a modifiable page writes `Rec` itself
/// (#272; measured on the BC 28.4 Linux sidecar through TestPage, a helper doing
/// only `Validate` on `Rec`, no `Modify`; a Windows Cronus confirmation is still
/// owed). OnBeforeValidate is by analogy with OnAfterValidate (not probed); the
/// rest were measured. Measured lost, so absent: OnAfterGetRecord. Every trigger
/// not listed here or in [`PAGE_TRIGGERS_REC_DELETED`] (OnOpenPage, ...) counts as
/// not persisting.
const PAGE_TRIGGERS_REC_PERSISTED: &[&str] = &[
    "OnAction",
    "OnValidate",
    "OnLookup",
    "OnAssistEdit",
    "OnDrillDown",
    "OnNewRecord",
    "OnInsertRecord",
    "OnModifyRecord",
    "OnBeforeAction",
    "OnAfterAction",
    "OnAfterValidate",
    "OnBeforeValidate",
];

/// Page triggers after which the platform deletes `Rec`: a write left on it is
/// moot (no write to lose, no fix to offer), as for table OnDelete. Not measured.
const PAGE_TRIGGERS_REC_DELETED: &[&str] = &["OnDeleteRecord"];

/// Table-extension triggers that run AFTER the platform wrote `Rec`, so a
/// `Validate` there is lost (#272; all three measured on the BC 28.4 Linux
/// sidecar, Windows Cronus confirmation owed). OnAfterDelete is absent on
/// purpose: the row is gone, so there is no write to lose and no fix to offer
/// (moot, not measured; the reason table OnDelete is exempt too).
const TABLEEXT_TRIGGERS_AFTER_WRITE: &[&str] = &["OnAfterInsert", "OnAfterModify", "OnAfterRename"];

/// Does someone other than `routine` persist the implicit `Rec` it leaves dirty?
/// d39's owner rule (#272; it absorbs detector-audit class B). Its Table arm is
/// [`table_rec_persisted_by_owner`], which d37 also reads for its receiver skip
/// (#299, with [`is_table_receiver_rec`] and [`receiver_reset_after`]). True for:
/// - a Table / TableExtension procedure or field trigger: `Rec` is the caller's
///   record (`Cust.Foo()`, `Cust.Validate(F)`), which the caller persists;
/// - any other table / tableext trigger except [`TABLEEXT_TRIGGERS_AFTER_WRITE`]:
///   table OnInsert / OnModify / OnRename and tableext OnBefore* were measured to
///   persist; OnDelete / OnAfterDelete are moot (the row is gone; not measured);
/// - a page OnDeleteRecord ([`PAGE_TRIGGERS_REC_DELETED`]): moot, not measured;
/// - a Page / PageExtension procedure or one of [`PAGE_TRIGGERS_REC_PERSISTED`],
///   on a page that is not `Editable = false` and not `ModifyAllowed = false`
///   (each measured to lose the write on its own; [`page_may_modify`]).
///
/// False (d39 reports) for every other trigger (OnAfterGetRecord measured lost,
/// OnOpenPage, ...), a read-only page and every other object type. "Measured" is
/// the BC 28.4 Linux sidecar through TestPage; a Windows Cronus confirmation is
/// still owed.
///
/// Limits:
/// - A table field OnLookup is exempt even when the field sits behind a
///   read-only page (the Table arm does not look at pages).
/// - An event subscriber inside a page is a page procedure here, so it is exempt
///   like one.
/// - Known false negative, runtime-only (as before #272): a modifiable page opened
///   in VIEW mode loses the write too (measured), but the open mode is a runtime
///   fact this cannot see. The same holds for a page procedure called from a
///   trigger that does not persist.
pub(crate) fn implicit_rec_persisted_by_owner(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    symbols: &SymbolTable,
) -> bool {
    let is_trigger = routine.kind == "trigger";
    let named = |names: &[&str]| names.iter().any(|t| routine.name.eq_fold_identifier(t));
    match routine.object_type.as_str() {
        "Table" | "TableExtension" => table_rec_persisted_by_owner(routine),
        "Page" | "PageExtension" => {
            (is_trigger && named(PAGE_TRIGGERS_REC_DELETED))
                || ((!is_trigger || named(PAGE_TRIGGERS_REC_PERSISTED))
                    && page_may_modify(routine, ctx, symbols))
        }
        _ => false,
    }
}

/// The Table / TableExtension arm of [`implicit_rec_persisted_by_owner`]: every
/// procedure and trigger except tableext OnAfterInsert / OnAfterModify /
/// OnAfterRename ([`TABLEEXT_TRIGGERS_AFTER_WRITE`]). Shared with d37 (#299),
/// which asks d39's question about a `Validate` on the receiver.
pub(crate) fn table_rec_persisted_by_owner(routine: &ModelRoutine) -> bool {
    routine.kind != "trigger"
        || !TABLEEXT_TRIGGERS_AFTER_WRITE
            .iter()
            .any(|t| routine.name.eq_fold_identifier(t))
}

/// #299: is `record_variable_name` the implicit receiver `Rec` of a Table /
/// TableExtension routine, the record its caller (or, for a trigger, the
/// platform) handed it? Read from the receiver flag `ir_record_variables` sets
/// on the seeded row only (ENG-246: under a reserved name when a declared `Rec` shadows it; the declared one is
/// never the receiver), and a missing flag reads `false`, so the detectors keep reporting.
pub(crate) fn is_table_receiver_rec(routine: &ModelRoutine, record_variable_name: &str) -> bool {
    routine
        .record_variables
        .iter()
        .any(|rv| rv.is_receiver && rv.name.eq_fold_identifier(record_variable_name))
}

/// #299: the anchors of every bare whole-record replacement `Rec := Other` in
/// `routine` (both sides bare identifiers: `rhs_identifier` is set; a member
/// target `X.Rec := v` never sets it). d37 reads the ones after a `Validate`,
/// d11 the ones before a `Modify`.
pub(crate) fn bare_rec_assignments(routine: &ModelRoutine) -> impl Iterator<Item = &PAnchor> {
    routine
        .var_assignments
        .iter()
        // ENG-246: only an assignment to the implicit record (a declared `Rec` is another variable).
        .filter(|asg| names_implicit_rec(routine, &asg.lhs_name) && asg.rhs_identifier.is_some())
        .map(|asg| &asg.source_anchor)
}

/// #299: does `routine` put its receiver `Rec` in a new state after `anchor`
/// (the `Validate` d37 judges, node `op_id`)? Two kinds of point:
/// - the shared "loaded" definition ([`record_load_points`]: own Get / Find* /
///   Next / Init / Copy / TransferFields and `var` helpers that load), read
///   through [`load_point_after`], the same check as d39;
/// - a bare `Rec := Other` ([`bare_rec_assignments`]). Assignments are not
///   leaves of `statement_tree`, so no branch exclusion applies to them: one in
///   the other arm keeps the finding.
///
/// `Clear(Rec)` never reaches here: d37's helper verdict already suppresses a
/// `Validate` followed by a call that takes the record through an unresolved
/// binding (`suppress-unknown`), which a builtin `Clear(Rec)` is.
///
/// ENG-246: `receiver` is the judged operation's own record name, the receiver row's (`Rec`, or the reserved name
/// when a declared `Rec` shadows it), so a load of a declared `Rec` is not read as one of the receiver.
pub(crate) fn receiver_reset_after(
    routine: &ModelRoutine,
    points: &HashMap<String, Vec<LoadPoint<'_>>>,
    receiver: &str,
    anchor: &PAnchor,
    op_id: &str,
) -> bool {
    load_point_after(
        points,
        routine.statement_tree.as_deref(),
        &field_key(receiver),
        None,
        anchor,
        op_id,
    ) || bare_rec_assignments(routine).any(|a| before_anchor(anchor, a))
}

/// The page holding `routine` (for a PageExtension, its base page, looked up by
/// name like `record_types` pass 3 does: last-wins when several pages share the
/// name) is neither `Editable = false` nor `ModifyAllowed = false`. A page that is
/// not in the model counts as modifiable. A dependency page known only from its
/// symbols carries them when its symbols declare them (#302, `abi_rows.rs`).
fn page_may_modify(routine: &ModelRoutine, ctx: &DetectorContext, symbols: &SymbolTable) -> bool {
    let Some(obj) = ctx.declaring.of(routine) else {
        return true;
    };
    let page = if obj.object_type == "PageExtension" {
        match obj
            .extends_target_name
            .as_deref()
            .and_then(|base| symbols.object_by_type_name("Page", base))
        {
            Some(p) => p,
            None => return true,
        }
    } else {
        obj
    };
    page.editable != Some(false) && page.modify_allowed != Some(false)
}

/// G-10 suppression signal: true iff a CALL SITE strictly before `op_anchor`
/// in `routine` provably loaded the record variable `record_variable_name`
/// (docs/engine-gaps.md G-10). Two exact, structural tiers:
///
/// Each call site is judged by [`call_site_loads`]: a platform loader on the
/// record, a by-`var` argument into a resolved callee that loads it (at any
/// depth, the ENG-179 summary), or a table procedure called on it that loads its
/// own `Rec`. Any load op in a callee body counts, regardless of branching, the
/// same as the in-routine `loaded_before` scan.
///
/// Anything uncertain (unresolved callee, by-value binding, different
/// variable, non-loading callee, a dependency callee the detectors' edge map
/// gives no `to`, ENG-184) returns `false` — the detectors keep firing.
pub(crate) fn record_loaded_by_call_before(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    record_variable_name: &str,
    op_anchor: &PAnchor,
) -> bool {
    let var_lc = al_syntax::fold_identifier(record_variable_name);
    // sol r2 (3): a call no path runs loads nothing. One walk per routine, only once a call would credit.
    let dead = std::cell::OnceCell::new();
    routine.call_sites.iter().any(|cs| {
        before_anchor(&cs.source_anchor, op_anchor)
            && call_site_loads(ctx, routine, cs, &var_lc)
            && !dead
                .get_or_init(|| may_load::never_run_ids(routine, ctx))
                .contains(cs.id.as_str())
    })
}

/// ENG-508: the record a BARE call of `routine` runs on: in a routine with a receiver row (a table or table
/// extension routine), a bare call to a table procedure runs on the caller's own `Rec`, so it is called ON
/// that record as `Rec.Proc()` would be. The receiver row's name (lowercased); `None` for a member call or a
/// routine with no receiver row, and for a call inside `with X do` (ENG-509, sol r1 (4) on ENG-508: AL binds the
/// bare name to `X`'s members first, so the call may run on `X`; `None` credits no load to `Rec`, the direction
/// that keeps a finding).
pub(crate) fn bare_call_record(routine: &ModelRoutine, cs: &PCallSite) -> Option<String> {
    (matches!(cs.callee, PCallee::Bare { .. }) && !cs.under_with())
        .then(|| receiver_name_lc(routine))
        .flatten()
}

/// Whether call site `cs` of `routine` loads the record variable `var_lc` (lowercased): tier 1, a
/// platform built-in loader called ON the record; tier 2, an argument into a resolved callee that
/// shares it ([`shares_argument`]: by `var`, or a by-value RecordRef) and loads it; tier 3
/// (ENG-179), a resolved procedure called ON the record (a table procedure runs on the caller's
/// record), bare or as `V.Proc()` (ENG-508), whose body loads its own `Rec`
/// (Base App's `TransferLine.FindLinesWithItemToPlan(..)`). One call's answer, for
/// [`record_loaded_by_call_before`] and the path walk ([`may_load`]).
pub(crate) fn call_site_loads(
    ctx: &DetectorContext,
    routine: &ModelRoutine,
    cs: &PCallSite,
    var_lc: &str,
) -> bool {
    call_site_loads_with(ctx, routine, cs, var_lc, true)
}

/// [`call_site_loads`], with the bare tier (ENG-508) counted only when `bare_own` holds (the path walk's
/// unordered fallback asks without it for a call after the operation).
pub(crate) fn call_site_loads_with(
    ctx: &DetectorContext,
    routine: &ModelRoutine,
    cs: &PCallSite,
    var_lc: &str,
    bare_own: bool,
) -> bool {
    // ENG-184 (a), ENG-835: where the model does not keep the caller's calls (dependency code)
    // "no edge" says nothing; the call may load what it is handed or called on. Not a bare
    // call's own `Rec` (ENG-508, Fable r1): with no edge, a bare `Message(..)` or `Format(..)`
    // looks the same as a table procedure. ENG-184 (b) gives dependency calls their edges; the
    // resolved arm below then reads them.
    let edge = ctx.site_edges.get(routine, cs);
    if edge.callee_unknown() {
        // ENG-1243: a bare call of which the build chooses the overload is one to a procedure.
        let on_own = bare_own && matches!(edge, SiteEdge::ByBuild);
        return call_names(cs).any(|n| n == var_lc)
            || on_own && bare_call_record(routine, cs).as_deref() == Some(var_lc);
    }
    // ENG-508: a bare call to a table procedure that loads its `Rec`, and still holds it loaded at its end (sol
    // r2), loads the caller's.
    if bare_own
        && bare_call_record(routine, cs).as_deref() == Some(var_lc)
        && let Some(callee) = receiver_procedure(ctx, routine, cs)
        && receiver_name_lc(callee).is_some_and(|n| callee_loads_param_at_exit(ctx, callee, &n))
    {
        return true;
    }
    // A platform method only when no user routine of that name took the call (Fable r1 on
    // ENG-179: a user `SetTable(R)` or table `GetTable()` loads nothing).
    let platform = matches!(edge, SiteEdge::None);
    if platform && set_table_target(cs).as_deref() == Some(var_lc) {
        return true;
    }
    if let PCallee::Member { receiver, method } = &cs.callee
        && receiver.fold_identifier() == var_lc
    {
        if platform && crate::engine::record_state::call_loads_receiver(method) {
            return true;
        }
        if let Some(callee) = receiver_procedure(ctx, routine, cs)
            && receiver_name_lc(callee).is_some_and(|n| callee_loads_param(ctx, callee, &n))
        {
            return true;
        }
    }
    callee_loads_shared_arg(ctx, routine, cs, var_lc)
}

/// The variable names (lowercased) a call touches: its receiver and each argument that spells one.
fn call_names(cs: &PCallSite) -> impl Iterator<Item = String> + '_ {
    let receiver = match &cs.callee {
        PCallee::Member { receiver, .. } => Some(receiver.as_str()),
        _ => None,
    };
    receiver
        .into_iter()
        .chain(cs.argument_texts.iter().map(String::as_str))
        .map(|t| {
            crate::record_ops::receiver_key_text(t)
                .trim_matches('"')
                .fold_identifier()
        })
}

/// The resolved table procedure a member call runs ON its receiver: a routine with the seeded
/// receiver `Rec` row, so its `rec` is the caller's record (Fable r1 on ENG-179: a callee's LOCAL
/// named `Rec` is not). `None` where the model does not keep `routine`'s calls (ENG-835).
fn receiver_procedure<'a>(
    ctx: &DetectorContext<'a>,
    routine: &ModelRoutine,
    cs: &PCallSite,
) -> Option<&'a ModelRoutine> {
    ctx.site_edges
        .get(routine, cs)
        .edge()
        .and_then(|e| match &e.target {
            CallTarget::One(to) => ctx.routine_by_id.get(to.as_str()).copied(),
            // `SiteEdges` holds edges with one target only.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        })
        .filter(|c| receiver_name_lc(c).is_some())
}

/// ENG-246: the lowercased name of `routine`'s receiver row (the table routine's own record, seeded by
/// `ir_record_variables`): `rec`, or the reserved name when a declared `Rec` shadows it. `None` when it has none.
/// A callee-side reader of "the record the routine was called on" asks this, never the text `rec`.
pub(crate) fn receiver_name_lc(routine: &ModelRoutine) -> Option<String> {
    routine
        .record_variables
        .iter()
        .find(|rv| rv.is_receiver)
        .map(|rv| rv.name.fold_identifier())
}

/// G-10/G-16 tier 2: does the RESOLVED callee of `cs` load the parameter bound to caller variable
/// `var_lc` (lowercased), where that parameter shares the caller's record ([`shares_argument`])?
/// Every hop is the same resolved-binding join; how deep the load lands is the summary's business
/// ([`callee_loads_param`]). Every uncertainty returns `false`.
fn callee_loads_shared_arg(
    ctx: &DetectorContext,
    routine: &ModelRoutine,
    cs: &PCallSite,
    var_lc: &str,
) -> bool {
    let Some(callee) = ctx
        .site_edges
        .get(routine, cs)
        .edge()
        .and_then(|e| match &e.target {
            CallTarget::One(to) => ctx.routine_by_id.get(to.as_str()),
            // `SiteEdges` holds edges with one target only.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        })
    else {
        return false;
    };
    cs.argument_bindings.iter().enumerate().any(|(i, b)| {
        binding_source(routine, cs, i).as_deref() == Some(var_lc)
            && shares_argument(ctx, routine, var_lc, callee, b)
            // Any parameter, a RecordRef included (ENG-179 (r1), ENG-243), as the summary maps it.
            && callee.variables.own().iter().any(|p| {
                p.is_parameter
                    && p.parameter_index == Some(b.parameter_index)
                    && callee_loads_param(ctx, callee, &p.name.fold_identifier())
            })
    })
}

/// Does `callee`'s body load its record `param_lc` (lowercased: a parameter, or `rec` for a
/// table procedure's own record) -- directly (a `record_state` text load or a tier-1
/// platform loader call on it), or through resolved callees it shares it with ([`shares_argument`])
/// or calls ON it, at any depth? ENG-179: one summary per run ([`param_loads`]) replaced the 3-hop bound
/// (a wrapper chain on CDO loads 4 calls deep). Branching is ignored, as the detectors'
/// intraprocedural scan ignores it (`if not R.Get(..) then begin R.Init(); R.Insert(); end`).
fn callee_loads_param(ctx: &DetectorContext, callee: &ModelRoutine, param_lc: &str) -> bool {
    param_loads(ctx).contains(&(callee.id.clone(), param_lc.to_string()))
}

/// [`callee_loads_param`] for a bare call (ENG-508, sol r2): the callee still holds `param_lc` loaded at its end.
fn callee_loads_param_at_exit(
    ctx: &DetectorContext,
    callee: &ModelRoutine,
    param_lc: &str,
) -> bool {
    param_loads_at_exit(ctx).contains(&(callee.id.clone(), param_lc.to_string()))
}

/// Whether `r` assigns the whole variable `var_lc` after `anchor` (`Rec := Saved` undoes a load before it).
fn reassigned_after(r: &ModelRoutine, anchor: &PAnchor, var_lc: &str) -> bool {
    r.var_assignments.iter().any(|a| {
        !a.lhs_is_member
            && a.lhs_name.eq_fold_identifier(var_lc)
            && before_anchor(anchor, &a.source_anchor)
    })
}

/// `RecRef.SetTable(X)`: the record `X` (lowercased) the call fills with the RecordRef's current
/// row, the mirror of `GetTable` (ENG-179; Base App `SourceRecordRef.SetTable(RequisitionLine);
/// RequisitionLine.TestField(..)`).
fn set_table_target(cs: &PCallSite) -> Option<String> {
    match &cs.callee {
        PCallee::Member { method, .. } if method.eq_fold_identifier("SetTable") => {
            let t = crate::record_ops::receiver_key_text(cs.argument_texts.first()?);
            Some(t.trim_matches('"').fold_identifier())
        }
        _ => None,
    }
}

/// The caller variable (lowercased) that argument `i` of `cs` binds: the binding's own record
/// variable, else (a RecordRef or other non-record local, which the body walk classes "unknown")
/// the argument's text when it spells one variable (ENG-179 (r1)).
fn binding_source(routine: &ModelRoutine, cs: &PCallSite, i: usize) -> Option<String> {
    if let Some(s) = cs.argument_bindings.get(i)?.source_variable_name.as_deref() {
        return Some(s.to_string());
    }
    let raw = cs.argument_texts.get(i)?;
    let qualified = raw
        .trim_start_matches(|c: char| c == '(' || c.is_whitespace())
        .get(..5)
        .is_some_and(|p| p.eq_fold_identifier("this."));
    let t = crate::record_ops::receiver_key_text(raw);
    let t = t.trim_matches('"');
    let t = (!t.is_empty()
        && t.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == ' '))
    .then(|| t.fold_identifier())?;
    // ENG-243 (sol r1 (1), Fable narrow): `this.X` names the global `X`. Stripped to `X` it names a local or
    // parameter `X` of the routine when one shadows the global: then no source, so no credit (the answer that
    // keeps a finding). With no shadow, `this.X` and `X` are one variable, as on master.
    (!(qualified && declares_own(routine, &t))).then_some(t)
}

/// Whether the resolved `callee`'s parameter for this argument works on the caller's own record:
/// a `var` parameter (its declaration says so), or a `RecordRef` taken by value, which AL does not
/// copy (ENG-243: measured on BC 28.4, a by-value RecordRef loaded in the callee is loaded in the
/// caller, while a by-value `Record` is a copy; `tests/bc-probes/eng187-record-state` P15). The
/// call-graph's upgraded bindings say `var` for record arguments only (a RecordRef argument stays
/// "non-record-arg"); the callee's parameter list says it for every argument (ENG-179 (r1)).
/// The by-value RecordRef shares only while the callee keeps the handle it was given: after
/// `R := Other`, `R.Close()` or `Clear(R)` the callee's `R` is its own (P15f-h), so a callee that
/// does any of them anywhere shares nothing ([`rebinds_record_ref`]). Nor does a caller that may
/// rebind its own `source` anywhere (sol r1 (4): `Find(RR); RR.Close(); RR.Open(..); RR.Modify()`
/// holds a fresh handle, not the one `Find` loaded). Only for a `source` the caller declares itself (a
/// local or parameter): any routine of the object may rebind a global, so a global shares nothing by
/// value (sol r2 (2): `Find(RR); Reopen(); RR.Modify()` with `Reopen` doing `RR.Close(); RR.Open(..)`).
fn shares_argument(
    ctx: &DetectorContext,
    caller: &ModelRoutine,
    source: &str,
    callee: &ModelRoutine,
    b: &crate::program::body::features::PCallArgumentBinding,
) -> bool {
    callee
        .parameters
        .get(b.parameter_index as usize)
        .is_some_and(|p| {
            p.is_var
                || (p.type_text.trim().eq_fold_identifier("recordref")
                    && declares_own(caller, source)
                    && !rebinds_record_ref(ctx, callee, &p.name.fold_identifier())
                    && !rebinds_record_ref(ctx, caller, source))
        })
}

/// Whether `routine` declares `name_lc` itself, as a parameter or a local.
fn declares_own(routine: &ModelRoutine, name_lc: &str) -> bool {
    routine.variables.own().iter().any(|v| {
        (v.is_parameter || v.scope.as_deref() == Some("local"))
            && v.name.fold_identifier() == name_lc
    })
}

/// Whether `routine` may replace the handle of its RecordRef `v` (lowercased): a whole assignment to
/// it, `Close` on it, or `Clear` of it, anywhere in the body (order ignored: the answer that keeps
/// the caller's finding). Measured on BC 28.4: after `R := Other` (P15f), `R.Close(); R.Open(..)`
/// (P15g) or `Clear(R); R.Open(..)` (P15h) in a callee taking `R: RecordRef` by value, the caller's
/// RecordRef is as before the call. `R.Close()` is a call site, never a record operation. Earlier
/// measurements agree: `Close` and `Clear` detach only their own variable
/// (`docs/superpowers/notes/2026-11-20-eng145-recordref-aliasing.md`,
/// `docs/superpowers/notes/2026-11-20-eng160-recordref-table-moves.md`). sol r1 (3): handing `v` on
/// to a resolved `var` parameter counts too, since the receiver may rebind it (`Replace(var R)` doing
/// `R.Close(); R.Open(..)`); ENG-511's summaries replace this with what the receiver does.
fn rebinds_record_ref(ctx: &DetectorContext, routine: &ModelRoutine, v: &str) -> bool {
    let names = |t: &str| {
        crate::record_ops::receiver_key_text(t)
            .trim_matches('"')
            .fold_identifier()
            == v
    };
    let by_var = |c: &PCallSite, i: usize| {
        let Some(b) = c.argument_bindings.get(i) else {
            return false;
        };
        match ctx.site_edges.get(routine, c) {
            // ENG-835: the callee is unknown, so it may rebind: no sharing proof.
            SiteEdge::NotKept => true,
            // ENG-1243: "it may rebind" keeps a finding, and one of several overloads makes none certain.
            SiteEdge::ByBuild => false,
            edge => edge
                .edge()
                .and_then(|e| match &e.target {
                    CallTarget::One(to) => ctx.routine_by_id.get(to.as_str()),
                    // `SiteEdges` holds edges with one target only.
                    CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
                })
                .and_then(|callee| callee.parameters.get(b.parameter_index as usize))
                .is_some_and(|p| p.is_var),
        }
    };
    routine
        .var_assignments
        .iter()
        .any(|a| a.lhs_name == v && !a.lhs_is_member)
        || routine.call_sites.iter().any(|c| {
            (c.argument_texts.iter().enumerate()).any(|(i, a)| names(a) && by_var(c, i)) || {
                let (name, receiver) = match &c.callee {
                    PCallee::Member { receiver, method } => (method, Some(receiver)),
                    PCallee::Bare { name } => (name, None),
                    _ => return false,
                };
                // `Clear(R)` bare or qualified (`System.Clear(R)`, Fable r2 F1); `R.Close()`.
                (name.eq_fold_identifier("clear") && c.argument_texts.iter().any(|a| names(a)))
                    || (name.eq_fold_identifier("close") && receiver.is_some_and(|r| names(r)))
            }
        })
}

/// The (routine id, record variable) pairs each routine loads, built once per run: seeded by
/// the direct loads (a recognised load op, a tier-1 loader call on it), then propagated
/// backwards over two kinds of edge -- a resolved binding that shares the caller's record
/// ([`shares_argument`]; the caller's variable loaded when the callee's parameter is) and a
/// resolved procedure called ON a record (loaded when the callee loads its own `rec`). A worklist, so each pair is visited once: cycle-safe,
/// no depth bound. Routines without a body or with an incomplete parse load nothing.
fn param_loads<'a>(ctx: &'a DetectorContext) -> &'a HashSet<(String, String)> {
    ctx.param_loads
        .get_or_init(|| load_summary(ctx, Some(param_loads_at_exit(ctx))))
}

/// ENG-508 (sol r2): [`param_loads`] where a load, or an edge, counts only when the routine does not assign the
/// whole variable after it (`Saved := Rec; Rec.Get(1); Rec := Saved;` ends unloaded). Bare table-procedure calls
/// read only this set, so they credit no load master did not: master had no bare reading at all.
fn param_loads_at_exit<'a>(ctx: &'a DetectorContext) -> &'a HashSet<(String, String)> {
    ctx.param_loads_at_exit
        .get_or_init(|| load_summary(ctx, None))
}

/// The worklist behind [`param_loads`] (`at_exit` = Some: master's rules, plus a bare caller's own `Rec` when the
/// callee is in that at-exit set) and [`param_loads_at_exit`] (`at_exit` = None: every seed and edge dropped when
/// its variable is assigned whole later in the routine; bare calls are edges).
fn load_summary(
    ctx: &DetectorContext,
    at_exit: Option<&HashSet<(String, String)>>,
) -> HashSet<(String, String)> {
    {
        let mut loaded: HashSet<(String, String)> = HashSet::new();
        let mut callers: HashMap<(String, String), Vec<(String, String)>> = HashMap::new();
        let mut queue: Vec<(String, String)> = Vec::new();
        let usable = |r: &ModelRoutine| r.body_available && !r.parse_incomplete;
        // The at-exit set keeps a load or edge only when no whole assignment of its variable follows.
        let holds = |r: &ModelRoutine, anchor: &PAnchor, v: &str| {
            at_exit.is_some() || !reassigned_after(r, anchor, v)
        };
        for r in ctx.routine_by_id.values().filter(|r| usable(r)) {
            // ENG-243 (sol r1 (2)): a load, or a call, that no path runs proves nothing (`if false then
            // R.FindFirst()`).
            let dead = may_load::never_run_ids(r, ctx);
            for op in &r.record_operations {
                let v = op.record_variable_name.fold_identifier();
                if crate::engine::record_state::text_loads(&op.op)
                    && holds(r, &op.source_anchor, &v)
                    && !dead.contains(op.id.as_str())
                {
                    queue.push((r.id.clone(), v));
                }
            }
            for cs in r
                .call_sites
                .iter()
                .filter(|cs| !dead.contains(cs.id.as_str()))
            {
                // ENG-184 (a), ENG-835: a call whose caller's calls the model does not keep
                // (dependency code) may load what it touches (not a bare call's own `Rec`: see
                // `call_site_loads`).
                let edge = ctx.site_edges.get(r, cs);
                if edge.callee_unknown() {
                    let own = matches!(edge, SiteEdge::ByBuild).then(|| bare_call_record(r, cs));
                    queue.extend(
                        call_names(cs)
                            .chain(own.flatten())
                            .filter(|n| holds(r, &cs.source_anchor, n))
                            .map(|n| (r.id.clone(), n)),
                    );
                    continue;
                }
                let held = |v: &str| holds(r, &cs.source_anchor, v);
                let callee = edge
                    .edge()
                    .and_then(|e| match &e.target {
                        CallTarget::One(to) => ctx.routine_by_id.get(to.as_str()),
                        // `SiteEdges` holds edges with one target only.
                        CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
                    })
                    .filter(|c| usable(c));
                // Platform methods only when no user routine took the call (as
                // `call_site_loads`).
                let platform = matches!(edge, SiteEdge::None);
                if platform
                    && let Some(target) = set_table_target(cs)
                    && held(&target)
                {
                    queue.push((r.id.clone(), target));
                }
                if let PCallee::Member { receiver, method } = &cs.callee
                    && let recv = receiver.fold_identifier()
                    && held(&recv)
                {
                    if platform && crate::engine::record_state::call_loads_receiver(method) {
                        queue.push((r.id.clone(), recv));
                    } else if let Some(c) = receiver_procedure(ctx, r, cs).filter(|c| usable(c))
                        && let Some(n) = receiver_name_lc(c)
                    {
                        callers
                            .entry((c.id.clone(), n))
                            .or_default()
                            .push((r.id.clone(), recv));
                    }
                }
                // ENG-508: a bare call to a table procedure runs on the caller's own `Rec`. Not when the caller
                // assigns its whole `Rec` after the call (sol r1 (3): `Saved := Rec; LoadMe(); Rec := Saved;`
                // restores the unloaded record), and only from a callee that still holds its `Rec` loaded at its
                // end (sol r2: `Saved := Rec; Rec.Get(1); Rec := Saved;` loads nothing for its caller).
                if let Some(own) = bare_call_record(r, cs)
                    && let Some(c) = receiver_procedure(ctx, r, cs).filter(|c| usable(c))
                    && let Some(n) = receiver_name_lc(c)
                    && !reassigned_after(r, &cs.source_anchor, &own)
                {
                    match at_exit {
                        Some(exit) => {
                            if exit.contains(&(c.id.clone(), n)) {
                                queue.push((r.id.clone(), own));
                            }
                        }
                        None => callers
                            .entry((c.id.clone(), n))
                            .or_default()
                            .push((r.id.clone(), own)),
                    }
                }
                let Some(c) = callee else { continue };
                for (i, b) in cs.argument_bindings.iter().enumerate() {
                    let Some(source) = binding_source(r, cs, i) else {
                        continue;
                    };
                    if !shares_argument(ctx, r, &source, c, b) || !held(&source) {
                        continue;
                    }
                    // Any parameter, a RecordRef included: a CDO procedure taking `var RecordRef`
                    // loads through it (ENG-179 (r1)), and so does one taking it by value
                    // (ENG-243). The variable list holds every parameter, the record rows only the
                    // record ones.
                    if let Some(p) =
                        c.variables.own().iter().find(|v| {
                            v.is_parameter && v.parameter_index == Some(b.parameter_index)
                        })
                    {
                        callers
                            .entry((c.id.clone(), p.name.fold_identifier()))
                            .or_default()
                            .push((r.id.clone(), source));
                    }
                }
            }
        }
        while let Some(k) = queue.pop() {
            if !loaded.insert(k.clone()) {
                continue;
            }
            if let Some(cs) = callers.get(&k) {
                queue.extend(cs.iter().filter(|c| !loaded.contains(*c)).cloned());
            }
        }
        loaded
    }
}

/// Shared G-10/G-3 one-hop callee-summary join: does the RESOLVED callee of
/// `cs` receive caller variable `var_lc` (lowercased) as a by-`var` record
/// parameter for which `param_check(callee, param_name_lc)` holds? One hop
/// only — the callee's own body is inspected directly, never its transitive
/// callees. Every uncertainty (unresolved callee, missing body, by-value
/// binding, unresolved binding, unknown parameter) returns `false` — the
/// detectors keep firing; so does a call whose caller's calls the model does not keep
/// (ENG-835: `NotKept` is an unknown callee). Only a call of which the build chooses the overload
/// returns `true` for the record it names (ENG-1243).
fn callee_applies_op_to_by_var_arg(
    ctx: &DetectorContext,
    routine: &ModelRoutine,
    cs: &PCallSite,
    var_lc: &str,
    param_check: impl Fn(&ModelRoutine, &str) -> bool,
) -> bool {
    let edge = ctx.site_edges.get(routine, cs);
    if matches!(edge, SiteEdge::ByBuild) {
        // ENG-1243: one of the overloads may do it, so the finding is not certain.
        return call_names(cs).any(|n| n == var_lc);
    }
    let Some(edge) = edge.edge() else {
        return false;
    };
    let to = match &edge.target {
        CallTarget::One(to) => to.as_str(),
        // `SiteEdges` holds edges with one target only.
        CallTarget::OneOf { .. } | CallTarget::NotKnown => return false,
    };
    let Some(callee) = ctx.routine_by_id.get(to) else {
        return false;
    };
    if !callee.body_available || callee.parse_incomplete {
        return false;
    }
    let upgraded = ctx.upgraded_bindings_by_callsite().get(&cs.id);
    for (i, binding) in cs.argument_bindings.iter().enumerate() {
        // The L3 binding's sourceVariableName is stored lowercased.
        if binding.source_variable_name.as_deref() != Some(var_lc) {
            continue;
        }
        // The post-upgrade resolution lives in the resolver's side table,
        // index-aligned with `argument_bindings` (same join as d37/d39/d40).
        let Some(up) = upgraded.and_then(|u| u.get(i)) else {
            continue;
        };
        // Only a RESOLVED by-`var` binding aliases the caller's record — a
        // by-value callee operates on its own copy, proving nothing for the
        // caller.
        if up.binding_resolution != "resolved" || !up.callee_parameter_is_var {
            continue;
        }
        // The callee's record parameter at this position…
        let Some(param_rv) = callee
            .record_variables
            .iter()
            .find(|rv| rv.is_parameter && rv.parameter_index == Some(binding.parameter_index))
        else {
            continue;
        };
        // …must satisfy the caller-supplied op predicate in the callee body.
        if param_check(callee, &param_rv.name.fold_identifier()) {
            return true;
        }
    }
    false
}

/// G-16(b): the BOUND on the record-assignment chain depth (`C := B; B := A;`
/// with `A` loaded proves `C` through 2 links). Bounded so a cyclic
/// assignment pair can never recurse forever.
const MAX_ASSIGN_CHAIN_DEPTH: u32 = 3;

/// G-16(b) suppression signal: true iff a whole-record assignment
/// `<record_variable_name> := <rhs>` strictly before `op_anchor` in `routine`
/// copies a PROVABLY-LOADED record var into the op's record
/// (docs/engine-gaps.md G-16). The RHS must be provably loaded AT THE
/// ASSIGNMENT POINT: a recognized load op / loading call strictly before the
/// assignment, the platform-loaded trigger `Rec`, a parameter record (caller-
/// loaded — the same skip d11/d21 apply to direct ops on parameters), or a
/// further assignment from a loaded var (bounded chain). Anything uncertain
/// (expression RHS, field write, unknown/unloaded RHS, assignment after the
/// op) returns `false` — the detectors keep firing.
pub(crate) fn record_loaded_by_assignment_before(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    record_variable_name: &str,
    op_anchor: &PAnchor,
    owned: &dyn Fn(&str, &PAnchor) -> bool,
) -> bool {
    assigned_from_loaded_var_before(
        routine,
        ctx,
        &al_syntax::fold_identifier(record_variable_name),
        op_anchor,
        MAX_ASSIGN_CHAIN_DEPTH,
        owned,
    )
}

/// One assignment-chain link: is there a `var_lc := <rhs-identifier>`
/// strictly before `anchor` whose RHS is provably loaded at that assignment?
/// Consumes one unit of `depth` per link.
fn assigned_from_loaded_var_before(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    var_lc: &str,
    anchor: &PAnchor,
    depth: u32,
    owned: &dyn Fn(&str, &PAnchor) -> bool,
) -> bool {
    if depth == 0 {
        return false;
    }
    routine.var_assignments.iter().any(|asg| {
        // `lhs_name` / `rhs_identifier` are stored lowercased; `rhs_identifier`
        // is only Some for a whole-variable copy (bare identifier on BOTH sides).
        asg.lhs_name == var_lc
            && before_anchor(&asg.source_anchor, anchor)
            && asg.rhs_identifier.as_deref().is_some_and(|rhs_lc| {
                variable_proven_loaded_before(
                    routine,
                    ctx,
                    rhs_lc,
                    &asg.source_anchor,
                    depth - 1,
                    owned,
                )
            })
    })
}

/// Is record variable `var_lc` (lowercased) PROVABLY loaded strictly before
/// `anchor` in `routine`? Exactly the signals d11/d21 already accept for the
/// op's own record: the platform-loaded trigger `Rec` (G-9), a parameter
/// record (caller-loaded — the detectors' own skip), a recognized load op, a
/// loading call (G-10/G-16a), or — recursively, bounded — an assignment from
/// another loaded var. A non-record or unknown identifier matches none of
/// these and returns `false`.
fn variable_proven_loaded_before(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    var_lc: &str,
    anchor: &PAnchor,
    depth: u32,
    owned: &dyn Fn(&str, &PAnchor) -> bool,
) -> bool {
    // ENG-179: a record whose state is not this routine's own (the caller's `Rec`, a page's
    // `Rec`, a platform-loaded row, a global its object loads) may be loaded, as a parameter;
    // `owned` is asked at the copy (`anchor`), so a `Rec := N` after it does not count (sol r2).
    if is_platform_loaded_trigger_rec(routine, var_lc) || owned(var_lc, anchor) {
        return true;
    }
    if routine
        .record_variables
        .iter()
        .any(|rv| rv.is_parameter && rv.name.eq_fold_identifier(var_lc))
    {
        return true;
    }
    if routine.record_operations.iter().any(|op| {
        crate::engine::record_state::text_loads(&op.op)
            && op.record_variable_name.eq_fold_identifier(var_lc)
            && before_anchor(&op.source_anchor, anchor)
    }) {
        return true;
    }
    if record_loaded_by_call_before(routine, ctx, var_lc, anchor) {
        return true;
    }
    assigned_from_loaded_var_before(routine, ctx, var_lc, anchor, depth, owned)
}

/// ENG-347: what one record operation or call does to its record's filters.
/// A record has two filter states: its field filters and `MarkedOnly`.
#[derive(Clone, Copy)]
enum FilterEvent<'a> {
    /// The field filters are set (`true`: `SetRange`, `SetFilter`, `SetView(V)`,
    /// `SetRecFilter`) or cleared (`false`: `SetView('')`).
    Field(bool),
    /// `MarkedOnly(x)`: on unless `x` is the literal `false`.
    Marked(bool),
    /// `Reset`: both states off.
    Reset,
    /// `Copy(Src)` / `CopyFilters(Src)`: the field filters are REPLACED by the
    /// source's (the argument as written; `None` = not known).
    CopyFrom(Option<&'a str>),
}

/// A record operation's [`FilterEvent`], `None` when it is not filter-relevant.
fn record_op_filter_event(op: &ModelRecordOperation) -> Option<FilterEvent<'_>> {
    Some(match op.op.as_str() {
        "SetRange" | "SetFilter" => FilterEvent::Field(true),
        "Reset" => FilterEvent::Reset,
        "Copy" => FilterEvent::CopyFrom(op.transfer_fields_source.as_deref()),
        _ => return None,
    })
}

/// An argument or receiver text with its outer parentheses and blanks dropped
/// (`(false)` is `false`).
fn bare_argument(t: &str) -> &str {
    t.trim_matches(|c: char| c == '(' || c == ')' || c.is_whitespace())
}

/// A call to `method` on a record: its [`FilterEvent`]. `MarkedOnly()` only
/// reads the flag. `record_op_names`: the record-op names count too (a table
/// method's implicit self reaches the model as call sites, G-17(a)); `new_names`:
/// the names that are not record operations count (ENG-347; a BARE call in a
/// table method keeps master's names only, since under `with X do` it may be on `X`).
fn call_filter_event<'a>(
    method: &str,
    cs: &'a PCallSite,
    record_op_names: bool,
    new_names: bool,
) -> Option<FilterEvent<'a>> {
    let arg = cs.argument_texts.first().map(|a| bare_argument(a));
    let name = method.fold_identifier();
    if new_names {
        match name.as_str() {
            "copyfilters" => return Some(FilterEvent::CopyFrom(arg)),
            "setview" => return Some(FilterEvent::Field(arg != Some("''"))),
            "setrecfilter" => return Some(FilterEvent::Field(true)),
            "markedonly" => return Some(FilterEvent::Marked(!arg?.eq_fold_identifier("false"))),
            "copy" if record_op_names => return Some(FilterEvent::CopyFrom(arg)),
            _ => {}
        }
    }
    if !record_op_names {
        return None;
    }
    match crate::record_ops::record_op_type(&name)? {
        "SetRange" | "SetFilter" => Some(FilterEvent::Field(true)),
        "Reset" => Some(FilterEvent::Reset),
        _ => None,
    }
}

/// ENG-347: the call resolved to a routine of the model (a user procedure that
/// shares a builtin's name, as a table's `SetRecFilter(Enable: Boolean)`), so it
/// is not the builtin.
fn calls_a_model_routine(edge: SiteEdge<'_>, ctx: &DetectorContext) -> bool {
    edge.edge().is_some_and(|e| match &e.target {
        CallTarget::One(to) => ctx.routine_by_id.contains_key(to.as_str()),
        // `SiteEdges` holds edges with one target only.
        CallTarget::OneOf { .. } | CallTarget::NotKnown => false,
    })
}

/// ENG-835: a filter event of a call whose callee is unknown (the model does not keep the
/// caller's calls: dependency code in a cut model). Every reader of [`narrowed_at`] suppresses a
/// finding on "narrowed" (d33, d52, the G-3 helper summaries), so only an event that may clear a
/// filter is kept: `Reset` and `SetView('')` as written, a `Copy` or `CopyFilters` as a clear (its
/// source may be unfiltered), `SetView(V)` with an argument other than a literal holding `WHERE` (a
/// variable, or a literal such as `'SORTING(..)'` that replaces the filters with none) as a clear,
/// and a call on the record that names no filter event and is not the platform's (a table method,
/// which may `Reset`) as a reset. An event that sets one (`SetRange`, `SetFilter`, `SetRecFilter`,
/// `SetView('WHERE(..)')`) is dropped, as is every `MarkedOnly` (marks are never on in such a
/// routine, so none can change an answer) and a platform method that [`call_filter_event`] names
/// no filter event for (a bare self-call is named with the full name list on this path, so a bare
/// `SetView`, `Copy` or `CopyFilters` reaches its arm above).
fn unknown_callee_filter_event<'a>(
    ev: Option<FilterEvent<'a>>,
    routine: &ModelRoutine,
    cs: &PCallSite,
    ctx: &DetectorContext,
    depth: u32,
) -> Option<FilterEvent<'a>> {
    let arg = cs.argument_texts.first().map(|a| bare_argument(a));
    let method = match &cs.callee {
        PCallee::Member { method, .. } => method.as_str(),
        PCallee::Bare { name } => name.as_str(),
        _ => "",
    };
    match ev {
        None => (!ctx.site_edges.calls().platform_sites.contains(&cs.id)
            && table_method_may_clear(routine, cs, ctx, depth))
        .then_some(FilterEvent::Reset),
        Some(FilterEvent::Field(true))
            if method.eq_fold_identifier("setview")
                && !arg.is_some_and(|a| {
                    a.len() > 2
                        && a.starts_with('\'')
                        && a.ends_with('\'')
                        && a.fold_identifier().contains("where")
                }) =>
        {
            Some(FilterEvent::Field(false))
        }
        // Unreachable as a result: marks are never on where calls are not kept (every
        // `MarkedOnly(true)` there is dropped, and no record operation sets them).
        Some(FilterEvent::Field(true) | FilterEvent::Marked(_)) => None,
        Some(FilterEvent::CopyFrom(_)) => Some(FilterEvent::Field(false)),
        ev => ev,
    }
}

/// ENG-835: may the not-kept, non-platform call `cs` (on a record of `routine`, or bare on a
/// table method's implicit self) clear that record's filters? It is a table method of the
/// record's table when one of that name is in the model; G-17(a) finds it the same way, by
/// name, never through the store's edges. Each such procedure's own body decides (its implicit
/// self's last field-filter event; its own not-kept calls by this rule): one that ends clearing
/// may clear, one that sets a filter or touches none does not. An event publisher's body is empty,
/// as on the kept path, where a call to a model routine moves nothing. No candidate, a body not
/// read whole, or the depth spent: it may clear.
fn table_method_may_clear(
    routine: &ModelRoutine,
    cs: &PCallSite,
    ctx: &DetectorContext,
    depth: u32,
) -> bool {
    let (table_id, method) = match &cs.callee {
        PCallee::Member { receiver, method } => {
            let receiver = bare_argument(receiver).trim_matches('"');
            let Some(t) = routine
                .record_variables
                .iter()
                .find(|rv| rv.name.eq_fold_identifier(receiver))
                .and_then(|rv| rv.table_id.as_deref())
            else {
                return true;
            };
            (t, method.as_str())
        }
        PCallee::Bare { name } if routine.object_type == "Table" => {
            (routine.object_id.as_str(), name.as_str())
        }
        _ => return true,
    };
    if depth == 0 {
        return true;
    }
    let mut found = false;
    for callee in ctx.routine_by_id.values() {
        if !callee.object_id.eq_fold_identifier(table_id)
            || !matches!(callee.kind.as_str(), "procedure" | "event-publisher")
            || !callee.name.eq_fold_identifier(method)
        {
            continue;
        }
        if !callee.body_available || callee.parse_incomplete {
            return true;
        }
        let (field, _) = filter_state(
            callee,
            ctx,
            &|name| names_implicit_rec(callee, name),
            true,
            None,
            depth - 1,
        );
        if field == Some(false) {
            return true;
        }
        found = true;
    }
    !found
}

/// How deep [`copy_source_may_filter`] follows `Copy`/`CopyFilters` sources.
const COPY_SOURCE_DEPTH: u32 = 4;

/// ENG-347: the ONE narrowing rule. Is the record named by `is_var` (a
/// record-op variable as its op keys it, or a member-call receiver without
/// outer parentheses) narrowed after the filter-relevant events in `routine` (strictly before
/// `cutoff`, when given), record operations and call sites ordered together by
/// source position? Narrowed = the last field-filter event set them, or the
/// last `MarkedOnly` event turned it on (only when `marks`; the one-hop helper
/// summaries count field filters only, as on master). `implicit_self`: the
/// record is a table method's implicit self, so a bare call is on it too
/// (`SetRange(..)`), as G-17(a) reads it.
fn last_filter_event(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    is_var: impl Fn(&str) -> bool,
    implicit_self: bool,
    cutoff: Option<&PAnchor>,
    marks: bool,
) -> bool {
    narrowed_at(
        routine,
        ctx,
        &is_var,
        implicit_self,
        cutoff,
        COPY_SOURCE_DEPTH,
        marks,
    )
}

fn narrowed_at(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    is_var: &dyn Fn(&str) -> bool,
    implicit_self: bool,
    cutoff: Option<&PAnchor>,
    depth: u32,
    marks: bool,
) -> bool {
    let (field_on, marked_on) = filter_state(routine, ctx, is_var, implicit_self, cutoff, depth);
    field_on.unwrap_or(false) || (marks && marked_on)
}

/// [`narrowed_at`]'s two answers: whether the last field-filter event leaves the record
/// filtered (`None`: no field-filter event at all), and whether marks are on.
fn filter_state(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    is_var: &dyn Fn(&str) -> bool,
    implicit_self: bool,
    cutoff: Option<&PAnchor>,
    depth: u32,
) -> (Option<bool>, bool) {
    let ops = routine.record_operations.iter().filter_map(|op| {
        is_var(&op.record_variable_name)
            .then(|| record_op_filter_event(op))
            .flatten()
            .map(|ev| (&op.source_anchor, ev))
    });
    let calls = routine.call_sites.iter().filter_map(|cs| {
        let edge = ctx.site_edges.get(routine, cs);
        let ev = match &cs.callee {
            // Parentheses only: `this.G` stays apart from a local `G` that shadows it.
            PCallee::Member { receiver, method } if is_var(bare_argument(receiver)) => {
                call_filter_event(method, cs, implicit_self, true)
            }
            // ENG-835: with an unknown callee every name counts (an event there only ever
            // moves toward "may clear", so ENG-347's `with X do` caveat does not apply).
            PCallee::Bare { name } if implicit_self => {
                call_filter_event(name, cs, true, edge.callee_unknown())
            }
            _ => return None,
        };
        let ev = match edge {
            // ENG-1243: a procedure in every build, as `calls_a_model_routine` below.
            SiteEdge::ByBuild => return None,
            SiteEdge::NotKept => unknown_callee_filter_event(ev, routine, cs, ctx, depth)?,
            edge if calls_a_model_routine(edge, ctx) => return None,
            _ => ev?,
        };
        Some((&cs.source_anchor, ev))
    });
    let mut field: Option<(&PAnchor, FilterEvent)> = None;
    let mut marked: Option<(&PAnchor, bool)> = None;
    for (anchor, ev) in ops.chain(calls) {
        if cutoff.is_some_and(|c| !before_anchor(anchor, c)) {
            continue;
        }
        let later = |prev: Option<&PAnchor>| prev.is_none_or(|p| !before_anchor(anchor, p));
        if !matches!(ev, FilterEvent::Marked(_)) && later(field.map(|f| f.0)) {
            field = Some((anchor, ev));
        }
        match ev {
            FilterEvent::Marked(on) if later(marked.map(|m| m.0)) => marked = Some((anchor, on)),
            FilterEvent::Reset if later(marked.map(|m| m.0)) => marked = Some((anchor, false)),
            _ => {}
        }
    }
    let field_on = field.map(|(anchor, ev)| match ev {
        FilterEvent::Field(on) => on,
        FilterEvent::CopyFrom(src) => copy_source_may_filter(routine, ctx, src, anchor, depth),
        _ => false,
    });
    (field_on, marked.is_some_and(|m| m.1))
}

/// ENG-347: may the source of a `Copy`/`CopyFilters` at `anchor` carry a
/// filter? Not when it is a LOCAL record of `routine` (not a parameter, a
/// global or the implicit record), before the copy the receiver or an argument
/// of no call (a method or helper may filter it) and the target of no whole
/// assignment (`Src := Other` may bring filters), and not narrowed just before
/// the call: it has no filter to copy. Any other source (or one not known) may.
/// Names keep `this.` (a global, not a local that shadows it) and compare
/// quote-stripped.
fn copy_source_may_filter(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    src: Option<&str>,
    anchor: &PAnchor,
    depth: u32,
) -> bool {
    let Some(src) = src.map(bare_argument) else {
        return true;
    };
    let src = src.trim_matches('"');
    let same = |name: &str| name.trim_matches('"').eq_fold_identifier(src);
    let local = routine.record_variables.iter().any(|rv| {
        rv.name.eq_fold_identifier(src)
            && !rv.is_parameter
            && !rv.is_implicit_rec
            && !rv.is_receiver
            && rv.scope.is_none()
    });
    let used_by_a_call = routine.call_sites.iter().any(|cs| {
        before_anchor(&cs.source_anchor, anchor)
            && (matches!(&cs.callee,
                    PCallee::Member { receiver, .. } if same(bare_argument(receiver)))
                || cs.argument_texts.iter().any(|a| same(bare_argument(a))))
    });
    let assigned = routine.var_assignments.iter().any(|asg| {
        !asg.lhs_is_member
            && before_anchor(&asg.source_anchor, anchor)
            && same(bare_argument(&asg.lhs_text))
    });
    if !local || used_by_a_call || assigned || depth == 0 {
        return true;
    }
    narrowed_at(routine, ctx, &same, false, Some(anchor), depth - 1, true)
}

/// G-3 suppression signal: true iff a CALL SITE strictly before `op_anchor`
/// in `routine` provably left a narrowing filter on the record variable
/// `record_variable_name` (docs/engine-gaps.md G-3, extended by G-17).
/// Three exact, structural tiers:
///
/// - By-`var` argument (G-3): the record variable is passed as an argument
///   whose binding RESOLVED to a by-`var` record parameter of a workspace
///   callee, and that callee's NET effect on that parameter is "filtered" by
///   the shared narrowing rule ([`last_filter_event`]).
/// - Receiver method (G-17a): the record variable is the RECEIVER of a member
///   call that RESOLVED to a procedure defined on the receiver's own table,
///   and that table method's NET effect on its implicit self record is
///   "filtered" (bare `SetRange(...)` in a table method filters the implicit
///   self, which aliases the caller's receiver — e.g.
///   `Seat.Free(); Seat.DeleteAll();`; a by-VALUE argument only supplies
///   the filter VALUES).
/// - Page selection (G-17b): `CurrPage.SetSelectionFilter(<var>)` — the
///   platform builtin that copies the page's row selection onto the argument
///   record as filters.
///
/// A `Reset` on the receiver in the CALLER between the call and `op_anchor`
/// wipes the callee-applied filters, so that call site proves nothing
/// (mirrors d33's intraprocedural `was_filtered_before`).
///
/// Anything uncertain (unresolved callee, by-value binding, different
/// variable, non-filtering callee, call after the op) returns `false` —
/// d33 keeps firing. The exception is `callee_applies_op_to_by_var_arg`'s.
pub(crate) fn record_filtered_by_call_before(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    record_variable_name: &str,
    op_anchor: &PAnchor,
) -> bool {
    let var_lc = al_syntax::fold_identifier(record_variable_name);
    for cs in &routine.call_sites {
        if !before_anchor(&cs.source_anchor, op_anchor) {
            continue;
        }
        // A caller-side Reset between the helper call and the bulk op wipes
        // whatever filters the callee applied.
        let reset_after_call = routine.record_operations.iter().any(|op| {
            op.op == "Reset"
                && op.record_variable_name.fold_identifier() == var_lc
                && before_anchor(&cs.source_anchor, &op.source_anchor)
                && before_anchor(&op.source_anchor, op_anchor)
        });
        if reset_after_call {
            continue;
        }
        // G-17(b): `<page>.SetSelectionFilter(<var>)` — page builtin.
        if call_is_set_selection_filter_on(cs, &var_lc) {
            return true;
        }
        // G-17(a): member call ON the receiver to a filter method defined on
        // the receiver's own table.
        if let PCallee::Member { receiver, method } = &cs.callee
            && receiver.fold_identifier() == var_lc
            && receiver_table_method_net_filters_self(routine, ctx, &var_lc, method)
        {
            return true;
        }
        // G-3: by-`var` argument into a resolved callee that filters it.
        if callee_applies_op_to_by_var_arg(ctx, routine, cs, &var_lc, |c, p| {
            callee_net_filters_param(ctx, c, p)
        }) {
            return true;
        }
    }
    false
}

/// G-17(b): is `cs` a member call `<receiver>.SetSelectionFilter(<var_lc>)`?
/// `SetSelectionFilter` is the page/platform builtin that copies the page's
/// row selection onto the argument record as filters — a narrowing filter on
/// that record. Matched structurally (the receiver — `CurrPage` or a page
/// variable — is not a workspace routine, so no callee summary can exist);
/// the bound argument must be exactly the bulk-op record variable.
fn call_is_set_selection_filter_on(cs: &PCallSite, var_lc: &str) -> bool {
    let PCallee::Member { method, .. } = &cs.callee else {
        return false;
    };
    if !method.eq_fold_identifier("SetSelectionFilter") {
        return false;
    }
    cs.argument_bindings
        .iter()
        .any(|b| b.source_variable_name.as_deref() == Some(var_lc))
}

/// G-17(a): does `method`, a procedure defined on the RECEIVER's own table,
/// provably leave its implicit self record (the caller's receiver) filtered?
///
/// The call resolver never resolves a member call through a RECORD receiver
/// (`parse_object_type_ref` has no `Record` keyword — the G-3 root cause), so
/// no resolved edge exists for this shape; the join is done here instead: the
/// receiver variable's RESOLVED `table_id` (the same resolution the bulk op's
/// own `table_id` uses) identifies the table object, and every in-source
/// procedure with that name on that object must net-filter its implicit self
/// (all-must-match is conservative under same-name overloads). An internal
/// table id is `${appGuid}/table/${n}` while an object id is
/// `${appGuid}/Table/${n}` — compared case-insensitively; a TableExtension's
/// `${appGuid}/TableExtension/${n}` can never match, so extension-defined
/// helpers (different implicit-self semantics on the SAME table) are excluded.
/// Every uncertainty (unresolved receiver table, no such method, missing
/// body, parse-incomplete) returns `false` — d33 keeps firing.
fn receiver_table_method_net_filters_self(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    var_lc: &str,
    method: &str,
) -> bool {
    let Some(table_id) = routine
        .record_variables
        .iter()
        .find(|rv| rv.name.fold_identifier() == var_lc)
        .and_then(|rv| rv.table_id.as_deref())
    else {
        return false;
    };
    let mut found = false;
    for callee in ctx.routine_by_id.values() {
        if !callee.object_id.eq_fold_identifier(table_id)
            || callee.kind != "procedure"
            || !callee.name.eq_fold_identifier(method)
        {
            continue;
        }
        if !callee.body_available || callee.parse_incomplete {
            return false;
        }
        if !callee_net_filters_implicit_self(ctx, callee) {
            return false;
        }
        found = true;
    }
    found
}

/// G-17(a): is the table method `callee`'s NET effect on its implicit SELF
/// record "filtered"? Inside a table method the implicit self's ops surface
/// in two shapes the L2 walk produces: bare call sites (`SetRange(...)` —
/// table PROCEDURES carry no implicit-Rec frame, so the op is recorded as a
/// bare call) and explicit-`Rec` shapes (`Rec.SetRange(...)` as a member call
/// site, or a record operation on `Rec` where the walk recognized it). The
/// shared narrowing rule ([`last_filter_event`]) must leave it narrowed; a bare
/// call counts with `SetRange`/`SetFilter`/`Reset` only (ENG-347).
/// No filter-relevant event at all returns `false`.
fn callee_net_filters_implicit_self(ctx: &DetectorContext, callee: &ModelRoutine) -> bool {
    // ENG-246: the callee's implicit record by its row (a declared `Rec` there is another variable).
    last_filter_event(
        callee,
        ctx,
        |name| names_implicit_rec(callee, name),
        true,
        None,
        false,
    )
}

/// Returns true if the shared narrowing rule ([`last_filter_event`]) leaves
/// `var_key` narrowed strictly BEFORE `bulk_op` in source order.
/// (Was d33's private `was_filtered_before`; shared with d52.)
pub(crate) fn record_filter_applied_before(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    var_key: &str,
    bulk_op: &ModelRecordOperation,
) -> bool {
    last_filter_event(
        routine,
        ctx,
        |name| name.eq_fold_identifier(var_key),
        false,
        Some(&bulk_op.source_anchor),
        true,
    )
}

/// G-3: is the callee's NET effect on its parameter `param_lc` (lowercased)
/// "filtered"? The shared rule ([`last_filter_event`]) must leave it
/// narrowed — a trailing `Reset` un-filters the record. No filter-relevant
/// event at all returns `false`.
fn callee_net_filters_param(ctx: &DetectorContext, callee: &ModelRoutine, param_lc: &str) -> bool {
    last_filter_event(
        callee,
        ctx,
        |name| name.eq_fold_identifier(param_lc),
        false,
        None,
        false,
    )
}

/// G-6: BC VIRTUAL/system tables with NO physical SQL backing (docs/engine-gaps.md
/// G-6). Reads of these resolve against the platform's in-memory metadata store
/// (object/field/session metadata, the `Integer`/`Date` number generators), never
/// a SQL round-trip — so SQL-cost detectors (d1/d4) must not fire on ops targeting
/// them. (d3/d33 already skip unresolved-table ops structurally, and a virtual
/// table never resolves in the source-only workspace, so they need no gate.)
///
/// EXACT BC table names, matched case-insensitively. Deliberately CONSERVATIVE:
/// only tables confidently known to be virtual are listed; any unlisted table
/// keeps firing (the safe direction). Extend by appending the exact table name.
const VIRTUAL_SYSTEM_TABLES: &[&str] = &[
    "AllObj",
    "AllObjWithCaption",
    "Field",
    "Key",
    "Object",
    "Table Metadata",
    "Page Metadata",
    "Codeunit Metadata",
    "Report Metadata",
    "Database Locks",
    "Session",
    "Integer",
    "Date",
    "License Permission",
];

/// True iff `name` EXACTLY matches (case-insensitive) a known BC virtual/system
/// table from the G-6 allowlist.
pub(crate) fn is_virtual_system_table(name: &str) -> bool {
    VIRTUAL_SYSTEM_TABLES
        .iter()
        .any(|t| t.eq_fold_identifier(name))
}

/// G-6 suppression signal (exact, structural): true iff this record op targets a
/// known BC virtual/system table — i.e. its type did NOT resolve to a workspace
/// table (a workspace table with a colliding name is a USER-defined physical
/// table → keep firing) AND the receiving record variable's DECLARED type name is
/// on the `VIRTUAL_SYSTEM_TABLES` allowlist, without a namespace or with one that
/// is `System` or starts with `System.`. The variable lookup mirrors
/// `describe_table`'s tier-2 (case-insensitive name match on the routine's record
/// variables). When unsure (resolved table, unknown variable, no declared type,
/// unlisted name) returns `false` — the detectors keep firing.
pub(crate) fn op_targets_virtual_system_table(
    op: &ModelRecordOperation,
    routine: &ModelRoutine,
    table_by_id: &HashMap<&str, &ModelTable>,
) -> bool {
    // A type that resolved to a table numbered below the platform range is a
    // physical table (a user's, or a dependency's) — never virtual. A resolved
    // PLATFORM table (2000000000+) can be virtual: the cross-app model resolves
    // `Field`, `AllObjWithCaption`, ... (engine-switch S8.5), so "it resolved" no
    // longer means "it is a user table"; the name allowlist below decides (the
    // platform also has physical tables, e.g. `Company`).
    if let Some(tid) = op.table_id.as_deref()
        && let Some(t) = table_by_id.get(tid)
        && t.table_number < 2_000_000_000
    {
        return false;
    }
    let lc = op.record_variable_name.fold_identifier();
    routine
        .record_variables
        .iter()
        .find(|v| v.name.fold_identifier() == lc)
        .and_then(|v| v.table_name.as_deref())
        .is_some_and(|written| match namespaced_key(written) {
            None => is_virtual_system_table(written),
            // Another namespace's `Field` is no table of the platform's (ENG-1328). `System` is
            // Microsoft's, so a table of one's own is not expected there.
            Some(key) => (key.split_once(NAMESPACE_END)).is_some_and(|(namespace, name)| {
                namespace.split('.').next() == Some("system") && is_virtual_system_table(name)
            }),
        })
}

/// G-1 (docs/engine-gaps.md): a `Next` op that IS the `until …` terminator of its
/// enclosing `repeat` loop. `in_until_condition` is the L2 body walk's EXACT
/// structural proof (the op node sits inside the `condition` field of its nearest
/// enclosing `repeat_statement`), so this `Next` is the loop's own per-iteration
/// cursor advancement — removing it breaks the loop, hence never actionable.
/// Suppression-direction safe: only a structurally-proven terminator `Next` is
/// skipped; a mid-body `Next` on another cursor (or ANY non-Next db op) keeps firing.
/// Shared by d1 (interprocedural terminals + in-loop op gate) and d2 (subscriber
/// db-op selection).
pub(crate) fn is_terminator_next(op: &ModelRecordOperation) -> bool {
    op.op == "Next" && op.in_until_condition
}

/// Why an in-loop companion op defeats a whole-set claim. `None` = no veto.
///
/// **This is NOT an eligibility test.** d5 keeps its own `ALLOWED_OTHER_OPS`
/// gate, which rejects `Delete`/`Insert`/`Validate`/`Get` and everything else
/// off that list; this predicate only ever VETOES ops that already passed it.
/// Making it the sole gate would newly ACCEPT those ops — it returns `None`
/// for anything it does not name — which would trade three false positives for
/// a new class of them (issue #21 spec panel, B2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WholeSetBreak {
    /// The loop does not visit every row (`Next(2)`, or an extra body advance).
    SkipsRows,
    /// The selected set is changed mid-iteration (`SetRange`/`SetFilter`).
    ChangesSet,
    /// The traversal order is changed mid-iteration (`SetCurrentKey`).
    ChangesOrder,
}

/// `true` when this `Next` is an ordinary one-row advance.
///
/// Three states, deliberately distinct (issue #21, B6):
/// * `Some([])` — captured, and there genuinely are no arguments → eligible.
/// * `Some([one integer literal "1"])` → eligible.
/// * anything else, **including `None`** → not eligible. `None` means the
///   argument information is unavailable, which must never be read as "no
///   arguments": before #21 every `Next` carried `None`, and reading that as
///   an empty list is exactly the bug.
///
/// `value` is the literal's RAW source text (`l2::ir_walk`'s
/// `ir_expression_info`), so `Next(+1)` and `Next(-1)` lower to unary
/// expressions rather than `Literal::Int` and are correctly rejected, as are
/// `Next(0)`, `Next(Step)` and any other expression.
pub(crate) fn is_unit_advance(op: &ModelRecordOperation) -> bool {
    match op.field_argument_infos.as_deref() {
        Some([]) => true,
        Some([only]) => only.kind == "integer" && only.value.as_deref() == Some("1"),
        _ => false,
    }
}

/// The traversal veto for one in-loop companion op on the loop's driver.
///
/// `Next` is judged by [`is_unit_advance`] plus placement: an advance that is
/// not the candidate loop's own terminator is an EXTRA advance, so the loop
/// skips rows even when every advance is unit-step. Cardinality ("exactly one")
/// is the caller's job — see [`whole_set_advance`] — because a
/// per-op predicate cannot count.
pub(crate) fn whole_set_break(
    op: &ModelRecordOperation,
    candidate_loop: &str,
) -> Option<WholeSetBreak> {
    match op.op.as_str() {
        "Next" => {
            let owns_terminator =
                is_terminator_next(op) && op.loop_stack.last().is_some_and(|l| l == candidate_loop);
            if owns_terminator && is_unit_advance(op) {
                None
            } else {
                Some(WholeSetBreak::SkipsRows)
            }
        }
        "SetRange" | "SetFilter" => Some(WholeSetBreak::ChangesSet),
        "SetCurrentKey" => Some(WholeSetBreak::ChangesOrder),
        // `Reset` clears the filters AND the key; `Copy` replaces the record's
        // whole state including both. Either mid-iteration and the "rest of
        // the set" is a different set.
        "Reset" | "Copy" => Some(WholeSetBreak::ChangesSet),
        // A second retrieval on the DRIVER repositions the cursor, so the loop
        // stops visiting the rows it was going to visit.
        "Find" | "FindFirst" | "FindLast" | "FindSet" | "Get" | "GetBySystemId" => {
            Some(WholeSetBreak::SkipsRows)
        }
        // SetLoadFields/AddLoadFields change which COLUMNS are fetched, not
        // which rows or in what order.
        //
        // Everything else returns no veto, which is safe for d5 because its
        // `ALLOWED_OTHER_OPS` gate rejects it first. d60 has NO such gate, so
        // the arms above are the only thing standing between it and a driver
        // op that breaks traversal — which is why `Reset`/`Copy`/`Find*`/`Get`
        // are named here rather than left to a caller that does not check.
        // Write-class ops on the driver (`Delete`, `Insert`, `ModifyAll`,
        // `DeleteAll`, `Validate`, `Rename`) are a DIFFERENT question: d5
        // name-rejects them via `ALLOWED_OTHER_OPS`, and d60 via its own
        // `DRIVER_OPS_DATATRANSFER_CAN_REPLACE` allow-list (issue #16).
        _ => None,
    }
}

/// The op id of the loop's whole-set advance on `driver`, or `None` when the
/// loop is not shown to visit every row of the driver's set.
///
/// All of: the loop's terminator EXHAUSTS the driver (`PLoop::exhausting_advance`:
/// `until R.Next() = 0`, or `until Done` with `Done := R.Next() = 0` -- #49, #50),
/// that terminator's `Next` is the ONLY advance on the driver in the loop, and
/// it steps one row. A compound or wrong-polarity `until` has no exhausting
/// advance and fails here, which is what silences those shapes (#49).
///
/// Counting is separate from [`whole_set_break`] because a per-op predicate
/// cannot see the other ops (issue #21, B10). Zero advances is also a failure.
/// The shared [`is_terminator_next`] is deliberately NOT strengthened: d1/d2
/// ask whether an op is loop control, not whether the loop exhausts (#49).
/// Callers exclude the returned op from their [`whole_set_break`] scan.
pub(crate) fn whole_set_advance<'a>(
    ops_in_loop: &[&'a ModelRecordOperation],
    driver: &str,
    lp: &crate::program::body::features::PLoop,
) -> Option<&'a str> {
    let (var, advance_id) = lp.exhausting_advance.as_ref()?;
    if var != driver {
        return None;
    }
    let advances: Vec<&&ModelRecordOperation> = ops_in_loop
        .iter()
        .filter(|op| op.op == "Next" && op.record_variable_name.fold_identifier() == driver)
        .collect();
    match advances.as_slice() {
        [only] if only.id == *advance_id && is_unit_advance(only) => Some(only.id.as_str()),
        _ => None,
    }
}

/// `temp_state.kind === "known" && value === true`. A `None` temp_state (al-sem
/// always sets `{kind:"unknown"}`) is NOT a known-temp. Shared by d1 and d2
/// (and mirrors d33's inline gate): an op provably on a temporary record does no
/// physical-db work. `routine` owns `op`.
///
/// ENG-1026: the keyword on a `var` parameter proves nothing, as its caller may pass a physical record.
/// The detectors still take the author's word for it; d1 asks the callers.
pub(crate) fn is_known_temp(op: &ModelRecordOperation, routine: &ModelRoutine) -> bool {
    is_temp_or_declared(op.temp_state.get(routine), routine)
}

/// ENG-1026: whether the table-event subscriber `to` exits first thing for a temporary record, in every
/// `#if` arm. It does nothing for an operation on one. The graph keeps the edge where only the callers
/// say the record is temporary, so a detector that asks what an operation runs has to ask this too.
pub(crate) fn exits_for_a_temporary_record(ctx: &DetectorContext, to: &str) -> bool {
    ctx.routine_by_id.get(to).is_some_and(|r| {
        let rows = ctx.arm_rows.rows_or(to, r);
        // Where only some build asks, the author still wants a stored record: no finding. A table's own
        // `IsTemporary` asks something else, so there the finding stays.
        (rows.iter()).all(|r| r.table_event_exits.may_leave().0)
    })
}

/// ENG-1026: whether the `table-event` edge from operation `op` of `from` to `to` runs nothing: the
/// operation's record is temporary and [`exits_for_a_temporary_record`]. Known as such, proven by its
/// callers, or a parameter declared so that no caller is seen to hand a stored record: the author's
/// word, as a caller may not be known. Needs `substrate::CLOSED_WORLD_TEMP`.
pub(crate) fn table_event_runs_nothing(
    ctx: &DetectorContext,
    from: &str,
    op: &str,
    to: &str,
) -> bool {
    let temporary = || {
        let routine = ctx.routine_for_site(from, op)?;
        let op = routine.record_operations.iter().find(|o| o.id == op)?;
        let state = op.temp_state.get(routine);
        let params = &ctx.closed_world_temp_params;
        // Known: `prove_event_param_temps` settles a state after the edges are built.
        Some(
            crate::program::body::features::temp_state_suppresses(state)
                || crate::engine::l5::closed_world_temp::pd_state_proven_temp(state, from, params),
        )
    };
    exits_for_a_temporary_record(ctx, to) && temporary() == Some(true)
}

/// [`is_known_temp`] of a `state` in `routine`.
pub(crate) fn is_temp_or_declared(
    state: Option<&crate::program::body::features::PTempState>,
    routine: &ModelRoutine,
) -> bool {
    let declared = state
        .filter(|s| s.kind == "parameter-dependent")
        .and_then(|s| s.parameter_index)
        .is_some_and(|i| {
            let mut params = routine.parameters.iter();
            params.any(|p| p.index == i && p.declared_temporary)
        });
    declared || crate::program::body::features::temp_state_suppresses(state)
}

/// ENG-541: lower `finding` to `info`, and say why, when every one of `ops` works on a record that
/// may be real but is expected temporary: its table's `OnInsert` refuses a real record and no known
/// caller passes one (`ctx.expected_temp_params`). `if_real` says what the finding means if the
/// record is real after all. Only for a finding whose harm needs a real record. The table is the
/// operation's own. Returns whether it lowered.
pub(crate) fn lower_if_expected_temporary<'a>(
    finding: &mut crate::engine::l5::finding::Finding,
    ops: impl IntoIterator<Item = &'a ModelRecordOperation>,
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    if_real: &str,
) -> bool {
    let mut table = None;
    for op in ops {
        table = op
            .table_id
            .as_deref()
            .and_then(|t| ctx.table_by_id.get(t))
            .filter(|t| {
                t.expects_temporary
                    && crate::engine::l5::closed_world_temp::pd_state_proven_temp(
                        op.temp_state.get(routine),
                        &routine.id,
                        &ctx.expected_temp_params,
                    )
            });
        if table.is_none() {
            return false;
        }
    }
    let Some(table) = table else { return false };
    finding.severity = "info".to_string();
    finding.root_cause.push_str(&format!(
        " al-sem can't tell whether this record is temporary. {}{EXPECTS_TEMPORARY}{if_real}",
        table.name
    ));
    true
}

/// Longer than a table's name can be, so a name never counts as the reason.
const EXPECTS_TEMPORARY: &str =
    " is meant for temporary records: its OnInsert refuses a real one. ";

/// The run's line on the findings [`lower_if_expected_temporary`] lowered: what al-sem can't see.
/// `None` when there are none.
pub(crate) fn expected_temporary_note(
    findings: &[crate::engine::l5::finding::Finding],
) -> Option<String> {
    let n = findings
        .iter()
        .filter(|f| f.root_cause.contains(EXPECTS_TEMPORARY))
        .count();
    let (are, their) = if n == 1 {
        (" is", "its")
    } else {
        ("s are", "their")
    };
    (n > 0).then(|| {
        format!(
            "{n} finding{are} at info because {their} table's OnInsert refuses real records. al-sem \
             can't see rows added without running that trigger, rows from before it was written, \
             or callers it can't resolve or that are in apps that are not loaded."
        )
    })
}

/// Anchor containment: `inner` sits fully inside `outer` (inclusive bounds).
/// Shared by the loop-body detectors (d56 clone-in-loop, d60 upgrade-loop) to
/// ask "is this statement/anchor within that loop?".
pub(crate) fn anchor_within(inner: &PAnchor, outer: &PAnchor) -> bool {
    let starts_ok = outer.start_line < inner.start_line
        || (outer.start_line == inner.start_line && outer.start_column <= inner.start_column);
    let ends_ok = inner.end_line < outer.end_line
        || (inner.end_line == outer.end_line && inner.end_column <= outer.end_column);
    starts_ok && ends_ok
}

/// The record-VARIABLE analogue of [`is_known_temp`]: `temp_state.kind == "known"
/// && value == Some(true)` on an `ModelRecordVariable`. A provably-temporary record
/// var is an in-memory buffer — ops on it do no physical-db work. Used by d56 to
/// exclude a temp-buffer source (materialize-into-persisted is not a redundant
/// cursor re-write).
pub(crate) fn is_known_temp_var(
    rv: &crate::program::model::workspace::ModelRecordVariable,
    routine: &ModelRoutine,
) -> bool {
    is_temp_or_declared(Some(&rv.temp_state), routine)
}

/// `unquotedFieldName` from `model/expression.ts`:
/// Resolve a field-name argument to its unquoted form. Prefers `.value` (set on
/// `quoted_identifier` / `string_literal` / `qualified_enum_value`) over `.text`.
/// Preserves original case — callers lowercase for comparison where needed.
/// Shared across d18 (CalcFields-arg literal check) and d22 (CalcFields-arg coverage).
pub(crate) fn unquoted_field_name(info: &PExpressionInfo) -> String {
    if let Some(v) = &info.value {
        return v.to_string();
    }
    info.text.to_string()
}

/// Build the internal `SourceAnchor` from an L2 `PAnchor` + the owning routine.
/// Drops `enclosingRoutineId` from the PAnchor (which doesn't carry one) and
/// stamps the routine's own id. Hash fields default to `None`.
pub(crate) fn anchor_of(a: &PAnchor, routine: &ModelRoutine) -> SourceAnchor {
    SourceAnchor {
        source_unit_id: a.source_unit_id.to_string(),
        start_line: a.start_line,
        start_column: a.start_column,
        end_line: a.end_line,
        end_column: a.end_column,
        enclosing_routine_id: routine.id.clone(),
        syntax_kind: a.syntax_kind.to_string(),
        normalized_text_hash: None,
        leading_context_hash: None,
        trailing_context_hash: None,
    }
}

/// #252: the resolved table of the caller's record variable (`vars` = the caller's
/// `record_variables`) that `binding` passes (d39-d42 loose subjects). Matched by
/// record-variable id, else by folded name; `None` when neither resolves to a
/// table ([`callee_param_table_subject`] then writes `?`).
pub(crate) fn binding_source_table<'r>(
    vars: &'r [std::sync::Arc<ModelRecordVariable>],
    binding: &PCallArgumentBinding,
) -> Option<&'r str> {
    let by_id = binding
        .source_record_variable_id
        .as_deref()
        .and_then(|id| vars.iter().find(|v| v.id == id));
    let by_name = || {
        let name = binding.source_variable_name.as_deref()?.fold_identifier();
        vars.iter().find(|v| v.name.fold_identifier() == name)
    };
    by_id.or_else(by_name)?.table_id.as_deref()
}

/// #252: the d39-d42 loose subject `{prefix}/{callee}/{param index}/{caller table}`:
/// the caller and its call site drop; an unresolved caller table is `?`.
pub(crate) fn callee_param_table_subject(
    prefix: &str,
    callee_id: &str,
    idx: u32,
    vars: &[std::sync::Arc<ModelRecordVariable>],
    binding: &PCallArgumentBinding,
) -> LooseSubject {
    LooseSubject {
        object_id: None,
        key: format!(
            "{prefix}/{callee_id}/{idx}/{}",
            binding_source_table(vars, binding).unwrap_or("?")
        ),
        // The source table is in the key already.
        own_table: false,
    }
}

/// The note of the evidence step [`dedupe_alternate_declarations`] adds for each
/// other declaration; [`suppression_sites`] reads it back.
pub(crate) const ALTERNATE_DECLARATION_NOTE: &str =
    "the same in another declaration of this routine (an #if arm)";

/// ENG-101 sol r2: the `(source unit, 1-based line)` sites an inline
/// `// al-sem-ignore` must ALL cover to suppress a finding that merges several
/// sites, or `None` for a finding with one site (the primary-line rule):
/// - d22's merged reads: every read in its evidence (one routine's reads, or the
///   reads of its `#if` declarations, possibly in different files);
/// - a finding [`dedupe_alternate_declarations`] kept: its primary location and
///   each other declaration's.
///
/// A directive above one of them must not hide the others, which were separate
/// findings before the merge.
pub(crate) fn suppression_sites(
    f: &crate::engine::l5::finding::Finding,
) -> Option<Vec<(String, u32)>> {
    let site = |a: &crate::engine::l5::finding::SourceAnchor| {
        (a.source_unit_id.to_string(), a.start_line + 1)
    };
    if f.detector == d22::DETECTOR {
        return (f.evidence_path.len() > 1).then(|| {
            f.evidence_path
                .iter()
                .map(|s| site(&s.source_anchor))
                .collect()
        });
    }
    let others: Vec<_> = f
        .evidence_path
        .iter()
        .filter(|s| s.note == ALTERNATE_DECLARATION_NOTE)
        .map(|s| site(&s.source_anchor))
        .collect();
    (!others.is_empty()).then(|| {
        let mut all = vec![site(&f.primary_location)];
        all.extend(others);
        all
    })
}

/// ENG-101 sol r1: ONE finding per `rootCauseKey` where a routine is declared more
/// than once (the `#if` arms of one routine: several model rows, one routine id).
/// Each row emits the same key, so the copies would share one fingerprint. The
/// finding kept is the first in source order (file, line, column, then id); each
/// other copy's primary location is appended to its evidence, so every declaration
/// stays visible. A key emitted once passes through unchanged.
pub(crate) fn dedupe_alternate_declarations(
    findings: Vec<crate::engine::l5::finding::Finding>,
) -> Vec<crate::engine::l5::finding::Finding> {
    use crate::engine::l5::finding::{EvidenceStep, Finding};
    let mut groups: std::collections::BTreeMap<String, Vec<Finding>> = Default::default();
    for f in findings {
        groups.entry(f.root_cause_key.clone()).or_default().push(f);
    }
    groups
        .into_values()
        .map(|mut copies| {
            copies.sort_by(|a, b| {
                let at = |f: &Finding| {
                    let l = &f.primary_location;
                    (l.source_unit_id.clone(), l.start_line, l.start_column)
                };
                at(a).cmp(&at(b)).then_with(|| a.id.cmp(&b.id))
            });
            let rest = copies.split_off(1);
            let mut kept = copies.pop().expect("a group has at least one finding");
            for other in rest {
                kept.evidence_path.push(EvidenceStep {
                    routine_id: other.primary_location.enclosing_routine_id.clone(),
                    operation_id: None,
                    callsite_id: None,
                    loop_id: None,
                    source_anchor: other.primary_location,
                    note: ALTERNATE_DECLARATION_NOTE.into(),
                });
            }
            kept
        })
        .collect()
}

/// The registered detector list, in the EXACT order of al-sem's ALL_DETECTORS
/// (DEFAULT_DETECTORS first, then OPT_IN_DETECTORS). This order governs the
/// `detectorStats` array for the `all` slot; the `default` slot is a subset in this
/// same order (as `select_detectors` filters by name while preserving registry order).
/// [`default_detectors`] defines that default set; this list is it followed by
/// [`opt_in_detectors`].
///
/// DEFAULT order (9): d1, d2, d5, d29, d32, d34, d36, d42, d60.
/// OPT_IN order (26, then [`FEW_USEFUL`]): d40, d46, d47, d48, d49, d50, d51, d17, d8, d45, d61, d62, d63, d64,
///   d65, d68, d69, d70, d66, d10, d10-key-unknown, d10-writes-unseen, d43, d44, d10-writes-unknown,
///   d34-commit-in-callee.
pub fn registered_detectors() -> Vec<Detector> {
    let mut all = default_detectors();
    all.extend(opt_in_detectors());
    all
}

/// Former default detectors that are opt-in. Those without a comment: few of their findings are useful
/// on real code (ENG-994), the owner's list of 2026-12-22, after an independent judging of findings on
/// Microsoft's open code. The three with one: the owner's decision of 2026-12-23 (ENG-1085). To bring one
/// back: delete its line, and move its name in `default_and_opt_in_membership`.
const FEW_USEFUL: &[&str] = &[
    d3::DETECTOR,
    // Compares only the first part of the key, so it calls two rows "the same key". Back in the
    // default set: ENG-1087 landed, and useful findings in a judged sample.
    d4::DETECTOR,
    d7::DETECTOR,
    d9::DETECTOR,
    d11::DETECTOR,
    d12::DETECTOR,
    // Has nothing to report on code that compiles (its module doc), so nothing brings it back.
    d13::DETECTOR,
    d14::DETECTOR,
    d16::DETECTOR,
    d18::DETECTOR,
    d19::DETECTOR,
    d20::DETECTOR,
    d21::DETECTOR,
    d22::DETECTOR,
    d33::DETECTOR,
    d35::DETECTOR,
    d37::DETECTOR,
    d38::DETECTOR,
    d39::DETECTOR,
    d41::DETECTOR,
    d52::DETECTOR,
    d54::DETECTOR,
    d55::DETECTOR,
    d56::DETECTOR,
    // Says that nothing clears the variable when the clearing routine is in a dependency's object of
    // which the model holds only a part. The preset `bcquality` still runs it, with that false case.
    // Back in the default set: ENG-1088 landed, and useful findings in a judged sample.
    d57::DETECTOR,
    d58::DETECTOR,
    d59::DETECTOR,
];

/// The detectors that keep a severity above `medium`, each with the highest one it gives (ENG-1023,
/// owner decision 2026-12-22): at least half of its judged findings were useful. A detector moves in
/// or out by its line here, with the numbers behind it.
const HALF_USEFUL: &[(&str, &str)] = &[
    // 15 of 30 useful, 2026-12-22
    (d2::DETECTOR, "high"),
];

/// The severity a report shows for a detector's own: at most `medium` unless it is in [`HALF_USEFUL`].
pub(crate) fn shown_severity<'a>(detector: &str, own: &'a str) -> &'a str {
    let capped = HALF_USEFUL.iter().all(|(name, _)| *name != detector);
    if capped && matches!(own, "high" | "critical") {
        "medium"
    } else {
        own
    }
}

/// Lowers each finding, and the routes it lists, to [`shown_severity`]. Gives back the own severity of
/// those it lowered, by id. The operations of a d1 finding keep theirs, so their order (worst first)
/// and a baseline read it; whoever prints one asks `shown_severity`.
pub(crate) fn cap_severity(
    findings: &mut [crate::engine::l5::finding::Finding],
) -> std::collections::HashMap<String, String> {
    let mut lowered = std::collections::HashMap::new();
    for f in findings {
        for c in f.cohort_contexts.iter_mut().flatten() {
            c.severity = shown_severity(&f.detector, &c.severity).to_string();
        }
        let shown = shown_severity(&f.detector, &f.severity).to_string();
        if shown != f.severity {
            let own = std::mem::replace(&mut f.severity, shown);
            lowered.insert(f.id.clone(), own);
        }
    }
    lowered
}

/// The detectors a plain run of alsem 3.1.0 did that could report `high` or `critical` then: what a build
/// with `--fail-on high` stood on. Without d53, which is gone, and d13, which finds nothing in code that
/// compiles. [`crate::engine::gate::run::check_fail_on`] names them.
pub(crate) const ABOVE_MEDIUM_IN_3_1_0: &[&str] = &[
    d1::DETECTOR,
    d2::DETECTOR,
    d7::DETECTOR,
    d10::DETECTOR,
    d16::DETECTOR,
    d33::DETECTOR,
    d34::DETECTOR,
    d35::DETECTOR,
    d38::DETECTOR,
    d41::DETECTOR,
    d43::DETECTOR,
    d52::DETECTOR,
    d55::DETECTOR,
];

/// `level` is above `medium`, where most detectors stop.
fn above_medium(level: &str) -> bool {
    matches!(level, "high" | "critical")
}

/// Those `running` that can report `level`, one above `medium`.
fn reaching(level: &str, running: &[Detector]) -> Vec<&'static str> {
    (HALF_USEFUL.iter())
        .filter(|(name, max)| {
            (*max == level || *max == "critical") && running.iter().any(|d| d.name == *name)
        })
        .map(|(name, _)| *name)
        .collect()
}

/// A finding of the detectors `running` can have the severity `level`.
pub(crate) fn can_reach(level: &str, running: &[Detector]) -> bool {
    !above_medium(level) || !reaching(level, running).is_empty()
}

/// What a run with `flag` (`--fail-on` or `--min-severity`) at a `level` above `medium` says: which of
/// its detectors can reach that level at all. `None` at `medium` and below.
pub(crate) fn severity_threshold_note(
    flag: &str,
    level: Option<&str>,
    running: &[Detector],
) -> Option<String> {
    let level = level.filter(|l| above_medium(l))?;
    let reach = reaching(level, running);
    Some(if reach.is_empty() {
        format!(
            "{flag} {level}: no detector in this run reports {level}, so no finding can reach this \
             level; use {flag} medium"
        )
    } else {
        format!(
            "{flag} {level}: in this run only {} can report {level}; every other detector reports \
             at most medium",
            reach.join(", ")
        )
    })
}

/// The DEFAULT detector set: what `alsem analyze` runs with no `--detector` or
/// `--preset`, and what digest, prove, fingerprint, `diff --strict`, events and
/// policy check run (on their `View`, #160).
/// Demote a detector by moving its entry from [`default_candidates`] to
/// [`opt_in_detectors`], or by a line in [`FEW_USEFUL`].
pub fn default_detectors() -> Vec<Detector> {
    let mut all = default_candidates();
    all.retain(|d| !FEW_USEFUL.contains(&d.name.as_str()));
    all
}

/// The default set with the [`FEW_USEFUL`] detectors still in it.
fn default_candidates() -> Vec<Detector> {
    // `requires` bits (W1.0): derived from the per-detector `ctx.<field>` audit +
    // the indirect-consumption grep (helpers reading substrate fields are attributed
    // to their callers). `0` = core-only (reads only always-built context). See
    // `registry::substrate`. Under-declaration is caught by the full-vs-minimal
    // parity test (`tests/gap/gap_detector_substrate_parity.rs`).
    vec![
        // --- DEFAULT_DETECTORS (al-sem registry order, then the BCQuality-wave defaults) ---
        Detector {
            name: d1::DETECTOR.to_string(),
            run: d1::detect_d1,
            rule_name: "DbOpInLoop",
            short_description: "Database operation inside a loop",
            concern: Concern::Performance,
            // summaries + uncertainties_by_node + closed_world_temp_params.
            requires: substrate::SUMMARIES
                | substrate::CORE_SUMMARIES
                | substrate::CLOSED_WORLD_TEMP,
        },
        Detector {
            name: d2::DETECTOR.to_string(),
            run: d2::detect_d2,
            rule_name: "EventFanoutInLoop",
            short_description: "Event raised inside a loop with DB-touching subscribers",
            concern: Concern::Performance,
            // summaries + uncertainties_by_node.
            requires: substrate::SUMMARIES | substrate::CORE_SUMMARIES,
        },
        Detector {
            name: d3::DETECTOR.to_string(),
            run: d3::detect_d3,
            rule_name: "MissingSetLoadFields",
            short_description: "Missing SetLoadFields before record retrieval",
            concern: Concern::Performance,
            // parameter_roles_by_routine + closed_world_temp_params + summaries
            // (confidence reads the coverage record, ENG-287).
            requires: substrate::SUMMARIES
                | substrate::CORE_SUMMARIES
                | substrate::CLOSED_WORLD_TEMP,
        },
        Detector {
            name: d4::DETECTOR.to_string(),
            run: d4::detect_d4,
            rule_name: "RepeatedLookupInLoop",
            short_description: "Repeated identical lookup inside a loop",
            concern: Concern::Performance,
            requires: substrate::CLOSED_WORLD_TEMP,
        },
        Detector {
            name: d5::DETECTOR.to_string(),
            run: d5::detect_d5,
            rule_name: "SetBasedOpportunity",
            short_description: "Loop-and-Modify candidate for ModifyAll",
            concern: Concern::Performance,
            // ENG-758: what runs on the table's modify, over the whole program.
            requires: substrate::TABLE_EVENTS,
        },
        Detector {
            name: d7::DETECTOR.to_string(),
            run: d7::detect_d7,
            rule_name: "RecursiveEventExpansion",
            short_description: "Event subscriber chain forms a cycle",
            concern: Concern::Behaviour,
            requires: 0,
        },
        Detector {
            name: d9::DETECTOR.to_string(),
            run: d9::detect_d9,
            rule_name: "TransactionSpanSummary",
            short_description: "Transaction span summary (info)",
            concern: Concern::Behaviour,
            requires: substrate::TRANSACTION_SPANS,
        },
        Detector {
            name: d11::DETECTOR.to_string(),
            run: d11::detect_d11,
            rule_name: "ModifyWithoutGet",
            short_description: "Modify without prior Get",
            concern: Concern::Behaviour,
            requires: 0,
        },
        Detector {
            name: d12::DETECTOR.to_string(),
            run: d12::detect_d12,
            rule_name: "DeadIntegrationEvent",
            short_description: "Integration event has no subscribers",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d13::DETECTOR.to_string(),
            run: d13::detect_d13,
            rule_name: "CrossAppInternalCall",
            short_description: "Cross-extension call into an internal procedure",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d14::DETECTOR.to_string(),
            run: d14::detect_d14,
            rule_name: "DeadRoutine",
            short_description: "Routine unreachable from any entry point",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d16::DETECTOR.to_string(),
            run: d16::detect_d16,
            rule_name: "ObsoleteRoutineCall",
            short_description: "Call to an obsolete routine",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d18::DETECTOR.to_string(),
            run: d18::detect_d18,
            rule_name: "ConstantFilterInLoop",
            short_description: "Constant SetRange/SetFilter inside a loop",
            concern: Concern::Performance,
            requires: 0,
        },
        Detector {
            name: d19::DETECTOR.to_string(),
            run: d19::detect_d19,
            rule_name: "UnusedParameter",
            short_description: "Procedure parameter never used in the body",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d20::DETECTOR.to_string(),
            run: d20::detect_d20,
            rule_name: "UnreachableAfterExit",
            short_description: "Statement after an unconditional exit is unreachable",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d21::DETECTOR.to_string(),
            run: d21::detect_d21,
            rule_name: "ReadWithoutLoad",
            short_description: "Read on a record variable that was never loaded",
            concern: Concern::Behaviour,
            requires: 0,
        },
        Detector {
            name: d22::DETECTOR.to_string(),
            run: d22::detect_d22,
            rule_name: "FlowFieldWithoutCalcFields",
            short_description: "FlowField read without prior CalcFields",
            concern: Concern::Behaviour,
            requires: 0,
        },
        Detector {
            name: d29::DETECTOR.to_string(),
            run: d29::detect_d29,
            rule_name: "SubscriberModifyOnEventRecord",
            short_description: "Subscriber modifies the event record, re-firing the same event",
            concern: Concern::Behaviour,
            requires: 0,
        },
        Detector {
            name: d32::DETECTOR.to_string(),
            run: d32::detect_d32,
            rule_name: "ConstantBooleanParameter",
            short_description: "Boolean parameter passed the same literal at every call site",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d33::DETECTOR.to_string(),
            run: d33::detect_d33,
            rule_name: "UnfilteredBulkWrite",
            short_description: "DeleteAll/ModifyAll without a narrowing filter",
            concern: Concern::Behaviour,
            requires: 0,
        },
        Detector {
            name: d34::DETECTOR.to_string(),
            run: d34::detect_d34,
            rule_name: "CommitInLoop",
            short_description: "Commit inside a loop",
            concern: Concern::Behaviour,
            requires: substrate::SUMMARIES,
        },
        Detector {
            name: d35::DETECTOR.to_string(),
            run: d35::detect_d35,
            rule_name: "CommitInEventSubscriber",
            short_description: "Commit reachable, or not ruled out, from an event subscriber",
            concern: Concern::Behaviour,
            // CORE_SUMMARIES: the unknown arm's `cappedBy` reads the uncertainty
            // view (#148); summaries: and the coverage record (ENG-287);
            // closed-world temp: subscribers that do nothing (ENG-1026).
            requires: substrate::SUMMARIES
                | substrate::CORE_SUMMARIES
                | substrate::CLOSED_WORLD_TEMP,
        },
        Detector {
            name: d36::DETECTOR.to_string(),
            run: d36::detect_d36,
            rule_name: "LateSetLoadFields",
            short_description: "SetLoadFields placed after the record is loaded",
            concern: Concern::Performance,
            requires: 0,
        },
        Detector {
            name: d37::DETECTOR.to_string(),
            run: d37::detect_d37,
            rule_name: "ValidateWithoutPersist",
            short_description: "Validate with no later Modify or Insert to persist it",
            concern: Concern::Behaviour,
            // parameter_roles_by_routine (+ upgraded_bindings, always-built core).
            requires: substrate::CORE_SUMMARIES,
        },
        Detector {
            name: d38::DETECTOR.to_string(),
            run: d38::detect_d38,
            rule_name: "SubscriberToObsoleteEvent",
            short_description: "Event subscriber bound to an obsolete publisher",
            concern: Concern::Maintainability,
            requires: 0,
        },
        Detector {
            name: d39::DETECTOR.to_string(),
            run: d39::detect_d39,
            rule_name: "RecordLeftDirtyAcrossChain",
            short_description: "Record changed by a helper is never persisted by the caller",
            concern: Concern::Behaviour,
            // parameter_roles_by_routine.
            requires: substrate::CORE_SUMMARIES,
        },
        Detector {
            name: d41::DETECTOR.to_string(),
            run: d41::detect_d41,
            rule_name: "TransitiveFilterLoss",
            short_description: "Callee resets filters the caller still relies on",
            concern: Concern::Behaviour,
            // parameter_roles_by_routine.
            requires: substrate::CORE_SUMMARIES,
        },
        Detector {
            name: d42::DETECTOR.to_string(),
            run: d42::detect_d42,
            rule_name: "CrossCallWrongSetLoadFields",
            short_description: "Caller's SetLoadFields omits fields the callee needs",
            concern: Concern::Performance,
            // parameter_roles_by_routine.
            requires: substrate::CORE_SUMMARIES,
        },
        // d52: BCQuality wave (bulk-write-param-no-temp-guard).
        Detector {
            name: d52::DETECTOR.to_string(),
            run: d52::detect_d52,
            rule_name: "BulkWriteParamNoTempGuard",
            short_description: "Bulk write on a var record parameter with no temporary guard",
            concern: Concern::Behaviour,
            requires: substrate::CLOSED_WORLD_TEMP,
        },
        // d54: BCQuality wave (publish-in-tryfunction-cone).
        Detector {
            name: d54::DETECTOR.to_string(),
            run: d54::detect_d54,
            rule_name: "PublishInTryFunctionCone",
            short_description: "Event published inside a TryFunction's call cone",
            concern: Concern::Behaviour,
            requires: 0,
        },
        // d55: BCQuality wave (event-publish-in-loop).
        Detector {
            name: d55::DETECTOR.to_string(),
            run: d55::detect_d55,
            rule_name: "EventPublishInLoop",
            short_description: "Event published directly inside a loop",
            concern: Concern::Performance,
            requires: 0,
        },
        // d56: BCQuality wave (clone-before-write-in-loop). Re-promoted from
        // opt-in: the keyRemappedClone skip (PK / SetCurrentKey field
        // reassignment on the clone) excludes the residual key-remap shape. See
        // d56.rs module doc.
        Detector {
            name: d56::DETECTOR.to_string(),
            run: d56::detect_d56,
            rule_name: "CloneBeforeWriteInLoop",
            short_description: "Record cloned before Modify/Delete inside a loop",
            concern: Concern::Performance,
            requires: 0,
        },
        // d57: BCQuality wave (singleinstance-growing-state).
        Detector {
            name: d57::DETECTOR.to_string(),
            run: d57::detect_d57,
            rule_name: "SingleInstanceGrowingState",
            short_description: "SingleInstance subscriber grows a global that is never cleared",
            concern: Concern::Performance,
            requires: 0,
        },
        // d58: BCQuality wave (query-filter-after-open).
        Detector {
            name: d58::DETECTOR.to_string(),
            run: d58::detect_d58,
            rule_name: "QueryFilterAfterOpen",
            short_description: "Query filter set after Open",
            concern: Concern::Behaviour,
            requires: 0,
        },
        // d59: BCQuality wave (integrationevent-var-boolean-guard).
        Detector {
            name: d59::DETECTOR.to_string(),
            run: d59::detect_d59,
            rule_name: "IntegrationEventVarBooleanGuard",
            short_description: "IntegrationEvent var Boolean parameter can bypass a guard",
            concern: Concern::Behaviour,
            requires: 0,
        },
        // d60: BCQuality wave (upgrade-loop-should-be-datatransfer).
        Detector {
            name: d60::DETECTOR.to_string(),
            run: d60::detect_d60,
            rule_name: "UpgradeLoopShouldBeDataTransfer",
            short_description: "Row-by-row Modify loop in upgrade code; use DataTransfer",
            concern: Concern::Performance,
            requires: 0,
        },
    ]
}

/// The OPT-IN detector set: run only when named by `--detector` or a preset.
/// The [`FEW_USEFUL`] detectors come last.
pub fn opt_in_detectors() -> Vec<Detector> {
    let mut all = vec![
        // --- OPT_IN_DETECTORS (al-sem opt-in order, then the BCQuality-wave opt-ins, then
        // ENG-719's and ENG-718's) ---
        // d40: OPT-IN in al-sem (transitive-load-missing).
        Detector {
            name: d40::DETECTOR.to_string(),
            run: d40::detect_d40,
            rule_name: "TransitiveLoadMissing",
            short_description: "Record passed unloaded to a callee that needs it loaded",
            concern: Concern::Behaviour,
            // parameter_roles_by_routine.
            requires: substrate::CORE_SUMMARIES,
        },
        // d46: OPT-IN in al-sem (commit-in-lifecycle).
        Detector {
            name: d46::DETECTOR.to_string(),
            run: d46::detect_d46,
            rule_name: "CommitInLifecycle",
            short_description: "Commit reachable from an Install/Upgrade codeunit trigger",
            concern: Concern::Behaviour,
            // uncertainties_by_node (path walker) + summaries (confidence reads
            // the coverage record, ENG-287).
            requires: substrate::SUMMARIES | substrate::CORE_SUMMARIES,
        },
        // d47: OPT-IN (io-unsafe-txn, surfaced by transaction-integrity preset).
        Detector {
            name: d47::DETECTOR.to_string(),
            run: d47::detect_d47,
            rule_name: "IoUnsafeTxn",
            short_description: "External IO inside an open write transaction / before commit",
            concern: Concern::Behaviour,
            requires: substrate::ORDERING_FACTS,
        },
        // d48: OPT-IN (io-in-loop, surfaced by transaction-integrity preset).
        Detector {
            name: d48::DETECTOR.to_string(),
            run: d48::detect_d48,
            rule_name: "IoInLoop",
            short_description: "External IO (HTTP/FILE) inside a loop",
            concern: Concern::Performance,
            // summaries + uncertainties_by_node.
            requires: substrate::SUMMARIES | substrate::CORE_SUMMARIES,
        },
        // d49: OPT-IN (uncommitted-write-before-ui, surfaced by transaction-integrity preset).
        Detector {
            name: d49::DETECTOR.to_string(),
            run: d49::detect_d49,
            rule_name: "UncommittedWriteBeforeUi",
            short_description: "DB write pending at a window-opening UI call (BC runtime error)",
            concern: Concern::Behaviour,
            requires: substrate::ORDERING_FACTS,
        },
        // d50: OPT-IN. ENG-22: a checked run with a write pending (BC raises
        // an error at the run); the id keeps its old name, the rule is new.
        Detector {
            name: d50::DETECTOR.to_string(),
            run: d50::detect_d50,
            rule_name: "CheckedRunWithPendingWrite",
            short_description: "Checked Codeunit.Run with a DB write pending (BC runtime error at the run)",
            concern: Concern::Behaviour,
            // summaries + transaction_spans.
            requires: substrate::SUMMARIES | substrate::TRANSACTION_SPANS,
        },
        // d51: OPT-IN (retry-side-effect-duplication).
        Detector {
            name: d51::DETECTOR.to_string(),
            run: d51::detect_d51,
            rule_name: "RetrySideEffectDuplication",
            short_description: "Write-direction external request before an escaping error — may duplicate on retry (advisory)",
            concern: Concern::Behaviour,
            requires: substrate::ORDERING_FACTS,
        },
        // d17: OPT-IN since engine-switch S8.5 (min-version-drift). It knows the
        // resolved version, not the MinVersion symbols, so it cannot tell whether
        // a called API is missing at MinVersion: all cross-app findings on
        // CDO/DO were false (80 % build drift, now ignored; the rest calls that exist at
        // MinVersion). Wake: a MinVersion symbol package to compare against.
        Detector {
            name: d17::DETECTOR.to_string(),
            run: d17::detect_d17,
            rule_name: "MinVersionDrift",
            short_description: "Call into API newer than declared MinVersion",
            concern: Concern::Maintainability,
            requires: 0,
        },
        // d8: OPT-IN since engine-switch S8 (owner decision 2026-10-07). It now
        // counts only the writes pending at the Commit (S8 gap 3: x0.25 on CDO),
        // but its verified false-positive rate is still above 30% and the real
        // findings are small intended Commits. Wake: the causes in OUTSTANDING
        // ("d8 after S8 gap 3").
        Detector {
            name: d8::DETECTOR.to_string(),
            run: d8::detect_d8,
            rule_name: "CommitInTransaction",
            short_description: "Commit inside a posting transaction span",
            concern: Concern::Behaviour,
            // summaries + transaction_spans.
            requires: substrate::SUMMARIES | substrate::TRANSACTION_SPANS,
        },
        // d45: OPT-IN since engine-switch S8 (2026-10-07). 20 of 40 sampled
        // cross-app findings were false at S8.4, and 12 of 12 verified S8.6
        // additions. The dominant cause is a subscriber that exits unless an
        // event argument read from a DATABASE ROW matches its own app (Guided
        // Experience `ExtensionId`), which no sound static tracking decides. Wake:
        // OUTSTANDING ("False-positive causes exposed by S8.6").
        Detector {
            name: d45::DETECTOR.to_string(),
            run: d45::detect_d45,
            rule_name: "EventTransitiveTableExposure",
            short_description: "Tables written by an event's transitive subscriber chain",
            concern: Concern::Behaviour,
            requires: substrate::SUMMARIES | substrate::CLOSED_WORLD_TEMP,
        },
        // d61: OPT-IN (BCQuality wave, ishandled-bypasses-critical-write).
        Detector {
            name: d61::DETECTOR.to_string(),
            run: d61::detect_d61,
            rule_name: "IsHandledBypassesCriticalWrite",
            short_description: "IsHandled lets a subscriber skip a critical record write",
            concern: Concern::Behaviour,
            requires: 0,
        },
        // d62: OPT-IN (BCQuality wave, telemetry-before-success).
        Detector {
            name: d62::DETECTOR.to_string(),
            run: d62::detect_d62,
            rule_name: "TelemetryBeforeSuccess",
            short_description: "Feature usage logged before a step that can fail",
            concern: Concern::Behaviour,
            requires: 0,
        },
        // d63: OPT-IN (BCQuality wave, html-concat-injection).
        Detector {
            name: d63::DETECTOR.to_string(),
            run: d63::detect_d63,
            rule_name: "HtmlConcatInjection",
            short_description: "HTML built by string concatenation (injection risk)",
            concern: Concern::Behaviour,
            requires: 0,
        },
        // d64: OPT-IN (BCQuality wave, api-page-write-surface).
        Detector {
            name: d64::DETECTOR.to_string(),
            run: d64::detect_d64,
            rule_name: "ApiPageWriteSurface",
            short_description: "API page leaves OData write operations exposed",
            concern: Concern::Behaviour,
            requires: 0,
        },
        // d65: OPT-IN (intent evidence, guard-bypass). Spec §4.5: it may run
        // by default only after a CDO triage under 30 % false positives.
        Detector {
            name: d65::DETECTOR.to_string(),
            run: d65::detect_d65,
            rule_name: "GuardBypass",
            short_description: "Write skips a check most other writers of the field apply",
            concern: Concern::Behaviour,
            // The per-field writer index, built from the model's rules.
            requires: substrate::RULES,
        },
        // d68: OPT-IN (ENG-719 phase 1, existence-check-reads-row) until its CDO/DO triage:
        // default only under 30 % false positives (CLAUDE.md, Testing Philosophy).
        Detector {
            name: d68::DETECTOR.to_string(),
            run: d68::detect_d68,
            rule_name: "ExistenceCheckReadsRow",
            short_description: "FindFirst/FindSet used only to test existence; use IsEmpty",
            concern: Concern::Performance,
            requires: 0,
        },
        // d69: OPT-IN (ENG-719, findfirst-before-next-loop), same triage rule as d68.
        Detector {
            name: d69::DETECTOR.to_string(),
            run: d69::detect_d69,
            rule_name: "FindFirstBeforeNextLoop",
            short_description: "Next() loop started with FindFirst; use FindSet",
            concern: Concern::Performance,
            requires: substrate::CLOSED_WORLD_TEMP,
        },
        // d70: OPT-IN (ENG-718, hard-coded-object-id) until its CDO/DO triage: default
        // only under 30 % false positives (CLAUDE.md, Testing Philosophy).
        Detector {
            name: d70::DETECTOR.to_string(),
            run: d70::detect_d70,
            rule_name: "HardCodedObjectId",
            short_description: "Object named by its number instead of by name",
            concern: Concern::Maintainability,
            requires: 0,
        },
        // d66: OPT-IN (ENG-741, hard-coded-related-value) until its CDO/DO triage: default
        // only under 30 % false positives (CLAUDE.md, Testing Philosophy).
        Detector {
            name: d66::DETECTOR.to_string(),
            run: d66::detect_d66,
            rule_name: "HardCodedRelatedValue",
            short_description: "Literal value for a field related to another table or list",
            concern: Concern::Maintainability,
            requires: 0,
        },
        // d10: OPT-IN with all its ids (ENG-994, owner decision 2026-12-22); not back before ENG-834.
        // It stays before its other ids: the first one registered prints as the bare `d10`
        // (`focus.rs`).
        Detector {
            name: d10::DETECTOR.to_string(),
            run: d10::detect_d10,
            rule_name: "SelfModifyingLoop",
            short_description: "Self-modifying loop",
            concern: Concern::Behaviour,
            requires: substrate::CLOSED_WORLD_TEMP,
        },
        // d10-key-unknown: OPT-IN (ENG-833) until the engine reads more of these keys (ENG-834).
        Detector {
            name: d10::KEY_UNKNOWN.to_string(),
            run: d10::detect_d10_key_unknown,
            rule_name: "SelfModifyingLoopKeyUnknown",
            short_description: "Loop changes its own record; the key it walks is not known",
            concern: Concern::Behaviour,
            requires: substrate::CLOSED_WORLD_TEMP,
        },
        // d10-writes-unseen: OPT-IN (ENG-871) until the engine reads other apps' triggers and
        // subscribers (ENG-793).
        Detector {
            name: d10::WRITES_UNSEEN.to_string(),
            run: d10::detect_d10_writes_unseen,
            rule_name: "SelfModifyingLoopWritesUnseen",
            short_description: "Loop changes its own record; not all code that runs on it is seen",
            concern: Concern::Behaviour,
            requires: substrate::CLOSED_WORLD_TEMP,
        },
        // d43: OPT-IN (ENG-746, event-ishandled-skip): too many subscribers skip the write on
        // purpose (ENG-965). Where the check belongs: ENG-966.
        Detector {
            name: d43::DETECTOR.to_string(),
            run: d43::detect_d43,
            rule_name: "EventIsHandledSkip",
            short_description: "IsHandled subscriber skips the publisher's default write",
            concern: Concern::Behaviour,
            requires: substrate::SUMMARIES | substrate::CLOSED_WORLD_TEMP,
        },
        // d44: OPT-IN (ENG-757, event-multi-subscriber-overlap): over 30 % false positives in its
        // triage, until the engine reads the guards behind them (ENG-972).
        Detector {
            name: d44::DETECTOR.to_string(),
            run: d44::detect_d44,
            rule_name: "EventMultiSubscriberOverlap",
            short_description: "Several subscribers of one event touch the same table",
            concern: Concern::Behaviour,
            requires: substrate::SUMMARIES | substrate::CLOSED_WORLD_TEMP,
        },
        // d10-writes-unknown: OPT-IN (ENG-994), as FEW_USEFUL.
        Detector {
            name: d10::WRITES_UNKNOWN.to_string(),
            run: d10::detect_d10_writes_unknown,
            rule_name: "SelfModifyingLoopWritesUnknown",
            short_description: "Loop changes its own record; which fields change is not known",
            concern: Concern::Behaviour,
            requires: substrate::CLOSED_WORLD_TEMP,
        },
        // d34-commit-in-callee: OPT-IN (ENG-994), as FEW_USEFUL.
        Detector {
            name: d34::IN_CALLEE.to_string(),
            run: d34::detect_d34_in_callee,
            rule_name: "CommitInLoopCallee",
            short_description: "Loop reaches a Commit through a callee",
            concern: Concern::Behaviour,
            requires: substrate::SUMMARIES,
        },
    ];
    let mut few_useful = default_candidates();
    few_useful.retain(|d| FEW_USEFUL.contains(&d.name.as_str()));
    all.extend(few_useful);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(ds: Vec<Detector>) -> Vec<String> {
        ds.into_iter().map(|d| d.name).collect()
    }

    /// Issue #68 (T1b): the default/opt-in split is pinned independently of
    /// the code that consumes it. The opt-in literal is HAND-STATED (each
    /// entry carries an `OPT-IN` comment above; d17, d8 and d45 state the
    /// S8/S8.5 owner decision), so a reclassification must edit it on purpose.
    #[test]
    fn default_and_opt_in_membership() {
        let default = names(default_detectors());
        let opt_in = names(opt_in_detectors());
        let all = names(registered_detectors());

        // (1) the registry is the default set, then the opt-in set, in order.
        let chained: Vec<String> = default.iter().chain(opt_in.iter()).cloned().collect();
        assert_eq!(all, chained, "registered_detectors() != default ++ opt_in");

        // (2) no name twice, inside one set or across the two.
        let unique: std::collections::HashSet<&String> = all.iter().collect();
        assert_eq!(
            unique.len(),
            all.len(),
            "duplicate detector name in {all:?}"
        );

        // (3) the opt-in set is exactly the owner-decided 15, plus d68/d69 (ENG-719), d70
        // (ENG-718) and d66 (ENG-741), opt-in until their CDO/DO triage, and d10-key-unknown
        // (ENG-833) and d10-writes-unseen (ENG-871), opt-in until ENG-834 and ENG-793, d43
        // (ENG-746, owner decision 2026-12-22), d44 (ENG-757), opt-in until ENG-972, and
        // ENG-994's d10, two new ids and FEW_USEFUL (owner decisions 2026-12-22).
        let expected_opt_in = [
            "d40-transitive-load-missing",
            "d46-commit-in-lifecycle",
            "d47-io-unsafe-txn",
            "d48-io-in-loop",
            "d49-uncommitted-write-before-ui",
            "d50-checked-run-implicit-commit",
            "d51-retry-side-effect-duplication",
            "d17-min-version-drift",
            "d8-commit-in-transaction",
            "d45-event-transitive-table-exposure",
            "d61-ishandled-bypasses-critical-write",
            "d62-telemetry-before-success",
            "d63-html-concat-injection",
            "d64-api-page-write-surface",
            "d65-guard-bypass",
            "d68-existence-check-reads-row",
            "d69-findfirst-before-next-loop",
            "d70-hard-coded-object-id",
            "d66-hard-coded-related-value",
            "d10-self-modifying-loop",
            "d10-key-unknown",
            "d10-writes-unseen",
            "d43-event-ishandled-skip",
            "d44-event-multi-subscriber-overlap",
            "d10-writes-unknown",
            "d34-commit-in-callee",
            // FEW_USEFUL; d4, d13 and d57 since ENG-1085.
            "d3-missing-setloadfields",
            "d4-repeated-lookup-in-loop",
            "d7-recursive-event-expansion",
            "d9-transaction-span-summary",
            "d11-modify-without-get",
            "d12-dead-integration-event",
            "d13-cross-app-internal-call",
            "d14-dead-routine",
            "d16-obsolete-routine-call",
            "d18-constant-filter-in-loop",
            "d19-unused-parameter",
            "d20-unreachable-after-exit",
            "d21-read-without-load",
            "d22-flowfield-without-calcfields",
            "d33-unfiltered-bulk-write",
            "d35-commit-in-event-subscriber",
            "d37-validate-without-persist",
            "d38-subscriber-to-obsolete-event",
            "d39-record-left-dirty-across-chain",
            "d41-transitive-filter-loss",
            "d52-bulk-write-param-no-temp-guard",
            "d54-publish-in-tryfunction-cone",
            "d55-event-publish-in-loop",
            "d56-clone-before-write-in-loop",
            "d57-singleinstance-growing-state",
            "d58-query-filter-after-open",
            "d59-integrationevent-var-boolean-guard",
        ];
        assert_eq!(opt_in, expected_opt_in, "opt-in set changed");

        // (4) the default set, whole: a detector deleted outright, or a name in FEW_USEFUL that
        // matches no entry, passes (1)-(3).
        let expected_default = [
            "d1-db-op-in-loop",
            "d2-event-fanout-in-loop",
            "d5-set-based-opportunity",
            "d29-subscriber-modify-on-event-record",
            "d32-constant-boolean-parameter",
            "d34-commit-in-loop",
            "d36-late-setloadfields",
            "d42-cross-call-wrong-setloadfields",
            "d60-upgrade-loop-should-be-datatransfer",
        ];
        assert_eq!(default, expected_default, "default set changed");
    }

    fn rec_var(id: &str, name: &str, table_id: Option<&str>) -> ModelRecordVariable {
        ModelRecordVariable {
            id: id.into(),
            name: name.to_string(),
            table_name: None,
            table_id: table_id.map(Into::into),
            is_parameter: false,
            parameter_index: None,
            temp_state: crate::program::body::features::PTempState {
                kind: "unknown".into(),
                value: None,
                parameter_index: None,
            },
            scope: None,
            is_receiver: false,
            is_implicit_rec: false,
        }
    }

    fn binding(var_id: Option<&str>, name: Option<&str>) -> PCallArgumentBinding {
        PCallArgumentBinding {
            parameter_index: 0,
            source_kind: "local".into(),
            source_variable_name: name.map(str::to_string),
            source_record_variable_id: var_id.map(Into::into),
            source_parameter_index: None,
            caller_source_parameter_is_var: None,
            source_temp_state: None,
            argument_anchor: PAnchor {
                source_unit_id: "ws:x.al".into(),
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: 1,
                syntax_kind: "identifier".into(),
            },
        }
    }

    /// #252 `binding_source_table`: by id first; else by FOLDED name (the binding
    /// holds `cust`, the variable is declared `Cust`); `None` (the detectors' `?`)
    /// when no variable matches or the match has no resolved table. Breaks: drop the
    /// name fallback (the `cust` row → `None`); return `""` instead of `None` for
    /// an unresolved table.
    #[test]
    fn binding_source_table_matches_id_then_folded_name() {
        let vars = [
            rec_var("v1", "Cust", Some("app/table/18")),
            rec_var("v2", "Item", Some("app/table/27")),
            rec_var("v3", "Loose", None),
        ]
        .map(std::sync::Arc::new);
        let t = |id, name| binding_source_table(&vars, &binding(id, name));
        assert_eq!(t(Some("v2"), Some("cust")), Some("app/table/27"), "id wins");
        assert_eq!(t(None, Some("cust")), Some("app/table/18"), "folded name");
        assert_eq!(t(Some("nope"), Some("cust")), Some("app/table/18"));
        assert_eq!(t(None, Some("other")), None, "no variable");
        assert_eq!(t(Some("v3"), None), None, "unresolved table");
        assert_eq!(t(None, None), None);
    }

    /// FR8: the d39-d42 subject carries `?` for an unresolved caller table, and the
    /// resolved table otherwise. Break: `unwrap_or("?")` → `unwrap_or("")`.
    #[test]
    fn callee_param_table_subject_marks_an_unresolved_table() {
        let vars = [rec_var("v1", "Cust", Some("app/table/18"))].map(std::sync::Arc::new);
        let s =
            |id, name| callee_param_table_subject("d41", "callee", 2, &vars, &binding(id, name));
        assert_eq!(s(Some("v1"), None).key, "d41/callee/2/app/table/18");
        assert_eq!(s(None, Some("other")).key, "d41/callee/2/?");
        assert_eq!(s(None, Some("other")).object_id, None);
    }
}

#[cfg(test)]
mod issue21_predicate_tests {
    use super::*;
    use crate::program::body::features::{PAnchor, PExpressionInfo};

    /// Hand-stated: an op is built literally, never asked of production code.
    /// The `None` case below is the reason this test has to exist at all --
    /// see the module test's doc.
    fn next_op(args: Option<Vec<PExpressionInfo>>) -> ModelRecordOperation {
        ModelRecordOperation {
            id: "op0".to_string(),
            op: "Next".to_string(),
            record_variable_name: "R".to_string(),
            record_variable_id: None,
            table_id: None,
            temp_state: crate::program::model::workspace::OpTemp::new(None),
            field_arguments: args
                .as_ref()
                .map(|v| v.iter().map(|i| i.text.to_string()).collect()),
            field_argument_infos: args,
            source_anchor: PAnchor {
                source_unit_id: "ws:probe.al".into(),
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: 9,
                syntax_kind: "call_expression".into(),
            },
            loop_stack: vec!["loop0".to_string()],
            in_until_condition: true,
            in_statement_position: false,
            run_trigger: None,
            modify_all_field: None,
            transfer_fields_source: None,
            flow_field_reads: Vec::new(),
            receiver_is_record_ref: false,
            dataset_reason: None,
            delete_events_subscribed: false,
            declared_temporary: None,
        }
    }

    fn info(kind: &str, value: &str) -> PExpressionInfo {
        PExpressionInfo {
            kind: kind.into(),
            text: value.into(),
            value: Some(value.into()),
            qualifier: None,
            member: None,
        }
    }

    /// B6's tri-state, pinned directly.
    ///
    /// **This is the only place the `None` arm can be pinned.** End-to-end it
    /// is no longer reachable: adding `"Next"` to `FIELD_ARGS_OPS` means L2
    /// now ALWAYS captures, so `None` never occurs in any fixture and a future
    /// edit making it eligible -- the actual bug direction -- would move no
    /// golden at all. Before that change every `Next` carried `None`, and
    /// reading it as "no arguments" is precisely the defect issue #21 fixes.
    #[test]
    fn issue21_unit_advance_is_a_tri_state_and_none_is_not_empty() {
        // captured, genuinely no arguments -> an ordinary advance
        assert!(is_unit_advance(&next_op(Some(vec![]))));

        // captured, exactly the integer literal 1 -> an ordinary advance
        assert!(is_unit_advance(&next_op(Some(vec![info("integer", "1")]))));

        // UNAVAILABLE -- must never be read as "no arguments"
        assert!(
            !is_unit_advance(&next_op(None)),
            "None means the argument info is unavailable, not that there are no arguments"
        );

        // every other shape
        assert!(!is_unit_advance(&next_op(Some(vec![info("integer", "2")]))));
        assert!(!is_unit_advance(&next_op(Some(vec![info("integer", "0")]))));
        assert!(!is_unit_advance(&next_op(Some(vec![info(
            "integer", "01"
        )]))));
        assert!(!is_unit_advance(&next_op(Some(vec![info(
            "unary_expression",
            "-1"
        )]))));
        assert!(!is_unit_advance(&next_op(Some(vec![info(
            "identifier",
            "Step"
        )]))));
        assert!(!is_unit_advance(&next_op(Some(vec![
            info("integer", "1"),
            info("integer", "1"),
        ]))));
    }

    /// The veto's traversal arms, including the ones d60 has no other gate for.
    #[test]
    fn issue21_traversal_veto_names_every_op_d60_has_no_gate_for() {
        let mut op = next_op(Some(vec![]));
        for (name, expected) in [
            ("SetRange", Some(WholeSetBreak::ChangesSet)),
            ("SetFilter", Some(WholeSetBreak::ChangesSet)),
            ("Reset", Some(WholeSetBreak::ChangesSet)),
            ("Copy", Some(WholeSetBreak::ChangesSet)),
            ("SetCurrentKey", Some(WholeSetBreak::ChangesOrder)),
            ("Find", Some(WholeSetBreak::SkipsRows)),
            ("FindFirst", Some(WholeSetBreak::SkipsRows)),
            ("FindLast", Some(WholeSetBreak::SkipsRows)),
            ("FindSet", Some(WholeSetBreak::SkipsRows)),
            ("Get", Some(WholeSetBreak::SkipsRows)),
            ("SetLoadFields", None),
            ("AddLoadFields", None),
        ] {
            op.op = name.to_string();
            assert_eq!(
                whole_set_break(&op, "loop0"),
                expected,
                "{name} classified wrongly"
            );
        }
    }

    /// An advance that is not THIS loop's terminator skips rows even at unit
    /// step -- the property no argument predicate can establish.
    #[test]
    fn issue21_an_advance_outside_this_loops_terminator_skips_rows() {
        let mut op = next_op(Some(vec![]));

        // the candidate loop's own terminator: fine
        assert_eq!(whole_set_break(&op, "loop0"), None);

        // same op, but the candidate is a DIFFERENT loop -- a nested loop's
        // terminator is not its parent's
        assert_eq!(
            whole_set_break(&op, "outer"),
            Some(WholeSetBreak::SkipsRows)
        );

        // in the body rather than the terminator
        op.in_until_condition = false;
        assert_eq!(
            whole_set_break(&op, "loop0"),
            Some(WholeSetBreak::SkipsRows)
        );
    }
}

/// #343: `walk_paths` over hand-built trees, with a toy question: leaf `d`
/// makes dirt, leaf `p` saves it, an exit (or the end) with unsaved dirt
/// fails, and an opaque node fails.
#[cfg(test)]
mod walk_paths_tests {
    use super::*;

    const UNSAVED: PathStates = 2;
    const SAVED: PathStates = 4;

    #[derive(Default)]
    struct Toy {
        failed: bool,
    }

    impl PathQuestion for Toy {
        fn leaf(&mut self, leaf: &PCFNNode, s: PathStates) -> PathStates {
            match leaf.callsite_id.as_deref() {
                Some("d") => UNSAVED,
                Some("p") if s & UNSAVED != 0 => (s & !UNSAVED) | SAVED,
                _ => s,
            }
        }
        fn arm(&mut self, cs_id: &str, value: bool, s: PathStates) -> PathStates {
            // `d` leaves nothing unsaved when it returned false.
            if cs_id == "d" && !value {
                (s & !UNSAVED) | SAVED
            } else {
                s
            }
        }
        fn exit(&mut self, _value: Option<bool>, s: PathStates) {
            self.failed |= s & UNSAVED != 0;
        }
        fn opaque(&mut self) {
            self.failed = true;
        }
    }

    fn node(kind: &str) -> PCFNNode {
        PCFNNode {
            kind: kind.to_string(),
            operation_id: None,
            callsite_id: None,
            condition_guard: None,
            condition_leaves: None,
            children: None,
            else_children: None,
            rare: None,
            source_range: None,
            flow: None,
        }
    }
    fn call(id: &str) -> PCFNNode {
        let mut n = node(if id == "error" { "error" } else { "call" });
        n.callsite_id = Some(id.to_string());
        n
    }
    fn block(kids: Vec<PCFNNode>) -> PCFNNode {
        let mut n = node("block");
        n.children = Some(kids);
        n
    }
    fn iff(then: Vec<PCFNNode>, els: Option<Vec<PCFNNode>>) -> PCFNNode {
        let mut n = node("if");
        n.children = Some(vec![block(then)]);
        n.else_children = els.map(|e| vec![block(e)]);
        n
    }
    fn looped(kind: &str, kids: Vec<PCFNNode>) -> PCFNNode {
        let mut n = node(kind);
        n.children = Some(if kind == "repeat" {
            kids
        } else {
            vec![block(kids)]
        });
        n
    }
    fn branch(kids: Vec<PCFNNode>, is_else: bool) -> PCFNNode {
        let mut n = node("case-branch");
        n.children = Some(vec![block(kids)]);
        if is_else {
            n.rare_mut().is_case_else = true;
        }
        n
    }
    fn ok(tree: PCFNNode) -> bool {
        let mut q = Toy::default();
        walk_paths(&tree, 1, &mut q);
        !q.failed
    }

    #[test]
    fn sequence_and_exit() {
        assert!(ok(block(vec![call("d"), call("p")])));
        assert!(!ok(block(vec![call("d")])), "end of body with dirt");
        assert!(
            !ok(block(vec![
                call("d"),
                iff(vec![node("exit")], None),
                call("p")
            ])),
            "an exit before the save"
        );
    }

    #[test]
    fn nested_if_joins_every_arm() {
        let inner = |els: bool| iff(vec![call("p")], els.then(|| vec![call("p")]));
        assert!(ok(block(vec![
            call("d"),
            iff(vec![inner(true)], Some(vec![call("p")]))
        ])));
        assert!(!ok(block(vec![
            call("d"),
            iff(vec![inner(false)], Some(vec![call("p")]))
        ])));
        assert!(
            !ok(block(vec![call("d"), iff(vec![call("p")], None)])),
            "if without else"
        );
    }

    #[test]
    fn case_without_else_falls_through() {
        let case = |with_else: bool| {
            let mut n = node("case");
            let mut brs = vec![branch(vec![call("p")], false)];
            if with_else {
                brs.push(branch(vec![call("p")], true));
            }
            n.children = Some(brs);
            n
        };
        assert!(ok(block(vec![call("d"), case(true)])));
        assert!(!ok(block(vec![call("d"), case(false)])));
    }

    #[test]
    fn loops_run_zero_or_more_times() {
        assert!(
            !ok(block(vec![call("d"), looped("while", vec![call("p")])])),
            "while: zero passes"
        );
        assert!(
            ok(block(vec![call("d"), looped("repeat", vec![call("p")])])),
            "repeat: at least one"
        );
        // A break before the save leaves the loop with dirt.
        let brk = looped("repeat", vec![iff(vec![node("break")], None), call("p")]);
        assert!(!ok(block(vec![call("d"), brk])));
        // Dirt made in the body, saved after the loop.
        assert!(ok(block(vec![looped("while", vec![call("d")]), call("p")])));
        // A `for` header runs once, before the body: it saves nothing made in it.
        let mut f = looped("for", vec![call("d")]);
        f.condition_leaves = Some(vec![call("p")]);
        assert!(!ok(block(vec![f])));
    }

    #[test]
    fn continue_joins_the_loop_condition() {
        // `d; repeat if c then continue; p; until x;` -> the `continue` path
        // skips `p`, reaches `until` with dirt, and may leave the loop.
        let body = vec![iff(vec![node("continue")], None), call("p")];
        assert!(!ok(block(vec![call("d"), looped("repeat", body)])));
        // The same loop with the save after it is fine.
        let body = vec![iff(vec![node("continue")], None), call("p")];
        assert!(ok(block(vec![
            call("d"),
            looped("repeat", body),
            call("p")
        ])));
    }

    #[test]
    fn error_ends_a_path_and_opaque_nodes_fail() {
        assert!(ok(block(vec![iff(vec![call("d"), call("error")], None)])));
        assert!(!ok(block(vec![call("d"), call("p"), node("try")])), "try");
        assert!(
            !ok(block(vec![call("d"), call("p"), node("break")])),
            "stray break"
        );
        let mut ae = node("other");
        ae.children = Some(vec![block(vec![call("error")])]);
        ae.rare_mut().path_hint = Some(PathHint::AssertError);
        assert!(!ok(block(vec![call("d"), call("p"), ae])), "asserterror");
    }

    #[test]
    fn may_run_leaf_and_cond_call_arms() {
        let mut maybe = call("p");
        maybe.rare_mut().path_hint = Some(PathHint::MayRun);
        assert!(!ok(block(vec![call("d"), maybe])));
        // `if not d() then exit; p` passes; `if d() then exit; p` does not.
        let guard = |negated: bool| {
            let mut n = iff(vec![node("exit")], None);
            n.condition_leaves = Some(vec![call("d")]);
            n.rare_mut().path_hint = Some(PathHint::CondCall { negated });
            n
        };
        assert!(ok(block(vec![guard(true), call("p")])));
        assert!(!ok(block(vec![guard(false), call("p")])));
    }
}

#[cfg(test)]
mod primary_key_tests {
    use super::*;
    use crate::program::model::workspace::ModelKey;

    /// ENG-217: the primary-key set (d3, d42 and d56 exclude its members)
    /// holds the members known to be key fields: `key(PK; "No.", SystemId,
    /// "Ext Code")` with "Ext Code" not resolved is {"no.", "systemid"}: the
    /// system field counts (Fable r1), the unresolved member does not, so the
    /// detectors keep firing on it (sol r1). Hand-stated key rows.
    /// DISCRIMINATION (2026-11-27, each break then restored, green): taking
    /// an unresolved member by its declared name fails "an unresolved member
    /// excludes nothing"; looking a member up among declared fields only fails
    /// "a system field is a key field".
    #[test]
    fn the_primary_key_set_holds_the_members_known_to_be_key_fields() {
        let mut t = crate::program::model::symbol_table::tests::tab("a", 1, "T", false);
        t.fields.push(crate::program::model::workspace::ModelField {
            id: "a/table/1/1".into(),
            physical_table_id: "a/table/1".into(),
            declaring_object_id: "a/Table/1".into(),
            declaring_app_id: "a".into(),
            field_number: 1,
            name: "No.".into(),
            field_class: "Normal".into(),
            data_type: "Code".into(),
            is_blob_like: false,
            captions: Default::default(),
            calc_formula: Vec::new(),
            table_relation: Vec::new(),
            table_relation_conditional: false,
            option_members: None,
            option_captions: None,
            conditional: false,
            access: None,
        });
        t.keys.push(ModelKey {
            id: "a/table/1/key/0".into(),
            fields: vec![
                Some("a/table/1/1".into()),
                Some("a/table/1/2000000000".into()),
                None,
            ],
            members: vec!["no.".into(), "systemid".into(), "ext code".into()],
            declared_by: None,
            conditional: false,
        });
        let pk = primary_key_field_names_lc(&t);
        assert!(pk.contains("no."), "{pk:?}");
        assert!(
            pk.contains("systemid"),
            "a system field is a key field: {pk:?}"
        );
        assert!(
            !pk.contains("ext code"),
            "an unresolved member excludes nothing: {pk:?}"
        );
    }
}

#[cfg(test)]
mod edge_unknown_tests {
    use super::*;
    use crate::engine::l5::test_support::{call_site, minimal_ctx, routine};

    /// ENG-184 (a), in ENG-179: a call with no resolved edge inside a DEPENDENCY routine (whose
    /// calls the detectors' model does not keep) may load the record it is called on; outside
    /// dependency code "no edge" still means a platform method, here not a loader, so nothing.
    /// Pins the three readers: `call_site_loads` (d11/d21's text-order rule), `call_may_load`
    /// (the path walk and the global rule) and the per-run summary `param_loads`.
    /// DISCRIMINATION (2026-11-28, each break restored and green): `edge_unknown` always false
    /// fails "call_site_loads in a dependency" (`call_may_load` reaches the same answer through
    /// `call_site_loads`); `param_loads` without its `edge_unknown` seed fails "param_loads in a
    /// dependency"; `call_names` without its argument arm (receiver only) fails "call_site_loads,
    /// an argument in a dependency". ENG-835: `edge_unknown` is gone; the same readers take the
    /// store's `SiteEdge::NotKept` (a cut store, `cut_calls`), proofs in the ENG-835 notes.
    #[test]
    fn a_dependency_call_with_no_edge_may_load_what_it_is_called_on() {
        let mut r = routine("dep/r", "procedure");
        let mut cs = call_site("dep/r/cs0", "DoIt", vec![]);
        cs.callee = PCallee::Member {
            receiver: "A".to_string(),
            method: "DoIt".to_string(),
        };
        // An argument naming a variable (Fable r3: the argument arm of `call_names`).
        cs.argument_texts = vec!["C".to_string()];
        r.call_sites.push(cs.clone());
        let routines = [r];
        for in_dependency in [false, true] {
            let mut owned = minimal_ctx(&routines, HashMap::new(), HashMap::new());
            // ENG-835: the routine's app ("app") is a dependency of a cut store's primary app.
            if in_dependency {
                owned.cut_calls("primary-app", Vec::new());
            }
            let ctx = owned.ctx();
            let at = if in_dependency {
                "in a dependency"
            } else {
                "in the workspace"
            };
            assert_eq!(
                call_site_loads(&ctx, &routines[0], &cs, "a"),
                in_dependency,
                "call_site_loads {at}"
            );
            assert_eq!(
                super::may_load::call_may_load(&ctx, &routines[0], &cs, "a"),
                in_dependency,
                "call_may_load {at}"
            );
            assert_eq!(
                callee_loads_param(&ctx, &routines[0], "a"),
                in_dependency,
                "param_loads {at}"
            );
            assert!(
                !call_site_loads(&ctx, &routines[0], &cs, "b"),
                "another record {at}"
            );
            assert_eq!(
                call_site_loads(&ctx, &routines[0], &cs, "c"),
                in_dependency,
                "call_site_loads, an argument {at}"
            );
            assert_eq!(
                callee_loads_param(&ctx, &routines[0], "c"),
                in_dependency,
                "param_loads, an argument {at}"
            );
        }
    }

    /// ENG-835: a dependency routine that hands its RecordRef `RR` to a call the store does not
    /// keep may rebind it (the unknown callee may take it `var` and `Close` it), so the handle is
    /// not proven shared. In the workspace (a complete store) the same call with no edge is a
    /// platform call, which takes nothing `var`: no rebind.
    #[test]
    fn a_not_kept_call_given_the_record_ref_may_rebind_it() {
        let mut r = routine("dep/rr", "procedure");
        let mut cs = call_site("dep/rr/cs0", "Replace", vec![]);
        cs.callee = PCallee::Member {
            receiver: "Other".to_string(),
            method: "Replace".to_string(),
        };
        cs.argument_texts = vec!["RR".to_string()];
        cs.argument_bindings = vec![PCallArgumentBinding {
            parameter_index: 0,
            source_kind: "variable".into(),
            source_variable_name: Some("RR".to_string()),
            source_record_variable_id: None,
            source_parameter_index: None,
            caller_source_parameter_is_var: None,
            source_temp_state: None,
            argument_anchor: cs.source_anchor.clone(),
        }];
        r.call_sites.push(cs);
        let routines = [r];
        for in_dependency in [false, true] {
            let mut owned = minimal_ctx(&routines, HashMap::new(), HashMap::new());
            if in_dependency {
                owned.cut_calls("primary-app", Vec::new());
            }
            let ctx = owned.ctx();
            assert_eq!(
                rebinds_record_ref(&ctx, &routines[0], "rr"),
                in_dependency,
                "in_dependency = {in_dependency}"
            );
        }
    }

    /// ENG-508 (Fable r1 F1): a BARE call with no edge in a dependency table routine does not load the routine's
    /// own `Rec`: with no edge, `Message('x')` cannot be told from a table procedure, so counting it silenced real
    /// findings (`X.Describe(); X.Modify();` where the dependency's `Describe` only calls `Format`). Following
    /// dependency calls is ENG-184 (b). DISCRIMINATION (2026-12-08, each break restored and green): the
    /// `edge_unknown` arm of `call_site_loads` also taking `bare_call_record` fails "call_site_loads"; the
    /// `param_loads` seed chaining `bare_call_record` fails "param_loads".
    #[test]
    fn a_dependency_bare_call_with_no_edge_does_not_load_its_own_rec() {
        let mut r = routine("dep/t", "procedure");
        r.record_variables
            .push(std::sync::Arc::new(ModelRecordVariable {
                id: "dep/t/rec".into(),
                name: "Rec".to_string(),
                table_name: None,
                table_id: None,
                is_parameter: false,
                parameter_index: None,
                temp_state: crate::engine::l5::test_support::ts_known(false),
                scope: None,
                is_receiver: true,
                is_implicit_rec: true,
            }));
        let bare = call_site("dep/t/cs0", "Message", vec![]);
        r.call_sites.push(bare.clone());
        let routines = [r];
        let mut owned = minimal_ctx(&routines, HashMap::new(), HashMap::new());
        owned.cut_calls("primary-app", Vec::new());
        let ctx = owned.ctx();
        assert_eq!(
            bare_call_record(&routines[0], &bare).as_deref(),
            Some("rec"),
            "the precondition: a bare call in a routine with a receiver row"
        );
        assert!(
            !call_site_loads(&ctx, &routines[0], &bare, "rec"),
            "call_site_loads"
        );
        assert!(
            !super::may_load::call_may_load(&ctx, &routines[0], &bare, "rec"),
            "call_may_load"
        );
        assert!(
            !callee_loads_param(&ctx, &routines[0], "rec"),
            "param_loads"
        );
    }
}
