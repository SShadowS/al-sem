//! Rules across calls (intent-evidence spec
//! `docs/superpowers/specs/2026-10-29-intent-evidence-design.md` §4.3): the
//! rules a routine inherits from the routines it calls, the rules its callers
//! apply before calling it, and the rules of the table triggers its writes run
//! or skip. `alsem explain` reads them; they are computed from the model alone
//! (the routines' own rules, `ModelRoutine::rules`, and the resolved calls).
//!
//! **What "runs before" means here.** Two facts decide whether a callee's rule
//! protects a write of its caller:
//!
//! - the call is `unconditional-on-success` (`conditionality.rs`, the call
//!   site's control context is `top-level`) and not under `asserterror`: it
//!   runs whenever the routine gets past it;
//! - by statement order, the call ends before the routine's first write
//!   starts (both are source anchors of the same routine).
//!
//! The order needs no new fact. A `top-level` site is not inside any branch or
//! loop, so in AL's structured statements every statement after it in the
//! source runs only after it has run, and every statement before it runs
//! before it. Comparing the call's END with the write's START also keeps a
//! write nested in the call's own arguments (`Check(Rec.Insert())`) from
//! counting as "after". This is why `RULES` does not need `ORDERING_FACTS`
//! (spec §4.1b as built): those facts are the IO / commit / UI hazard pairs
//! d47/d49/d51 read, not a statement order.
//!
//! A routine's **writes** are: an assignment to a record field (`R.F := …`,
//! compound forms included), a mutating record operation (`Insert`, `Modify`,
//! `ModifyAll`, `Delete`, `DeleteAll`, `Rename`, `Validate`) — both unless the
//! record is known temporary — and a call that may reach a write: a callee that
//! writes, through any number of resolved calls, or a callee with no body in
//! the model (it may write; the engine cannot see). Its **first write** is the
//! one that starts first in the source.
//!
//! **Inheritance**, for routine `R` and a call step `C` to `T`:
//!
//! - `C` ends before `R`'s first write: every rule `T` runs whenever it runs
//!   (`all(T)`: its own rules, and `all` of each callee it calls
//!   `top-level`) holds before the write;
//! - `C` is itself `R`'s first write (`T` writes): only the rules `T` runs
//!   before ITS first write (`pre(T)`) hold;
//! - otherwise nothing.
//!
//! A call step is a resolved `direct` / `method` call with exactly one target
//! routine. A call to a `[TryFunction]` whose result is used catches the error,
//! so it gives no step. A `Codeunit.Run`, a page or report run, an interface
//! dispatch with more than one implementer and an unresolved call give none
//! either.
//!
//! **Table triggers** (spec §5): a `Validate`, a `Rename`, or an `Insert` /
//! `Modify` / `Delete` with a literal `true` RunTrigger runs the table's
//! trigger (the resolver's `implicit-trigger` edge with `fires: always`). Its
//! rules run as part of that write, so they are inherited with the write
//! named (`TriggerAt`), whatever the write's position. A plain assignment, a
//! `Modify(false)` / `Modify()`, or a non-literal RunTrigger does not (surely)
//! run them: [`CrossRules::skipped_triggers`] lists those triggers' rules.
//!
//! **Parameters across the edge** (`param_guard::across_edge`'s rule, applied
//! to rule atoms): a callee's `ParamBool { i, v }` atom is rewritten with the
//! caller's argument `i`. A contradicting literal drops the rule (it cannot
//! fire through this call), a matching literal drops the atom, a forwarded
//! caller parameter re-anchors it to the caller's `ParamBool`. Any other
//! argument becomes an `Other` atom with the argument's text. Substitution is
//! valid only when the callee's parameter still holds the argument at the
//! check: `param_guard`'s usability (a by-value `Boolean`, never assigned,
//! never passed to a `var` parameter). For a parameter that is not usable the
//! atom becomes an `Other` atom with its text as written in the callee.
//!
//! **Caller rules**: for each known caller (a resolved call edge, or a record
//! operation's trigger edge, into the routine), the rules the caller runs
//! before every one of its calls: its own rules on the path to the call
//! (`PRule::guards`: not one in a sibling branch, nor one in a loop body
//! before it), and `all` of each `top-level` call step that ends before it. A
//! rule is *applied* by a caller only when it always stops (`MayNotStop` rules
//! are listed, never applied).
//!
//! **On the path.** A routine's own rule counts before a site only when the
//! check is on every path to it (`program::body::rules`, "On the path"); `all`
//! of a routine keeps its rules that are passed on every path to its end
//! (`PRule::at_exit`). Until intent-evidence step 6 any own rule anchored
//! before the site counted, even one in a branch that does not lead to it.
//! That would hide a skipped check from d65, whose rule key drops the
//! conditions that are not on the written table.
//!
//! **Bounds.** Cycles are cut: a routine already on the walk's stack adds
//! nothing again (its rules are already being collected). Results are
//! memoised per routine when no cycle was cut beneath them. The whole run has
//! a budget of [`EXPANSION_BUDGET`] routine expansions, and one chain of calls
//! is followed at most [`MAX_DEPTH`] deep (the walk recurses once per call, so
//! this keeps it inside the thread's stack). Past either, the walk stops and
//! [`CrossRules::truncated`] says so (the card states it as a gap). No other
//! cap.
//!
//! **One index, one walk per run** (context-server plan 2026-11-03 W2). What
//! is a function of the model alone (the steps, the site targets, the
//! callers, who may write) is a [`CrossRulesIndex`]: owned, never changed
//! after it is built, so a resident revision keeps one and shares it. The
//! memo, the stack, the budget and the stop flag are a [`CrossRules`] walk's
//! own, made fresh by [`CrossRules::over`] once per run: the run's cards
//! share them, as they always did, and no other run sees them. A budget or
//! depth stop in one request therefore never shows in the next.
//!
//! **Before a site** (caller rules, the rules in force at a write): a call
//! step counts when it ends before the site and runs on every path to it —
//! `top-level`, or, by the routine's statement tree, evaluated in a
//! statement before the one holding the site in the same block or a block
//! around it, or in the condition of a branch around the site (round-2 c06:
//! of two calls in a row inside one `if`, the first one's rules apply to the
//! second; before, only a `top-level` step counted, so such a check was
//! missed). The depth
//! across calls is unchanged and unbounded but for [`MAX_DEPTH`]: `all` of
//! the step's target follows its `top-level` calls, and theirs.
//!
//! **Stated limits.** A call after an early `if C then exit;` is `conditional`,
//! not `top-level`, so its rules are not inherited by the routine's callers
//! (`all`, `pre`) even though the write after it is also past the exit. A
//! routine's `all` and `pre` still take `top-level` steps only. The statement
//! tree lists both arms of an `#if` in one block, so a call in one arm counts
//! before a later site as if it always ran (the control context the
//! `top-level` test reads is built from the same tree). Writes made by event
//! subscribers are not
//! counted as writes of the publisher's caller, nor are their checks as its checks. A callee's `FieldCompare` and
//! similar atoms keep the callee's record-variable names (the `via` path says
//! whose). A check in a `while` / `for` / `foreach` body never counts for a
//! site after the loop, even when the loop surely runs.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use al_syntax::IdentifierFoldExt;

use crate::engine::l4::combined_graph::TriggerFires;
use crate::engine::l4::param_guard::{SiteCallees, frame_guards_over};
use crate::engine::l5::conditionality::{UNCONDITIONAL, context_to_conditionality};
use crate::engine::l5::detectors::{is_known_temp, is_known_temp_var};
use crate::engine::l5::rules_index::ShownWriter;
use crate::engine::l5::undecided_calls::UndecidedCalls;
use crate::program::body::features::{FieldAccessKind, PAnchor, PCallSite, PCallee};
use crate::program::body::rules::{ConditionAtom, PRule, Stops};
use crate::program::expression_calls::may_run_before;
use crate::program::model::calls::{CallEdge, CallTarget, OpenChoice, Shown};
use crate::program::model::platform_natives::pure_native;
use crate::program::model::taxonomy::{DispatchKind, Resolution};
use crate::program::model::workspace::{
    Model, ModelObject, ModelRecordOperation, ModelRoutine, table_by_id_preferring_real,
};
use crate::program::resolve::event::is_platform_page_event;

/// The most routine expansions one run makes (see the module doc, "Bounds").
pub const EXPANSION_BUDGET: usize = 200_000;

/// The longest chain of calls one walk follows (see the module doc,
/// "Bounds"): the walk recurses once per call, so this keeps it inside the
/// thread's stack.
pub const MAX_DEPTH: usize = 512;

/// A rule seen from another routine.
#[derive(Debug, Clone)]
pub struct Inh {
    /// The rule, its atoms rewritten into the frame of the routine it is
    /// listed for.
    pub rule: PRule,
    /// The row that holds the check.
    pub owner: usize,
    /// The rows from the first callee to `owner` (owner last); empty for a
    /// rule of the routine itself.
    pub via: Vec<usize>,
    /// For a table trigger's rule: the write that runs the trigger.
    pub trigger: Option<TriggerAt>,
}

/// The write that runs a table trigger.
#[derive(Debug, Clone)]
pub struct TriggerAt {
    /// The record operation as written (`Validate`, `Modify`, ...).
    pub op: String,
    pub anchor: PAnchor,
}

/// [`crate::engine::l5::detectors::dependency_may_run_test`], kept.
type DependencyMayRun<'m> = Box<dyn Fn(Option<&ModelObject>, &ModelRoutine) -> bool + 'm>;

/// What may run a routine beside its known callers, and apply none of their rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnseenCaller {
    /// A call that could not be decided (ENG-1014, ENG-1243).
    Undecided,
    /// An expression outside a routine, or lost code (ENG-312).
    Unread,
    /// Dependency code, whose calls a cut model does not hold (ENG-835).
    Dependency,
}

/// A rule a known caller has before its call.
#[derive(Debug, Clone)]
pub struct CallerRule {
    /// The rule, in the frame of the first caller that has it.
    pub inh: Inh,
    /// The callers (rows) that run it before every call they make.
    pub present_in: Vec<usize>,
    /// Those of them for which it always stops.
    pub applied_by: Vec<usize>,
    /// Every other known caller.
    pub skipped_by: Vec<usize>,
}

/// Table-trigger rules a write does not run.
#[derive(Debug, Clone)]
pub struct SkippedTriggers {
    /// `assign`, or the record operation as written.
    pub op: String,
    pub table: String,
    /// For an assignment, the field.
    pub field: Option<String>,
    /// Why the triggers do not (surely) run.
    pub reason: &'static str,
    pub triggers: Vec<usize>,
    pub rules: Vec<Inh>,
    pub anchor: PAnchor,
}

/// One site of a row, owned: an index into the row's call sites or record
/// operations.
#[derive(Debug, Clone, Copy)]
enum SiteIx {
    Call(usize),
    Op(usize),
}

/// A [`Step`] as the index keeps it: the site as an index into its row.
#[derive(Debug, Clone, Copy)]
struct OwnedStep {
    to: usize,
    site: SiteIx,
    top_level: bool,
}

/// One site of a row that runs another routine for sure when it runs: an
/// [`OwnedStep`] resolved against the model, for the walk.
#[derive(Debug, Clone)]
struct Step<'m> {
    to: usize,
    anchor: &'m PAnchor,
    /// The site runs whenever the routine gets past it.
    top_level: bool,
    /// The call, for a call step (`None` for a trigger step).
    call: Option<&'m PCallSite>,
    /// The record operation, for a trigger step.
    op: Option<&'m ModelRecordOperation>,
}

/// Round-4 literal routes: a `Variant` type test across one call step
/// ([`CrossRules::variant_across`]).
enum VariantAcross {
    /// The argument's static type decides it: whether the test holds.
    Decided(bool),
    /// The caller's own usable `Variant` parameter is passed: re-anchored.
    Forwarded(u32),
    /// Nothing is known: kept as written.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    All,
    Pre,
}

/// Finished `all` / `pre` results, per (row, kind), each with whether its walk reached a row
/// whose calls the model does not keep (ENG-835: a later walk that hits the memo says so too).
type Memo = HashMap<(usize, Kind), (Rc<Vec<Inh>>, bool)>;

/// The part of [`CrossRules`] that is a function of the model alone: the
/// steps, the site targets, the callers and who may write. Owned (rows and
/// sites as indexes, ids as owned strings), so a resident revision keeps one
/// beside its model and every request walks over it (plan 2026-11-03 W2).
/// It is never changed after [`CrossRulesIndex::new`]: everything a walk
/// changes (its memo, its stack, its expansion budget, whether it stopped)
/// is the walk's own, in [`CrossRules`].
#[derive(Debug)]
pub struct CrossRulesIndex {
    /// The model's routine count (checked by [`CrossRules::over`]).
    routines: usize,
    first_row: HashMap<String, usize>,
    /// Per row: its definite steps, in site order.
    steps: HashMap<usize, Vec<OwnedStep>>,
    /// Per row: every site that has an edge (call site id or op id) -> the
    /// target rows.
    site_targets: HashMap<usize, HashMap<String, Vec<usize>>>,
    /// Per row: a call site of which the build chooses the overload -> the overloads (ENG-1243). It may
    /// write what any of them writes; no rule crosses it.
    possible: HashMap<usize, HashMap<String, Vec<usize>>>,
    /// Per row: whether it may write (itself or through its callees).
    may_write: Vec<bool>,
    /// Per row: the model does not keep its calls (dependency code in a cut cross-app model,
    /// ENG-835). Such a row is opaque: it may write, any call of it may be its first write, and a
    /// walk that reaches it says so ([`CrossRules::reached_unread_calls`]).
    opaque: Vec<bool>,
    /// Per row: the callers' edges into it: (caller row, the caller's site).
    callers: HashMap<usize, Vec<(usize, SiteIx)>>,
    /// Object id -> its rows.
    rows_of_object: HashMap<String, Vec<usize>>,
}

/// ENG-1243: where a rule may apply that no walk sees, because a call may mean one of several
/// overloads. By row.
struct Doubt<'m> {
    /// Its calls of which one of several overloads may run a check.
    checks: HashMap<usize, Vec<&'m PCallSite>>,
    /// It has such a call, or runs a routine that has one.
    reaches_check: HashSet<usize>,
    /// No way al-sem sees leads to it without a call that has several possible targets, for any reason:
    /// what ran before is not known. In a cycle with no certain way in, that holds for all of it.
    only_by_undecided: HashSet<usize>,
}

/// Cross-call rules over one model: one walk, over a [`CrossRulesIndex`].
/// Make one per run (a resident request is a run), query per card: the memo
/// and the expansion budget are shared by the run's cards, as they always
/// were, and by nothing else.
pub struct CrossRules<'m> {
    model: &'m Model,
    ix: &'m CrossRulesIndex,
    usable: RefCell<HashMap<usize, Vec<u32>>>,
    memo: RefCell<Memo>,
    stack: RefCell<Vec<(usize, Kind)>>,
    expansions: Cell<usize>,
    truncated: Cell<bool>,
    /// ENG-835: the walk reached a row whose calls the model does not keep.
    reached_unread: Cell<bool>,
    /// ENG-218 (Fable r2): built on first use by [`Self::table_triggers`],
    /// once per walk, not per call: each tableextension row's own base, and
    /// the declaring row of a routine.
    extension_bases: std::cell::OnceCell<Vec<Option<&'m str>>>,
    declaring: std::cell::OnceCell<crate::program::model::declaring::DeclaringObjects<'m>>,
    /// Built on first use, once per walk ([`Self::unseen_caller`]): it reads every object and routine.
    dependency_may_run: std::cell::OnceCell<DependencyMayRun<'m>>,
    /// Built on first use, once per walk ([`Self::undecided_call_to`]).
    undecided: std::cell::OnceCell<UndecidedCalls<'m>>,
    doubt: std::cell::OnceCell<Doubt<'m>>,
    calls_from: std::cell::OnceCell<CallsFrom<'m>>,
}

/// For [`CrossRules::shown_writer`]: routine id -> the ids it may run, and the routines that call one
/// outside the model.
type CallsFrom<'m> = (HashMap<&'m str, Vec<&'m str>>, HashSet<&'m str>);

fn pos_start(a: &PAnchor) -> (u32, u32) {
    (a.start_line, a.start_column)
}

fn pos_end(a: &PAnchor) -> (u32, u32) {
    (a.end_line, a.end_column)
}

/// The call runs whenever its routine gets past it.
fn call_is_top_level(cs: &PCallSite) -> bool {
    context_to_conditionality(cs.control_context.as_deref()) == UNCONDITIONAL
        && cs.under_asserterror != Some(true)
}

/// Whether record operation `id` of `r` runs whenever the routine gets past it. `None`: what its
/// triggers check never counts.
fn op_runs(r: &ModelRoutine, id: &str) -> Option<bool> {
    let os = r.operation_sites.iter().find(|o| o.id == id);
    let context = os.and_then(|o| o.control_context.as_deref());
    let under = os.is_some_and(|o| o.under_asserterror == Some(true));
    (context != Some("unreachable") && !under)
        .then(|| context_to_conditionality(context) == UNCONDITIONAL)
}

/// `a` ends before `b` starts (same routine, so the same file).
fn ends_before(a: &PAnchor, b: &PAnchor) -> bool {
    pos_end(a) <= pos_start(b)
}

/// A step's site as the statement tree names it.
#[derive(Clone, Copy)]
enum LeafId<'a> {
    Call(&'a str),
    Op(&'a str),
}

/// Statement-tree range `r` holds `site` (the same basis: 0-based row,
/// utf16 column).
fn range_holds(r: (u32, u32, u32, u32), site: &PAnchor) -> bool {
    (r.0, r.1) <= pos_start(site) && pos_end(site) <= (r.2, r.3)
}

/// Node `n` evaluates `id` whenever it is reached: `n` is that call or
/// operation, or `id` is one of the leaves its own expressions evaluate (an
/// assignment's value, an argument, an `if` / `case` / loop condition), not
/// one inside a nested block. A leaf from one alternative of a ternary may
/// not run (`PathHint::MayRun`).
fn evaluates(n: &crate::program::body::features::PCFNNode, id: LeafId<'_>) -> bool {
    use crate::program::body::features::PathHint;
    if n.path_hint() == Some(PathHint::MayRun) {
        return false;
    }
    let me = match id {
        LeafId::Call(c) => n.callsite_id.as_deref() == Some(c),
        LeafId::Op(o) => n.operation_id.as_deref() == Some(o),
    };
    me || n
        .condition_leaves
        .iter()
        .flatten()
        .any(|l| evaluates(l, id))
}

/// `id` runs before `site` on every path that reaches `site` (structured
/// code: the block that holds `site`, or one enclosing it, evaluates `id`
/// in a statement before the one that holds `site`, or a branching
/// statement around `site` evaluates it in its own condition). Round-2 c06:
/// of two calls in a row inside one `if`, the first runs before the second on
/// every path, though neither is top-level.
fn runs_before(
    nodes: &[crate::program::body::features::PCFNNode],
    id: LeafId<'_>,
    site: &PAnchor,
) -> bool {
    for (i, n) in nodes.iter().enumerate() {
        if !n.source_range.is_some_and(|r| range_holds(r, site)) {
            continue;
        }
        if nodes[..i].iter().any(|p| evaluates(p, id)) {
            return true;
        }
        let nested = n.children.iter().chain(n.else_children.iter());
        let mut inside = false;
        for list in nested {
            if list
                .iter()
                .any(|c| c.source_range.is_some_and(|r| range_holds(r, site)))
            {
                inside = true;
                if runs_before(list, id, site) {
                    return true;
                }
            }
        }
        // A site in a nested block of `n` comes after `n`'s condition. (A
        // `repeat`'s `until` runs after its body; it also ends after any site
        // in the body, so the caller's `ends_before` already rules it out.)
        return inside
            && n.condition_leaves
                .iter()
                .flatten()
                .any(|l| evaluates(l, id));
    }
    false
}

fn same_site(a: &PAnchor, b: &PAnchor) -> bool {
    pos_start(a) == pos_start(b) && pos_end(a) == pos_end(b)
}

/// A rule's key: its id and its (rewritten) condition.
fn rule_key(i: &Inh) -> (String, Vec<String>) {
    (i.rule.id.clone(), i.rule.when_texts.clone())
}

/// Keep, per rule key, the entry with the shortest `via` (then the smallest).
fn dedup(v: &mut Vec<Inh>) {
    let mut best: BTreeMap<(String, Vec<String>), usize> = BTreeMap::new();
    for (i, x) in v.iter().enumerate() {
        match best.entry(rule_key(x)) {
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(i);
            }
            std::collections::btree_map::Entry::Occupied(mut e) => {
                let cur = &v[*e.get()];
                if (x.via.len(), &x.via) < (cur.via.len(), &cur.via) {
                    e.insert(i);
                }
            }
        }
    }
    let keep: HashSet<usize> = best.into_values().collect();
    let mut i = 0;
    v.retain(|_| {
        let k = keep.contains(&i);
        i += 1;
        k
    });
}

/// `not X` / `not (X)` for an argument text.
fn not_text(t: &str) -> String {
    let simple = t
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '"' || c == '.');
    if simple {
        format!("not {t}")
    } else {
        format!("not ({t})")
    }
}

/// The site `site` of `r`'s row.
fn site_anchor(r: &ModelRoutine, site: SiteIx) -> &PAnchor {
    match site {
        SiteIx::Call(i) => &r.call_sites[i].source_anchor,
        SiteIx::Op(i) => &r.record_operations[i].source_anchor,
    }
}

impl CrossRulesIndex {
    /// The index over `model` (see the module doc).
    #[must_use]
    pub fn new(model: &Model) -> CrossRulesIndex {
        let routines = &model.workspace.routines;
        let mut first_row: HashMap<&str, usize> = HashMap::new();
        let mut rows_of_object: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, r) in routines.iter().enumerate() {
            first_row.entry(r.id.as_str()).or_insert(i);
            rows_of_object
                .entry(r.object_id.as_str())
                .or_default()
                .push(i);
        }
        // Edges grouped by (row, site).
        let mut groups: BTreeMap<(usize, &str), Vec<&CallEdge>> = BTreeMap::new();
        for e in model.calls.kept_edges() {
            // A table event's subscriber (F1) is dispatched, not called, as an
            // integration event's is (the model's calls hold no publisher ->
            // subscriber edge): neither a caller of it nor a rule step.
            // DISCRIMINATION (2026-11-06): without this skip,
            // `cli_tests_selection::explain_callers_equal_the_cones_direct_callers`
            // fails (explain counts the raiser of `OnAfterInsertLedger`).
            // ENG-691: so is a builtin's platform-event subscriber, and a test's handler is run
            // by the test runner, not called (both typed with no call site, as a table event).
            if matches!(
                e.dispatch_kind,
                DispatchKind::TableEvent | DispatchKind::PlatformEvent | DispatchKind::TestHandler
            ) {
                continue;
            }
            groups
                .entry((e.from_ix.get(), e.callsite_id.as_str()))
                .or_default()
                .push(e);
        }
        let mut steps: HashMap<usize, Vec<OwnedStep>> = HashMap::new();
        let mut site_targets: HashMap<usize, HashMap<String, Vec<usize>>> = HashMap::new();
        let mut callers: HashMap<usize, Vec<(usize, SiteIx)>> = HashMap::new();
        let mut possible: HashMap<usize, HashMap<String, Vec<usize>>> = HashMap::new();
        let mut possible_callers: HashMap<usize, Vec<usize>> = HashMap::new();
        for ((from, site), edges) in &groups {
            let from = *from;
            let r = &routines[from];
            for e in edges {
                let ids = match &e.target {
                    CallTarget::OneOf {
                        ids,
                        why: OpenChoice::OverloadByBuild,
                    } => ids,
                    // Read below, or left open by the arguments, as an unresolved call is.
                    CallTarget::One(_)
                    | CallTarget::OneOf {
                        why: OpenChoice::Other,
                        ..
                    }
                    | CallTarget::NotKnown => continue,
                };
                let rows = ids.iter().filter_map(|id| first_row.get(id.as_str()));
                let rows: Vec<usize> = rows.copied().collect();
                for &to in &rows {
                    possible_callers.entry(to).or_default().push(from);
                }
                let of_row = possible.entry(from).or_default();
                of_row.insert((*site).to_string(), rows);
            }
            let row_of = |e: &CallEdge| match &e.target {
                CallTarget::One(to) => first_row.get(to.as_str()).copied(),
                // A rule crosses only a call that names one routine (`definite`, below).
                CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
            };
            let tos: Vec<usize> = {
                let mut t: Vec<usize> = edges.iter().filter_map(|e| row_of(e)).collect();
                t.sort_unstable();
                t.dedup();
                t
            };
            site_targets
                .entry(from)
                .or_default()
                .insert((*site).to_string(), tos.clone());
            let trigger = edges
                .iter()
                .any(|e| e.dispatch_kind == DispatchKind::ImplicitTrigger);
            if trigger {
                let Some(op_ix) = r.record_operations.iter().position(|o| o.id == *site) else {
                    continue;
                };
                let runs = op_runs(r, site);
                for &to in &tos {
                    callers
                        .entry(to)
                        .or_default()
                        .push((from, SiteIx::Op(op_ix)));
                }
                let Some(top_level) = runs else {
                    continue;
                };
                for e in edges {
                    if e.fires != Some(TriggerFires::Always) {
                        continue;
                    }
                    let Some(to) = row_of(e) else {
                        continue;
                    };
                    steps.entry(from).or_default().push(OwnedStep {
                        to,
                        site: SiteIx::Op(op_ix),
                        top_level,
                    });
                }
                continue;
            }
            let Some(cs_ix) = r.call_sites.iter().position(|c| c.id == *site) else {
                continue;
            };
            let cs = &r.call_sites[cs_ix];
            for &to in &tos {
                callers
                    .entry(to)
                    .or_default()
                    .push((from, SiteIx::Call(cs_ix)));
            }
            // B6 round 2: a run into a trigger it may skip (`Rep.SaveAsPdf(…)`
            // into a dataitem's `OnAfterGetRecord`, `CallEdge::fires`) runs
            // nothing for certain.
            let definite = edges.iter().all(|e| {
                matches!(e.dispatch_kind, DispatchKind::Direct | DispatchKind::Method)
                    && e.resolution == Resolution::Resolved
                    && e.fires.is_none()
                    && match &e.target {
                        CallTarget::One(_) => true,
                        CallTarget::OneOf { .. } | CallTarget::NotKnown => false,
                    }
            });
            if !definite || tos.len() != 1 {
                continue;
            }
            let to = tos[0];
            let callee = &routines[to];
            let try_function = callee
                .attributes_parsed
                .iter()
                .any(|a| a.name.eq_fold_identifier("TryFunction"));
            if try_function && cs.result_consumed == Some(true) {
                // A used TryFunction result catches the error.
                continue;
            }
            steps.entry(from).or_default().push(OwnedStep {
                to,
                site: SiteIx::Call(cs_ix),
                top_level: call_is_top_level(cs),
            });
        }
        for (&from, v) in &mut steps {
            let r = &routines[from];
            v.sort_by_key(|s| (pos_start(site_anchor(r, s.site)), s.to));
        }
        // May-write: own writes, or no body (cannot see), or calls the model does not keep
        // (ENG-835: cannot see either), then up the callers.
        // A row with no call site and no record operation (whose trigger routes are edges too)
        // has no call to miss.
        let opaque: Vec<bool> = routines
            .iter()
            .map(|r| {
                let no_calls = r.call_sites.is_empty() && r.record_operations.is_empty();
                !model.calls.keeps(r) && !no_calls
            })
            .collect();
        let mut may_write: Vec<bool> = routines
            .iter()
            .zip(&opaque)
            .map(|(r, &opaque)| opaque || !r.body_available || !own_writes(r).is_empty())
            .collect();
        let mut queue: Vec<usize> = (0..routines.len()).filter(|&i| may_write[i]).collect();
        while let Some(n) = queue.pop() {
            let certain = callers.get(&n).into_iter().flatten().map(|&(c, _)| c);
            for c in certain.chain(possible_callers.get(&n).into_iter().flatten().copied()) {
                if !may_write[c] {
                    may_write[c] = true;
                    queue.push(c);
                }
            }
        }
        fn owned<V>(m: HashMap<&str, V>) -> HashMap<String, V> {
            m.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
        }
        CrossRulesIndex {
            routines: routines.len(),
            first_row: owned(first_row),
            steps,
            site_targets,
            possible,
            may_write,
            opaque,
            callers,
            rows_of_object: owned(rows_of_object),
        }
    }
}

impl<'m> CrossRules<'m> {
    /// One walk over `ix`, the index of `model` (built from it): a fresh
    /// memo and a fresh expansion budget, so the walk answers the same
    /// whatever other walks over `ix` did before it.
    #[must_use]
    pub fn over(model: &'m Model, ix: &'m CrossRulesIndex) -> CrossRules<'m> {
        assert_eq!(
            ix.routines,
            model.workspace.routines.len(),
            "a cross-rules index walked over another model than its own"
        );
        CrossRules {
            model,
            ix,
            usable: RefCell::new(HashMap::new()),
            memo: RefCell::new(HashMap::new()),
            stack: RefCell::new(Vec::new()),
            expansions: Cell::new(0),
            truncated: Cell::new(false),
            reached_unread: Cell::new(false),
            extension_bases: std::cell::OnceCell::new(),
            declaring: std::cell::OnceCell::new(),
            dependency_may_run: std::cell::OnceCell::new(),
            undecided: std::cell::OnceCell::new(),
            doubt: std::cell::OnceCell::new(),
            calls_from: std::cell::OnceCell::new(),
        }
    }

    fn row(&self, i: usize) -> &'m ModelRoutine {
        &self.model.workspace.routines[i]
    }

    /// `row`'s definite steps, in site order, resolved against the model.
    fn steps(&self, row: usize) -> Vec<Step<'m>> {
        let r = self.row(row);
        self.ix
            .steps
            .get(&row)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|s| Step {
                to: s.to,
                anchor: site_anchor(r, s.site),
                top_level: s.top_level,
                call: match s.site {
                    SiteIx::Call(i) => Some(&r.call_sites[i]),
                    SiteIx::Op(_) => None,
                },
                op: match s.site {
                    SiteIx::Op(i) => Some(&r.record_operations[i]),
                    SiteIx::Call(_) => None,
                },
            })
            .collect()
    }

    /// The callers' edges into `row`: (caller row, site anchor).
    fn callers_of(&self, row: usize) -> impl Iterator<Item = (usize, &'m PAnchor)> + '_ {
        self.ix
            .callers
            .get(&row)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|&(c, site)| (c, site_anchor(self.row(c), site)))
    }

    /// Whether the walk stopped at [`EXPANSION_BUDGET`].
    #[must_use]
    pub fn truncated(&self) -> bool {
        self.truncated.get()
    }

    /// Whether this walk reached a routine whose calls the model does not keep (ENG-835): the
    /// rules it collected beneath one may be incomplete.
    #[must_use]
    pub fn reached_unread_calls(&self) -> bool {
        self.reached_unread.get()
    }

    /// Start a new question over this walk (explain's next card): [`Self::reached_unread_calls`]
    /// then says only what the walks since reached, memoised parts included.
    pub fn reset_reached_unread(&self) {
        self.reached_unread.set(false);
    }

    /// The anchor of `row`'s first write, `None` when it writes nothing. ENG-835: in a row whose
    /// calls the model does not keep, any call may write.
    #[must_use]
    pub fn first_write(&self, row: usize) -> Option<&'m PAnchor> {
        let r = self.row(row);
        let mut best: Option<&PAnchor> = own_writes(r).into_iter().min_by_key(|a| pos_start(a));
        let sites = self.ix.site_targets.get(&row);
        let opaque = self.ix.opaque[row];
        let possible = self.ix.possible.get(&row);
        for cs in &r.call_sites {
            let writes = opaque
                || [sites, possible]
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.get(cs.id.as_str()))
                    .any(|tos| tos.iter().any(|&t| self.ix.may_write[t]));
            if writes && best.is_none_or(|b| pos_start(&cs.source_anchor) < pos_start(b)) {
                best = Some(&cs.source_anchor);
            }
        }
        best
    }

    /// The usable guard parameters of `row` (`param_guard`'s rule).
    fn usable(&self, row: usize) -> Vec<u32> {
        if let Some(u) = self.usable.borrow().get(&row) {
            return u.clone();
        }
        let r = self.row(row);
        let routines = &self.model.workspace.routines;
        let targets = self.ix.site_targets.get(&row);
        let by_id: HashMap<&str, &ModelRoutine> = targets
            .into_iter()
            .flat_map(|m| m.values())
            .flatten()
            .map(|&t| (routines[t].id.as_str(), &routines[t]))
            .collect();
        let callees_at = |cs: &str| {
            SiteCallees::of(
                targets
                    .and_then(|m| m.get(cs))
                    .map(|tos| tos.iter().map(|&t| routines[t].id.as_str()).collect())
                    .unwrap_or_default(),
                // Both halves: a cross-app model's calls keep the whole set.
                self.model.calls.platform_sites.contains(cs),
            )
        };
        let u = frame_guards_over(r, callees_at, &by_id)
            .map(|f| f.usable)
            .unwrap_or_default();
        self.usable.borrow_mut().insert(row, u.clone());
        u
    }

    /// Round-4 literal routes: what a type test of the callee's `Variant`
    /// parameter `index` becomes across `step`. The parameter must still
    /// hold the argument at the test: never assigned in the callee, and
    /// passed on only to `RecRef.GetTable` / `Format` or to a resolved
    /// routine taking it by value. Then a caller variable of known static
    /// type decides it, and a caller `Variant` parameter usable the same way
    /// takes it over.
    fn variant_across(
        &self,
        caller: usize,
        step: &Step<'_>,
        index: u32,
        method: &str,
    ) -> VariantAcross {
        let Some(cs) = step.call else {
            return VariantAcross::Unknown;
        };
        // A caller with a `with` is opaque to name resolution: the argument's name may be a
        // field of the `with` receiver (sol on ENG-30).
        let c = self.row(caller);
        if crate::program::body::features::names_opaque(
            c.statement_tree.as_deref(),
            c.body_available,
        ) {
            return VariantAcross::Unknown;
        }
        if !self.variant_usable(step.to, index) {
            return VariantAcross::Unknown;
        }
        let Some(info) = cs.argument_infos.get(index as usize) else {
            return VariantAcross::Unknown;
        };
        if !matches!(info.kind.as_str(), "identifier" | "quoted_identifier") {
            return VariantAcross::Unknown;
        }
        let fold = |s: &str| s.trim().trim_matches('"').fold_identifier();
        let name = fold(&info.text);
        if let Some(p) = c.parameters.iter().find(|p| fold(&p.name) == name)
            && !p.is_var
            && p.type_text.trim().eq_fold_identifier("variant")
        {
            return if self.variant_usable(caller, p.index) {
                VariantAcross::Forwarded(p.index)
            } else {
                VariantAcross::Unknown
            };
        }
        let ty = match c.variables.iter().find(|v| fold(&v.name) == name) {
            Some(v) => {
                crate::engine::l5::literal_reach::values::variant_type_name(&v.declared_type)
            }
            None => c
                .record_variables
                .iter()
                .any(|v| v.is_implicit_rec && fold(&v.name) == name)
                .then_some("record"),
        };
        match ty.and_then(|t| crate::engine::l5::literal_reach::values::variant_test(method, t)) {
            Some(holds) => VariantAcross::Decided(holds),
            None => VariantAcross::Unknown,
        }
    }

    /// Whether row `row`'s by-value `Variant` parameter `index` holds its
    /// argument everywhere in the routine ([`Self::variant_across`]).
    fn variant_usable(&self, row: usize, index: u32) -> bool {
        let r = self.row(row);
        let Some(p) = r.parameters.iter().find(|p| p.index == index) else {
            return false;
        };
        // A callee with a `with`: a use of the parameter's name may be a field (sol on ENG-30).
        if p.is_var
            || !p.type_text.trim().eq_fold_identifier("variant")
            || crate::program::body::features::names_opaque(
                r.statement_tree.as_deref(),
                r.body_available,
            )
        {
            return false;
        }
        let fold = |s: &str| al_syntax::fold_identifier(s.trim().trim_matches('"'));
        let name = fold(&p.name);
        if r.var_assignments.iter().any(|a| fold(&a.lhs_name) == name) {
            return false;
        }
        let routines = &self.model.workspace.routines;
        let targets = self.ix.site_targets.get(&row);
        // Each call passing the parameter (bound or by its text, quoted or not: sol on ENG-30)
        // keeps it: a resolved callee taking it by value, else `GetTable` or `Format`.
        let passes_by_value = |cs_id: &str, k: u32| {
            let Some(cs) = r.call_sites.iter().find(|c| c.id == cs_id) else {
                return false;
            };
            match targets.and_then(|m| m.get(cs.id.as_str())) {
                Some(tos) if !tos.is_empty() => tos.iter().all(|&t| {
                    routines[t]
                        .parameters
                        .iter()
                        .find(|q| q.index == k)
                        .is_some_and(|q| !q.is_var)
                }),
                _ => match &cs.callee {
                    // ENG-137: only the platform's `GetTable` (the resolver's class), never a
                    // target-less call of that name (an interface method, an unresolved one).
                    crate::program::body::features::PCallee::Member { method, .. } => {
                        method.eq_fold_identifier("gettable")
                            && self.model.calls.platform_sites.contains(&cs.id)
                    }
                    // ENG-266: not an own `Format` procedure. ENG-382: nor an undecided one
                    // (no value passes through it: it needs the firm reading).
                    crate::program::body::features::PCallee::Bare { name } => {
                        name.eq_fold_identifier("format") && cs.platform_firm()
                    }
                    _ => false,
                },
            }
        };
        !crate::engine::l4::param_guard::passes_param_unsafely(r, p, passes_by_value)
    }

    /// `rule`, a rule in `callee`'s frame, seen from `caller` across `step`.
    /// `None`: an argument contradicts it, so it cannot fire through this call.
    fn across(&self, rule: &PRule, caller: usize, step: &Step<'_>) -> Option<PRule> {
        let mut when = Vec::with_capacity(rule.when.len());
        let mut texts = Vec::with_capacity(rule.when.len());
        let mut earlier = Vec::with_capacity(rule.when.len());
        let callee_usable = self.usable(step.to);
        // Each atom kept keeps where it came from (`when_earlier`): an
        // iteration pushes at most one atom, so the flag of the atom it
        // pushed is filled in at the next iteration's start (and at the end).
        let mut last = false;
        for (k, (atom, text)) in rule.when.iter().zip(&rule.when_texts).enumerate() {
            earlier.resize(when.len(), last);
            last = rule.when_earlier.get(k).copied().unwrap_or(false);
            if let ConditionAtom::ParamVariantTest {
                index,
                method,
                negated,
            } = atom
            {
                match self.variant_across(caller, step, *index, method) {
                    // The argument's type decides the test: a rule whose
                    // atom is then false cannot fire through this call; a
                    // true atom holds and is dropped.
                    VariantAcross::Decided(holds) => {
                        if holds == *negated {
                            return None;
                        }
                    }
                    VariantAcross::Forwarded(j) => {
                        when.push(ConditionAtom::ParamVariantTest {
                            index: j,
                            method: method.clone(),
                            negated: *negated,
                        });
                        texts.push(text.clone());
                    }
                    VariantAcross::Unknown => {
                        when.push(ConditionAtom::Other {
                            text: text.clone(),
                            anchor: rule.anchor.clone(),
                        });
                        texts.push(text.clone());
                    }
                }
                continue;
            }
            let ConditionAtom::ParamBool { index, value } = atom else {
                when.push(atom.clone());
                texts.push(text.clone());
                continue;
            };
            let (index, value) = (*index, *value);
            let as_written = || ConditionAtom::Other {
                text: text.clone(),
                anchor: rule.anchor.clone(),
            };
            let Some(cs) = step.call.filter(|_| callee_usable.contains(&index)) else {
                // Assigned (or passed to a `var`) in the callee, or a trigger:
                // the argument does not decide it.
                when.push(as_written());
                texts.push(text.clone());
                continue;
            };
            let arg = cs.argument_texts.get(index as usize).map(|t| t.trim());
            match arg.map(str::to_ascii_lowercase).as_deref() {
                Some("true") | Some("false") => {
                    if (arg.map(str::to_ascii_lowercase).as_deref() == Some("true")) != value {
                        return None;
                    }
                    // A matching literal: the atom holds.
                }
                Some(_) => {
                    let forwarded = cs
                        .argument_bindings
                        .iter()
                        .find(|b| b.parameter_index == index && b.source_kind == "parameter")
                        .and_then(|b| b.source_parameter_index)
                        .filter(|j| self.usable(caller).contains(j));
                    let arg = arg.unwrap_or_default();
                    match forwarded {
                        Some(j) => {
                            let name = self
                                .row(caller)
                                .parameters
                                .iter()
                                .find(|p| p.index == j)
                                .map_or_else(|| arg.to_string(), |p| p.name.clone());
                            when.push(ConditionAtom::ParamBool { index: j, value });
                            texts.push(if value { name } else { not_text(&name) });
                        }
                        None => {
                            let t = if value {
                                arg.to_string()
                            } else {
                                not_text(arg)
                            };
                            when.push(ConditionAtom::Other {
                                text: t.clone(),
                                anchor: cs.source_anchor.clone(),
                            });
                            texts.push(t);
                        }
                    }
                }
                None => {
                    when.push(as_written());
                    texts.push(text.clone());
                }
            }
        }
        earlier.resize(when.len(), last);
        Some(PRule {
            when_text: texts.join(" and "),
            when_texts: texts,
            when,
            when_earlier: earlier,
            ..rule.clone()
        })
    }

    /// `T`'s results seen from `caller` across `step`: rewritten, `via`
    /// prefixed with `T`.
    fn lift(&self, caller: usize, step: &Step<'_>, sub: &[Inh], out: &mut Vec<Inh>) {
        for i in sub {
            if let Some(rule) = self.across(&i.rule, caller, step) {
                let mut via = Vec::with_capacity(i.via.len() + 1);
                via.push(step.to);
                via.extend_from_slice(&i.via);
                out.push(Inh {
                    rule,
                    owner: i.owner,
                    via,
                    trigger: None,
                });
            }
        }
    }

    fn own(&self, row: usize) -> Vec<Inh> {
        self.row(row)
            .rules()
            .iter()
            .map(|r| Inh {
                rule: r.clone(),
                owner: row,
                via: Vec::new(),
                trigger: None,
            })
            .collect()
    }

    /// `all` / `pre` of `row`, memoised; `low` gets the lowest stack position
    /// a cut reached.
    fn compute(&self, row: usize, kind: Kind, low: &mut usize) -> Rc<Vec<Inh>> {
        if let Some((r, unread)) = self.memo.borrow().get(&(row, kind)) {
            if *unread {
                self.reached_unread.set(true);
            }
            return r.clone();
        }
        if let Some(p) = self.stack.borrow().iter().position(|&x| x == (row, kind)) {
            *low = (*low).min(p);
            return Rc::new(Vec::new());
        }
        if self.stack.borrow().len() >= MAX_DEPTH {
            // Too deep a chain of calls: stop, say so, and keep every
            // routine on the stack from memoising an incomplete result.
            self.truncated.set(true);
            *low = 0;
            return Rc::new(Vec::new());
        }
        if self.expansions.get() >= EXPANSION_BUDGET {
            self.truncated.set(true);
            return Rc::new(Vec::new());
        }
        self.expansions.set(self.expansions.get() + 1);
        // ENG-835: this subtree's own "reached unread", apart from the walk's so far.
        let unread_before = self.reached_unread.replace(false);
        if self.ix.opaque[row] {
            // Its own rules only; the calls it makes are not read.
            self.reached_unread.set(true);
        }
        let me = self.stack.borrow().len();
        self.stack.borrow_mut().push((row, kind));
        let mut my_low = usize::MAX;
        let fw = match kind {
            Kind::All => None,
            Kind::Pre => self.first_write(row),
        };
        // Own rules on the path: to the first write (`pre`), else to the
        // routine's end (`all`).
        let mut out: Vec<Inh> = self
            .own(row)
            .into_iter()
            .filter(|i| match fw {
                Some(w) => i.rule.guards(w),
                None => i.rule.at_exit,
            })
            .collect();
        let steps = self.steps(row);
        for s in steps.iter().filter(|s| s.top_level) {
            let sub_kind = match fw {
                None => Some(Kind::All),
                Some(w) if s.op.is_some() => {
                    (pos_start(s.anchor) <= pos_start(w)).then_some(Kind::All)
                }
                Some(w) if ends_before(s.anchor, w) => Some(Kind::All),
                Some(w) if same_site(s.anchor, w) => Some(Kind::Pre),
                Some(_) => None,
            };
            let Some(sub_kind) = sub_kind else { continue };
            let sub = self.compute(s.to, sub_kind, &mut my_low);
            self.lift(row, s, &sub, &mut out);
        }
        dedup(&mut out);
        self.stack.borrow_mut().pop();
        let out = Rc::new(out);
        let unread = self.reached_unread.get();
        self.reached_unread.set(unread_before || unread);
        if my_low >= me {
            self.memo
                .borrow_mut()
                .insert((row, kind), (out.clone(), unread));
        } else {
            *low = (*low).min(my_low);
        }
        out
    }

    fn all(&self, row: usize) -> Rc<Vec<Inh>> {
        let mut low = usize::MAX;
        self.compute(row, Kind::All, &mut low)
    }

    /// Every rule `row` runs whenever it runs: its own and its `top-level`
    /// callees' (spec §5's subscriber rules use this).
    #[must_use]
    pub fn rules_run_by(&self, row: usize) -> Vec<Inh> {
        self.all(row).as_ref().clone()
    }

    /// The rules `rows` (one routine's rows) inherit: their callees' rules that
    /// run before the first write, and the table-trigger rules each write runs
    /// (with the write named). Sorted by the check's anchor.
    #[must_use]
    pub fn inherited(&self, rows: &[usize]) -> Vec<Inh> {
        let mut out = Vec::new();
        for &row in rows {
            // The routine itself is on the stack: a cycle back to it adds
            // nothing (its rules are its own).
            self.stack.borrow_mut().push((row, Kind::All));
            self.stack.borrow_mut().push((row, Kind::Pre));
            let fw = self.first_write(row);
            let steps = self.steps(row);
            for s in &steps {
                let mut low = usize::MAX;
                if let Some(op) = s.op {
                    // A trigger runs as part of its write, wherever it is.
                    let sub = self.compute(s.to, Kind::All, &mut low);
                    let start = out.len();
                    self.lift(row, s, &sub, &mut out);
                    for i in &mut out[start..] {
                        i.trigger = Some(TriggerAt {
                            op: op.op.clone(),
                            anchor: op.source_anchor.clone(),
                        });
                    }
                    continue;
                }
                if !s.top_level {
                    continue;
                }
                let kind = match fw {
                    None => Kind::All,
                    Some(w) if ends_before(s.anchor, w) => Kind::All,
                    Some(w) if same_site(s.anchor, w) => Kind::Pre,
                    Some(_) => continue,
                };
                let sub = self.compute(s.to, kind, &mut low);
                self.lift(row, s, &sub, &mut out);
            }
            self.stack.borrow_mut().pop();
            self.stack.borrow_mut().pop();
        }
        // A trigger rule keeps its write; dedup within each write and among
        // the plain ones.
        let (mut plain, triggered): (Vec<Inh>, Vec<Inh>) =
            out.into_iter().partition(|i| i.trigger.is_none());
        dedup(&mut plain);
        let mut by_write: BTreeMap<(u32, u32), Vec<Inh>> = BTreeMap::new();
        for i in triggered {
            let a = &i.trigger.as_ref().expect("a trigger rule").anchor;
            by_write.entry(pos_start(a)).or_default().push(i);
        }
        for mut v in by_write.into_values() {
            dedup(&mut v);
            plain.extend(v);
        }
        sort_inh(&mut plain);
        plain
    }

    /// Step `s` of `row` runs on every path to `site`: it is `top-level`, or
    /// the routine's statement tree evaluates it before `site` in the block
    /// that holds `site` or one around it ([`runs_before`]). The depth
    /// across calls is unchanged: `all` of the step's target follows every
    /// `top-level` call beneath it (memoised, cycles cut, [`MAX_DEPTH`]).
    fn on_every_path(&self, row: usize, s: &Step<'_>, site: &PAnchor) -> bool {
        let id = match (s.call, s.op) {
            (Some(c), _) => LeafId::Call(c.id.as_str()),
            (None, Some(o)) => LeafId::Op(o.id.as_str()),
            (None, None) => return s.top_level,
        };
        self.leaf_on_every_path(row, s.top_level, id, site)
    }

    fn leaf_on_every_path(
        &self,
        row: usize,
        top_level: bool,
        id: LeafId<'_>,
        site: &PAnchor,
    ) -> bool {
        if top_level {
            return true;
        }
        self.row(row)
            .statement_tree
            .as_deref()
            .is_some_and(|t| runs_before(std::slice::from_ref(t), id, site))
    }

    /// The rules `caller` runs before `site` (its own that are on the path to
    /// it, [`PRule::guards`], and `all` of each step that ends before it and
    /// runs on every path to it, [`Self::on_every_path`]).
    fn before_site(&self, caller: usize, site: &PAnchor) -> Vec<Inh> {
        let mut out: Vec<Inh> = self
            .own(caller)
            .into_iter()
            .filter(|i| i.rule.guards(site))
            .collect();
        let steps = self.steps(caller);
        for s in steps
            .iter()
            .filter(|s| ends_before(s.anchor, site) && self.on_every_path(caller, s, site))
        {
            let mut low = usize::MAX;
            let sub = self.compute(s.to, Kind::All, &mut low);
            self.lift(caller, s, &sub, &mut out);
        }
        dedup(&mut out);
        out
    }

    /// The rules in force at `site`, a write of `row` (spec §4.5 step 2,
    /// before the caller rules): the routine's own rules on the path to it,
    /// `all` of each `top-level` call that ends before it, and the rules of
    /// the table triggers the write itself runs (a `Validate`'s `OnValidate`;
    /// those carry `trigger`). Sorted like [`CrossRules::inherited`].
    #[must_use]
    pub fn effective_at(&self, row: usize, site: &PAnchor) -> Vec<Inh> {
        let mut out = self.before_site(row, site);
        let steps = self.steps(row);
        for s in steps
            .iter()
            .filter(|s| s.op.is_some() && same_site(s.anchor, site))
        {
            let op = s.op.expect("a trigger step");
            let mut low = usize::MAX;
            let sub = self.compute(s.to, Kind::All, &mut low);
            let start = out.len();
            self.lift(row, s, &sub, &mut out);
            for i in &mut out[start..] {
                i.trigger = Some(TriggerAt {
                    op: op.op.clone(),
                    anchor: op.source_anchor.clone(),
                });
            }
        }
        dedup(&mut out);
        sort_inh(&mut out);
        out
    }

    /// The known callers of `rows` (other rows; distinct routines by stable
    /// id, the first row of each), in row order.
    #[must_use]
    pub fn known_callers(&self, rows: &[usize]) -> Vec<usize> {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut out: BTreeSet<usize> = BTreeSet::new();
        for r in rows {
            for (c, _) in self.callers_of(*r) {
                if rows.contains(&c) {
                    continue;
                }
                if seen.insert(self.row(c).stable_routine_id.as_str()) {
                    out.insert(c);
                }
            }
        }
        out.into_iter().collect()
    }

    /// Whether a call al-sem could not decide may be one to a routine of `rows` (ENG-1014).
    pub(crate) fn undecided_call_to(&self, rows: &[usize]) -> bool {
        let undecided = self
            .undecided
            .get_or_init(|| UndecidedCalls::of(self.model));
        rows.iter().any(|&r| undecided.may_call(self.row(r)))
    }

    fn doubt(&self) -> &Doubt<'m> {
        self.doubt.get_or_init(|| {
            let routines = &self.model.workspace.routines;
            // Row -> what its undecided calls may run; and back.
            let mut sets: Vec<(usize, &str, Vec<usize>)> = Vec::new();
            let mut callers: HashMap<usize, Vec<usize>> = HashMap::new();
            let mut callees: HashMap<usize, Vec<usize>> = HashMap::new();
            for (&to, from) in &self.ix.callers {
                for &(c, _) in from {
                    callers.entry(to).or_default().push(c);
                    callees.entry(c).or_default().push(to);
                }
            }
            // The callers over a certain call only, before the undecided ones join.
            let called: HashSet<usize> = callers.keys().copied().collect();
            for e in self.model.calls.kept_edges() {
                // ENG-1227: a table event may be open too; the index takes none for a call (above).
                if e.dispatch_kind == DispatchKind::TableEvent {
                    continue;
                }
                let ids = match &e.target {
                    CallTarget::OneOf { ids, .. } => ids,
                    // Followed above, and a call with no candidate names no routine to look into.
                    CallTarget::One(_) | CallTarget::NotKnown => continue,
                };
                let rows = ids
                    .iter()
                    .filter_map(|id| self.ix.first_row.get(id.as_str()));
                let rows: Vec<usize> = rows.copied().collect();
                for &to in &rows {
                    callers.entry(to).or_default().push(e.from_ix.get());
                }
                sets.push((e.from_ix.get(), e.callsite_id.as_str(), rows));
            }
            let spread = |mut queue: Vec<usize>, next: &HashMap<usize, Vec<usize>>| {
                let mut seen: HashSet<usize> = queue.iter().copied().collect();
                while let Some(n) = queue.pop() {
                    for &c in next.get(&n).into_iter().flatten() {
                        if seen.insert(c) {
                            queue.push(c);
                        }
                    }
                }
                seen
            };
            let stops = |r: &ModelRoutine| r.rules().iter().any(|p| p.stops == Stops::Always);
            let own = (0..routines.len()).filter(|&i| stops(&routines[i]));
            let may_check = spread(own.collect(), &callers);
            let mut checks: HashMap<usize, Vec<&PCallSite>> = HashMap::new();
            for (from, site, rows) in &sets {
                if rows.iter().any(|t| may_check.contains(t))
                    && let Some(cs) = routines[*from].call_sites.iter().find(|c| c.id == *site)
                {
                    checks.entry(*from).or_default().push(cs);
                }
            }
            let undecided = |i: usize| self.undecided_call_to(&[i]);
            let (open, closed): (Vec<usize>, Vec<usize>) =
                (0..routines.len()).partition(|&i| undecided(i));
            let entries = closed.into_iter().filter(|i| !called.contains(i));
            let surely = spread(entries.collect(), &callees);
            let mut only_by_undecided = spread(open, &callees);
            only_by_undecided.retain(|i| !surely.contains(i));
            Doubt {
                reaches_check: spread(checks.keys().copied().collect(), &callers),
                checks,
                only_by_undecided,
            }
        })
    }

    /// ENG-1243: whether a check may run before `site` in `row` that [`Self::effective_at`] does not
    /// list: an undecided call ends before it that may run one, or a call or a record operation's trigger
    /// that leads to such a call. Only what [`Self::before_site`] would take from a certain call counts: one
    /// that a way to `site` leaves out surely leaves that way unchecked. With `write`, `site` is a write, whose
    /// own trigger counts too; a call at `site` is the way to the writer, not something before it.
    pub(crate) fn undecided_check_before(&self, row: usize, site: &PAnchor, write: bool) -> bool {
        let doubt = self.doubt();
        let r = self.row(row);
        // `O.Copy(..)` that may be the platform's or the table's own: the tree holds the two in the arms of an
        // `if` of its own, so such a call counts wherever it stands. The operations that al-sem adds at a call
        // (a report's reads) have no operation site.
        let or_platform = |c: &PCallSite| {
            (r.operation_sites.iter()).any(|o| same_site(&o.source_anchor, &c.source_anchor))
        };
        let call_before = |c: &PCallSite| {
            let id = LeafId::Call(c.id.as_str());
            ends_before(&c.source_anchor, site)
                && (or_platform(c) || self.leaf_on_every_path(row, call_is_top_level(c), id, site))
        };
        let own = doubt.checks.get(&row).into_iter().flatten();
        if own.copied().any(call_before) {
            return true;
        }
        let Some(targets) = self.ix.site_targets.get(&row) else {
            return false;
        };
        let op_before = |o: &ModelRecordOperation| {
            let id = LeafId::Op(o.id.as_str());
            ends_before(&o.source_anchor, site)
                && op_runs(r, &o.id).is_some_and(|top| self.leaf_on_every_path(row, top, id, site))
        };
        let calls = (r.call_sites.iter())
            .filter(|c| call_before(c) || (write && same_site(&c.source_anchor, site)))
            .map(|c| &c.id);
        let ops = (r.record_operations.iter())
            .filter(|o| op_before(o) || (write && same_site(&o.source_anchor, site)))
            .map(|o| &o.id);
        calls
            .chain(ops)
            .filter_map(|id| targets.get(id.as_str()))
            .flatten()
            .any(|to| doubt.reaches_check.contains(to))
    }

    /// ENG-1243: whether it is not known what ran before the calls of `rows` that `caller` makes: a
    /// check there is undecided, or nothing but an undecided call leads to `caller`.
    pub(crate) fn caller_in_doubt(&self, caller: usize, rows: &[usize]) -> bool {
        let id = self.row(caller).stable_routine_id.as_str();
        rows.iter()
            .flat_map(|&r| self.callers_of(r))
            .filter(|&(c, _)| self.row(c).stable_routine_id == id)
            .any(|(c, site)| {
                self.doubt().only_by_undecided.contains(&c)
                    || self.undecided_check_before(c, site, false)
            })
    }

    /// The rules that may run before the expression of `shown` (ENG-1283): those of every routine that its
    /// triggers or other expressions, or a subscriber to the page's own events, may reach, wherever the
    /// check stands. As with a known caller, a call that alsem can't resolve adds none.
    pub(crate) fn shown_writer(&self, shown: &Shown) -> ShownWriter {
        let (calls, leaves) = self.calls_from.get_or_init(|| {
            let mut calls: HashMap<&str, Vec<&str>> = HashMap::new();
            let mut leaves: HashSet<&str> = HashSet::new();
            for e in self.model.calls.kept_edges() {
                let to = match &e.target {
                    CallTarget::One(to) => std::slice::from_ref(to),
                    CallTarget::OneOf { ids, .. } => ids,
                    CallTarget::NotKnown => &[],
                };
                // A routine that the model doesn't hold.
                let outside = matches!(
                    e.resolution,
                    Resolution::ExternalTarget | Resolution::Opaque
                );
                if to.is_empty() && outside {
                    leaves.insert(e.from.as_str());
                }
                let of = calls.entry(e.from.as_str()).or_default();
                of.extend(to.iter().map(String::as_str));
            }
            let events = &self.model.events.graph;
            let raised: HashMap<&str, &str> = (events.events.iter())
                .filter_map(|e| Some((e.id.as_str(), e.publisher_routine_id.as_deref()?)))
                .collect();
            for e in &events.edges {
                if let Some(publisher) = raised.get(e.event_id.as_str()) {
                    let of = calls.entry(publisher).or_default();
                    of.push(e.subscriber_routine_id.as_str());
                }
            }
            (calls, leaves)
        });
        let events = &self.model.events.graph;
        let of_the_page: HashSet<&str> = (events.events.iter())
            .filter(|e| {
                let name = e.event_name.fold_identifier();
                e.publisher_routine_id.is_none()
                    && shown.objects.contains(&e.publisher_object_id)
                    && is_platform_page_event(&name)
                    && may_run_before(false, &name)
            })
            .map(|e| e.id.as_str())
            .collect();
        let subscribers = (events.edges.iter())
            .filter(|e| of_the_page.contains(e.event_id.as_str()))
            .map(|e| e.subscriber_routine_id.as_str());
        let mut stack: Vec<&str> = shown.before.iter().map(String::as_str).collect();
        stack.extend(subscribers);
        let mut seen: HashSet<&str> = HashSet::new();
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                stack.extend(calls.get(id).into_iter().flatten().copied());
            }
        }
        let mut out = ShownWriter {
            before: Vec::new(),
            unread: shown.unread,
            missing_app: shown.missing_app,
        };
        for (row, r) in self.model.workspace.routines.iter().enumerate() {
            if seen.contains(r.id.as_str()) {
                // An extension may name a dataitem or a protected variable of its base, whose record its
                // rules don't have: `TestField` on it gives no rule.
                // Nor does a bare `TestField` outside a table give one, which means `Rec`, nor `Dialog.Error`.
                let is_check = |n: &str| {
                    n.eq_fold_identifier("TestField") || n.eq_fold_identifier("FieldError")
                };
                let calls = r.call_sites.iter().filter(|c| match &c.callee {
                    PCallee::Bare { name } => is_check(name),
                    PCallee::Member { receiver, method } => {
                        is_check(method)
                            || method.eq_fold_identifier("Error")
                                && receiver.trim_matches('"').eq_fold_identifier("Dialog")
                    }
                    _ => false,
                });
                let on_records = r.record_operations.iter().filter(|o| is_check(&o.op));
                let start = |a: &PAnchor| (a.start_line, a.start_column);
                let no_rule = (calls.map(|c| &c.source_anchor))
                    .chain(on_records.map(|o| &o.source_anchor))
                    // Inside a `with`, a bare one in a table has a rule, but on the table's own `Rec`.
                    .any(|a| {
                        r.names_opaque || !r.rules().iter().any(|p| start(&p.anchor) == start(a))
                    });
                out.unread |= self.ix.opaque[row]
                    || leaves.contains(r.id.as_str())
                    || !r.body_available && pure_native(r).is_none()
                    || no_rule;
                out.before.extend(self.own(row));
            }
        }
        out
    }

    /// The caller rules of `rows` (spec §4.3): none where another caller may apply none of them.
    #[must_use]
    pub fn caller_rules(&self, rows: &[usize]) -> Vec<CallerRule> {
        if self.unseen_caller(rows).is_some() {
            return Vec::new();
        }
        self.known_caller_rules(rows)
    }

    /// Why the known callers of `rows` may not be all, if they may not.
    pub(crate) fn unseen_caller(&self, rows: &[usize]) -> Option<UnseenCaller> {
        if self.undecided_call_to(rows) {
            return Some(UnseenCaller::Undecided);
        }
        if (rows.iter()).any(|&r| self.model.may_have_unseen_caller(self.row(r))) {
            return Some(UnseenCaller::Unread);
        }
        if !self.model.calls.is_cut() {
            return None;
        }
        let may_run = self.dependency_may_run.get_or_init(|| {
            let ws = &self.model.workspace;
            Box::new(crate::engine::l5::detectors::dependency_may_run_test(ws))
        });
        (rows.iter().map(|&r| self.row(r)))
            .any(|r| may_run(self.declaring().of(r), r))
            .then_some(UnseenCaller::Dependency)
    }

    fn declaring(&self) -> &crate::program::model::declaring::DeclaringObjects<'m> {
        self.declaring.get_or_init(|| {
            let objects = &self.model.workspace.objects;
            crate::program::model::declaring::DeclaringObjects::new(objects)
        })
    }

    /// Whether the platform runs `row`, a trigger, itself: one of a page or a report, or an install or upgrade
    /// trigger (one of these that ran before may have checked: not looked at). A table's, or a codeunit's
    /// `OnRun`, needs code or a user.
    pub(crate) fn platform_runs(&self, row: usize) -> bool {
        let r = self.row(row);
        match &*r.object_type {
            "Page" | "PageExtension" | "Report" | "ReportExtension" => true,
            "Codeunit" => {
                let subtype = (self.declaring().of(r)).and_then(|o| o.object_subtype.as_deref());
                !r.name.eq_fold_identifier("OnRun")
                    && subtype.is_some_and(|s| {
                        s.eq_fold_identifier("Install") || s.eq_fold_identifier("Upgrade")
                    })
            }
            _ => false,
        }
    }

    /// [`Self::caller_rules`] of the known callers, also where there may be others.
    pub(crate) fn known_caller_rules(&self, rows: &[usize]) -> Vec<CallerRule> {
        let callers = self.known_callers(rows);
        // caller -> its sites into the routine.
        let mut sites: BTreeMap<usize, Vec<&PAnchor>> = BTreeMap::new();
        for r in rows {
            for (c, a) in self.callers_of(*r) {
                if rows.contains(&c) {
                    continue;
                }
                let id = self.row(c).stable_routine_id.as_str();
                let Some(&first) = callers
                    .iter()
                    .find(|&&x| self.row(x).stable_routine_id == id)
                else {
                    continue;
                };
                sites.entry(first).or_default().push(a);
            }
        }
        let mut found: BTreeMap<(String, Vec<String>), (Inh, Vec<usize>)> = BTreeMap::new();
        for (&c, at) in &sites {
            // Applied before EVERY call the caller makes.
            let mut common: Option<BTreeMap<(String, Vec<String>), Inh>> = None;
            for a in at {
                let here: BTreeMap<_, _> = self
                    .before_site(c, a)
                    .into_iter()
                    .map(|i| (rule_key(&i), i))
                    .collect();
                common = Some(match common {
                    None => here,
                    Some(prev) => prev
                        .into_iter()
                        .filter(|(k, _)| here.contains_key(k))
                        .collect(),
                });
            }
            for (k, i) in common.unwrap_or_default() {
                found.entry(k).or_insert_with(|| (i, Vec::new())).1.push(c);
            }
        }
        let mut out: Vec<CallerRule> = found
            .into_values()
            .map(|(inh, present_in)| {
                let applied_by: Vec<usize> = if inh.rule.stops == Stops::Always {
                    present_in.clone()
                } else {
                    Vec::new()
                };
                let skipped_by = callers
                    .iter()
                    .copied()
                    .filter(|c| !applied_by.contains(c))
                    .collect();
                CallerRule {
                    inh,
                    present_in,
                    applied_by,
                    skipped_by,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            inh_key(&a.inh)
                .cmp(&inh_key(&b.inh))
                .then(a.present_in.cmp(&b.present_in))
        });
        out
    }

    /// The table-trigger rows a write would run: the table's own trigger and
    /// its table extensions' (`OnValidate` / `OnBeforeValidate` /
    /// `OnAfterValidate` of `field`, else `On<Op>` / `OnBefore<Op>` /
    /// `OnAfter<Op>`).
    #[must_use]
    pub fn table_triggers(&self, table_id: &str, field: Option<&str>, op: &str) -> Vec<usize> {
        let tables = table_by_id_preferring_real(&self.model.workspace.tables);
        let Some(table) = tables.get(table_id) else {
            return Vec::new();
        };
        let base = match field {
            Some(_) => "validate".to_string(),
            None => op.fold_identifier(),
        };
        let names = [
            format!("on{base}"),
            format!("onbefore{base}"),
            format!("onafter{base}"),
        ];
        let field = field.map(|f| f.trim_matches('"').fold_identifier());
        // A table's id (`{app}/table/{number}`) is not its object's id
        // (`{app}/Table/{number}`): match the object by app and number, and
        // its table extensions by the object ROWS that extend THIS table
        // (ENG-218: the base each extension row's own app sees, as its stub
        // records it, not the extended name, which an unrelated app's table
        // may share). A routine of a tableextension counts only when its own
        // declaring row (its `#if` alternative) is one of them (sol r1: a
        // split extension's other alternative may extend another table).
        let ws = &self.model.workspace;
        let bases = self.extension_bases.get_or_init(|| {
            crate::program::model::extension_fields::extension_bases(&ws.objects, &ws.tables)
        });
        let mut objects: Vec<&str> = Vec::new();
        let mut extension_rows: Vec<&crate::program::model::workspace::ModelObject> = Vec::new();
        for (row, o) in ws.objects.iter().enumerate() {
            let is_table = o.object_type == "Table"
                && o.object_number == table.table_number
                && o.app_guid.eq_ignore_ascii_case(&table.app_guid);
            if is_table {
                objects.push(o.id.as_str());
            } else if bases[row] == Some(table_id) {
                objects.push(o.id.as_str());
                extension_rows.push(o);
            }
        }
        objects.sort_unstable();
        objects.dedup();
        let declaring = self.declaring();
        let mut out: Vec<usize> = objects
            .iter()
            .flat_map(|o| self.ix.rows_of_object.get(*o).into_iter().flatten())
            .copied()
            .filter(|&i| {
                let r = self.row(i);
                if r.object_type == "TableExtension"
                    && !declaring
                        .of(r)
                        .is_some_and(|d| extension_rows.iter().any(|e| std::ptr::eq(*e, d)))
                {
                    return false;
                }
                r.kind == "trigger"
                    && names.contains(&r.name.fold_identifier())
                    && r.enclosing_member
                        .as_deref()
                        .map(|m| m.trim_matches('"').fold_identifier())
                        == field
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The writes of `rows` that do not (surely) run their table triggers,
    /// with those triggers' rules; only writes whose triggers have rules.
    #[must_use]
    pub fn skipped_triggers(&self, rows: &[usize]) -> Vec<SkippedTriggers> {
        let tables = table_by_id_preferring_real(&self.model.workspace.tables);
        let mut out = Vec::new();
        for &row in rows {
            let r = self.row(row);
            let table_of_var = |var: &str| {
                let key = var.trim_matches('"').fold_identifier();
                r.record_variables
                    .iter()
                    .find(|rv| rv.name.trim_matches('"').fold_identifier() == key)
            };
            let mut found = |op: &str,
                             table_id: &str,
                             field: Option<&str>,
                             reason: &'static str,
                             anchor: &PAnchor| {
                let triggers = self.table_triggers(table_id, field, op);
                let mut rules: Vec<Inh> = triggers
                    .iter()
                    .flat_map(|&t| {
                        self.all(t)
                            .iter()
                            .cloned()
                            .map(|mut i| {
                                i.via.insert(0, t);
                                i
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                dedup(&mut rules);
                if rules.is_empty() {
                    return;
                }
                sort_inh(&mut rules);
                out.push(SkippedTriggers {
                    op: op.to_string(),
                    table: tables
                        .get(table_id)
                        .map_or_else(|| table_id.to_string(), |t| t.name.clone()),
                    field: field.map(str::to_string),
                    reason,
                    triggers,
                    rules,
                    anchor: anchor.clone(),
                });
            };
            for fa in &r.field_accesses {
                if !matches!(
                    fa.access,
                    FieldAccessKind::Write | FieldAccessKind::ReadWrite
                ) {
                    continue;
                }
                let Some(table_id) =
                    table_of_var(&fa.record_variable_name).and_then(|rv| rv.table_id.as_deref())
                else {
                    continue;
                };
                found(
                    "assign",
                    table_id,
                    Some(&fa.field_name),
                    "a plain assignment does not run the field's OnValidate trigger",
                    &fa.source_anchor,
                );
            }
            let sites = self.ix.site_targets.get(&row);
            for op in &r.record_operations {
                let name = op.op.fold_identifier();
                if !matches!(name.as_str(), "insert" | "modify" | "delete" | "deleteall") {
                    continue;
                }
                let Some(table_id) = op.table_id.as_deref() else {
                    continue;
                };
                let has_edge = sites
                    .and_then(|s| s.get(op.id.as_str()))
                    .is_some_and(|t| !t.is_empty());
                let surely = self.ix.steps.get(&row).is_some_and(|s| {
                    s.iter().any(|x| match x.site {
                        SiteIx::Op(i) => r.record_operations[i].id == op.id,
                        SiteIx::Call(_) => false,
                    })
                });
                let reason = match (has_edge, surely) {
                    (_, true) => continue,
                    (true, false) => "the RunTrigger argument is not a literal true",
                    (false, _) => "without RunTrigger = true the table trigger does not run",
                };
                let base = if name == "deleteall" { "delete" } else { &name };
                found(base, table_id, None, reason, &op.source_anchor);
            }
        }
        out.sort_by(|a, b| {
            (pos_start(&a.anchor), &a.op, &a.field).cmp(&(pos_start(&b.anchor), &b.op, &b.field))
        });
        out
    }

    /// The first row of a routine id.
    #[must_use]
    pub fn row_of(&self, id: &str) -> Option<usize> {
        self.ix.first_row.get(id).copied()
    }

    /// The rows the edges at `site` (a call-site or operation id) of `row`
    /// reach.
    #[must_use]
    pub fn targets_at(&self, row: usize, site: &str) -> &[usize] {
        self.ix
            .site_targets
            .get(&row)
            .and_then(|m| m.get(site))
            .map_or(&[], Vec::as_slice)
    }
}

/// The record-field assignments and mutating operations of `r` (not on a
/// record known temporary).
fn own_writes(r: &ModelRoutine) -> Vec<&PAnchor> {
    // A by-name lookup: in a routine opaque to names the receiver may be a `with` record, so it
    // proves nothing temporary there (ENG-30, sol r10).
    let temp_var = |var: &str| {
        if r.names_opaque {
            return false;
        }
        let key = var.trim_matches('"').fold_identifier();
        r.record_variables.iter().any(|rv| {
            rv.name.trim_matches('"').fold_identifier() == key && is_known_temp_var(rv, r)
        })
    };
    let mut out: Vec<&PAnchor> = r
        .field_accesses
        .iter()
        .filter(|fa| {
            matches!(
                fa.access,
                FieldAccessKind::Write | FieldAccessKind::ReadWrite
            ) && !temp_var(&fa.record_variable_name)
        })
        .map(|fa| &fa.source_anchor)
        .collect();
    out.extend(
        r.record_operations
            .iter()
            // ENG-479: the one class table's writes, and `Validate` (it assigns
            // a field). A Record Link write happens whatever the receiver's
            // temporary state (`record_ops::link_write_ignores_temp`).
            .filter(|op| {
                (crate::engine::l5::op_classification::is_db_write(&op.op) || op.op == "Validate")
                    && !is_known_temp(op, r)
                    && (crate::record_ops::link_write_ignores_temp(&op.op)
                        // ENG-759: the variable's mark speaks of what follows the guard.
                        || r.in_entry_guard(&op.record_variable_name, &op.source_anchor)
                        || !temp_var(&op.record_variable_name))
            })
            .map(|op| &op.source_anchor),
    );
    out
}

fn inh_key(i: &Inh) -> ((&str, u32, u32), &str, usize) {
    let a = &i.rule.anchor;
    (
        (a.source_unit_id.as_str(), a.start_line, a.start_column),
        i.rule.id.as_str(),
        i.via.len(),
    )
}

/// By the write a trigger rule protects (plain rules first), then the
/// check's anchor.
fn sort_inh(v: &mut [Inh]) {
    v.sort_by(|a, b| {
        let ta = a.trigger.as_ref().map(|t| pos_start(&t.anchor));
        let tb = b.trigger.as_ref().map(|t| pos_start(&t.anchor));
        ta.cmp(&tb)
            .then(inh_key(a).cmp(&inh_key(b)))
            .then(a.rule.when_texts.cmp(&b.rule.when_texts))
    });
}
