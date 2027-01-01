//! G34: where the table a RecordRef (or a record in a Variant) holds comes
//! from, so a guard on `R.Number` can be read against the root's own record.
//!
//! Example: a routine puts a Vendor Ledger Entry in a RecordRef, hands it to a
//! print handler that keeps it in a codeunit global, and prints through that
//! handler. The print path copies the global (with `Duplicate()`) and passes
//! the copy down to a routine that leaves at once when the RecordRef holds no
//! Sales Header, and otherwise runs `Sales-Calc. Discount`. That codeunit
//! cannot run from there, but `prove … writes-table:Vendor` answered `yes`
//! through it.
//!
//! Each routine gets a flow-insensitive summary: for each of its RecordRef and
//! Variant variables, the [`Atom`]s it may hold anywhere in the routine (its
//! value on entry for a parameter, `Unset` for a local, a table bound by
//! `GetTable` of a record, another variable's atoms by `:=` or `Duplicate()`,
//! or `Top` for anything the summary cannot follow), and for the object's
//! globals the atoms the routine may assign. A variable passed to a resolved
//! call takes on what the callee may leave in that parameter (its own
//! summary, read across the call); an event publisher answers for its loaded
//! subscribers, and an interface call for its loaded implementers. An
//! unresolved or dynamic call, an `Open`, a `Copy` or an unknown value is
//! `Top`, so a summary over-approximates every value the variable can hold.
//!
//! The loaded worlds are the ones `prove` already answers in: a cone follows
//! only loaded subscribers (its `no` carries `loaded-subscribers`), and an
//! interface call in the cone is an `open-world-dispatch` blocker unless the
//! interface is provably closed (or `--closed-world` waives it). A summary
//! reads only calls of routines the cone reaches, so a value an unloaded
//! implementer could give never decides an answer the cone's own blockers
//! leave open.
//!
//! A codeunit global is read through the INSTANCE it lives on: a codeunit a
//! routine declares as a local (not `SingleInstance`, never passed on or
//! assigned) is fresh for each call of that routine, so its globals hold only
//! `Unset` or what the calls made on it assign
//! ([`RecRefFlow::instance_globals`]). A self-call carries the caller's
//! instance along.
//!
//! [`LiteralReach`](crate::engine::l5::literal_reach::LiteralReach) evaluates
//! the atoms under the parameter tables and globals one search state knows.

use crate::engine::l4::summary_runner::event_publisher_param;
use crate::engine::l5::snapshot::SnapshotGraphEdge;
use crate::program::body::features::{
    NAMESPACE_END, PCFNNode, PCallSite, PCallee, PlatformBinding, TableCase, namespaced_key,
};
use crate::program::model::calls::CallTarget;
use crate::program::model::recref_alias::{BindSite, RecRefBind, bind_sites};
use crate::program::model::workspace::ModelParameter;
use crate::program::model::workspace::{Model, ModelRoutine, table_by_id_preferring_real};
use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

/// A lock that a panicked holder does not poison: every map behind one is a
/// pure memo, whole after each insert.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// One value a RecordRef or Variant may hold, in one routine's terms.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Atom {
    /// A table, by its folded logical name.
    Table(Arc<str>),
    /// No table (a RecordRef never opened, `Number` 0; an empty Variant).
    Unset,
    /// What parameter `i` held on entry.
    Param(u32),
    /// What the routine's own instance holds in this global (folded name).
    Global(Arc<str>),
    /// Anything.
    Top,
}

pub(crate) type Atoms = BTreeSet<Atom>;

/// A known set of tables, folded and sorted; `""` is [`Atom::Unset`].
pub(crate) type TSet = Arc<[Arc<str>]>;

/// Per routine (flow index), the parameters a search state carries.
pub(crate) type RelevantParams = HashMap<usize, BTreeSet<u32>>;
/// Per object, the globals a search state carries.
pub(crate) type RelevantGlobals<'a> = HashMap<&'a str, BTreeSet<Arc<str>>>;

/// Where a variable is rebound in place: (position, what it is bound to).
type InPlace = HashMap<String, Vec<((u32, u32), Part)>>;

/// The most rounds the summaries are iterated; past it nothing is tracked.
const MAX_ROUNDS: usize = 64;

/// A name's fold, for a LOGICAL name (a declaration, a parameter, an assignment side, a method or
/// table name) or a text that names no variable. Raw source text naming a variable goes through
/// [`text_key`] (ENG-176): only the scope can tell `this.G` (the global) from `"this.G"` (a
/// local) or from a local hiding `G`.
fn lc(s: &str) -> String {
    crate::program::model::recref_alias::strip_parens(s)
        .trim_matches('"')
        .fold_identifier()
}

fn is_tracked_type(t: &str) -> bool {
    let t = t.trim();
    t.eq_fold_identifier("recordref") || t.eq_fold_identifier("variant")
}

fn is_publisher(r: &ModelRoutine) -> bool {
    use crate::program::attributes::has_attribute;
    ["IntegrationEvent", "BusinessEvent", "InternalEvent"]
        .iter()
        .any(|a| has_attribute(&r.attributes_parsed, a))
}

fn top() -> Atoms {
    Atoms::from([Atom::Top])
}

/// Adds atoms; `Top` does not absorb the others, so what a value depends on
/// (its parameters and globals) stays readable for [`RecRefFlow::relevance`].
fn add(into: &mut Atoms, from: impl IntoIterator<Item = Atom>) -> bool {
    let before = into.len();
    into.extend(from);
    into.len() != before
}

/// G35: a condition a fact runs under: the RecordRef variable, whether its
/// table must be IN the tables (else NOT in them), the folded tables.
type Cond = (String, bool, Arc<[String]>);

/// A source region `[from, to)` whose code runs only under a condition.
type CondRegion = ((u32, u32), (u32, u32), Cond);

/// A fact: the variable, what it may take on, and where it sits.
type FixedFact = (String, Part, Option<(u32, u32)>);

/// A value under known inputs: the tables, or `None` for anything.
pub(crate) type Val = Option<TSet>;

fn union_val(a: &Val, b: &Val) -> Val {
    match (a, b) {
        (Some(x), Some(y)) => {
            let s: BTreeSet<Arc<str>> = x.iter().chain(y.iter()).cloned().collect();
            Some(s.into_iter().collect())
        }
        _ => None,
    }
}

fn empty_val() -> Val {
    Some(Arc::from([]))
}

/// A tracked variable of one routine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarKind {
    Param(u32),
    Local,
    Global,
}

/// One part of a binding's value.
#[derive(Debug, Clone)]
enum Part {
    /// What the named variable (or record) holds.
    Copy(String),
    Atoms(Atoms),
}

/// One routine's binding facts: a variable may take on the union of parts.
#[derive(Debug, Default)]
struct Facts {
    tracked: HashMap<String, VarKind>,
    /// Facts that do not depend on other routines, with where they sit.
    fixed: Vec<FixedFact>,
    /// (call site index, argument position, variable): the variable passed there.
    passed: Vec<(usize, usize, String)>,
    /// ENG-159: per `passed` fact, the other tracked members of its variable's alias class: a
    /// callee's rebinding moves the one handle they share, so each takes the write-back too
    /// (computed once per call and argument, not once per member).
    passed_members: Vec<Vec<String>>,
    /// G35: the conditions each fact runs under (parallel to `fixed`/`passed`).
    fixed_conds: Vec<Vec<Cond>>,
    passed_conds: Vec<Vec<Cond>>,
    /// ENG-1056: the calls (their indices) that run only under such a condition, and theirs.
    checked_calls: HashMap<usize, Vec<Cond>>,
    /// Variables an alias rebinding reaches (a by-value Variant parameter in
    /// it may hand a changed RecordRef back).
    alias_shared: HashSet<String>,
    /// The routine is opaque to names ([`crate::program::body::features::names_opaque`]: a
    /// `with`, or a body with no tree): a name in it may be a `with` receiver's field, so every
    /// variable may hold anything, no argument is read by name ([`RecRefFlow::atoms_of`],
    /// [`RecRefFlow::val_of_text`]) and no exit guard is taken (sol on ENG-30).
    opaque: bool,
    /// ENG-159: the start positions two or more call sites or record operations share (a chained
    /// call), computed once per routine for [`arg_reach`].
    shared_starts: HashSet<(u32, u32)>,
    /// ENG-176: each raw source text of the routine that names a variable (a receiver, an
    /// argument, an assignment side), resolved once by its scope ([`HolderScope`]) to the tracked
    /// name it denotes: `this.G` is the global `G`, `"this.G"` the local of that name, and a
    /// global a local hides, or an element `X[1]`, is `""` (no tracked name). A text that names no
    /// variable is absent ([`text_key`] folds it).
    ///
    /// [`HolderScope`]: crate::program::model::recref_alias::HolderScope
    text_names: HashMap<String, String>,
    /// ENG-176 (sol): assignments to a global a local of the routine hides (`this.G := R` with a
    /// local `G`), by the global's folded name: the routine tracks no such name, but the write
    /// is one of the object's global writes ([`Summary::global_writes`]).
    hidden_global_writes: Vec<(String, Part)>,
}

/// ENG-176: the tracked name raw source text `raw` of a routine denotes ([`Facts::text_names`]),
/// else its fold (a text that names no variable).
fn text_key(f: &Facts, raw: &str) -> String {
    f.text_names.get(raw).cloned().unwrap_or_else(|| lc(raw))
}

/// ENG-176: [`Facts::text_names`] for routine `r`: every raw text it holds that names a variable.
fn text_names_of(r: &ModelRoutine) -> HashMap<String, String> {
    use crate::program::model::recref_alias::HolderScope;
    let scope = HolderScope::of(r);
    let mut out = HashMap::new();
    let mut add = |raw: &str| {
        if out.contains_key(raw) {
            return;
        }
        if let Some(h) = scope.text(raw) {
            let n = &scope.variable(h.key).name;
            // A whole variable whose name resolves back to it; else no tracked name.
            let name = if !h.indexed && scope.logical(n) == Some(h.key) {
                n.clone()
            } else {
                String::new()
            };
            out.insert(raw.to_string(), name);
        }
    };
    for cs in &r.call_sites {
        for a in &cs.argument_texts {
            add(a);
        }
        if let PCallee::Member { receiver, .. } = &cs.callee {
            add(receiver);
        }
    }
    for op in &r.record_operations {
        add(&op.record_variable_name);
    }
    for site in crate::program::model::recref_alias::bind_sites(r) {
        add(site.receiver);
        for a in site.args {
            add(a);
        }
    }
    for a in &r.var_assignments {
        add(&a.lhs_text);
        if let Some(w) = &a.rhs_text {
            add(w);
        }
    }
    out
}

/// Per routine: the atoms of each tracked own variable, and of each global it
/// assigns.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Summary {
    vars: HashMap<String, Atoms>,
    global_writes: HashMap<String, Atoms>,
    /// ENG-159 Part A: in a positional routine, each binding of a tracked parameter or local
    /// with where it sits and what it binds, so a read at a point (an argument) takes only the
    /// bindings before it ([`RecRefFlow::arg_atoms`]). Empty otherwise.
    timeline: SummaryTimeline,
}

/// ENG-159 Part A: a variable, where it is bound (none: from entry) and to what.
type Bound<T> = (String, Option<(u32, u32)>, T);
/// ENG-159 Part A: [`Summary::timeline`]'s rows.
type SummaryTimeline = Vec<Bound<Atoms>>;
/// ENG-159 Part A: the evaluator's [`Summary::timeline`] under inputs.
type Timeline = Vec<Bound<Val>>;
/// An evaluation's answer: each variable's value, with its timeline; `None` when it does not
/// settle.
type EvalAnswer = Option<(HashMap<String, Val>, Timeline)>;

/// The value flow over one model, read by one request's searches. What the solve found is shared
/// ([`FlowCore`]); the evaluations a read asks for are its own.
pub(crate) struct RecRefFlow<'a> {
    routines: &'a [ModelRoutine],
    core: Arc<FlowCore>,
    /// ENG-18: each top-level evaluation's answer, by its key. An answer is
    /// computed from a fresh [`EvalState`] (its own budget, depth and memo), so
    /// it is the key's alone: what else the read asked before cannot change it.
    /// TLS-22: shared by the literal pass's workers, never locked while
    /// evaluating; two workers may evaluate one key, and get the same answer.
    results: Mutex<HashMap<EvalKey, EvalAnswer>>,
    /// Tests: runs after a `results` miss, the lock released, before the
    /// evaluation (TLS-22 forces two workers to miss one key).
    #[cfg(test)]
    evaluate_hook: Mutex<Option<EvaluateHook>>,
}

impl std::ops::Deref for RecRefFlow<'_> {
    type Target = FlowCore;
    fn deref(&self) -> &FlowCore {
        &self.core
    }
}

/// What a flow reads of the model's calls and objects, the same for both flows of a model.
pub(crate) struct FlowSites {
    by_stable: HashMap<Box<str>, usize>,
    /// Call site id -> the routines it resolves to.
    targets: HashMap<Box<str>, Vec<usize>>,
    /// Call sites that may run code no summary describes (interface dispatch,
    /// a dynamic or unresolved target), and platform builtins.
    open_sites: HashSet<Box<str>>,
    builtin_sites: HashSet<Box<str>>,
    /// Publisher -> its loaded subscribers.
    subscribers: HashMap<usize, Vec<usize>>,
    table_names: HashMap<Box<str>, Arc<str>>,
    numbers: TableNumbers,
    /// Object id -> `SingleInstance`.
    single_instance: HashMap<Box<str>, bool>,
    /// Objects whose instance escapes (`this`/`CurrCodeunit` passed on).
    self_escapes: HashSet<Box<str>>,
    /// Per object: the tracked globals some routine rebinds in place.
    in_place: HashMap<Box<str>, HashSet<String>>,
    /// ENG-160: the tables whose `RecordId` is the record's own ID.
    own_id_tables: HashSet<Box<str>>,
    /// ENG-159 (sol): the record built-ins some table declares as a procedure.
    shadowed: crate::program::model::recref_alias::ShadowedBuiltins,
}

/// One solved flow: a function of the model and of the tree's whole edge list, never of the root
/// asked for. It owns all it holds, so a revision keeps it ([`FlowSlot`]).
pub(crate) struct FlowCore {
    sites: Arc<FlowSites>,
    facts: Vec<Facts>,
    summaries: Vec<Summary>,
    /// Per object: the globals' writes over each routine's self-call closure,
    /// in that routine's terms (`closure_writes`).
    closure: HashMap<Box<str>, HashMap<usize, HashMap<String, Atoms>>>,
    /// ENG-1056: the routines whose `closure` holds a fill behind a check of a held table.
    checked_fills: HashSet<usize>,
    converged: bool,
    /// G35: per routine, whether it is evaluated under its inputs.
    sensitive: Vec<bool>,
    /// ENG-159: which holders may be kept elsewhere (the constructor's input).
    kept: KeptElsewhere,
    /// ENG-1056: a holder keeps only the tables something names; a place that may leave anything
    /// in it adds none. "Anything" (`None`) is then only what the root itself is given. Read by
    /// the search for a route that rests on no lost table ([`RecRefFlow::known_only`]).
    known_only: bool,
}

impl std::ops::Deref for FlowCore {
    type Target = FlowSites;
    fn deref(&self) -> &FlowSites {
        &self.sites
    }
}

/// ENG-1056: the solved flows of one tree base, each built by the first read that needs it and
/// shared by every tree over that base. A refresh derives a new base, so it drops them. Building
/// one runs no parallel code, so a worker that waits for another's build cannot block it.
#[derive(Default)]
pub struct FlowSlot {
    /// The rows the flows index into (address and count): a tree read with another model's rows
    /// takes nothing from here.
    of: std::sync::OnceLock<(usize, usize)>,
    all: std::sync::OnceLock<Arc<FlowCore>>,
    known: std::sync::OnceLock<Arc<FlowCore>>,
}

impl std::fmt::Debug for FlowSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowSlot")
            .field("all", &self.all.get().is_some())
            .field("known", &self.known.get().is_some())
            .finish()
    }
}

impl FlowSlot {
    fn holds(&self, routines: &[ModelRoutine]) -> bool {
        let this = (routines.as_ptr() as usize, routines.len());
        *self.of.get_or_init(|| this) == this
    }

    /// Tests: which flows are kept: over every table, and over known tables only.
    #[cfg(test)]
    pub(crate) fn kept_flows(&self) -> (bool, bool) {
        (self.all.get().is_some(), self.known.get().is_some())
    }
}

/// Tests: a hook [`RecRefFlow::evaluate`] runs after a `results` miss, given
/// the missed key's hash.
#[cfg(test)]
pub(crate) type EvaluateHook = Arc<dyn Fn(u64) + Send + Sync>;

#[cfg(test)]
thread_local! {
    /// Tests (ENG-695): this thread's reads of an in-progress evaluation (a cycle).
    static CYCLE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Tests (ENG-695): this thread's nested evaluations (each takes one unit of the budget).
    static EVALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Tests (ENG-695): passes after which no routine value grew but a call's argument read was
    /// stale (the late-growth shape).
    static STALE_PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Tests (ENG-683 C): nested calls answered by a clean key's finished value.
    static REUSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Tests (ENG-683 C): evaluations run again without reuse (the fallback).
    static FALLBACKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Tests (ENG-683 C): rounds run by top-level evaluations.
    static ROUNDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Tests (ENG-683 C): the budget each top-level evaluation starts with, when set.
    static TEST_BUDGET: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The budget a top-level evaluation starts with: [`EVAL_BUDGET`], or a test's own.
fn eval_budget() -> usize {
    #[cfg(test)]
    if let Some(b) = TEST_BUDGET.with(std::cell::Cell::get) {
        return b;
    }
    EVAL_BUDGET
}

/// One evaluation's key: the routine, its tracked parameters' input tables,
/// its instance's globals.
type EvalKey = (usize, Vec<(u32, Val)>, Vec<(Arc<str>, Val)>);

/// G35: memoized evaluations of sensitive routines under concrete inputs
/// (a least fixpoint, by chaotic iteration over recursive calls).
#[derive(Default)]
struct EvalState {
    memo: HashMap<EvalKey, HashMap<String, Val>>,
    /// ENG-159 Part A: each evaluated key's latest [`Timeline`].
    timelines: HashMap<EvalKey, Timeline>,
    /// ENG-695: each positional key's latest per-fact values (`fixed`, `passed`), the start of its
    /// next evaluation.
    fact_memo: HashMap<EvalKey, (Vec<Val>, Vec<Val>)>,
    /// ENG-695: depth or budget cuts so far (a cut evaluation keeps no `fact_memo` entry).
    cuts: u64,
    in_progress: HashSet<EvalKey>,
    /// An in-progress value was read, or a memo value grew, this iteration.
    read_partial: bool,
    grew: bool,
    /// Evaluations left before everything is `None` (anything).
    budget: usize,
    /// ENG-683 C: reuse a clean key's finished value instead of evaluating it again
    /// ([`RecRefFlow::eval_routine`]). Off in the fallback run ([`RecRefFlow::evaluate`]).
    reuse: bool,
    /// ENG-683 C: reads of an in-progress value so far (a key whose evaluation saw this move read
    /// a value a later round may grow, so it is not clean).
    partial_reads: u64,
    /// ENG-683 C: keys whose last evaluation in this round finished with no in-progress read
    /// below it. Emptied at the start of every round.
    clean: HashSet<EvalKey>,
}

/// Evaluations one top-level evaluation ([`RecRefFlow::evaluate`]) may run.
const EVAL_BUDGET: usize = 200_000;
/// The deepest chain of calls one evaluation follows.
const EVAL_DEPTH: usize = 48;

/// Which RecordRefs and Variants may share a record with code the routine cannot see, so a place
/// that may run user code may rebind them (the sound rule, ENG-159; BC 28.4: `A := R` shares one
/// handle, `GetTable` through either rebinds both).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeptElsewhere {
    /// Every parameter, global, call result, and holder already passed to a call that may keep
    /// it (`recref_alias::AliasClasses`' retainable holders): production, until escape facts
    /// (ENG-161) say which are kept.
    AnyExternal,
    /// None: the caller states that no code keeps a record of the program's RecordRefs (a test
    /// fixture with no store; what escape facts prove for such a program). Production builds it
    /// once ENG-161's escape facts prove it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "stated by tests until ENG-161's escape facts compute it"
        )
    )]
    Nothing,
}

impl<'a> RecRefFlow<'a> {
    /// `kept`: which RecordRefs and Variants code the routine cannot see may hold a record of
    /// (ENG-159). Production passes [`KeptElsewhere::AnyExternal`] (the sound rule); ENG-161's
    /// escape facts will compute it. `builtin`: every caller's builtin call sites
    /// ([`crate::engine::l5::snapshot::CapabilitySnapshot::builtin_callsites`]; ENG-464:
    /// `model.calls` holds the workspace callers' only).
    pub(crate) fn new(
        model: &'a Model,
        edges: &'a [SnapshotGraphEdge],
        builtin: impl IntoIterator<Item = &'a str>,
        kept: KeptElsewhere,
    ) -> Self {
        let sites = Arc::new(FlowSites::of(model, edges, builtin));
        Self::solved(&model.workspace.routines, sites, kept, false)
    }

    /// [`Self::new`] over `tree`, kept in its [`FlowSlot`] when it is production's.
    pub(crate) fn of_tree(
        tree: &'a crate::engine::l5::snapshot::CapabilitySnapshot,
        model: &'a Model,
        kept: KeptElsewhere,
    ) -> Self {
        let build = || Self::new(model, &tree.typed_edges, tree.builtin_callsites(), kept);
        let routines = model.workspace.routines.as_slice();
        if kept != KeptElsewhere::AnyExternal || !tree.flows.holds(routines) {
            return build();
        }
        let core = tree.flows.all.get_or_init(|| build().core);
        Self::over(routines, Arc::clone(core))
    }

    /// ENG-1056: `self`, a flow of `tree`, over known tables only (`known_only`).
    pub(crate) fn known_only(
        &self,
        tree: &'a crate::engine::l5::snapshot::CapabilitySnapshot,
    ) -> Self {
        let build = || Self::solved(self.routines, Arc::clone(&self.sites), self.kept, true);
        if self.kept != KeptElsewhere::AnyExternal || !tree.flows.holds(self.routines) {
            return build();
        }
        let core = tree.flows.known.get_or_init(|| build().core);
        Self::over(self.routines, Arc::clone(core))
    }

    fn over(routines: &'a [ModelRoutine], core: Arc<FlowCore>) -> Self {
        RecRefFlow {
            routines,
            core,
            results: Mutex::new(HashMap::new()),
            #[cfg(test)]
            evaluate_hook: Mutex::new(None),
        }
    }

    /// The solved part, while [`Self::solved`] still builds it (nobody shares it yet).
    fn building(&mut self) -> &mut FlowCore {
        Arc::get_mut(&mut self.core).expect("a flow is shared only once it is solved")
    }

    fn solved(
        routines: &'a [ModelRoutine],
        sites: Arc<FlowSites>,
        kept: KeptElsewhere,
        known_only: bool,
    ) -> Self {
        let none = HashSet::new();
        let mut facts: Vec<Facts> = routines
            .iter()
            .map(|r| {
                facts_of(
                    r,
                    sites.in_place.get(r.object_id.as_str()).unwrap_or(&none),
                    &sites.own_id_tables,
                    kept,
                    known_only,
                    &sites.shadowed,
                )
            })
            .collect();
        if known_only {
            for f in &mut facts {
                let fixed = f.fixed.iter_mut().map(|(_, p, _)| p);
                for part in fixed.chain(f.hidden_global_writes.iter_mut().map(|(_, p)| p)) {
                    if let Part::Atoms(a) = part {
                        a.remove(&Atom::Top);
                    }
                }
            }
        }
        let core = FlowCore {
            sites,
            summaries: facts.iter().map(initial_summary).collect(),
            facts,
            closure: HashMap::new(),
            checked_fills: HashSet::new(),
            converged: false,
            sensitive: Vec::new(),
            kept,
            known_only,
        };
        let mut flow = Self::over(routines, Arc::new(core));
        flow.solve_alias_reach();
        flow.solve();
        if flow.converged {
            flow.solve_closures();
            flow.solve_sensitive();
            if known_only {
                flow.solve_checked_fills();
            }
        }
        flow
    }

    /// What a holder takes on where anything may be left in it: `Top`, or nothing more when only
    /// known tables count ([`Self::known_only`]).
    fn anything(&self) -> Atoms {
        if self.known_only { Atoms::new() } else { top() }
    }

    /// [`Self::anything`] as a value.
    fn anything_val(&self) -> Val {
        self.known_only.then(|| Arc::from([]))
    }
}

impl FlowSites {
    fn of<'a>(
        model: &'a Model,
        edges: &'a [SnapshotGraphEdge],
        builtin: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let routines = model.workspace.routines.as_slice();
        // A call targets EVERY row of its routine (a routine declared in two `#if` arms is two
        // rows with one id): one row's summary would miss what only the other arm does to a
        // passed RecordRef or Variant (sol, ENG-135).
        let mut rows_by_id: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut rows_by_stable: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_stable = HashMap::new();
        for (i, r) in routines.iter().enumerate() {
            rows_by_id.entry(r.id.as_str()).or_default().push(i);
            rows_by_stable
                .entry(r.stable_routine_id.as_str())
                .or_default()
                .push(i);
            let first = by_stable.entry(Box::from(r.stable_routine_id.as_str()));
            first.or_insert(i);
        }
        // A call's targets: the model's resolved calls (workspace callers) and
        // the snapshot graph's call edges (dependency callers too).
        // A site with interface dispatch, or a dynamic or unresolved target, may
        // run code no summary describes; a platform builtin keeps its arguments.
        let mut targets: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut open_sites: HashSet<&str> = HashSet::new();
        let mut builtin_sites: HashSet<&str> = HashSet::new();
        let mut push = |cs: &'a str, t: usize| {
            let v = targets.entry(cs).or_default();
            if !v.contains(&t) {
                v.push(t);
            }
        };
        for e in model.calls.kept_edges() {
            use crate::program::model::taxonomy::DispatchKind;
            match e.dispatch_kind {
                DispatchKind::Dynamic | DispatchKind::Unresolved => {
                    open_sites.insert(e.callsite_id.as_str());
                    continue;
                }
                DispatchKind::Builtin => {
                    builtin_sites.insert(e.callsite_id.as_str());
                    continue;
                }
                // ENG-691: a builtin's platform-event subscriber (keyed by the builtin's call
                // site) and a test's handler take none of the call's arguments: no target.
                DispatchKind::PlatformEvent | DispatchKind::TestHandler => continue,
                _ => {}
            }
            let rows = match &e.target {
                CallTarget::One(to) => rows_by_id.get(to.as_str()),
                // An open site (below).
                CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
            };
            match rows {
                Some(rows) => {
                    for &t in rows {
                        push(e.callsite_id.as_str(), t);
                    }
                }
                None => {
                    open_sites.insert(e.callsite_id.as_str());
                }
            }
        }
        for e in edges {
            let (cs, to) = match e {
                SnapshotGraphEdge::DirectCall {
                    callsite_id, to, ..
                }
                | SnapshotGraphEdge::VariableTypedCall {
                    callsite_id, to, ..
                }
                | SnapshotGraphEdge::InterfaceDispatch {
                    callsite_id, to, ..
                }
                | SnapshotGraphEdge::ObjectRunResolved {
                    callsite_id, to, ..
                } => (callsite_id, to),
                SnapshotGraphEdge::ObjectRunUnresolved { callsite_id, .. } => {
                    open_sites.insert(callsite_id.as_str());
                    continue;
                }
                _ => continue,
            };
            match rows_by_stable.get(to.as_str()) {
                Some(rows) => {
                    for &t in rows {
                        push(cs.as_str(), t);
                    }
                }
                None => {
                    open_sites.insert(cs.as_str());
                }
            }
        }
        // ENG-464: a platform method in dependency code keeps its arguments too.
        builtin_sites.extend(builtin);
        // B6: a report save/print or query save is an object run now (its
        // triggers, or no target for a dynamic id), but it is still the
        // platform method it was: it cannot rebind a RecordRef or Variant
        // passed to it (`Report.SaveAs(Id, …, RecRef)`), as a builtin.
        for r in routines {
            for cs in &r.call_sites {
                if is_platform_run_site(cs) {
                    let id = cs.id.as_str();
                    targets.remove(id);
                    open_sites.remove(id);
                    builtin_sites.insert(id);
                }
            }
        }
        let mut subscribers: HashMap<usize, Vec<usize>> = HashMap::new();
        for e in edges {
            if let SnapshotGraphEdge::EventDispatch { from, to, .. } = e
                && let (Some(ps), Some(ss)) = (
                    rows_by_stable.get(from.as_str()),
                    rows_by_stable.get(to.as_str()),
                )
            {
                for &p in ps {
                    let v = subscribers.entry(p).or_default();
                    for &s in ss {
                        if !v.contains(&s) {
                            v.push(s);
                        }
                    }
                }
            }
        }
        // ENG-1318: an extension's row may have the number, so the id, of a table.
        let table_names = table_by_id_preferring_real(&model.workspace.tables)
            .into_iter()
            .map(|(id, t)| (id.into(), Arc::from(t.name.fold_identifier())))
            .collect();
        let single_instance = model
            .workspace
            .objects
            .iter()
            .map(|o| (o.id.as_str().into(), o.single_instance == Some(true)))
            .collect();
        let mut in_place: HashMap<Box<str>, HashSet<String>> = HashMap::new();
        for r in routines {
            // ENG-176: the receiver by the routine's scope: `this.G.GetTable(…)` rebinds the global
            // `G` even when a local hides it, and the bare `G` then names the local.
            let scope = crate::program::model::recref_alias::HolderScope::of(r);
            for site in bind_sites(r) {
                if let Some(h) = scope.text(site.receiver)
                    && let crate::program::model::recref_alias::HolderKey::Global(_) = h.key
                    && !h.indexed
                {
                    let v = scope.variable(h.key);
                    if is_tracked_type(&v.declared_type) {
                        in_place
                            .entry(r.object_id.as_str().into())
                            .or_default()
                            .insert(v.name.clone());
                    }
                }
            }
        }
        let shadowed = crate::program::model::recref_alias::ShadowedBuiltins::of(routines);
        // ENG-160 (Fable): the resolved tables (their loaded extensions' fields merged in) with no
        // field named `RecordId`, and no procedure of that name in the table or a loaded
        // extension of it (alc binds `X.RecordId()` to the procedure, with warning AL0524): on a
        // record of one, `X.RecordId` is the record's own ID. An extension whose target is not
        // known turns the record path off (no table counts).
        let mut proc_tables: HashSet<String> = HashSet::new();
        let mut proc_target_unknown = false;
        for r in routines
            .iter()
            .filter(|r| r.name.eq_fold_identifier("recordid"))
        {
            let Some(o) = model.workspace.objects.iter().find(|o| o.id == r.object_id) else {
                continue;
            };
            match o.object_type.fold_identifier().as_str() {
                "table" => {
                    proc_tables.insert(o.name.fold_identifier());
                }
                "tableextension" => match &o.extends_target_name {
                    Some(t) => {
                        proc_tables.insert(t.trim().trim_matches('"').fold_identifier());
                    }
                    None => proc_target_unknown = true,
                },
                _ => {}
            }
        }
        // ENG-1201: nor one that adds the field, whose fields were merged into no table.
        proc_target_unknown |= (model.workspace.tables.iter())
            .filter(|t| t.is_extension_stub && t.extends_table_id.is_none())
            .flat_map(|t| &t.fields)
            .any(|f| f.name.eq_fold_identifier("recordid"));
        let own_id_tables = model
            .workspace
            .tables
            .iter()
            .filter(|t| {
                !proc_target_unknown
                    && !t.is_extension_stub
                    && !proc_tables.contains(&t.name.fold_identifier())
                    && !t
                        .fields
                        .iter()
                        .any(|f| f.name.eq_fold_identifier("recordid"))
            })
            .map(|t| t.id.as_str().into())
            .collect();
        let passes_itself = |r: &&ModelRoutine| {
            let mut arguments = r.call_sites.iter().flat_map(|cs| &cs.argument_texts);
            arguments.any(|a| matches!(lc(a).as_str(), "this" | "currcodeunit"))
        };
        let escaping = routines.iter().filter(passes_itself);
        let owned = |ids: HashSet<&str>| ids.into_iter().map(Box::from).collect();
        FlowSites {
            by_stable,
            targets: targets.into_iter().map(|(k, v)| (k.into(), v)).collect(),
            open_sites: owned(open_sites),
            builtin_sites: owned(builtin_sites),
            subscribers,
            table_names,
            numbers: TableNumbers::of(model),
            single_instance,
            self_escapes: escaping.map(|r| r.object_id.as_str().into()).collect(),
            in_place,
            own_id_tables,
            shadowed,
        }
    }
}

impl<'a> RecRefFlow<'a> {
    /// G35: a variable reaches an alias rebinding when its routine rebinds an
    /// alias of it, or passes it on to a call that may (an open or unresolved
    /// call, or a parameter that reaches one). Only such a by-value Variant
    /// parameter can hand a changed RecordRef back ([`keeps_by_value`]).
    fn solve_alias_reach(&mut self) {
        loop {
            let mut grown: Vec<(usize, String)> = Vec::new();
            for (i, f) in self.facts.iter().enumerate() {
                let r = &self.routines[i];
                for (ci, k, v) in &f.passed {
                    if f.alias_shared.contains(v) {
                        continue;
                    }
                    let cs = &r.call_sites[*ci];
                    let reaches = if self.open_sites.contains(cs.id.as_str()) {
                        true
                    } else if let Some(ts) = self.targets.get(cs.id.as_str()) {
                        ts.iter().any(|&t| {
                            let callees: Vec<(usize, Option<&ModelParameter>)> =
                                if is_publisher(&self.routines[t]) {
                                    let name = self.routines[t]
                                        .parameters
                                        .iter()
                                        .find(|p| p.index == *k as u32)
                                        .map(|p| lc(&p.name));
                                    self.subscribers
                                        .get(&t)
                                        .into_iter()
                                        .flatten()
                                        .map(|&s| {
                                            (
                                                s,
                                                self.routines[s].parameters.iter().find(|p| {
                                                    name.as_deref() == Some(lc(&p.name).as_str())
                                                }),
                                            )
                                        })
                                        .collect()
                                } else {
                                    vec![(
                                        t,
                                        self.routines[t]
                                            .parameters
                                            .iter()
                                            .find(|p| p.index == *k as u32),
                                    )]
                                };
                            callees.into_iter().any(|(c, p)| match p {
                                Some(p) => self.facts[c].alias_shared.contains(&lc(&p.name)),
                                None => !is_publisher(&self.routines[t]),
                            })
                        })
                    } else {
                        writes_arguments(cs)
                            || !(self.builtin_sites.contains(cs.id.as_str())
                                || keeps_unresolved(r, cs))
                    };
                    if reaches {
                        grown.push((i, v.clone()));
                    }
                }
            }
            if grown.is_empty() {
                return;
            }
            for (i, v) in grown {
                self.building().facts[i].alias_shared.insert(v);
            }
        }
    }

    /// G35: a routine is SENSITIVE when one of its facts runs under a
    /// condition, or a call it passes a tracked variable to reaches one: its
    /// values then depend on the inputs beyond what a summary keeps, and
    /// [`Self::arg_tables`] evaluates it under them.
    fn solve_sensitive(&mut self) {
        let n = self.routines.len();
        let mut s: Vec<bool> = self
            .facts
            .iter()
            .map(|f| {
                f.fixed_conds.iter().any(|c| !c.is_empty())
                    || f.passed_conds.iter().any(|c| !c.is_empty())
            })
            .collect();
        loop {
            let mut changed = false;
            for i in 0..n {
                if s[i] {
                    continue;
                }
                let r = &self.routines[i];
                let hit = self.facts[i].passed.iter().any(|(ci, _, _)| {
                    self.targets
                        .get(r.call_sites[*ci].id.as_str())
                        .into_iter()
                        .flatten()
                        .any(|&t| {
                            s[t] || self
                                .subscribers
                                .get(&t)
                                .into_iter()
                                .flatten()
                                .any(|&x| s[x])
                        })
                });
                if hit {
                    s[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        self.building().sensitive = s;
    }

    /// The routines whose closure ignores a check a fill of a global sits behind: their own, one
    /// around a self-call, or one in a routine they call on the same instance.
    fn solve_checked_fills(&mut self) {
        let own = |&i: &usize| self.sensitive[i] || self.fills_behind_a_check(i);
        let members = || self.closure.values().flat_map(HashMap::keys).copied();
        let mut out: HashSet<usize> = members().filter(own).collect();
        loop {
            let before = out.len();
            for i in members() {
                let calls = &self.routines[i].call_sites;
                let targets = calls.iter().filter(|cs| on_self(cs));
                let mut targets = targets
                    .filter_map(|cs| self.targets.get(cs.id.as_str()))
                    .flatten();
                if targets.any(|t| out.contains(t)) {
                    out.insert(i);
                }
            }
            if out.len() == before {
                break;
            }
        }
        self.building().checked_fills = out;
    }

    /// Whether `i` calls, behind a check of a held table, a routine that fills a global.
    fn fills_behind_a_check(&self, i: usize) -> bool {
        let fills = |&t: &usize| {
            let object = self.closure.get(self.routines[t].object_id.as_str());
            let written = object.and_then(|c| c.get(&t)).into_iter();
            let mut atoms = written.flat_map(HashMap::values).flatten();
            atoms.any(|a| !matches!(a, Atom::Top | Atom::Unset))
        };
        self.facts[i].checked_calls.keys().any(|&ci| {
            let cs = self.routines[i].call_sites[ci].id.as_str();
            self.targets.get(cs).into_iter().flatten().any(fills)
        })
    }

    /// The tables the argument at position `k` of call site `cs` of `i` may
    /// hold when `i` runs with these parameter tables and globals. A
    /// sensitive routine is evaluated under them (G35); any other reads its
    /// summary.
    pub(crate) fn arg_tables(
        &self,
        i: usize,
        cs: &PCallSite,
        k: u32,
        params: &[(u32, TSet)],
        globals: &[(Arc<str>, TSet)],
    ) -> Val {
        // ENG-176: the argument's text resolved by the routine's scope to a tracked name.
        match cs.argument_texts.get(k as usize) {
            Some(a) => self.tables_at(i, cs, &text_key(&self.facts[i], a), params, globals),
            None => self.anything_val(),
        }
    }

    /// The tables `name` may hold in `i` at call site `cs`, as [`Self::arg_tables`].
    fn tables_at(
        &self,
        i: usize,
        cs: &PCallSite,
        name: &str,
        params: &[(u32, TSet)],
        globals: &[(Arc<str>, TSet)],
    ) -> Val {
        let summary = eval(&self.atoms_at(i, cs, name), params, globals);
        // The evaluation adds what the summary cannot know (it may also give
        // up); both over-approximate, so either answer is sound.
        // ENG-1056: over known tables only, a summary is no answer for a sensitive routine: it
        // counts a table bound behind a check that nothing known passes (`if R.Number <> T then
        // exit; ..; R.GetTable(X)` in a loop), and that table would then pass the check itself.
        // The evaluation adds a bind only when its check passes on what is known so far.
        let settled = summary.is_some() && !self.known_only;
        if settled || !self.sensitive.get(i).copied().unwrap_or(false) {
            return summary;
        }
        self.evaluate_at(i, cs, name, params, globals)
    }

    /// Whether call site `ci` of `i` may run: each check of a held table around it passes on a
    /// table held there.
    fn call_may_run(
        &self,
        i: usize,
        ci: usize,
        params: &[(u32, TSet)],
        globals: &[(Arc<str>, TSet)],
    ) -> bool {
        let conds = self.facts[i].checked_calls.get(&ci).into_iter().flatten();
        let cs = &self.routines[i].call_sites[ci];
        conds.into_iter().all(|c| {
            let held = self.tables_at(i, cs, &lc(&c.0), params, globals);
            cond_holds(&held, c, &self.numbers)
        })
    }

    /// ENG-1056, for a reason's words: where in `i` the argument at position `k` of `cs` first
    /// becomes anything, under these inputs; the call itself when `i` is not read by position
    /// (a loop). `None` when `i` loses nothing of it.
    pub(crate) fn first_lost(
        &self,
        i: usize,
        cs: &PCallSite,
        k: u32,
        params: &[(u32, TSet)],
        globals: &[(Arc<str>, TSet)],
    ) -> Option<(u32, u32)> {
        if self.arg_tables(i, cs, k, params, globals).is_some()
            || !self.arg_atoms(i, cs, k).contains(&Atom::Top)
        {
            return None;
        }
        let call = (cs.source_anchor.start_line, cs.source_anchor.start_column);
        let arg = text_key(&self.facts[i], cs.argument_texts.get(k as usize)?);
        let seen = arg_reach(&self.facts[i], cs);
        let first = self.summaries[i]
            .timeline
            .iter()
            .filter(|(u, q, atoms)| *u == arg && seen(*q) && atoms.contains(&Atom::Top))
            .filter_map(|(_, q, _)| *q)
            .min();
        Some(first.unwrap_or(call))
    }

    /// `tables_at` by evaluating `i` under its inputs.
    fn evaluate_at(
        &self,
        i: usize,
        cs: &PCallSite,
        arg: &str,
        params: &[(u32, TSet)],
        globals: &[(Arc<str>, TSet)],
    ) -> Val {
        if self.facts[i].opaque {
            return self.anything_val();
        }
        let mut inputs: Vec<(u32, Val)> = self.facts[i]
            .tracked
            .values()
            .filter_map(|v| match v {
                VarKind::Param(p) => Some((
                    *p,
                    params
                        .iter()
                        .find(|(j, _)| j == p)
                        .map(|(_, s)| Arc::clone(s)),
                )),
                _ => None,
            })
            .collect();
        inputs.sort();
        let globals: Vec<(Arc<str>, Val)> = globals
            .iter()
            .map(|(g, s)| (Arc::clone(g), Some(Arc::clone(s))))
            .collect();
        let entry = self.initial_vals(i, &inputs);
        let Some((vals, timeline)) = self.evaluate(i, inputs, globals.clone()) else {
            return self.anything_val();
        };
        // ENG-159 Part A: an argument naming a local or parameter is what it holds AT the call,
        // before the call's own write-back ([`arg_reach`]).
        if self.positional(i) && self.is_reachable_local(i, arg) && !timeline.is_empty() {
            let w = arg.to_string();
            let seen = arg_reach(&self.facts[i], cs);
            let mut out = entry.get(&w).cloned().unwrap_or_else(empty_val);
            // A timeline's order varies between runs (one key, two processes): read it
            // order-insensitively, as this union does.
            for (u, q, val) in &timeline {
                if *u == w && seen(*q) {
                    out = union_val(&out, val);
                }
            }
            return out;
        }
        self.val_of_text(i, &vals, &globals, arg)
    }

    /// Evaluates `i` under its inputs to a fixpoint over recursive calls:
    /// repeats while an iteration read a value still being computed and some
    /// value grew. `None` when it does not settle.
    ///
    /// ENG-18: every top-level evaluation starts from a fresh [`EvalState`]:
    /// its own budget ([`EVAL_BUDGET`]), depth cutoff ([`EVAL_DEPTH`]), memo
    /// and fixpoint rounds. A cut-off ("anything") never outlives the
    /// evaluation that made it, and a value one evaluation memoized never
    /// starts another, so the answer depends on the key alone, never on what
    /// else the same read asked first (`prove` on one root and `impact` on
    /// many answer it the same). Its answer is kept by key ([`Self::results`]).
    fn evaluate(
        &self,
        i: usize,
        inputs: Vec<(u32, Val)>,
        globals: Vec<(Arc<str>, Val)>,
    ) -> Option<(HashMap<String, Val>, Timeline)> {
        let key: EvalKey = (i, inputs.clone(), globals.clone());
        if let Some(answer) = lock(&self.results).get(&key) {
            return answer.clone();
        }
        #[cfg(test)]
        {
            // Cloned out first: the hook may block, and must not hold the lock.
            let hook = lock(&self.evaluate_hook).clone();
            if let Some(hook) = hook {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                key.hash(&mut h);
                hook(h.finish());
            }
        }
        // ENG-683 C: first with reuse ([`Self::eval_routine`]). A run that settled with no depth or
        // budget cut anywhere is the least fixed point of the routine's equations (ENG-695 made
        // each pass's reads fresh), so it equals today's answer or is inside it (today's adds the
        // Top its cuts gave). Any other run is thrown away and the key is evaluated as before,
        // with reuse off, from a fresh state: its answer is today's (with reuse off, the new state
        // is a counter nothing reads and an empty set, and the reuse checks skip).
        let (answer, cuts) = self.run_rounds(&key, true);
        let answer = if cuts == 0 && answer.is_some() {
            answer
        } else {
            #[cfg(test)]
            FALLBACKS.with(|c| c.set(c.get() + 1));
            self.run_rounds(&key, false).0
        };
        // First insert wins; a second evaluation of the key computed the same.
        lock(&self.results).entry(key).or_insert(answer).clone()
    }

    /// One top-level evaluation of `key` from a fresh state, up to 12 rounds over recursive
    /// calls: its answer (`None` when it does not settle) and the depth or budget cuts it made.
    fn run_rounds(&self, key: &EvalKey, reuse: bool) -> (EvalAnswer, u64) {
        let (i, inputs, globals) = key;
        // TLS-22: the state is this evaluation's local, so nothing of it can
        // outlive it or reach another evaluation (the type is the guard).
        let mut st = EvalState {
            budget: eval_budget(),
            reuse,
            ..Default::default()
        };
        let mut answer = None;
        for _ in 0..12 {
            st.read_partial = false;
            st.grew = false;
            // A value finished in an earlier round may still grow in this one (a partial read
            // there saw less): reuse only what this round finished.
            st.clean.clear();
            #[cfg(test)]
            ROUNDS.with(|c| c.set(c.get() + 1));
            let vals = self.eval_routine(&mut st, *i, inputs, globals, 0);
            if !(st.read_partial && st.grew) {
                let timeline = st.timelines.remove(key).unwrap_or_default();
                answer = Some((vals, timeline));
                break;
            }
        }
        (answer, st.cuts)
    }

    /// Tests: set the hook [`Self::evaluate`] runs after a `results` miss.
    #[cfg(test)]
    pub(crate) fn set_evaluate_hook(&self, f: EvaluateHook) {
        *lock(&self.evaluate_hook) = Some(f);
    }

    /// Tests: how many answers are kept.
    #[cfg(test)]
    pub(crate) fn results_len(&self) -> usize {
        lock(&self.results).len()
    }

    /// The starting values of `i`'s tracked own variables: a parameter its
    /// input, a local no table.
    fn initial_vals(&self, i: usize, inputs: &[(u32, Val)]) -> HashMap<String, Val> {
        self.facts[i]
            .tracked
            .iter()
            .filter_map(|(name, k)| match k {
                VarKind::Param(p) => Some((
                    name.clone(),
                    inputs
                        .iter()
                        .find(|(j, _)| j == p)
                        .and_then(|(_, v)| v.clone()),
                )),
                VarKind::Local => Some((name.clone(), Some(Arc::from([Arc::from("")])))),
                VarKind::Global => None,
            })
            .collect()
    }

    fn eval_routine(
        &self,
        st: &mut EvalState,
        i: usize,
        inputs: &[(u32, Val)],
        globals: &[(Arc<str>, Val)],
        depth: usize,
    ) -> HashMap<String, Val> {
        // A routine that is not sensitive reads its summary: no memo, no budget.
        if !self.sensitive[i] {
            let mut vals = self.initial_vals(i, inputs);
            for (v, atoms) in &self.summaries[i].vars {
                vals.insert(v.clone(), eval_val(atoms, inputs, globals));
            }
            return vals;
        }
        let key: EvalKey = (i, inputs.to_vec(), globals.to_vec());
        let all_top = || -> HashMap<String, Val> {
            self.facts[i]
                .tracked
                .keys()
                .map(|k| (k.clone(), self.anything_val()))
                .collect()
        };
        // ENG-683 C (review r1): a reuse run that has cut is thrown away ([`Self::evaluate`]), so
        // nothing it computes from here is read: stop at once rather than spend up to the whole
        // budget before the fallback spends today's cost again.
        if st.reuse && st.cuts > 0 {
            return all_top();
        }
        if st.in_progress.contains(&key) {
            st.read_partial = true;
            st.partial_reads += 1;
            #[cfg(test)]
            CYCLE_READS.with(|c| c.set(c.get() + 1));
            return st
                .memo
                .get(&key)
                .cloned()
                .unwrap_or_else(|| self.initial_vals(i, inputs));
        }
        // ENG-683 C: a key this round finished clean (no in-progress read below it) computes the
        // same value again: every value it read was itself finished, and the key is the whole
        // input (routine, inputs, globals). So its memo value answers, with no budget and no
        // depth spent. Only within a round (`clean` is emptied per round), and only with reuse on.
        // "Clean" means no partial read below, not no cut: a key with a cut below may be marked
        // clean, but it is never reused, since the early stop above ends the run at its first
        // cut, and a run with any cut falls back. The partial-read check and the per-round reset guard as a pair: either
        // alone is redundant given the other (review r1, sol and Opus); dropping both reuses a
        // round-1 value a later round grows.
        if st.reuse
            && st.clean.contains(&key)
            && let Some(v) = st.memo.get(&key)
        {
            #[cfg(test)]
            REUSES.with(|c| c.set(c.get() + 1));
            return v.clone();
        }
        if depth > EVAL_DEPTH || st.budget == 0 {
            st.cuts += 1;
            return all_top();
        }
        st.budget -= 1;
        #[cfg(test)]
        EVALS.with(|c| c.set(c.get() + 1));
        let cuts_before = st.cuts;
        // ENG-683 C: every early return above (a cut, a partial read, a reuse) leaves before the
        // clean mark at the end, so it is never marked clean; where this is taken does not matter.
        let partial_before = st.partial_reads;
        st.in_progress.insert(key.clone());
        let mut vals = self.initial_vals(i, inputs);
        // Invariant (ENG-683 review): what seeds a run only grows, or is Top. `prev` is the key's
        // latest memo value: a value from below (a partial read's round saw less) or Top (a cut);
        // ENG-695's `fact_memo` seeds only from a run with no cut below it. Unioning a value from
        // below into a run that computes the full value adds nothing wrong, and Top only widens.
        if let Some(prev) = st.memo.get(&key) {
            for (k, v) in prev {
                let cur = vals.entry(k.clone()).or_insert_with(empty_val);
                *cur = union_val(cur, v);
            }
        }
        let f = &self.facts[i];
        if !self.sensitive[i] {
            for (v, atoms) in &self.summaries[i].vars {
                vals.insert(v.clone(), eval_val(atoms, inputs, globals));
            }
        } else {
            // ENG-159 Part A: each fact's own value, so a copy reads what reaches it.
            let entry_vals = self.initial_vals(i, inputs);
            let positional = self.positional(i);
            let r = &self.routines[i];
            let passed_at: Vec<(u32, u32)> = f
                .passed
                .iter()
                .map(|(ci, _, _)| {
                    let a = &r.call_sites[*ci].source_anchor;
                    (a.start_line, a.start_column)
                })
                .collect();
            // ENG-695: each fact's own value starts from this key's previous evaluation, as
            // `vals` does (an earlier value never exceeds the fixed point), so a re-evaluation's
            // first pass does not see every fact grow from empty again. Only an evaluation with
            // no depth or budget cut below it keeps a seed (see where `fact_memo` is written): a
            // cut leaves Top that a later, shallower evaluation of the key may compute finite
            // (sol), and from empty it does, as today. Nothing crosses to another `evaluate`:
            // `fact_memo`, like `memo`, lives in its local `EvalState`.
            let (mut fixed_vals, mut passed_vals): (Vec<Val>, Vec<Val>) = match st
                .fact_memo
                .get(&key)
                .filter(|(a, b)| a.len() == f.fixed.len() && b.len() == f.passed.len())
            {
                Some((a, b)) => (a.clone(), b.clone()),
                None => (
                    vec![empty_val(); f.fixed.len()],
                    vec![empty_val(); f.passed.len()],
                ),
            };
            // The facts in source order (those with no position first): a positional routine has
            // no loop, so a read at `p` sees only facts before it, each already this pass's
            // value. The exception is a call's argument read (`arg_reach`): it sees the facts
            // inside the call's span (a nested call's write-back, `Outer(X, Inner(X, A))`) and,
            // at a start it shares (`F(R).G()`), a fact there, its own write-back included. Those
            // come after the read in this order, so the read may be STALE. After each pass such
            // a call's argument values are read again; when one differs the loop runs again even
            // if no routine value grew (ENG-695).
            //
            // Why that stopping rule reaches a fixed point of the routine's own reads, with its
            // callees' answers held as they were on the last pass (ENG-683 C relies on it): a pass
            // that ends with no routine value grown and no stale argument read would compute the
            // same again. A read of an earlier fact in this order (`pos_val` through
            // `reaches`) sees that fact recomputed after its own inputs in the same pass. A read
            // of the routine's values (`conds_hold`, `val_of_text`, a non-positional argument)
            // sees nothing new, since no routine value grew. A call's argument read was checked
            // against the pass's final fact values. A callee is evaluated again on each pass, from
            // those same inputs; the memo of a key still in progress is written only when it ends,
            // so a cycle's read is the same too. This pass alone is not the whole fixed point.
            // Two cases are handled outside this loop: a callee that learns more through a cycle
            // on its next run sets `read_partial` and `grew`, and `evaluate` runs another round (up
            // to its round cap); a callee cut off by the depth or the budget gives Top, which only
            // widens.
            // `(is_passed, index)`.
            let mut order: Vec<(bool, usize)> = (0..f.fixed.len())
                .map(|n| (false, n))
                .chain((0..f.passed.len()).map(|n| (true, n)))
                .collect();
            if positional {
                let at = |&(is_passed, n): &(bool, usize)| -> Option<(u32, u32)> {
                    if is_passed {
                        Some(passed_at[n])
                    } else {
                        f.fixed[n].2
                    }
                };
                order.sort_by_key(|e| at(e));
            }
            // ENG-695: what passed fact `n`'s call reads for its tracked argument variables, under
            // the facts' current values.
            let arg_reads = |n: usize, fixed_vals: &[Val], passed_vals: &[Val]| {
                let cs = &r.call_sites[f.passed[n].0];
                let seen = arg_reach(f, cs);
                cs.argument_texts
                    .iter()
                    .filter_map(|a| {
                        let w = text_key(f, a);
                        matches!(f.tracked.get(&w), Some(VarKind::Param(_) | VarKind::Local)).then(
                            || {
                                let v = pos_val(
                                    f,
                                    &entry_vals,
                                    fixed_vals,
                                    passed_vals,
                                    &passed_at,
                                    &w,
                                    &seen,
                                );
                                (w, v)
                            },
                        )
                    })
                    .collect::<Vec<(String, Val)>>()
            };
            // ENG-695: whether call `n`'s argument read may see a fact later in the order: one
            // strictly inside its span, or a start it shares.
            let may_be_stale: Vec<bool> = (0..f.passed.len())
                .map(|n| {
                    if !positional {
                        return false;
                    }
                    let a = &r.call_sites[f.passed[n].0].source_anchor;
                    let (s, e) = ((a.start_line, a.start_column), (a.end_line, a.end_column));
                    f.shared_starts.contains(&s)
                        || f.fixed
                            .iter()
                            .filter_map(|x| x.2)
                            .chain(passed_at.iter().copied())
                            .any(|q| s < q && q < e)
                })
                .collect();
            // ENG-695: per passed fact, what its call read this pass (only where it may be stale).
            let mut used: Vec<Option<Vec<(String, Val)>>> = vec![None; f.passed.len()];
            loop {
                let mut changed = false;
                let mut merge = |vals: &mut HashMap<String, Val>, v: &str, add: &Val| {
                    if matches!(f.tracked.get(v), None | Some(VarKind::Global)) {
                        return;
                    }
                    let cur = vals.entry(v.to_string()).or_insert_with(empty_val);
                    let new = union_val(cur, add);
                    if new != *cur {
                        *cur = new;
                        changed = true;
                    }
                };
                for &(is_passed, n) in &order {
                    if !is_passed {
                        let (v, part, at) = &f.fixed[n];
                        if !self.conds_hold(i, &f.fixed_conds[n], &vals, globals) {
                            continue;
                        }
                        let add = match part {
                            Part::Copy(w) => match at.filter(|_| positional) {
                                Some(p) if self.is_reachable_local(i, w) => pos_val(
                                    f,
                                    &entry_vals,
                                    &fixed_vals,
                                    &passed_vals,
                                    &passed_at,
                                    &lc(w),
                                    |q| reaches(q, p),
                                ),
                                _ => self.val_of_text(i, &vals, globals, w),
                            },
                            Part::Atoms(a) => eval_val(a, inputs, globals),
                        };
                        fixed_vals[n] = union_val(&fixed_vals[n], &add);
                        merge(&mut vals, v, &add);
                        continue;
                    }
                    let (ci, k, v) = &f.passed[n];
                    if !self.conds_hold(i, &f.passed_conds[n], &vals, globals) {
                        continue;
                    }
                    // The arguments are what the caller's locals hold AT the call: only the
                    // call's own argument variables are read there (`callee_out`).
                    let at_vals: std::borrow::Cow<'_, HashMap<String, Val>> = if positional {
                        let reads = arg_reads(n, &fixed_vals, &passed_vals);
                        let mut m = vals.clone();
                        m.extend(reads.iter().cloned());
                        if may_be_stale[n] {
                            used[n] = Some(reads);
                        }
                        std::borrow::Cow::Owned(m)
                    } else {
                        std::borrow::Cow::Borrowed(&vals)
                    };
                    let out = self.out_val(st, i, &at_vals, globals, *ci, *k as u32, depth);
                    if let Some(add) = out {
                        passed_vals[n] = union_val(&passed_vals[n], &add);
                        merge(&mut vals, v, &add);
                        for m in &f.passed_members[n] {
                            merge(&mut vals, m, &add);
                        }
                    }
                }
                // ENG-695: a call whose argument read differs from what the pass's final fact
                // values give read a stale value.
                let stale = (0..f.passed.len()).any(|n| {
                    used[n]
                        .as_ref()
                        .is_some_and(|u| *u != arg_reads(n, &fixed_vals, &passed_vals))
                });
                #[cfg(test)]
                if !changed && stale {
                    STALE_PASSES.with(|c| c.set(c.get() + 1));
                }
                if !changed && !stale {
                    break;
                }
            }
            if positional {
                let timeline: Timeline = f
                    .fixed
                    .iter()
                    .zip(&fixed_vals)
                    .map(|((v, _, at), val)| (v.clone(), *at, val.clone()))
                    .chain(
                        f.passed
                            .iter()
                            .zip(&f.passed_members)
                            .zip(&passed_vals)
                            .zip(&passed_at)
                            .flat_map(|((((_, _, v), members), val), at)| {
                                std::iter::once(v)
                                    .chain(members)
                                    .map(move |w| (w.clone(), Some(*at), val.clone()))
                            }),
                    )
                    .collect();
                st.timelines.insert(key.clone(), timeline);
                // A cut below this evaluation may have left Top in a fact that a later, uncut
                // evaluation of the key (a shallower one) computes finite: keep no seed then.
                if st.cuts == cuts_before {
                    st.fact_memo.insert(key.clone(), (fixed_vals, passed_vals));
                } else {
                    st.fact_memo.remove(&key);
                }
            }
        }
        st.in_progress.remove(&key);
        let before = st
            .memo
            .get(&key)
            .cloned()
            .unwrap_or_else(|| self.initial_vals(i, inputs));
        if before != vals {
            st.grew = true;
        }
        // ENG-683 C: clean when no in-progress value was read below it (a reuse reads none).
        if st.reuse && st.partial_reads == partial_before {
            st.clean.insert(key.clone());
        }
        st.memo.insert(key, vals.clone());
        vals
    }

    /// What `text` (an argument or a value) holds in `i` under `vals`.
    fn val_of_text(
        &self,
        i: usize,
        vals: &HashMap<String, Val>,
        globals: &[(Arc<str>, Val)],
        text: &str,
    ) -> Val {
        // As `atoms_of`: a name read in an opaque routine is unknown (sol r5).
        if self.facts[i].opaque {
            return self.anything_val();
        }
        let name = lc(text);
        match self.facts[i].tracked.get(&name) {
            Some(VarKind::Global) => {
                return globals
                    .iter()
                    .find(|(g, _)| **g == *name)
                    .and_then(|(_, v)| v.clone());
            }
            Some(_) => return vals.get(&name).cloned().unwrap_or(None),
            None => {}
        }
        match self.atoms_of(i, &HashMap::new(), &name).into_iter().next() {
            Some(Atom::Table(t)) => Some(Arc::from([t])),
            _ => self.anything_val(),
        }
    }

    fn conds_hold(
        &self,
        i: usize,
        conds: &[Cond],
        vals: &HashMap<String, Val>,
        globals: &[(Arc<str>, Val)],
    ) -> bool {
        conds
            .iter()
            .all(|c| cond_holds(&self.val_of_text(i, vals, globals, &c.0), c, &self.numbers))
    }

    /// What the variable passed at position `k` of call site `ci` of `i` may
    /// hold after the call, under `vals`; `None` when the call keeps it.
    #[allow(clippy::too_many_arguments)]
    fn out_val(
        &self,
        st: &mut EvalState,
        i: usize,
        vals: &HashMap<String, Val>,
        globals: &[(Arc<str>, Val)],
        ci: usize,
        k: u32,
        depth: usize,
    ) -> Option<Val> {
        let r = &self.routines[i];
        let cs = &r.call_sites[ci];
        if self.open_sites.contains(cs.id.as_str()) {
            return Some(self.anything_val());
        }
        let Some(ts) = self.targets.get(cs.id.as_str()) else {
            let keeps = !writes_arguments(cs)
                && (self.builtin_sites.contains(cs.id.as_str()) || keeps_unresolved(r, cs));
            return (!keeps).then(|| self.anything_val());
        };
        let mut out = empty_val();
        for &t in ts {
            let callee = &self.routines[t];
            if is_publisher(callee) {
                let Some(pname) = callee
                    .parameters
                    .iter()
                    .find(|p| p.index == k)
                    .map(|p| lc(&p.name))
                else {
                    out = union_val(&out, &self.anything_val());
                    continue;
                };
                for &s in self.subscribers.get(&t).into_iter().flatten() {
                    if let Some(sp) = self.routines[s]
                        .parameters
                        .iter()
                        .find(|p| lc(&p.name) == pname)
                        && let Some(o) =
                            self.callee_out(st, i, vals, globals, cs, s, sp, Some(callee), depth)
                    {
                        out = union_val(&out, &o);
                    }
                }
                continue;
            }
            let Some(p) = callee.parameters.iter().find(|p| p.index == k) else {
                out = union_val(&out, &self.anything_val());
                continue;
            };
            if let Some(o) = self.callee_out(st, i, vals, globals, cs, t, p, None, depth) {
                out = union_val(&out, &o);
            }
        }
        Some(out)
    }

    /// What callee `t` may leave in its parameter `p`, run with the arguments
    /// of `cs` under `vals` (for a subscriber, `publisher`'s positions);
    /// `None` when it keeps the caller's value.
    #[allow(clippy::too_many_arguments)]
    fn callee_out(
        &self,
        st: &mut EvalState,
        i: usize,
        vals: &HashMap<String, Val>,
        globals: &[(Arc<str>, Val)],
        cs: &PCallSite,
        t: usize,
        p: &ModelParameter,
        publisher: Option<&ModelRoutine>,
        depth: usize,
    ) -> Option<Val> {
        let callee = &self.routines[t];
        if !callee.body_available || callee.parse_incomplete {
            return Some(self.anything_val());
        }
        let pname = lc(&p.name);
        if !self.facts[t].tracked.contains_key(&pname) {
            return (!p.is_record && !is_plain_copy(p)).then(|| self.anything_val());
        }
        if keeps_by_value(callee, &self.facts[t], p) {
            return None;
        }
        // ENG-1056: a callee that leaves `p` alone hands nothing back, as in [`Self::out_mapped`].
        // Its input handed back read as a rebinding, which every alias of the argument follows:
        // a helper that only reads `M` and `F` gave `F` whatever `M` held.
        if self.summaries[t].vars.get(&pname).is_some_and(|a| {
            a.iter()
                .all(|x| matches!(x, Atom::Param(j) if *j == p.index))
        }) {
            return None;
        }
        let mut inputs: Vec<(u32, Val)> = Vec::new();
        for (name, kind) in &self.facts[t].tracked {
            let VarKind::Param(j) = kind else { continue };
            let pos = match publisher {
                None => Some(*j),
                Some(pb) => pb
                    .parameters
                    .iter()
                    .find(|y| lc(&y.name) == *name)
                    .map(|y| y.index),
            };
            let v = pos
                .and_then(|pos| cs.argument_texts.get(pos as usize))
                .map_or_else(
                    || self.anything_val(),
                    |a| self.val_of_text(i, vals, globals, &text_key(&self.facts[i], a)),
                );
            inputs.push((*j, v));
        }
        inputs.sort();
        let g: Vec<(Arc<str>, Val)> =
            if publisher.is_none() && on_self(cs) && callee.object_id == self.routines[i].object_id
            {
                globals.to_vec()
            } else if self.known_only {
                // Another instance's globals: not known, and not the root's to choose.
                let mut names = self.facts[t].tracked.iter().collect::<Vec<_>>();
                names.retain(|(_, k)| **k == VarKind::Global);
                names.sort_by_key(|(n, _)| *n);
                names
                    .into_iter()
                    .map(|(n, _)| (Arc::from(n.as_str()), empty_val()))
                    .collect()
            } else {
                Vec::new()
            };
        let res = self.eval_routine(st, t, &inputs, &g, depth + 1);
        Some(
            res.get(&pname)
                .cloned()
                .unwrap_or_else(|| self.anything_val()),
        )
    }

    /// Whether the summaries reached a fixpoint (else nothing is tracked).
    pub(crate) fn usable(&self) -> bool {
        self.converged
    }

    pub(crate) fn index_of(&self, stable: &str) -> Option<usize> {
        self.by_stable.get(stable).copied()
    }

    /// The index of the model row `r` itself (one `#if` arm of its routine), when `r` is one of
    /// the model's routines. A call site belongs to one row: its argument is read in that row's
    /// facts, not in the first row's ([`Self::index_of`]).
    pub(crate) fn index_of_row(&self, r: &ModelRoutine) -> Option<usize> {
        let base = self.routines.as_ptr();
        // Address arithmetic only (no unsafe): the result is checked to be that very row.
        let off = (r as *const ModelRoutine as usize).checked_sub(base as usize)?;
        let size = std::mem::size_of::<ModelRoutine>();
        let i = off / size;
        (off % size == 0 && i < self.routines.len() && std::ptr::eq(&self.routines[i], r))
            .then_some(i)
    }

    /// ENG-1056: whether routine `i` gives a variable a table behind a check of one (G35),
    /// itself or by a call there: its summary counts that table whether the check passes or not.
    pub(crate) fn binds_behind_a_check(&self, i: usize) -> bool {
        let f = &self.facts[i];
        let itself = f.fixed.iter().zip(&f.fixed_conds).any(|((_, part, _), c)| {
            let binds = match part {
                Part::Copy(_) => true,
                Part::Atoms(a) => a.iter().any(|a| !matches!(a, Atom::Top | Atom::Unset)),
            };
            !c.is_empty() && binds
        });
        let hands_back = |t: &usize| {
            self.summaries[*t].vars.iter().any(|(v, atoms)| {
                let Some(VarKind::Param(p)) = self.facts[*t].tracked.get(v) else {
                    return false;
                };
                let own = |a: &Atom| matches!(a, Atom::Top | Atom::Unset) || *a == Atom::Param(*p);
                !atoms.iter().all(own)
            })
        };
        itself
            || self.fills_behind_a_check(i)
            || f.passed.iter().zip(&f.passed_conds).any(|((cs, _, _), c)| {
                let cs = self.routines[i].call_sites[*cs].id.as_str();
                !c.is_empty() && self.targets.get(cs).into_iter().flatten().any(hands_back)
            })
    }

    /// ENG-1056: whether this is [`Self::known_only`]'s flow.
    pub(crate) fn is_known_only(&self) -> bool {
        self.known_only
    }

    /// ENG-159: the "may be kept elsewhere" input the flow was built with.
    pub(crate) fn kept(&self) -> KeptElsewhere {
        self.kept
    }

    /// ENG-159: the record built-ins some table of the model declares as a procedure.
    pub(crate) fn shadowed(&self) -> &crate::program::model::recref_alias::ShadowedBuiltins {
        &self.shadowed
    }

    pub(crate) fn numbers(&self) -> &TableNumbers {
        &self.numbers
    }

    pub(crate) fn routine(&self, i: usize) -> &'a ModelRoutine {
        &self.routines[i]
    }

    fn solve(&mut self) {
        for _ in 0..MAX_ROUNDS {
            let mut changed = false;
            for i in 0..self.routines.len() {
                if self.facts[i].tracked.is_empty() {
                    continue;
                }
                let s = self.summarize(i);
                if s != self.summaries[i] {
                    self.building().summaries[i] = s;
                    changed = true;
                }
            }
            if !changed {
                self.building().converged = true;
                return;
            }
        }
    }

    /// The atoms `text` (an argument or a value) stands for in routine `i`.
    fn atoms_of(&self, i: usize, vars: &HashMap<String, Atoms>, text: &str) -> Atoms {
        // Every name read in an opaque routine (its arguments mapped into a callee, a callee's
        // effects mapped back, self-call summaries) may be a `with` field: anything (sol r5).
        if self.facts[i].opaque {
            return self.anything();
        }
        let r = &self.routines[i];
        let name = lc(text);
        match self.facts[i].tracked.get(&name) {
            Some(VarKind::Global) => return Atoms::from([Atom::Global(Arc::from(name))]),
            Some(_) => return vars.get(&name).cloned().unwrap_or_else(|| self.anything()),
            None => {}
        }
        r.record_variables
            .iter()
            .find(|v| lc(&v.name) == name)
            .and_then(|v| {
                v.table_id
                    .as_deref()
                    .and_then(|id| self.table_names.get(id).cloned())
                    .or_else(|| (v.table_name.as_deref()).map(|n| Arc::from(declared_table(n))))
            })
            .map_or_else(|| self.anything(), |t| Atoms::from([Atom::Table(t)]))
    }

    /// What callee `t` may leave in its parameter `k`, in the caller `i`'s
    /// terms at call site `cs`.
    fn out_of(
        &self,
        i: usize,
        vars: &HashMap<String, Atoms>,
        cs: &PCallSite,
        t: usize,
        k: u32,
    ) -> Atoms {
        let callee = &self.routines[t];
        if is_publisher(callee) {
            // The loaded subscribers, matched by parameter name.
            let Some(pname) = callee
                .parameters
                .iter()
                .find(|p| p.index == k)
                .map(|p| lc(&p.name))
            else {
                return self.anything();
            };
            let mut out = Atoms::new();
            for &s in self.subscribers.get(&t).into_iter().flatten() {
                let sub = &self.routines[s];
                if let Some(sk) = sub.parameters.iter().find(|p| lc(&p.name) == pname) {
                    add(
                        &mut out,
                        self.out_mapped(i, vars, cs, s, sk.index, Some(callee)),
                    );
                }
            }
            return out;
        }
        self.out_mapped(i, vars, cs, t, k, None)
    }

    /// `out_of` for one routine `t` whose parameter `k` the argument at the
    /// same position of `cs` binds (for a subscriber, `publisher`'s).
    fn out_mapped(
        &self,
        i: usize,
        vars: &HashMap<String, Atoms>,
        cs: &PCallSite,
        t: usize,
        k: u32,
        publisher: Option<&ModelRoutine>,
    ) -> Atoms {
        let callee = &self.routines[t];
        if !callee.body_available || callee.parse_incomplete {
            return self.anything();
        }
        let Some(p) = callee.parameters.iter().find(|p| p.index == k) else {
            return self.anything();
        };
        let Some(atoms) = self.summaries[t].vars.get(&lc(&p.name)) else {
            // A record parameter has a fixed table: the record passed in
            // keeps it. A plain value is a copy. Any other type may hand anything back.
            return if p.is_record || is_plain_copy(p) {
                Atoms::new()
            } else {
                self.anything()
            };
        };
        if keeps_by_value(callee, &self.facts[t], p) {
            return Atoms::new();
        }
        let self_call =
            publisher.is_none() && on_self(cs) && callee.object_id == self.routines[i].object_id;
        let mut out = Atoms::new();
        for a in atoms {
            match a {
                Atom::Param(j) if *j == k => {}
                Atom::Param(j) => {
                    // The caller's argument at the callee's position j (for a
                    // subscriber, at the publisher's parameter of that name).
                    let pos = match publisher {
                        None => Some(*j),
                        Some(pb) => callee
                            .parameters
                            .iter()
                            .find(|x| x.index == *j)
                            .and_then(|x| pb.parameters.iter().find(|y| lc(&y.name) == lc(&x.name)))
                            .map(|y| y.index),
                    };
                    match pos.and_then(|pos| cs.argument_texts.get(pos as usize)) {
                        Some(arg) => {
                            let arg = text_key(&self.facts[i], arg);
                            add(&mut out, self.atoms_of(i, vars, &arg));
                        }
                        None if self.known_only => {}
                        None => return top(),
                    }
                }
                Atom::Global(g) if self_call => {
                    out.insert(Atom::Global(Arc::clone(g)));
                }
                Atom::Global(_) | Atom::Top if self.known_only => {}
                Atom::Global(_) | Atom::Top => return top(),
                Atom::Table(_) | Atom::Unset => {
                    out.insert(a.clone());
                }
            }
        }
        out
    }

    /// What a variable passed at position `k` of call site `cs` of `i` may
    /// hold after the call, beyond what it held; `None` when the call keeps it.
    fn passed_atoms(
        &self,
        i: usize,
        vars: &HashMap<String, Atoms>,
        cs: &PCallSite,
        k: u32,
    ) -> Option<Atoms> {
        if self.open_sites.contains(cs.id.as_str()) {
            return Some(self.anything());
        }
        match self.targets.get(cs.id.as_str()) {
            Some(ts) => {
                let mut out = Atoms::new();
                for &t in ts {
                    add(&mut out, self.out_of(i, vars, cs, t, k));
                }
                Some(out)
            }
            None if !writes_arguments(cs)
                && (self.builtin_sites.contains(cs.id.as_str())
                    || keeps_unresolved(&self.routines[i], cs)) =>
            {
                None
            }
            None => Some(self.anything()),
        }
    }

    /// ENG-159 Part A: whether routine `i` reads a copy (`RR.GetTable(V)`, `A := B`) at its
    /// position: what the source holds by then, not every value it takes anywhere. A routine
    /// with a loop keeps the union (a binding later in a loop body reaches an earlier read on the
    /// next round), and so does one opaque to names.
    fn positional(&self, i: usize) -> bool {
        self.routines[i].loops.is_empty() && !self.facts[i].opaque
    }

    /// Whether `text` names a tracked parameter or local of `i` (a global's value lives across
    /// routines, so it keeps the union).
    fn is_reachable_local(&self, i: usize, text: &str) -> bool {
        matches!(
            self.facts[i].tracked.get(&lc(text)),
            Some(VarKind::Param(_) | VarKind::Local)
        )
    }

    fn summarize(&self, i: usize) -> Summary {
        let r = &self.routines[i];
        let f = &self.facts[i];
        let mut s = initial_summary(f);
        let entry = s.vars.clone();
        // Parts that may read other routines' summaries, resolved once per round, each with
        // where it binds (a callee's write-back at its call site).
        let mut parts: Vec<FixedFact> = f.fixed.clone();
        for ((ci, k, v), members) in f.passed.iter().zip(&f.passed_members) {
            let cs = &r.call_sites[*ci];
            if let Some(atoms) = self.passed_atoms(i, &self.summaries[i].vars, cs, *k as u32) {
                let at = (cs.source_anchor.start_line, cs.source_anchor.start_column);
                for w in std::iter::once(v).chain(members) {
                    parts.push((w.clone(), Part::Atoms(atoms.clone()), Some(at)));
                }
            }
        }
        // ENG-159 Part A: each part's own value, so a copy reads what reaches it.
        let mut vals: Vec<Atoms> = vec![Atoms::new(); parts.len()];
        let positional = self.positional(i);
        // Resolve within the routine to a fixpoint.
        loop {
            let mut changed = false;
            for n in 0..parts.len() {
                let (v, part, at) = &parts[n];
                let atoms = match part {
                    Part::Atoms(a) => a.clone(),
                    Part::Copy(w) => match at.filter(|_| positional) {
                        Some(p) if self.is_reachable_local(i, w) => {
                            let w = lc(w);
                            let mut out = entry.get(&w).cloned().unwrap_or_default();
                            for (m, (u, _, q)) in parts.iter().enumerate() {
                                if *u == w && reaches(*q, p) {
                                    add(&mut out, vals[m].iter().cloned());
                                }
                            }
                            out
                        }
                        _ => self.atoms_of(i, &s.vars, w),
                    },
                };
                changed |= add(&mut vals[n], atoms.iter().cloned());
                let into = match f.tracked.get(v) {
                    Some(VarKind::Global) => s.global_writes.entry(v.clone()).or_default(),
                    Some(_) => s.vars.entry(v.clone()).or_default(),
                    None => continue,
                };
                changed |= add(into, atoms);
            }
            if !changed {
                break;
            }
        }
        // ENG-176 (sol): a hidden global's write, read with the routine's settled values.
        for (g, part) in &f.hidden_global_writes {
            let atoms = match part {
                Part::Atoms(a) => a.clone(),
                Part::Copy(w) => self.atoms_of(i, &s.vars, w),
            };
            add(s.global_writes.entry(g.clone()).or_default(), atoms);
        }
        if positional {
            s.timeline = parts
                .iter()
                .zip(vals)
                .filter(|((v, _, _), _)| {
                    matches!(f.tracked.get(v), Some(VarKind::Param(_) | VarKind::Local))
                })
                .map(|((v, _, at), atoms)| (v.clone(), *at, atoms))
                .collect();
        }
        s
    }

    /// Per object, each routine's writes to each global over its self-call
    /// closure, in its own terms: its own writes, and a self-call's (read
    /// across the call, a global of the instance staying itself).
    fn solve_closures(&mut self) {
        let mut by_object: HashMap<&'a str, Vec<usize>> = HashMap::new();
        for (i, r) in self.routines.iter().enumerate() {
            if self.facts[i]
                .tracked
                .values()
                .any(|k| *k == VarKind::Global)
            {
                by_object.entry(r.object_id.as_str()).or_default();
            }
        }
        for (i, r) in self.routines.iter().enumerate() {
            if let Some(v) = by_object.get_mut(r.object_id.as_str()) {
                v.push(i);
            }
        }
        for (obj, members) in by_object {
            let mut w: HashMap<usize, HashMap<String, Atoms>> = members
                .iter()
                .map(|&m| (m, self.summaries[m].global_writes.clone()))
                .collect();
            let mut converged = false;
            for _ in 0..MAX_ROUNDS {
                let mut changed = false;
                for &m in &members {
                    let r = &self.routines[m];
                    let mut mine = w[&m].clone();
                    for cs in &r.call_sites {
                        if !on_self(cs) {
                            continue;
                        }
                        for &t in self.targets.get(cs.id.as_str()).into_iter().flatten() {
                            if self.routines[t].object_id != r.object_id {
                                continue;
                            }
                            let Some(tw) = w.get(&t) else { continue };
                            for (g, atoms) in tw {
                                let mapped = self.map_into_caller(m, cs, atoms);
                                changed |= add(mine.entry(g.clone()).or_default(), mapped);
                            }
                        }
                    }
                    w.insert(m, mine);
                }
                if !changed {
                    converged = true;
                    break;
                }
            }
            if converged {
                self.building().closure.insert(obj.into(), w);
            }
        }
    }

    /// A callee's atoms across a self-call `cs` of `i`: its parameters become
    /// the arguments, a global stays itself.
    fn map_into_caller(&self, i: usize, cs: &PCallSite, atoms: &Atoms) -> Atoms {
        let mut out = Atoms::new();
        for a in atoms {
            match a {
                Atom::Param(j) => match cs.argument_texts.get(*j as usize) {
                    Some(arg) => {
                        let arg = text_key(&self.facts[i], arg);
                        add(&mut out, self.atoms_of(i, &self.summaries[i].vars, &arg));
                    }
                    None if self.known_only => {}
                    None => return top(),
                },
                _ => {
                    add(&mut out, [a.clone()]);
                }
            }
        }
        out
    }

    /// The atoms of the argument at position `k` of call site `cs` of `i`.
    pub(crate) fn arg_atoms(&self, i: usize, cs: &PCallSite, k: u32) -> Atoms {
        // ENG-176: the argument's text resolved by the routine's scope to a tracked name.
        match cs.argument_texts.get(k as usize) {
            Some(a) => self.atoms_at(i, cs, &text_key(&self.facts[i], a)),
            None => self.anything(),
        }
    }

    /// The atoms `name` stands for in `i` at call site `cs`.
    fn atoms_at(&self, i: usize, cs: &PCallSite, name: &str) -> Atoms {
        if self.facts[i].opaque {
            return self.anything();
        }
        // ENG-159 Part A: a local or parameter is what it holds AT the call, before the call's
        // own write-back ([`arg_reach`]).
        if !(self.positional(i) && self.is_reachable_local(i, name)) {
            return self.atoms_of(i, &self.summaries[i].vars, name);
        }
        let seen = arg_reach(&self.facts[i], cs);
        let mut out = initial_summary(&self.facts[i])
            .vars
            .remove(name)
            .unwrap_or_default();
        for (u, q, atoms) in &self.summaries[i].timeline {
            if u == name && seen(*q) {
                add(&mut out, atoms.iter().cloned());
            }
        }
        out
    }

    /// Whether `name` is a tracked variable of `i`, and how.
    pub(crate) fn initial_atom(&self, i: usize, name: &str) -> Option<Atom> {
        Some(match self.facts[i].tracked.get(name)? {
            VarKind::Param(p) => Atom::Param(*p),
            VarKind::Local => Atom::Unset,
            VarKind::Global => Atom::Global(Arc::from(name)),
        })
    }

    /// Whether call site `cs` of `i` is a call on a codeunit instance `i`
    /// owns (a local codeunit variable, fresh per call, never passed on or
    /// assigned, of a codeunit that is not `SingleInstance` and does not pass
    /// itself on): the receiver's folded name.
    fn own_instance(&self, i: usize, cs: &PCallSite) -> Option<String> {
        let r = &self.routines[i];
        let PCallee::Member { receiver, .. } = &cs.callee else {
            return None;
        };
        let f = &self.facts[i];
        let x = text_key(f, receiver);
        let var = r.variables.iter().find(|v| lc(&v.name) == x)?;
        if var.is_parameter
            || var.scope.as_deref() != Some("local")
            || !var
                .declared_type
                .trim()
                .fold_identifier()
                .starts_with("codeunit")
        {
            return None;
        }
        let escapes = r
            .call_sites
            .iter()
            .any(|c| c.argument_texts.iter().any(|a| text_key(f, a) == x))
            || r.var_assignments.iter().any(|a| {
                text_key(f, &a.lhs_text) == x
                    || a.rhs_text.as_deref().is_some_and(|w| text_key(f, w) == x)
            });
        (!escapes).then_some(x)
    }

    /// The atoms, in `i`'s terms, the globals of the instance call site `cs`
    /// runs on may hold over that instance's life, for the globals `wanted`
    /// of the callee's object: `Unset`, and whatever every call `i` makes on
    /// that instance may assign them. `None` when the instance is not one `i`
    /// owns, or a call on it is not followed.
    ///
    /// ENG-1056: over known tables only, what `i` hands over is worked out under `i`'s own
    /// `params` and `globals` ([`Self::arg_tables`]), and no table counts that a called routine
    /// binds behind a check of a held table: its closure ignores the check.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn instance_globals(
        &self,
        i: usize,
        cs: &PCallSite,
        callee: usize,
        wanted: &[Arc<str>],
        params: &[(u32, TSet)],
        globals: &[(Arc<str>, TSet)],
    ) -> Option<Vec<(Arc<str>, Atoms)>> {
        if wanted.is_empty() {
            return Some(Vec::new());
        }
        let obj = self.routines[callee].object_id.as_str();
        if self.single_instance.get(obj).copied().unwrap_or(true) || self.self_escapes.contains(obj)
        {
            return None;
        }
        let closure = self.closure.get(obj)?;
        let x = self.own_instance(i, cs)?;
        let r = &self.routines[i];
        let mut out: Vec<(Arc<str>, Atoms)> = wanted
            .iter()
            .map(|g| (Arc::clone(g), Atoms::from([Atom::Unset])))
            .collect();
        for (ci, c) in r.call_sites.iter().enumerate() {
            let PCallee::Member { receiver, .. } = &c.callee else {
                continue;
            };
            // One behind a check no known table passes fills nothing either.
            if text_key(&self.facts[i], receiver) != x
                || self.known_only && !self.call_may_run(i, ci, params, globals)
            {
                continue;
            }
            let ts = self.targets.get(c.id.as_str())?;
            for &t in ts {
                if self.routines[t].object_id != obj {
                    return None;
                }
                let Some(w) = closure.get(&t) else {
                    // A routine with no tracked global writes none.
                    continue;
                };
                for (g, atoms) in out.iter_mut() {
                    let Some(written) = w.get(&**g) else { continue };
                    for a in written {
                        match a {
                            Atom::Param(j) if self.known_only => {
                                match self.arg_tables(i, c, *j, params, globals) {
                                    Some(set) => atoms.extend(set.iter().map(|t| {
                                        if t.is_empty() {
                                            Atom::Unset
                                        } else {
                                            Atom::Table(Arc::clone(t))
                                        }
                                    })),
                                    // What `i`'s own caller chooses.
                                    None => {
                                        add(atoms, top());
                                    }
                                }
                            }
                            Atom::Table(_) if self.checked_fills.contains(&t) => {}
                            Atom::Param(j) => match c.argument_texts.get(*j as usize) {
                                Some(arg) => {
                                    let arg = text_key(&self.facts[i], arg);
                                    add(atoms, self.atoms_of(i, &self.summaries[i].vars, &arg));
                                }
                                None => {
                                    add(atoms, self.anything());
                                }
                            },
                            // The same global keeps a value it already holds.
                            Atom::Global(h) if h == g => {}
                            Atom::Global(_) | Atom::Top => {
                                add(atoms, self.anything());
                            }
                            Atom::Table(_) | Atom::Unset => {
                                atoms.insert(a.clone());
                            }
                        }
                    }
                }
            }
        }
        Some(out)
    }

    /// Whether call site `cs` of `i` is a self-call (it keeps the instance).
    pub(crate) fn is_self_call(&self, i: usize, cs: &PCallSite, callee: usize) -> bool {
        on_self(cs) && self.routines[callee].object_id == self.routines[i].object_id
    }

    /// ENG-1056: what the variables stand for whose tables decide whether some binding runs
    /// (`case G.Number of "T": F.GetTable(…)`), per routine. Over known tables only, a search
    /// must carry them: one it does not carry reads as the root caller's choice, and passes.
    pub(crate) fn condition_atoms(&self) -> impl Iterator<Item = (usize, Atom)> + '_ {
        self.facts.iter().enumerate().flat_map(move |(i, f)| {
            let conds = f.fixed_conds.iter().chain(&f.passed_conds);
            let conds = conds.chain(f.checked_calls.values()).flatten();
            conds.flat_map(move |(rv, _, _)| {
                let own = match f.tracked.get(&lc(rv)) {
                    Some(VarKind::Param(p)) => Some(Atom::Param(*p)),
                    _ => None,
                };
                let held = self.atoms_of(i, &self.summaries[i].vars, rv);
                held.into_iter().chain(own).map(move |a| (i, a))
            })
        })
    }

    /// The parameters and globals whose values matter, given `seeds` (atoms
    /// a guard reads, per routine): a callee's relevant parameter makes the
    /// atoms of every argument passed to it relevant in its caller, and a
    /// relevant global makes relevant what assigns it.
    pub(crate) fn relevance(
        &self,
        seeds: impl IntoIterator<Item = (usize, Atom)>,
    ) -> (RelevantParams, RelevantGlobals<'a>) {
        let mut params: RelevantParams = HashMap::new();
        let mut globals: RelevantGlobals<'a> = HashMap::new();
        let mut q: VecDeque<(usize, Atom)> = seeds.into_iter().collect();
        // Callee -> (caller, call site index).
        let mut callers: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for (i, r) in self.routines.iter().enumerate() {
            for (ci, cs) in r.call_sites.iter().enumerate() {
                for &t in self.targets.get(cs.id.as_str()).into_iter().flatten() {
                    callers.entry(t).or_default().push((i, ci));
                }
            }
        }
        // Object -> routines.
        let mut members: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, r) in self.routines.iter().enumerate() {
            members.entry(r.object_id.as_str()).or_default().push(i);
        }
        // ENG-1056: over known tables only, a subscriber takes what its publisher was given.
        let mut publishers: HashMap<usize, Vec<usize>> = HashMap::new();
        if self.known_only {
            for (&p, subs) in &self.subscribers {
                for &s in subs {
                    publishers.entry(s).or_default().push(p);
                }
            }
        }
        while let Some((i, a)) = q.pop_front() {
            match a {
                Atom::Param(p) => {
                    if !params.entry(i).or_default().insert(p) {
                        continue;
                    }
                    for &f in publishers.get(&i).into_iter().flatten() {
                        let (from, to) = (&self.routines[f], &self.routines[i]);
                        if let Some(pp) = event_publisher_param(from, to, p) {
                            q.push_back((f, Atom::Param(pp.index)));
                        }
                    }
                    for &(f, ci) in callers.get(&i).into_iter().flatten() {
                        let cs = &self.routines[f].call_sites[ci];
                        for b in self.arg_atoms(f, cs, p) {
                            q.push_back((f, b));
                        }
                    }
                }
                Atom::Global(g) => {
                    let obj = self.routines[i].object_id.as_str();
                    if !globals.entry(obj).or_default().insert(Arc::clone(&g)) {
                        continue;
                    }
                    let Some(closure) = self.closure.get(obj) else {
                        continue;
                    };
                    for &m in members.get(obj).into_iter().flatten() {
                        // What assigns it, in each member's terms, and the
                        // arguments of the calls made on an instance of it.
                        for b in closure
                            .get(&m)
                            .and_then(|w| w.get(&*g))
                            .into_iter()
                            .flatten()
                        {
                            q.push_back((m, b.clone()));
                        }
                        for &(f, ci) in callers.get(&m).into_iter().flatten() {
                            let cs = &self.routines[f].call_sites[ci];
                            if self.own_instance(f, cs).is_none() {
                                continue;
                            }
                            for b in closure
                                .get(&m)
                                .and_then(|w| w.get(&*g))
                                .into_iter()
                                .flatten()
                            {
                                if let Atom::Param(j) = b {
                                    for c in self.arg_atoms(f, cs, *j) {
                                        q.push_back((f, c));
                                    }
                                }
                            }
                        }
                    }
                }
                Atom::Table(_) | Atom::Unset | Atom::Top => {}
            }
        }
        (params, globals)
    }
}

/// `atoms` under known parameter tables and globals: the tables, or `None`
/// when one atom is not known.
pub(crate) fn eval(
    atoms: &Atoms,
    params: &[(u32, TSet)],
    globals: &[(Arc<str>, TSet)],
) -> Option<TSet> {
    let mut out: BTreeSet<Arc<str>> = BTreeSet::new();
    for a in atoms {
        match a {
            Atom::Table(t) => {
                out.insert(Arc::clone(t));
            }
            Atom::Unset => {
                out.insert(Arc::from(""));
            }
            Atom::Param(i) => {
                let (_, s) = params.iter().find(|(j, _)| j == i)?;
                out.extend(s.iter().cloned());
            }
            Atom::Global(g) => {
                let (_, s) = globals.iter().find(|(h, _)| h == g)?;
                out.extend(s.iter().cloned());
            }
            Atom::Top => return None,
        }
    }
    Some(out.into_iter().collect())
}

/// [`eval`] with inputs that may themselves be anything.
fn eval_val(atoms: &Atoms, inputs: &[(u32, Val)], globals: &[(Arc<str>, Val)]) -> Val {
    let params: Vec<(u32, TSet)> = inputs
        .iter()
        .filter_map(|(j, v)| v.as_ref().map(|s| (*j, Arc::clone(s))))
        .collect();
    let globals: Vec<(Arc<str>, TSet)> = globals
        .iter()
        .filter_map(|(g, v)| v.as_ref().map(|s| (Arc::clone(g), Arc::clone(s))))
        .collect();
    eval(atoms, &params, &globals)
}

/// ENG-159 Part A: whether a binding at `q` may be what a read at `p` sees, in a routine read
/// positionally ([`RecRefFlow::positional`]): one with no position (from entry, or at any time)
/// or one before it.
fn reaches(q: Option<(u32, u32)>, p: (u32, u32)) -> bool {
    q.is_none_or(|q| q < p)
}

/// Whether a condition passes on some table of `held`.
fn cond_holds(held: &Val, (_, must_in, tables): &Cond, numbers: &TableNumbers) -> bool {
    held.as_ref()
        .is_none_or(|h| h.iter().any(|t| may_pass(t, *must_in, tables, numbers)))
}

/// ENG-1315: the loaded tables' numbers by folded last name, each with its folded namespace (`None`:
/// not known). A check compares numbers, and a table moved to another app keeps its number there under
/// another namespace or name, so a name alone never says "another table". The `bool`: whether the
/// whole name surely means this table, not one of an app that isn't loaded.
pub(crate) struct TableNumbers {
    by_name: HashMap<String, Vec<(Option<String>, i64, bool)>>,
    /// [`Model::has_every_app`].
    has_every_app: bool,
}

impl TableNumbers {
    fn of(model: &Model) -> TableNumbers {
        let scope = model.table_scope.as_deref();
        let mut out: HashMap<String, Vec<_>> = HashMap::new();
        for t in (model.workspace.tables.iter()).filter(|t| !t.is_extension_stub) {
            let namespace = scope
                .and_then(|s| s.namespace_of(&t.id))
                .map(str::to_string);
            let of_name = out.entry(t.name.fold_identifier()).or_default();
            let sure = scope.is_none_or(|s| s.surely_named_everywhere(&t.id));
            of_name.push((namespace, t.table_number, sure));
        }
        TableNumbers {
            by_name: out,
            has_every_app: model.has_every_app(),
        }
    }

    /// The numbers of the loaded tables that `name`, in [`same_table`]'s form, may mean; `None` where
    /// a whole name may mean a table that isn't loaded. A lone name's file may have a `using` that
    /// decides it, which isn't known here: the loaded tables of the name count.
    fn of_name(&self, name: &str) -> Option<HashSet<i64>> {
        let lone = !name.contains(NAMESPACE_END);
        let named = |namespace: Option<&str>, last: &str| -> Vec<Option<i64>> {
            (self.by_name.get(last).into_iter().flatten())
                .filter(|(own, _, _)| match (own, namespace) {
                    (Some(own), Some(written)) => own == written,
                    _ => true,
                })
                .map(|(_, n, sure)| (lone || *sure).then_some(*n))
                .collect()
        };
        let whole = |(namespace, last): (&str, &str)| named(Some(namespace), last);
        match name.strip_prefix(NAMESPACE_END) {
            // The declaration's quotes are lost: this may be the missing app's table `"Mill.Crate"`.
            Some(_) if !self.has_every_app => None,
            Some(dotted) => (named(None, dotted).into_iter())
                .chain(dotted.rsplit_once('.').into_iter().flat_map(whole))
                .collect(),
            None => (name.split_once(NAMESPACE_END))
                .map_or_else(|| named(None, name), whole)
                .into_iter()
                .collect(),
        }
    }

    /// Whether two different names mean tables of different numbers. With a namespace written on either
    /// side a table of each must be loaded; two lone names differ unless loaded tables share a number.
    /// `a` may be `""`, no table ([`Atom::Unset`]): its number is no table's.
    fn differ(&self, a: &str, b: &str) -> bool {
        if a.is_empty() {
            return true;
        }
        let lone = !a.contains(NAMESPACE_END) && !b.contains(NAMESPACE_END);
        let (Some(a), Some(b)) = (self.of_name(a), self.of_name(b)) else {
            return false;
        };
        (lone || !a.is_empty() && !b.is_empty()) && a.is_disjoint(&b)
    }
}

/// Whether a check that its table is (or is not) one of `tables` may pass on `held`.
pub(crate) fn may_pass(
    held: &str,
    must_be_in: bool,
    tables: &[String],
    numbers: &TableNumbers,
) -> bool {
    if must_be_in {
        (tables.iter()).any(|t| same_table(held, t) != Some(false) || !numbers.differ(held, t))
    } else {
        !tables.iter().any(|t| same_table(held, t) == Some(true))
    }
}

/// ENG-1302: whether the table a RecordRef holds is the one a check names, both folded, a written
/// namespace in front of [`NAMESPACE_END`]. `None`: not known.
///
/// AL writes a namespace in full (AL0791), so two different whole names are two declarations; whether
/// their numbers differ too is [`TableNumbers::differ`]'s to say. Two equal ones
/// may be: two dependencies that don't know each other may each have `Mill.Crate` (alc 18.0.41 accepts
/// it), and an app between them hands the record of the one to the check of the other. Two names
/// without a namespace are compared as they are. With one on one side only, the same last name may be
/// either table.
fn same_table(held: &str, checked: &str) -> Option<bool> {
    // Nothing in front: the table `"Mill.Crate"` or the `Crate` of `Mill` ([`declared_table`]).
    if let Some(dotted) = held.strip_prefix(NAMESPACE_END) {
        let may_be = match checked.split_once(NAMESPACE_END) {
            Some(whole) => dotted == whole.1 || dotted.rsplit_once('.') == Some(whole),
            None => dotted == checked || dotted.rsplit_once('.').is_some_and(|d| d.1 == checked),
        };
        return (!may_be).then_some(false);
    }
    let may_be = match (
        held.split_once(NAMESPACE_END),
        checked.split_once(NAMESPACE_END),
    ) {
        (None, None) => return Some(held == checked),
        (Some(_), Some(_)) => held == checked,
        // A table's own name may hold quotes and a dot, as a name with a namespace does.
        (Some((_, name)), None) => name == checked || checked.contains('"'),
        (None, Some((_, name))) => held == name,
    };
    (!may_be).then_some(false)
}

/// The table a record variable's declaration names, for [`same_table`]. `name` lost the quotes of a
/// lone quoted name (`parse_record_table_name`), so only one that still has some is surely one with
/// a namespace. One without a quote that has a dot and no white space may be either: it gets
/// [`NAMESPACE_END`] in front. `No. Series` is surely a table: only a quoted name holds a space.
fn declared_table(name: &str) -> String {
    match namespaced_key(name) {
        Some(whole) if name.contains('"') => whole,
        Some(_) if !name.contains(char::is_whitespace) => format!("{NAMESPACE_END}{}", lc(name)),
        _ => lc(name),
    }
}

/// ENG-159: which bindings (by position) an argument of call `cs` may see. The call reads its
/// arguments once they have all run, nested calls among them (`Check(R, MoveToVendor(R))`, sol),
/// so every binding before its end, except its own effects (its write-back and its user code,
/// anchored at its start). A call or operation chained on another (`F(R).G(R)`) shares its
/// start: the two cannot be told apart there, so both are seen (`f.shared_starts`).
fn arg_reach(f: &Facts, cs: &PCallSite) -> impl Fn(Option<(u32, u32)>) -> bool + use<> {
    let start = (cs.source_anchor.start_line, cs.source_anchor.start_column);
    let end = (cs.source_anchor.end_line, cs.source_anchor.end_column);
    let shared = f.shared_starts.contains(&start);
    move |q: Option<(u32, u32)>| q.is_none_or(|q| q < end && (shared || q != start))
}

/// The start positions two or more of `r`'s call sites or record operations share.
fn shared_starts(r: &ModelRoutine) -> HashSet<(u32, u32)> {
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let mut shared = HashSet::new();
    for a in r
        .call_sites
        .iter()
        .map(|c| &c.source_anchor)
        .chain(r.record_operations.iter().map(|o| &o.source_anchor))
    {
        let start = (a.start_line, a.start_column);
        if !seen.insert(start) {
            shared.insert(start);
        }
    }
    shared
}

/// ENG-159 Part A: what tracked local or parameter `w` of a positional routine holds at a read
/// under the evaluator's facts: its entry value and every fixed fact or callee write-back of it
/// the read sees (`seen`: [`reaches`] for a copy, [`reaches_call`] for an argument).
fn pos_val(
    f: &Facts,
    entry: &HashMap<String, Val>,
    fixed_vals: &[Val],
    passed_vals: &[Val],
    passed_at: &[(u32, u32)],
    w: &str,
    seen: impl Fn(Option<(u32, u32)>) -> bool,
) -> Val {
    let mut out = entry.get(w).cloned().unwrap_or_else(empty_val);
    for (m, (u, _, q)) in f.fixed.iter().enumerate() {
        if u == w && seen(*q) {
            out = union_val(&out, &fixed_vals[m]);
        }
    }
    for (m, (_, _, u)) in f.passed.iter().enumerate() {
        if (u == w || f.passed_members[m].iter().any(|x| x == w)) && seen(Some(passed_at[m])) {
            out = union_val(&out, &passed_vals[m]);
        }
    }
    out
}

fn initial_summary(f: &Facts) -> Summary {
    let mut s = Summary::default();
    for (name, kind) in &f.tracked {
        let a = match kind {
            VarKind::Param(p) => Atom::Param(*p),
            VarKind::Local => Atom::Unset,
            VarKind::Global => continue,
        };
        s.vars.insert(name.clone(), Atoms::from([a]));
    }
    s
}

/// What bind site `site` binds its receiver to ([`recref_alias::RecRefBind`],
/// the one list, ENG-160): `GetTable(X)` what `X` holds, `Close` no table,
/// `Open` and `Get(Id)` anything.
fn in_place_part(site: &BindSite<'_>, f: &Facts) -> Part {
    match site.how {
        // ENG-176: `X` resolved by the routine's scope (`this.X` is the global).
        RecRefBind::GetTable => match site.args.first() {
            Some(arg) => Part::Copy(text_key(f, arg)),
            None => Part::Atoms(top()),
        },
        RecRefBind::Open | RecRefBind::Get => Part::Atoms(top()),
        RecRefBind::Close => Part::Atoms(Atoms::from([Atom::Unset])),
    }
}

/// What bind site `site` leaves in its receiver: [`in_place_part`], and over known tables only
/// (ENG-1056) the table it names, where "anything" would count for nothing.
fn bind_part(site: &BindSite<'_>, f: &Facts, known_only: bool) -> Part {
    known_only
        .then(|| named_part(site, f))
        .flatten()
        .unwrap_or_else(|| in_place_part(site, f))
}

/// ENG-1056: the table bind site `site` names: `Open(Database::T)`, `GetTable(X)`,
/// `Get(X.RecordId)`. `None` when it names none.
fn named_part(site: &BindSite<'_>, f: &Facts) -> Option<Part> {
    let arg = site.args.first()?;
    match site.how {
        RecRefBind::GetTable => Some(Part::Copy(text_key(f, arg))),
        RecRefBind::Open => {
            let (kw, name) = arg.split_once("::")?;
            let table =
                namespaced_key(name).unwrap_or_else(|| lc(name.trim()).replace("\"\"", "\""));
            kw.trim()
                .eq_fold_identifier("database")
                .then(|| Part::Atoms(Atoms::from([Atom::Table(Arc::from(table))])))
        }
        RecRefBind::Get => {
            let (x, id) = arg.trim().trim_end_matches("()").rsplit_once('.')?;
            id.eq_fold_identifier("recordid")
                .then(|| Part::Copy(text_key(f, x)))
        }
        RecRefBind::Close => None,
    }
}

/// ENG-160: the variables (folded) whose table `R.Get(Id)` at `site` moves `R` to: the `X` of
/// every `Id := X.RecordId`, when `Id` is a local that only such assignments write. Measured on
/// BC 28.4, `Get(Id)` moves R to the RecordId's table (or leaves it, when it finds nothing), and a
/// RecordId keeps the table of what it was taken from. In a summary that reads each variable
/// over the whole routine, `Copy(X)` covers X at every assignment; it is the shape
/// `Id := R.RecordId; R := Other.Duplicate(); R.Get(Id)`.
/// `None` (anything) when `Id` is anything else: a parameter or global, passed to a call (it may
/// be written), a `for`/`foreach` variable (Fable on ENG-160), or written another way.
fn get_id_sources(
    r: &ModelRoutine,
    site: &BindSite<'_>,
    own_id_tables: &HashSet<Box<str>>,
) -> Option<Vec<String>> {
    let [id] = site.args else {
        return None;
    };
    let id = lc(id);
    if !r
        .variables
        .iter()
        .any(|v| lc(&v.name) == id && !v.is_parameter && v.scope.as_deref() == Some("local"))
    {
        return None;
    }
    if r.call_sites
        .iter()
        .any(|cs| cs.argument_texts.iter().any(|a| lc(a) == id))
    {
        return None;
    }
    fn loops_over(n: &PCFNNode, id: &str) -> bool {
        use crate::program::body::features::ValueFact;
        let is_loop = matches!(n.kind.as_str(), "for" | "foreach");
        let var = match n.value_fact() {
            Some(ValueFact::LoopVar(v)) => Some(v.as_str()),
            _ => None,
        };
        (is_loop && var.is_none_or(|v| v == id))
            || [&n.condition_leaves, &n.children, &n.else_children]
                .into_iter()
                .flatten()
                .flatten()
                .any(|c| loops_over(c, id))
    }
    if r.statement_tree
        .as_deref()
        .is_none_or(|t| loops_over(t, &id))
    {
        return None;
    }
    // `X.RecordId` must be X's own record ID. It is on a RecordRef (no fields of its own). On a
    // record it is a FIELD when X's table has one of that name (AL binds the field; alc
    // 18.0.41), which may hold any record's ID (Fable on ENG-160): a record counts only when its
    // table is resolved and has no such field, its loaded extensions' fields included
    // (`own_id_tables`). Anything else, or a table not resolved, is no source.
    let recordref = |x: &str| {
        r.variables
            .iter()
            .any(|v| lc(&v.name) == x && v.declared_type.trim().eq_fold_identifier("recordref"))
            || r.record_variables.iter().any(|v| {
                lc(&v.name) == x
                    && v.table_id
                        .as_deref()
                        .is_some_and(|t| own_id_tables.contains(t))
            })
    };
    let mut out = Vec::new();
    for a in r.var_assignments.iter().filter(|a| lc(&a.lhs_name) == id) {
        match &a.rhs_member {
            Some((x, m)) if m.eq_fold_identifier("recordid") && recordref(&lc(x)) => {
                out.push(lc(x));
            }
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Whether call `cs` runs on the caller's own instance: `Proc(…)`,
/// `this.Proc(…)` or `CurrCodeunit.Proc(…)` (the target must be in the same
/// object).
fn on_self(cs: &PCallSite) -> bool {
    match &cs.callee {
        PCallee::Bare { .. } => true,
        PCallee::Member { receiver, .. } => {
            matches!(lc(receiver).as_str(), "this" | "currcodeunit")
        }
        _ => false,
    }
}

/// A platform method or function that hands a value back through an
/// argument (`Dict.Get(Key, Value)`, `List.Get(I, Value)`, `Evaluate(X, …)`):
/// it may rebind a Variant passed to it.
fn writes_arguments(cs: &PCallSite) -> bool {
    match &cs.callee {
        PCallee::Member { method, .. } => {
            let m = method.fold_identifier();
            // `R.GetTable(X)` reads `X` (it binds `R`; BC 28.4: X keeps its fields). `R.SetTable(X)`
            // fills X with R's row but never changes the TABLE a Variant holds, which is what this
            // flow tracks: a Variant of R's table gets the row, one of another table, or holding no
            // record, raises an error (ENG-139, BC 28.4: tests/bc-probes/eng139-settable).
            (m.starts_with("get") && m != "gettable")
                || m.starts_with("tryget")
                || matches!(
                    m.as_str(),
                    "record" | "read" | "readfrom" | "selecttoken" | "value" | "remove"
                )
        }
        // ENG-266: an own `Evaluate` / `CopyArray` procedure is an ordinary call. (An
        // undecided site never gets here: it is an open site, which every caller reads first.)
        PCallee::Bare { name } => {
            cs.platform() != PlatformBinding::Declared
                && matches!(lc(name).as_str(), "evaluate" | "copyarray")
        }
        _ => true,
    }
}

/// B6: whether `cs` is a report's static save, print or execute, or a
/// query's static save, through its keyword (`Report.SaveAs(Id, …, RecRef)`,
/// `Report.Print(…)`, `Query.SaveAsCsv(…)`). They resolved as catalog
/// builtins until B6 made them object runs
/// ([`crate::program::resolve::dataset::keyword_run_kind`]): a static one now
/// reaches the object's triggers, a dynamic one no target at all, and either
/// read as a call that may rebind its arguments. They are still platform
/// methods, which cannot rebind a RecordRef or Variant passed to them (the
/// object's triggers get their own record); [`RecRefFlow::new`] reads them as
/// builtins. Losing that costs a routine that saves or prints reports most of
/// its literal pruning (`explain` then lists tables it cannot write).
/// (`Report.Run(Id)` and `Xmlport.Import(…)`, object runs from the start,
/// keep their own reading.)
fn is_platform_run_site(cs: &PCallSite) -> bool {
    use al_syntax::ir::ObjectKind;
    // ENG-382 (design §3.2): an undecided one may be a user procedure: it stays open.
    let PCallee::Member { receiver, method } = &cs.callee else {
        return false;
    };
    if !cs.platform_firm() {
        return false;
    }
    let method = method.fold_identifier();
    let kind =
        crate::program::resolve::dataset::keyword_run_kind(&receiver.fold_identifier(), &method);
    match kind {
        Some(ObjectKind::Report) => {
            crate::program::resolve::dataset::is_report_output_method(&method)
        }
        Some(ObjectKind::Query) => true,
        _ => false,
    }
}

/// An unresolved call that cannot rebind a RecordRef or Variant passed to it:
/// a method of a platform value (a record, a RecordRef, a FieldRef…) or an
/// object's static run/save (`Report.SaveAs(…, RecRef)`), or `Format`.
fn keeps_unresolved(r: &ModelRoutine, cs: &PCallSite) -> bool {
    // An undecided site never gets here: its edge is unresolved, so it is an open site
    // (ENG-382, design §3.2), which every caller reads first.
    match &cs.callee {
        PCallee::Member { receiver, method } => {
            let x = lc(receiver);
            // ENG-176: the receiver by the routine's scope (`this.X` is the global).
            let scope = crate::program::model::recref_alias::HolderScope::of(r);
            if let Some(v) = scope.text(receiver).map(|h| scope.variable(h.key)) {
                let t = v.declared_type.trim().fold_identifier();
                // An object variable's unresolved method could do anything.
                return ![
                    "codeunit",
                    "page",
                    "report",
                    "xmlport",
                    "query",
                    "interface",
                    "dotnet",
                ]
                .iter()
                .any(|k| t.starts_with(k));
            }
            if r.record_variables.iter().any(|v| lc(&v.name) == x) {
                return true;
            }
            // A RecordRef method on a named return value (`procedure
            // GetRecRef(…) RecRef: RecordRef` … `RecRef.GetTable(RecVariant)`):
            // it reads its argument.
            if r.return_type
                .as_deref()
                .is_some_and(|t| t.trim().eq_fold_identifier("recordref"))
                && matches!(
                    method.fold_identifier().as_str(),
                    "gettable" | "settable" | "setview" | "setposition" | "copy"
                )
            {
                return true;
            }
            matches!(x.as_str(), "report" | "page" | "xmlport")
                && matches!(
                    method.fold_identifier().as_str(),
                    "run"
                        | "runmodal"
                        | "saveas"
                        | "print"
                        | "execute"
                        | "saveasxml"
                        | "saveaspdf"
                        | "saveasexcel"
                        | "saveasword"
                        | "saveashtml"
                )
        }
        // Text formatting and dialogs read their values (ENG-266: not an own
        // procedure of the name).
        PCallee::Bare { name } => {
            cs.platform() != PlatformBinding::Declared
                && matches!(
                    lc(name).as_str(),
                    "format" | "strsubstno" | "error" | "message" | "confirm"
                )
        }
        _ => false,
    }
}

/// G34: each top-level `if R.Number <> Database::"T" then exit;` of `r`
/// whose `R` holds, at the guard, a value the caller can name: a variable
/// nothing binds before it (no assignment, no method call on it, not passed
/// on), or any variable `anytime` says holds one value at all times (an
/// object global's instance value). Returns `(R, [T], the operation and
/// call-site ids after the guard)`.
pub(crate) fn exit_guards(
    r: &ModelRoutine,
    anytime: impl Fn(&str) -> bool,
    kept_elsewhere: KeptElsewhere,
    shadowed: &crate::program::model::recref_alias::ShadowedBuiltins,
) -> Vec<(String, Vec<String>, HashSet<String>)> {
    let mut out: Vec<(String, Vec<String>, HashSet<String>)> = Vec::new();
    let Some(tree) = r.statement_tree.as_ref() else {
        return out;
    };
    // A guard's receiver named in a routine with a `with` may be the `with` receiver's field
    // (sol on ENG-30): no exit guard is taken from it.
    if crate::program::body::features::names_opaque(Some(tree), r.body_available) {
        return out;
    }
    let top: &[PCFNNode] = match tree.kind.as_str() {
        "block" => tree.children.as_deref().unwrap_or_default(),
        _ => std::slice::from_ref(tree),
    };
    // ENG-160: the binds (`R.Get(Id)` is a record operation, not a call site), and the aliases
    // a bind may go through (`A := R; A.Get(Id)`: one handle).
    let sites = bind_sites(r);
    // ENG-176: every name by the routine's scope (`this.G` is the global, a quoted local named
    // `"this.G"` is that local).
    let scope = crate::program::model::recref_alias::HolderScope::of(r);
    let aliases =
        crate::program::model::recref_alias::AliasClasses::of(scope, &r.var_assignments, |_| true);
    // ENG-159: the classes that also join every parameter and global (`for_routine`: a caller
    // may pass one record as two parameters, `Twice(R, R)`), and the sound rule's retainable
    // holders (a record kept elsewhere may be rebound by a place that may run user code;
    // `RetainedNumber`: `Store.Rebind(); if A.Number <> …`).
    let kept = crate::program::model::recref_alias::AliasClasses::for_routine(r, shadowed);
    // ENG-189's kept binds are not added here: a holder joined to the guard's by a call is bound
    // before the guard by that call (`bound_before` below). A `foreach` element of a holder list
    // shares the guard's record without any call (BC 28.4); holder containers are ENG-161's
    // (Fable r1 on ENG-189: `foreach L in Refs do L.GetTable(D)` before the guard).
    let user_code = match kept_elsewhere {
        KeptElsewhere::AnyExternal => {
            crate::program::model::recref_alias::user_code_points(r, shadowed)
        }
        KeptElsewhere::Nothing => Vec::new(),
    };
    for (n, stmt) in top.iter().enumerate() {
        let (Some((rec, tables)), Some((line, col, ..))) =
            (stmt.table_exit_guard(), stmt.source_range)
        else {
            continue;
        };
        let before = |a: &crate::program::body::features::PAnchor| {
            (a.start_line, a.start_column) < (line, col)
        };
        // Bound before the guard through any member of its alias class: an assignment, a call
        // it is passed to or called on, a `Get` (ENG-160: a local's guard otherwise reads its
        // `Unset` entry, sol), or an assignment into an array of holders (any may be shared).
        // The class includes every parameter and global the routine may share a record with
        // (ENG-159: `Twice(R, R)`'s `B.GetTable(L)` rebinds `A`; exposed once arguments are read
        // at their call), and a place that may run user code while the record may be kept
        // elsewhere binds it too.
        // The guard's record is a logical name (the walk strips its quotes).
        let Some(rec_key) = scope.logical(rec) else {
            continue;
        };
        let members: HashSet<crate::program::model::recref_alias::HolderKey> = aliases
            .members(rec_key)
            .into_iter()
            .chain(kept.members(rec_key))
            .collect();
        let named = |t: &str| scope.text(t).is_some_and(|h| members.contains(&h.key));
        let bound_before = !anytime(rec)
            && (r.var_assignments.iter().any(|a| {
                before(&a.source_anchor)
                    && (named(&a.lhs_text)
                        || crate::program::model::recref_alias::into_holder_array(r, a))
            }) || r.call_sites.iter().any(|cs| {
                before(&cs.source_anchor)
                    && (cs.argument_texts.iter().any(|a| named(a))
                        // ENG-175: a ternary leaf may be the receiver or argument.
                        || cs.ternary_holders().iter().any(|a| named(a))
                        || matches!(&cs.callee, PCallee::Member { receiver, .. }
                            if named(receiver)))
            }) || sites
                .iter()
                .any(|s| s.call.is_none() && named(s.receiver) && before(s.anchor))
                || user_code
                    .iter()
                    .any(|p| p.at < (line, col) && kept.rebinds_at(rec_key, p.runs)));
        if bound_before {
            continue;
        }
        let mut ids = HashSet::new();
        for later in &top[n + 1..] {
            subtree_ids(later, &mut ids);
        }
        out.push((rec.clone(), tables.clone(), ids));
    }
    out
}

/// The operation and call-site ids in `node`'s subtree.
pub(super) fn subtree_ids(node: &PCFNNode, out: &mut HashSet<String>) {
    for id in [&node.operation_id, &node.callsite_id]
        .into_iter()
        .flatten()
    {
        out.insert(id.clone());
    }
    for c in node
        .condition_leaves
        .iter()
        .chain(&node.children)
        .chain(&node.else_children)
        .flatten()
    {
        subtree_ids(c, out);
    }
}

/// Whether positions `a` and `b` of one routine lie in different branches of
/// one `if` or `case` that no loop encloses, so neither runs after the other
/// in one call.
fn exclusive(n: &PCFNNode, a: (u32, u32), b: (u32, u32)) -> bool {
    let holds = |c: &PCFNNode, p: (u32, u32)| {
        c.source_range
            .is_some_and(|(sl, sc, el, ec)| (sl, sc) <= p && p < (el, ec))
    };
    if matches!(n.kind.as_str(), "while" | "repeat" | "for" | "foreach") {
        return false;
    }
    let branches: Vec<&PCFNNode> = match n.kind.as_str() {
        "if" => n
            .children
            .iter()
            .chain(&n.else_children)
            .flatten()
            .collect(),
        "case" => n.children.iter().flatten().collect(),
        _ => Vec::new(),
    };
    let (ba, bb) = (
        branches.iter().position(|c| holds(c, a)),
        branches.iter().position(|c| holds(c, b)),
    );
    if let (Some(x), Some(y)) = (ba, bb)
        && x != y
    {
        return true;
    }
    n.children
        .iter()
        .chain(&n.else_children)
        .flatten()
        .find(|c| holds(c, a) && holds(c, b))
        .is_some_and(|c| exclusive(c, a, b))
}

/// Whether `V.GetTable(X)` at `cs` runs only past an exit guard that `V`
/// held table `T`, with `X` a record of table `T`: `V` then already held `T`,
/// so the rebinding adds no table (a routine that leaves unless `V` holds a
/// Sales Header, and later puts its own Sales Header back in `V`).
fn rebinds_to_guarded(
    r: &ModelRoutine,
    guards: &[(String, Vec<String>, HashSet<String>)],
    site_id: &str,
    v: &str,
    part: &Part,
) -> bool {
    let Part::Copy(x) = part else {
        return false;
    };
    let Some(table) = r
        .record_variables
        .iter()
        .find(|rv| lc(&rv.name) == *x)
        .and_then(|rv| rv.table_name.as_deref())
        .map(lc)
    else {
        return false;
    };
    guards.iter().any(|(rec, tables, ids)| {
        rec == v && tables.len() == 1 && tables[0] == table && ids.contains(site_id)
    })
}

/// ENG-683: the tracked names in a fixed order. `tracked` is a hash map, and the facts built
/// from it are evaluated in push order under a budget: two builds of one routine must push them
/// alike, or a budget cut could fall on another call (sol, ENG-683 review).
fn sorted_tracked(f: &Facts) -> Vec<String> {
    let mut names: Vec<String> = f.tracked.keys().cloned().collect();
    names.sort();
    names
}

fn facts_of(
    r: &ModelRoutine,
    obj_in_place: &HashSet<String>,
    own_id_tables: &HashSet<Box<str>>,
    kept: KeptElsewhere,
    known_only: bool,
    shadowed: &crate::program::model::recref_alias::ShadowedBuiltins,
) -> Facts {
    let mut f = Facts {
        shared_starts: shared_starts(r),
        ..Facts::default()
    };
    for v in r.variables.iter() {
        if !is_tracked_type(&v.declared_type) {
            continue;
        }
        let kind = if v.is_parameter {
            match v.parameter_index {
                Some(p) => VarKind::Param(p),
                None => continue,
            }
        } else if v.scope.as_deref() == Some("global") {
            VarKind::Global
        } else {
            VarKind::Local
        };
        // ENG-176: the declared name as is (logical, folded): `lc` would strip a `this.` the
        // name holds (a quoted local `"this.G"` is `this.g`, not `g`).
        f.tracked.insert(v.name.fold_identifier(), kind);
    }
    f.text_names = text_names_of(r);
    f.opaque =
        crate::program::body::features::names_opaque(r.statement_tree.as_deref(), r.body_available);
    if f.opaque {
        let names = sorted_tracked(&f);
        for n in names {
            f.fixed.push((n.clone(), Part::Atoms(top()), None));
            f.alias_shared.insert(n);
        }
    }
    if f.tracked.is_empty() {
        return f;
    }
    let guards = exit_guards(
        r,
        |n| f.tracked.get(n) == Some(&VarKind::Global),
        kept,
        shadowed,
    );
    // Aliases: `A := B` between tracked variables shares one RecordRef (a
    // Variant holds the reference), unlike `A := B.Duplicate()`. Rebinding one
    // in place (`Open`, `GetTable`…) after the assignment rebinds every member
    // of its alias class, so each member may then hold anything. An object
    // global rebound in place in any routine of the object may be at any time.
    let mut in_place: InPlace = HashMap::new();
    let sites = bind_sites(r);
    for site in &sites {
        let x = text_key(&f, site.receiver);
        if f.tracked.contains_key(&x) {
            let at = (site.anchor.start_line, site.anchor.start_column);
            // A `Get` whose record ID's sources the routine names moves the shared handle to
            // one of their tables, for every member of the class alike (real code
            // hands its RecRef to a Variant before its `Get` of a saved ID).
            let parts = match (site.how, site.call) {
                (RecRefBind::Get, None) => get_id_sources(r, site, own_id_tables)
                    .map(|xs| xs.into_iter().map(Part::Copy).collect::<Vec<_>>()),
                _ => None,
            }
            .unwrap_or_else(|| vec![bind_part(site, &f, known_only)]);
            let entry = in_place.entry(x).or_default();
            for part in parts {
                entry.push((at, part));
            }
        }
    }
    // The alias classes (one source, ENG-145: `program::model::recref_alias`): the routine's own
    // `A := B`, and every parameter and global joined (a caller may pass one record twice,
    // `Victim(R, R)`, or have aliased two globals: sol round 2).
    // ENG-176: the classes are keyed by `HolderKey`; a tracked name is its variable's declared
    // name, and a key's name is that name only when the name resolves back to it (a global a
    // local hides is no tracked variable: its name is the local's).
    let scope = crate::program::model::recref_alias::HolderScope::of(r);
    let name_of = |k: crate::program::model::recref_alias::HolderKey| -> Option<String> {
        let n = &scope.variable(k).name;
        (scope.logical(n) == Some(k)).then(|| n.clone())
    };
    let holders: Vec<(crate::program::model::recref_alias::HolderKey, bool)> = sorted_tracked(&f)
        .iter()
        .filter_map(|n| Some((scope.logical(n)?, !matches!(f.tracked[n], VarKind::Local))))
        .collect();
    // ENG-1056: over known tables only, a bind counts for the holders the routine itself joins
    // (`A := R`), not for each one some caller or callee MAY have joined: a table bound through
    // an unrelated holder would pass the check.
    let classes = if known_only {
        crate::program::model::recref_alias::AliasClasses::of(scope, &r.var_assignments, |k| {
            holders.iter().any(|(h, _)| *h == k)
        })
    } else {
        crate::program::model::recref_alias::AliasClasses::build(r, &holders, false, shadowed)
    };
    // A whole variable's tracked name from source text (`None`: an element, a member, a global a
    // local hides, an untracked name).
    let tracked_of = |text: &str| -> Option<String> {
        scope
            .text(text)
            .filter(|h| !h.indexed)
            .and_then(|h| name_of(h.key))
    };
    // A copy of a tracked variable reads it; a copy of anything else (a global a local hides,
    // an untracked name) may hold anything.
    let part_of =
        |a: &crate::program::body::features::PVarAssignment| match (&a.rhs_text, &a.rhs_member) {
            (Some(w), _) => tracked_of(w).map_or_else(|| Part::Atoms(top()), Part::Copy),
            (None, Some((w, m))) if m == "duplicate" => Part::Copy(lc(w)),
            _ => Part::Atoms(top()),
        };
    for a in &r.var_assignments {
        if let Some(h) = scope.text(&a.lhs_text)
            && let crate::program::model::recref_alias::HolderKey::Global(_) = h.key
            && !h.indexed
        {
            let v = scope.variable(h.key);
            if scope.logical(&v.name) != Some(h.key) && is_tracked_type(&v.declared_type) {
                f.hidden_global_writes
                    .push((v.name.fold_identifier(), part_of(a)));
                continue;
            }
        }
        let Some(l) = tracked_of(&a.lhs_text).filter(|l| f.tracked.contains_key(l)) else {
            // ENG-160 (sol): `Slot[1] := R` shares R's record with an array slot, which the flow
            // does not track (`recref_alias::into_holder_array`): each holder may hold anything
            // from there on.
            if crate::program::model::recref_alias::into_holder_array(r, a) {
                let at = (a.source_anchor.start_line, a.source_anchor.start_column);
                let names = sorted_tracked(&f);
                for w in names {
                    f.alias_shared.insert(w.clone());
                    f.fixed.push((w, Part::Atoms(top()), Some(at)));
                }
            }
            continue;
        };
        let at = (a.source_anchor.start_line, a.source_anchor.start_column);
        f.fixed.push((l, part_of(a), Some(at)));
    }
    {
        for root in classes
            .names()
            .map(|n| classes.root(n))
            .collect::<BTreeSet<_>>()
        {
            let keys = classes.members(root);
            let assigns: Vec<(u32, u32)> = classes
                .assignments
                .iter()
                .filter(|(l, _)| keys.contains(l))
                .map(|(_, p)| *p)
                .collect();
            // A class holding a parameter or global shares from entry: every rebinding of a
            // member may follow (sol round 2 on ENG-145).
            let from_entry = keys.iter().any(|&m| classes.is_external(m));
            let owned: Vec<String> = keys.iter().filter_map(|&k| name_of(k)).collect();
            let members: Vec<&String> = owned.iter().collect();
            // What a rebinding that may run after an alias assignment binds.
            let mut shared: Vec<(Part, Option<(u32, u32)>)> = Vec::new();
            for m in &members {
                if f.tracked.get(*m) == Some(&VarKind::Global) && obj_in_place.contains(*m) {
                    shared.push((Part::Atoms(top()), None));
                }
                for (s, part) in in_place.get(*m).into_iter().flatten() {
                    let may_follow = from_entry
                        || assigns.iter().any(|&p| {
                            !r.statement_tree
                                .as_ref()
                                .is_some_and(|t| exclusive(t, p, *s))
                        });
                    if may_follow {
                        shared.push((part.clone(), Some(*s)));
                    }
                }
            }
            for m in members {
                if !shared.is_empty() {
                    f.alias_shared.insert(m.clone());
                }
                for (part, at) in &shared {
                    f.fixed.push((m.clone(), part.clone(), *at));
                }
            }
        }
    }
    // ENG-160: a `Get` on a tracked RecordRef is a record operation, not a call site. It moves
    // the RecordRef to the record ID's table: what the ID was taken from, when the routine
    // alone says ([`get_id_sources`]), else anything.
    for site in sites.iter().filter(|s| s.call.is_none()) {
        let v = text_key(&f, site.receiver);
        if f.tracked.contains_key(&v) {
            let at = Some((site.anchor.start_line, site.anchor.start_column));
            match get_id_sources(r, site, own_id_tables) {
                Some(xs) => {
                    for x in xs {
                        f.fixed.push((v.clone(), Part::Copy(x), at));
                    }
                }
                None => {
                    let part = bind_part(site, &f, known_only);
                    f.fixed.push((v, part, at));
                }
            }
        }
    }
    // sol round 2 on ENG-145 (ENG-159): a place that may run user code may rebind a record
    // retained elsewhere (a SingleInstance store, a caller's alias): every retainable variable
    // may hold anything from there on. A call, or a record operation that fires a trigger or a
    // table event (`recref_alias::user_code_points`). Only for records `kept` says may be kept.
    // ENG-189: an in-place bind through a holder retainable there too (it may share the record
    // of any other retainable holder: `L := Same(R); L.GetTable(Doc)`).
    let user_code = match kept {
        KeptElsewhere::AnyExternal => {
            let mut v = crate::program::model::recref_alias::user_code_points(r, shadowed);
            v.extend(crate::program::model::recref_alias::kept_bind_points(
                r, &classes,
            ));
            v
        }
        KeptElsewhere::Nothing => Vec::new(),
    };
    // "Anything" absorbs every other value, so a holder needs one such fact per set of conditions
    // (G35) for the reads after it: a later place under the same conditions that starts after an
    // earlier kept one ENDED adds nothing (every read that sees it sees the earlier one too: a
    // copy before it, an argument of a call it is nested in, `arg_reach`). A place nested in
    // another's arguments is kept: the outer call's own argument read skips the outer place but
    // sees the nested one. Without this a routine with U such places and H holders made U x H
    // facts, which every summary round and positional read scanned (cdo-speed: prove x2.2).
    let regions_early = cond_regions(r, &f.tracked);
    let conds_of = |p: (u32, u32)| -> Vec<Cond> {
        regions_early
            .iter()
            .filter(|(from, to, _)| *from <= p && p < *to)
            .map(|(_, _, c)| c.clone())
            .collect()
    };
    let mut user_code = user_code;
    user_code.sort_by_key(|p| (p.at, p.runs));
    let mut kept_until: HashMap<(String, Vec<Cond>), (u32, u32)> = HashMap::new();
    for p in user_code {
        let at = Some(p.at);
        let conds = conds_of(p.at);
        let mut rebound: Vec<String> = p.rebinds(&classes).filter_map(&name_of).collect();
        rebound.sort();
        for v in rebound {
            f.alias_shared.insert(v.clone());
            let key = (v.clone(), conds.clone());
            if kept_until.get(&key).is_some_and(|&end| end <= p.at) {
                continue;
            }
            kept_until.insert(key, p.runs);
            f.fixed.push((v.clone(), Part::Atoms(top()), at));
        }
    }
    for (ci, cs) in r.call_sites.iter().enumerate() {
        let at = Some((cs.source_anchor.start_line, cs.source_anchor.start_column));
        // ENG-175: a leaf of a ternary receiver or argument may be the handle this call rebinds
        // or hands on (BC 28.4: the chosen branch's), so it and its aliases may hold anything
        // from here on; a global a local hides is one of the object's global writes.
        for t in cs.ternary_holders() {
            if let Some(h) = scope.text(t)
                && let crate::program::model::recref_alias::HolderKey::Global(_) = h.key
                && !h.indexed
            {
                let g = scope.variable(h.key);
                if scope.logical(&g.name) != Some(h.key) && is_tracked_type(&g.declared_type) {
                    f.hidden_global_writes
                        .push((g.name.fold_identifier(), Part::Atoms(top())));
                    continue;
                }
            }
            let Some(v) = tracked_of(t).filter(|v| f.tracked.contains_key(v)) else {
                continue;
            };
            let members: Vec<String> = scope
                .logical(&v)
                .map(|key| classes.members(key))
                .unwrap_or_default()
                .into_iter()
                .filter_map(&name_of)
                .filter(|m| f.tracked.contains_key(m))
                .chain(std::iter::once(v))
                .collect();
            for w in members {
                f.alias_shared.insert(w.clone());
                f.fixed.push((w, Part::Atoms(top()), at));
            }
        }
        if let PCallee::Member { receiver, .. } = &cs.callee {
            let v = text_key(&f, receiver);
            if f.tracked.contains_key(&v) {
                if let Some(site) = sites.iter().find(|s| s.id == cs.id) {
                    let part = bind_part(site, &f, known_only);
                    if !rebinds_to_guarded(r, &guards, &cs.id, &v, &part) {
                        f.fixed.push((v, part, at));
                    }
                }
                continue;
            }
        }
        // ENG-266: an own `Clear` / `ClearAll` procedure resets nothing. ENG-382: nor an
        // undecided one (a reset is a kill: it needs the firm reading).
        if let PCallee::Bare { name } = &cs.callee
            && cs.platform_firm()
        {
            match lc(name).as_str() {
                "clear" => {
                    if let Some(v) = cs.argument_texts.first().map(|a| text_key(&f, a))
                        && f.tracked.contains_key(&v)
                    {
                        f.fixed
                            .push((v, Part::Atoms(Atoms::from([Atom::Unset])), at));
                    }
                    continue;
                }
                "clearall" => {
                    for v in sorted_tracked(&f) {
                        if f.tracked.get(&v) == Some(&VarKind::Global) {
                            f.fixed
                                .push((v, Part::Atoms(Atoms::from([Atom::Unset])), at));
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        for (k, a) in cs.argument_texts.iter().enumerate() {
            let Some(v) = tracked_of(a).filter(|v| f.tracked.contains_key(v)) else {
                continue;
            };
            {
                // A callee's rebinding moves the one handle every alias shares (Fable on
                // ENG-159: `A := RR; Mut(RR); Guarded(A)`), as an in-place bind does.
                let members: Vec<String> = scope
                    .logical(&v)
                    .map(|key| classes.members(key))
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(&name_of)
                    .filter(|m| *m != v && f.tracked.contains_key(m))
                    .collect();
                f.alias_shared.extend(members.iter().cloned());
                f.passed.push((ci, k, v));
                f.passed_members.push(members);
            }
        }
    }
    // G35: the conditions each fact runs under.
    let regions = cond_regions(r, &f.tracked);
    let conds_at = |at: Option<(u32, u32)>| -> Vec<Cond> {
        let Some(p) = at else {
            return Vec::new();
        };
        regions
            .iter()
            .filter(|(from, to, _)| *from <= p && p < *to)
            .map(|(_, _, c)| c.clone())
            .collect()
    };
    f.fixed_conds = f.fixed.iter().map(|(_, _, at)| conds_at(*at)).collect();
    f.passed_conds = f
        .passed
        .iter()
        .map(|(ci, _, _)| {
            let a = &r.call_sites[*ci].source_anchor;
            conds_at(Some((a.start_line, a.start_column)))
        })
        .collect();
    if !regions.is_empty() {
        let checked = r.call_sites.iter().enumerate().map(|(ci, cs)| {
            let a = &cs.source_anchor;
            (ci, conds_at(Some((a.start_line, a.start_column))))
        });
        f.checked_calls = checked.filter(|(_, c)| !c.is_empty()).collect();
    }
    f
}

/// G35: the regions of `r` that run only under a condition on a tracked
/// RecordRef's table: each branch of a `case R.Number of Database::"T": …`
/// (an `else` for the tables no branch names, when every branch names
/// tables), and what follows a top-level `if R.Number <> Database::"T" then
/// exit;`. The condition is on the table `R` holds when the `case` or the
/// guard runs, which is one of the tables `R` may hold at all.
fn cond_regions(r: &ModelRoutine, tracked: &HashMap<String, VarKind>) -> Vec<CondRegion> {
    let mut out = Vec::new();
    let Some(tree) = r.statement_tree.as_ref() else {
        return out;
    };
    fn walk(n: &PCFNNode, tracked: &HashMap<String, VarKind>, out: &mut Vec<CondRegion>) {
        if n.kind == "case"
            && let Some(TableCase::On(rv)) = n.table_case()
            && tracked.contains_key(rv)
        {
            let branches: Vec<&PCFNNode> = n.children.iter().flatten().collect();
            let mut listed: Vec<String> = Vec::new();
            let mut all_named = true;
            for b in &branches {
                match b.table_case() {
                    Some(TableCase::Tables(t)) => listed.extend(t.iter().cloned()),
                    _ if b.is_case_else() => {}
                    _ => all_named = false,
                }
            }
            let listed: Arc<[String]> = listed.into();
            for b in &branches {
                let Some((sl, sc, el, ec)) = b.source_range else {
                    continue;
                };
                let cond = match b.table_case() {
                    Some(TableCase::Tables(t)) => Some((rv.clone(), true, t.clone().into())),
                    _ if b.is_case_else() && all_named => {
                        Some((rv.clone(), false, Arc::clone(&listed)))
                    }
                    _ => None,
                };
                if let Some(c) = cond {
                    out.push(((sl, sc), (el, ec), c));
                }
            }
        }
        for c in n.children.iter().chain(&n.else_children).flatten() {
            walk(c, tracked, out);
        }
    }
    walk(tree, tracked, &mut out);
    let top: &[PCFNNode] = match tree.kind.as_str() {
        "block" => tree.children.as_deref().unwrap_or_default(),
        _ => std::slice::from_ref(tree),
    };
    for stmt in top {
        if let (Some((rv, tables)), Some((_, _, el, ec))) =
            (stmt.table_exit_guard(), stmt.source_range)
            && tracked.contains_key(rv)
        {
            out.push((
                (el, ec),
                (u32::MAX, u32::MAX),
                (rv.clone(), true, tables.clone().into()),
            ));
        }
    }
    out
}

/// ENG-1056: a by-value parameter of a plain type takes a converted copy of the argument
/// (`Log.SetEMail(V)` with a `Text` parameter), so the callee has no handle to rebind.
fn is_plain_copy(p: &ModelParameter) -> bool {
    let ty = p.type_text.fold_identifier();
    let base = ty.split(['[', ' ']).find(|s| !s.is_empty()).unwrap_or("");
    !p.is_var
        && matches!(
            base,
            "text"
                | "code"
                | "integer"
                | "biginteger"
                | "decimal"
                | "boolean"
                | "date"
                | "time"
                | "datetime"
                | "duration"
                | "guid"
                | "char"
                | "byte"
                | "option"
                | "enum"
        )
}

/// G35: a by-value Variant parameter is the callee's own copy: rebinding it
/// does not reach the caller, unless an alias rebinding of a RecordRef it
/// holds does (`R := Variant; R.Open(…)`).
fn keeps_by_value(_callee: &ModelRoutine, f: &Facts, p: &ModelParameter) -> bool {
    !p.is_var
        && p.type_text.trim().eq_fold_identifier("variant")
        && !f.alias_shared.contains(&lc(&p.name))
}

#[cfg(test)]
mod eng382_tests {
    use super::*;
    use crate::engine::l5::test_support::{call_site, routine};

    fn site(callee: PCallee, p: PlatformBinding) -> PCallSite {
        let mut cs = call_site("r/cs0", "x", Vec::new());
        cs.callee = callee;
        cs.platform = p;
        cs
    }

    /// ENG-382 (design §3.2): an undecided `Report.SaveAs(…)` may be a user procedure: it
    /// stays open (not re-read as a builtin). An undecided site never reaches
    /// `keeps_unresolved` or `writes_arguments` (it is open); their platform and declared
    /// readings are pinned here.
    #[test]
    fn an_undecided_save_stays_open() {
        let r = routine("r", "procedure");
        let format = |p| {
            site(
                PCallee::Bare {
                    name: "Format".into(),
                },
                p,
            )
        };
        let save = |p| {
            site(
                PCallee::Member {
                    receiver: "Report".into(),
                    method: "SaveAs".into(),
                },
                p,
            )
        };
        let evaluate = |p| {
            site(
                PCallee::Bare {
                    name: "Evaluate".into(),
                },
                p,
            )
        };
        assert!(keeps_unresolved(&r, &format(PlatformBinding::Platform)));
        assert!(keeps_unresolved(&r, &save(PlatformBinding::Platform)));
        assert!(is_platform_run_site(&save(PlatformBinding::Platform)));
        assert!(!is_platform_run_site(&save(PlatformBinding::Undecided)));
        assert!(writes_arguments(&evaluate(PlatformBinding::Platform)));
        assert!(!writes_arguments(&evaluate(PlatformBinding::Declared)));
    }
}

/// ENG-695's tests. They enter through `evaluate`, so since ENG-709 (ENG-683 C) they run on the
/// reuse path, falling back where a run cuts; the evidence their docs record was taken before
/// reuse (it was green on both paths when ENG-709 landed).
#[cfg(test)]
mod eng695_tests {
    use super::*;
    use crate::engine::l5::literal_reach::KeptElsewhere;

    const SOURCE: &str = r#"table 50695 "SR G" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50696 "SR T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50697 "SR Other" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50698 "SR Flow"
{
    procedure Root(G: RecordRef)
    var
        A: RecordRef;
        X: RecordRef;
        Y: RecordRef;
        TG: Record "SR G";
        TT: Record "SR T";
    begin
        case G.Number of
            Database::"SR G":
                A.GetTable(TT);
        end;
        Outer(X, Inner(X, A), Y);
        G.GetTable(TG);
        A.GetTable(TT);
        X.GetTable(TT);
    end;

    procedure Cycle(var A: RecordRef; var Y: RecordRef)
    var
        X: RecordRef;
        TG: Record "SR G";
        TT: Record "SR T";
    begin
        Cycle(A, Y);
        Outer(X, Inner(X, A), Y);
        case Y.Number of
            Database::"SR G":
                X.GetTable(TG);
        end;
        A.GetTable(TT);
    end;

    procedure CondCycle(var G: RecordRef; var Y: RecordRef)
    var
        A: RecordRef;
        X: RecordRef;
        TG: Record "SR G";
        TT: Record "SR T";
    begin
        CondCycle(G, Y);
        case G.Number of
            Database::"SR G":
                A.GetTable(TT);
        end;
        Outer(X, Inner(X, A), Y);
        G.GetTable(TG);
    end;

    procedure NoCycle(var A: RecordRef; var Y: RecordRef)
    var
        X: RecordRef;
        TG: Record "SR G";
        TT: Record "SR T";
    begin
        Outer(X, Inner(X, A), Y);
        case Y.Number of
            Database::"SR G":
                X.GetTable(TG);
        end;
        A.GetTable(TT);
    end;

    local procedure Inner(var X: RecordRef; A: RecordRef): Boolean
    begin
        X := A;
        exit(true);
    end;

    local procedure Outer(X: RecordRef; B: Boolean; var Y: RecordRef)
    begin
        Y := X;
    end;

    procedure Shared(G: RecordRef)
    var
        A: RecordRef;
        X: RecordRef;
        Y: RecordRef;
        TG: Record "SR G";
        TT: Record "SR T";
    begin
        case G.Number of
            Database::"SR G":
                A.GetTable(TT);
        end;
        Pick(X, A).Take(X, Y);
        G.GetTable(TG);
        A.GetTable(TT);
        X.GetTable(TT);
    end;

    procedure Pick(var X: RecordRef; A: RecordRef): Codeunit "SR Flow"
    begin
        X := A;
    end;

    procedure Take(X: RecordRef; var Y: RecordRef)
    begin
        Y := X;
    end;
}
"#;

    /// What `y` may hold after `name` runs, each parameter entering as `input(param name)`.
    fn y_after(name: &str, input: impl Fn(&str) -> Val) -> Seen {
        y_after_in(SOURCE, name, 2, input)
    }

    /// [`y_after`] over `source`, reading `y` at the call that passes it at position `y_pos`.
    fn y_after_in(source: &str, name: &str, y_pos: usize, input: impl Fn(&str) -> Val) -> Seen {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("app.json"),
            r#"{"id":"e6950695-0000-4000-8000-000000000695","name":"ENG695","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("src/Flow.al"), source).unwrap();
        let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
            tmp.path(),
            crate::engine::l4::cone_derived::WitnessScope::All,
        );
        let model = &base.resolved;
        let flow = RecRefFlow::new(
            model,
            &tree.typed_edges,
            tree.builtin_callsites(),
            KeptElsewhere::Nothing,
        );
        assert!(flow.usable(), "precondition: the flow converged");
        let r = model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("precondition: {name} is a model routine"));
        let i = flow.index_of(&r.stable_routine_id).unwrap();
        assert!(flow.sensitive[i], "precondition: {name} is evaluated");
        assert!(
            flow.positional(i),
            "precondition: {name} is read positionally"
        );
        let mut inputs: Vec<(u32, Val)> = flow.facts[i]
            .tracked
            .iter()
            .filter_map(|(n, k)| match k {
                VarKind::Param(p) => Some((*p, input(n))),
                _ => None,
            })
            .collect();
        inputs.sort();
        CYCLE_READS.with(|c| c.set(0));
        STALE_PASSES.with(|c| c.set(0));
        EVALS.with(|c| c.set(0));
        let (_, timeline) = flow
            .evaluate(i, inputs, Vec::new())
            .expect("precondition: the evaluation settles");
        // The call reading `y` (`Outer(X, Inner(X, A), Y)`, `….Take(X, Y)`) is the only one
        // passing it at `y_pos`.
        let outer = flow.facts[i]
            .passed
            .iter()
            .find(|(_, k, v)| *k == y_pos && v == "y")
            .map(|(ci, _, _)| &r.call_sites[*ci].source_anchor)
            .map(|a| (a.start_line, a.start_column))
            .expect("precondition: the reading call passes y");
        if name == "Shared" {
            let s = (outer.0, outer.1);
            assert!(
                flow.facts[i].shared_starts.contains(&s),
                "precondition: `Pick(X, A).Take(X, Y)` shares one start: {:?}",
                flow.facts[i].shared_starts
            );
        }
        let rows: Vec<&Val> = timeline
            .iter()
            .filter(|(v, at, _)| v == "y" && *at == Some(outer))
            .map(|(_, _, val)| val)
            .collect();
        assert!(!rows.is_empty(), "precondition: Outer's row for y");
        let outer_y = rows.iter().fold(empty_val(), |acc, v| union_val(&acc, v));
        Seen {
            y: outer_y,
            cycle_reads: CYCLE_READS.with(|c| c.get()),
            stale_passes: STALE_PASSES.with(|c| c.get()),
            evals: EVALS.with(|c| c.get()),
        }
    }

    /// What one evaluation gave `y`, and the shapes it went through.
    #[derive(Debug)]
    struct Seen {
        y: Val,
        cycle_reads: u64,
        stale_passes: u64,
        evals: u64,
    }

    fn holds_t(v: &Val) -> bool {
        v.as_ref()
            .is_some_and(|s| s.iter().any(|t| t.fold_identifier().contains("sr t")))
    }

    fn table(name: &str) -> Val {
        Some(Arc::from([Arc::from(name)]))
    }

    /// ENG-695: `Outer` reads `X` before `Inner` (its nested argument) in the evaluation order,
    /// and `A` gains `SR T` at `Inner` only on the second pass (the `case` reads `G`, which a
    /// later line opens on `SR G`). No routine value grows on that pass (`A` and `X` already hold
    /// `SR T` from the last lines), so the loop stopped there and `Outer` never read `Inner`'s
    /// new write-back. The flow's own equations give `Y` `SR T`; the evaluation must reach that
    /// fixed point (ENG-683 C's "never wider than today" needs it).
    ///
    /// Today's run gave `Outer`'s `Y` only `""`: a table the code cannot hold there (the `case`
    /// sees `G`'s input, `SR Other`), so the fix widens this answer to the flow's own fixed point.
    ///
    /// Discrimination (2026-12-17): the loop breaking on `!changed` alone (no staleness check)
    /// fails: `Y` = `[""]`, 1 stale pass; restored, passes (`Y` = `["", "sr t"]`).
    #[test]
    fn a_nested_write_back_read_late_reaches_the_outer_call() {
        let s = y_after("Root", |_| table("sr other"));
        assert!(
            s.stale_passes > 0,
            "precondition: a pass read a stale argument with no routine value grown: {s:?}"
        );
        assert!(
            holds_t(&s.y),
            "Y reaches SR T at the flow's own fixed point (its equations, not the code's run): {s:?}"
        );
    }

    /// ENG-695 (the orchestrator: settle the cycle case by a test): `Cycle` calls itself first, so
    /// `A` holds `SR T` at `Inner` for real (the inner activation opens it last), and `Y` may hold
    /// `SR T` at `Outer`. The evaluation reads its own in-progress key, and the table reaches
    /// `Outer`'s row; `NoCycle` (no recursive call) is the solver control that it came through
    /// the cycle. Like the fixture, it has no recursion base case: it checks the flow's
    /// equations, not that the recursion can run.
    ///
    /// Evidence (2026-12-17): today's rule (no staleness check, no seeding) stays green: `Outer`'s
    /// `Y` = `["", "sr t"]` with 10 cycle reads and 1 stale pass it does not rerun; the fix gives
    /// the same `Y`. `NoCycle` gives `[""]`.
    #[test]
    fn a_cycle_fed_write_back_reaches_the_outer_call() {
        let s = y_after("Cycle", |_| table(""));
        assert!(
            s.cycle_reads > 0,
            "precondition: the evaluation read its own in-progress key: {s:?}"
        );
        assert!(
            holds_t(&s.y),
            "Y may hold SR T through the recursion: {s:?}"
        );
        // The control: with no recursive call, `SR T` does not reach `Outer` (it is opened only
        // after it), so `Outer`'s `SR T` above came through the cycle.
        let c = y_after("NoCycle", |_| table(""));
        assert!(
            c.y.is_some() && !holds_t(&c.y),
            "precondition: no cycle, a known value without SR T at Outer: {c:?}"
        );
    }

    /// ENG-695 (the orchestrator: a cycle feeding a condition): `CondCycle` calls itself first,
    /// and the inner activation opens `G` on `SR G` last, so for real `G` holds `SR G` at the
    /// `case`, `A` takes `SR T`, and `Inner` hands it through `X` to `Outer`'s `Y`. The condition's
    /// value arrives through the recursion. Today's rule must not miss `SR T` at `Outer`.
    ///
    /// Why it cannot be missed, by construction: a condition reads the routine's WHOLE value
    /// (`conds_hold`), and growth of that value already forces another pass under today's rule,
    /// so a condition fed by a cycle is never read stale. This test is the executable check of
    /// that. Its limit: with no clean control (the last line's `G.GetTable` makes the `case` hold
    /// even without the recursion), it shows no miss, not that the table came through the cycle.
    ///
    /// Evidence (2026-12-17): today's rule (no staleness check, no seeding) stays green: `Outer`'s
    /// `Y` = `["", "sr g", "sr t"]` with 10 cycle reads and 1 stale pass it does not rerun; the fix
    /// gives the same `Y`.
    #[test]
    fn a_cycle_fed_condition_reaches_the_outer_call() {
        let s = y_after("CondCycle", |_| table(""));
        assert!(
            s.cycle_reads > 0,
            "precondition: the evaluation read its own in-progress key: {s:?}"
        );
        assert!(
            holds_t(&s.y),
            "Y may hold SR T through the recursion and the case: {s:?}"
        );
    }

    /// ENG-695 (sol r1): `Pick(X, A).Take(X, Y)` is two calls at one start (`shared_starts`).
    /// `Take`'s argument read sees `Pick`'s write-back of `X` there (`arg_reach`), which may come
    /// after it in the evaluation order, and `A` gains `SR T` at `Pick` only on the second pass
    /// (the `case`, as in `Root`) while `A` and `X` already hold `SR T` as routine values. So only a
    /// staleness check that includes a call at a shared start makes `Take` read `SR T`.
    ///
    /// Discrimination (2026-12-17): `may_be_stale` without the shared-start case fails this
    /// test with Y = [""] and no stale pass; restored, it passes.
    #[test]
    fn a_shared_start_write_back_read_late_reaches_the_call() {
        let s = y_after_in(SOURCE, "Shared", 1, |_| table("sr other"));
        assert!(
            holds_t(&s.y),
            "Take's Y reaches SR T at the flow's own fixed point: {s:?}"
        );
    }

    /// ENG-695 (review): a chain of 20 routines, each with the nested shape and then a call to
    /// the next under the same input (`V` does not change between passes, so the next frame is
    /// the same key). A frame's first evaluation needs a second pass (`Outer` read `Inner`'s
    /// write-back stale), so the next frame is evaluated again under its key. That
    /// re-evaluation starts from the key's previous fact values (`fact_memo`) and needs one
    /// pass, as under today's rule: the chain costs O(N^2) evaluations. Starting from empty,
    /// every re-evaluation read stale on its first pass and took two, 2^N in all.
    ///
    /// Discrimination (2026-12-17): with the fix, 400 evaluations; with seeding from `fact_memo`
    /// removed, the whole budget (200,000; 199,971 stale passes): fails; restored, passes.
    /// Today's rule (neither change) also takes 400, so the fix costs this chain nothing.
    #[test]
    fn a_chain_of_nested_calls_stays_within_the_budget() {
        const N: usize = 20;
        let s = y_after_in(&chain_source(N), "C1", 2, |_| table("sr t"));
        assert!(holds_t(&s.y), "C1's Outer reads SR T from Inner: {s:?}");
        assert!(
            s.evals <= (2 * N * N) as u64,
            "the chain stays O(N^2) evaluations, far from the budget: {s:?}"
        );
    }

    /// `SOURCE` plus `C1` … `Cn`: each runs the nested shape, then calls the next with its `V`.
    fn chain_source(n: usize) -> String {
        let mut src = SOURCE
            .trim_end()
            .strip_suffix('}')
            .expect("SOURCE ends its codeunit")
            .to_string();
        for k in 1..=n {
            // The last frame's condition makes every frame sensitive (each reaches it), and it may
            // rebind `V`: a call that leaves its parameter alone is not evaluated (ENG-1056).
            let tail = if k < n {
                format!("        C{}(V);\n", k + 1)
            } else {
                "        case V.Number of\n            Database::\"SR G\":\n                V.GetTable(TT);\n        end;\n".to_string()
            };
            src.push_str(&format!(
                "\n    procedure C{k}(var V: RecordRef)\n    var\n        X: RecordRef;\n        Y: RecordRef;\n        TT: Record \"SR T\";\n    begin\n        Outer(X, Inner(X, V), Y);\n{tail}    end;\n"
            ));
        }
        src.push_str("}\n");
        src
    }

    /// ENG-695 (sol r2): an evaluation with a cut below it keeps no seed. `C1` evaluated at the
    /// depth limit cuts its call to `C2` (Top); a later, shallower evaluation of the same key
    /// must not start from that Top, so the deep one leaves no `fact_memo` entry and the shallow
    /// (uncut) one does.
    ///
    /// Discrimination (2026-12-17): `fact_memo` written whatever the cuts fails this test
    /// ("a cut evaluation keeps no seed"); restored, it passes.
    #[test]
    fn a_cut_evaluation_leaves_no_seed() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("app.json"),
            r#"{"id":"e6950695-0000-4000-8000-000000000696","name":"ENG695b","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("src/Flow.al"), chain_source(2)).unwrap();
        let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
            tmp.path(),
            crate::engine::l4::cone_derived::WitnessScope::All,
        );
        let model = &base.resolved;
        let flow = RecRefFlow::new(
            model,
            &tree.typed_edges,
            tree.builtin_callsites(),
            KeptElsewhere::Nothing,
        );
        let r = model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "C1")
            .unwrap();
        let i = flow.index_of(&r.stable_routine_id).unwrap();
        assert!(flow.sensitive[i] && flow.positional(i), "precondition");
        let inputs: Vec<(u32, Val)> = flow.facts[i]
            .tracked
            .values()
            .filter_map(|k| match k {
                VarKind::Param(p) => Some((*p, table("sr t"))),
                _ => None,
            })
            .collect();
        let key: EvalKey = (i, inputs.clone(), Vec::new());
        let mut st = EvalState {
            budget: EVAL_BUDGET,
            ..Default::default()
        };
        flow.eval_routine(&mut st, i, &inputs, &[], EVAL_DEPTH);
        assert!(
            st.cuts > 0,
            "precondition: the deep evaluation cut its callee"
        );
        assert!(
            !st.fact_memo.contains_key(&key),
            "a cut evaluation keeps no seed"
        );
        let cuts = st.cuts;
        flow.eval_routine(&mut st, i, &inputs, &[], 0);
        assert_eq!(
            st.cuts, cuts,
            "precondition: the shallow evaluation is uncut"
        );
        assert!(
            st.fact_memo.contains_key(&key),
            "an uncut evaluation keeps its seed"
        );
    }
}

/// ENG-683: a routine's facts come out in one order, however its hash maps iterate. The
/// evaluation runs them in that order under a budget, so a cut must not depend on a hash seed.
#[cfg(test)]
mod eng683_order_tests {
    use super::*;
    use crate::engine::l5::literal_reach::KeptElsewhere;

    const SOURCE: &str = r#"
table 50683 "FO T"
{
    fields { field(1; K; Integer) { } }
}

codeunit 50683 "FO Flow"
{
    var
        G1: RecordRef;
        G2: RecordRef;
        G3: RecordRef;
        G4: RecordRef;
        G5: RecordRef;
        G6: RecordRef;
        G7: RecordRef;
        G8: RecordRef;

    procedure Reset()
    begin
        G1.Close();
        ClearAll();
    end;

    procedure Alias()
    var
        A1: RecordRef;
        A2: RecordRef;
        A3: RecordRef;
        A4: RecordRef;
        A5: RecordRef;
        A6: RecordRef;
        A7: RecordRef;
        A8: RecordRef;
        T: Record "FO T";
    begin
        A1 := A2;
        A3 := A4;
        A5 := A6;
        A7 := A8;
        A2.GetTable(T);
        A4.GetTable(T);
        A6.GetTable(T);
        A8.GetTable(T);
    end;
}
"#;

    /// Each routine's fixed facts (variable, position) and passed facts (variable, members),
    /// from a fresh flow: every `RecRefFlow::new` builds new hash maps, so new seeds.
    type Order = Vec<(
        String,
        Vec<(String, Option<(u32, u32)>)>,
        Vec<(String, Vec<String>)>,
    )>;

    fn orders(runs: usize) -> Vec<Order> {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("app.json"),
            r#"{"id":"e6830683-0000-4000-8000-000000000683","name":"ENG683","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("src/Flow.al"), SOURCE).unwrap();
        let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
            tmp.path(),
            crate::engine::l4::cone_derived::WitnessScope::All,
        );
        let model = &base.resolved;
        (0..runs)
            .map(|_| {
                let flow = RecRefFlow::new(
                    model,
                    &tree.typed_edges,
                    tree.builtin_callsites(),
                    KeptElsewhere::Nothing,
                );
                ["Reset", "Alias"]
                    .iter()
                    .map(|name| {
                        let r = model
                            .workspace
                            .routines
                            .iter()
                            .find(|r| r.name == *name)
                            .unwrap_or_else(|| panic!("precondition: {name} is a model routine"));
                        let f = &flow.facts[flow.index_of(&r.stable_routine_id).unwrap()];
                        (
                            (*name).to_string(),
                            f.fixed.iter().map(|(v, _, at)| (v.clone(), *at)).collect(),
                            f.passed
                                .iter()
                                .zip(&f.passed_members)
                                .map(|((_, _, v), m)| (v.clone(), m.clone()))
                                .collect(),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    /// `ClearAll` gives a fact per global, all at one position, from `tracked` (a hash map); the
    /// four alias classes push their facts class by class, from a set of roots. Their build
    /// order is the order they are evaluated in (a routine that is not positional runs them
    /// unsorted; a positional one keeps it among facts at one position).
    ///
    /// Discrimination (2026-12-18): `ClearAll` over `f.tracked` unsorted fails it (build 1 orders
    /// Reset's eight `ClearAll` facts otherwise); the class roots back in a `HashSet` fail it
    /// too; each restored, it passes.
    #[test]
    fn a_routines_facts_come_out_in_one_order() {
        let all = orders(16);
        let first = &all[0];
        for (name, fixed, _) in first {
            assert!(
                fixed.len() >= 8,
                "precondition: {name} has 8 facts or more: {fixed:?}"
            );
        }
        let reset = &first[0].1;
        assert!(
            reset
                .iter()
                .filter(|(_, at)| *at == reset.last().unwrap().1)
                .count()
                >= 8,
            "precondition: ClearAll's 8 facts share one position: {reset:?}"
        );
        for (k, o) in all.iter().enumerate().skip(1) {
            assert_eq!(o, first, "build {k} ordered the facts otherwise");
        }
    }
}

/// ENG-683 C: a clean key's finished value answers a nested call again, and a run that cut or did
/// not settle falls back to today's evaluation.
#[cfg(test)]
mod eng683_reuse_tests {
    use super::*;
    use crate::engine::l5::literal_reach::KeptElsewhere;

    /// `D1` .. `D{n}`: each frame calls the next `calls` times with the same `V`, so the next
    /// frame's key is the same at every call; the last frame's condition on `V` makes every frame
    /// sensitive, and it may rebind `V` (a call that leaves its parameter alone is not evaluated,
    /// ENG-1056). With two calls a frame, today that is 2^n evaluations; with reuse about n.
    fn ladder(n: usize, calls: usize) -> String {
        let mut src = String::from(
            "table 50683 \"LR G\"\n{\n    fields { field(1; K; Integer) { } }\n}\n\ntable 50685 \"LR H\"\n{\n    fields { field(1; K; Integer) { } }\n}\n\ncodeunit 50684 \"LR Flow\"\n{\n",
        );
        for k in 1..=n {
            let body = if k < n {
                format!("        D{}(V);\n", k + 1).repeat(calls)
            } else {
                "        case V.Number of\n            Database::\"LR G\":\n                V.GetTable(TH);\n        end;\n".to_string()
            };
            src.push_str(&format!(
                "    procedure D{k}(var V: RecordRef)\n    var\n        TH: Record \"LR H\";\n    begin\n{body}    end;\n\n"
            ));
        }
        src.push_str("}\n");
        src
    }

    /// An answer without its timeline's order (that order varies between runs; readers union).
    type Canon = (
        std::collections::BTreeMap<String, Val>,
        Vec<(String, Option<(u32, u32)>, Val)>,
    );

    fn canon(a: &EvalAnswer) -> Option<Canon> {
        a.as_ref().map(|(vals, tl)| {
            let mut tl = tl.clone();
            tl.sort();
            (vals.clone().into_iter().collect(), tl)
        })
    }

    /// What one top-level evaluation of `name` gave, and how.
    struct Outcome {
        /// `evaluate`'s answer (the shipped path), under `budget` when given.
        answer: EvalAnswer,
        /// One run with reuse on (its raw answer, before any fallback), under `budget`.
        raw_reuse: EvalAnswer,
        /// One run with reuse off at the full budget: today's answer.
        today: EvalAnswer,
        evals: u64,
        reuses: u64,
        fallbacks: u64,
        /// Rounds of a run with reuse on (the first run `evaluate` makes).
        rounds: u64,
        /// Nested evaluations of the raw reuse run alone.
        raw_reuse_evals: u64,
    }

    /// A table set of one; `"*"` is Top (anything).
    fn table(name: &str) -> Val {
        (name != "*").then(|| Arc::from([Arc::from(name)]))
    }

    /// Evaluate `name` with each tracked parameter on the table `inputs` names (folded; `"*"`
    /// for Top).
    fn outcome(
        source: &str,
        name: &str,
        inputs: &[(&str, &str)],
        budget: Option<usize>,
    ) -> Outcome {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("app.json"),
            r#"{"id":"e6830683-0000-4000-8000-000000000684","name":"ENG683C","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("src/Flow.al"), source).unwrap();
        let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
            tmp.path(),
            crate::engine::l4::cone_derived::WitnessScope::All,
        );
        let model = &base.resolved;
        let flow = RecRefFlow::new(
            model,
            &tree.typed_edges,
            tree.builtin_callsites(),
            KeptElsewhere::Nothing,
        );
        assert!(flow.usable(), "precondition: the flow converged");
        let r = model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("precondition: {name} is a model routine"));
        let i = flow.index_of(&r.stable_routine_id).unwrap();
        assert!(flow.sensitive[i], "precondition: {name} is evaluated");
        let mut key_inputs: Vec<(u32, Val)> = inputs
            .iter()
            .map(|(v, t)| match flow.facts[i].tracked.get(*v) {
                Some(VarKind::Param(p)) => (*p, table(t)),
                k => panic!("precondition: {name}'s {v} is a tracked parameter: {k:?}"),
            })
            .collect();
        key_inputs.sort();
        let key: EvalKey = (i, key_inputs.clone(), Vec::new());
        TEST_BUDGET.with(|c| c.set(budget));
        EVALS.with(|c| c.set(0));
        REUSES.with(|c| c.set(0));
        FALLBACKS.with(|c| c.set(0));
        // The reuse run's rounds: `evaluate` runs it first; a fallback adds its own, so read
        // them from a reuse run alone below.
        let answer = flow.evaluate(i, key_inputs, Vec::new());
        let (evals, reuses, fallbacks) = (
            EVALS.with(|c| c.get()),
            REUSES.with(|c| c.get()),
            FALLBACKS.with(|c| c.get()),
        );
        EVALS.with(|c| c.set(0));
        ROUNDS.with(|c| c.set(0));
        let raw_reuse = flow.run_rounds(&key, true).0;
        let (raw_reuse_evals, rounds) = (EVALS.with(|c| c.get()), ROUNDS.with(|c| c.get()));
        TEST_BUDGET.with(|c| c.set(None));
        let today = flow.run_rounds(&key, false).0;
        Outcome {
            answer,
            raw_reuse,
            today,
            evals,
            reuses,
            fallbacks,
            rounds,
            raw_reuse_evals,
        }
    }

    fn var(a: &EvalAnswer, v: &str) -> Val {
        a.as_ref()
            .and_then(|(vals, _)| vals.get(v).cloned())
            .unwrap_or_else(|| panic!("precondition: the answer settles and tracks {v}"))
    }

    fn holds(v: &Val, t: &str) -> bool {
        v.as_ref().is_some_and(|s| s.iter().any(|x| &**x == t))
    }

    /// A 12-frame ladder needs 4,095 evaluations today; under a budget of 1,000 today's answer is
    /// cut to Top. With reuse the run takes about one evaluation per frame and makes no cut, and
    /// its whole answer (variables and timeline) equals today's at the full budget.
    ///
    /// Discrimination (2026-12-18): reuse off (the reuse check made `false`) fails it ("V is
    /// exact: evals 2000, reuses 0, fallbacks 1": both runs cut at the budget); restored, it
    /// passes.
    #[test]
    fn a_finished_key_answers_again_within_the_budget() {
        let o = outcome(&ladder(12, 2), "D1", &[("v", "lr t")], Some(1_000));
        let (evals, reuses, fallbacks) = (o.evals, o.reuses, o.fallbacks);
        assert_eq!(
            var(&o.answer, "v"),
            table("lr t"),
            "V is exact: evals {evals}, reuses {reuses}, fallbacks {fallbacks}"
        );
        assert_eq!(
            canon(&o.answer),
            canon(&o.today),
            "the whole answer is today's at the full budget"
        );
        assert!(reuses >= 11, "each frame's second call is reused: {reuses}");
        assert_eq!(fallbacks, 0, "the reuse run made no cut");
        assert!(evals <= 4 * 12, "about one evaluation per frame: {evals}");
    }

    /// `D1` evaluates `L(V)` at depth 1, then reaches the same key again at the end of a chain
    /// past `EVAL_DEPTH` (reused with reuse on, cut to Top with reuse off), then runs a chain on
    /// `W` that cuts either way. So the reuse run has a cut and falls back, and its raw answer
    /// differs from today's (`V` exact there, Top today). The answer must be today's. The early
    /// stop skips the 30 `F` frames after the cut.
    ///
    /// Discrimination (2026-12-18), each restored after and green again:
    /// - the fallback dropped (the reuse run's answer kept whatever its cuts) fails on the answer
    ///   ("the answer is today's, not the reuse run's");
    /// - the fallback run with reuse left on fails the same way;
    /// - the early stop dropped fails on the work bound ("128 evaluations": the 30 `F` frames).
    #[test]
    fn a_run_that_cuts_falls_back_to_todays_answer() {
        let o = outcome(&past_depth(), "D1", &[("w", "*")], None);
        assert!(
            var(&o.raw_reuse, "v").is_some(),
            "precondition: the reuse run reused L past the depth limit (V not Top)"
        );
        assert_eq!(var(&o.today, "v"), None, "precondition: today V is Top");
        assert_ne!(
            canon(&o.raw_reuse),
            canon(&o.today),
            "precondition: the runs differ"
        );
        assert_eq!(
            canon(&o.answer),
            canon(&o.today),
            "the answer is today's, not the reuse run's"
        );
        assert_eq!(o.fallbacks, 1, "the cut run fell back");
        // D1, L, C2..C49 and E2..E49 (E50 is cut): 98; the F chain would add 30.
        assert!(
            o.raw_reuse_evals <= 100,
            "the reuse run stops at its first cut: {} evaluations",
            o.raw_reuse_evals
        );
    }

    /// `T` calls `B` while `T` is in progress; `B` reads `T` (a partial read: in round 1 `V` is
    /// only its input) and copies `V` to `W`; then `T` rebinds `V` to `LR G`. A later round must
    /// evaluate `B` again (it read a value that grew), so B's write-back of `W` in `T` gets
    /// `LR G` too. The answer must equal today's, B's write-back row included.
    ///
    /// Discrimination (2026-12-18): both guards dropped (the partial-read check made `true` and
    /// the per-round reset removed) fails it ("the answer equals today's"), and ENG-695's
    /// `a_cycle_fed_write_back_reaches_the_outer_call` too; each guard alone dropped stays green
    /// (all nine tests pass), as review r1 argued: they guard as a pair. Restored, it passes.
    #[test]
    fn a_value_that_read_a_partial_one_is_evaluated_again() {
        let o = outcome(CYCLE, "T", &[("v", "lr t"), ("w", "lr t")], None);
        assert!(
            o.rounds >= 2,
            "precondition: the reuse run took two rounds or more: {}",
            o.rounds
        );
        assert!(
            holds(&var(&o.today, "w"), "lr g"),
            "precondition: today W holds LR G: {:?}",
            var(&o.today, "w")
        );
        assert_eq!(
            canon(&o.answer),
            canon(&o.today),
            "the answer equals today's"
        );
    }

    const CYCLE: &str = r#"
table 50683 "LR G"
{
    fields { field(1; K; Integer) { } }
}

codeunit 50685 "LR Cycle"
{
    procedure T(var V: RecordRef; var W: RecordRef)
    var
        X: RecordRef;
        TG: Record "LR G";
    begin
        B(V, W);
        V.GetTable(TG);
        case V.Number of
            Database::"LR G":
                X.GetTable(TG);
        end;
    end;

    procedure B(var V: RecordRef; var W: RecordRef)
    begin
        T(V, W);
        W := V;
    end;
}
"#;

    /// `D1(var W)` with a local `V`: `L(V)`; `C2(V)` .. `C49(V)`, whose last frame calls `L(V)` at
    /// depth 49; `E2(W)` .. `E52(W)`, a chain past the depth limit; then `F2(W)` .. `F31(W)`, 30
    /// frames the early stop skips. `V` is a local so no parameter alias carries `W`'s Top to it
    /// (sol r2: parameters share a class from entry), and `W` starts at Top so nothing grows
    /// after the cut and no second pass reads `L(V)` after the early stop (Opus r2). Each leaf may
    /// rebind its parameter: a call that leaves it alone is not evaluated (ENG-1056).
    fn past_depth() -> String {
        let leaf = |f: &str, v: &str| {
            format!(
                "    procedure {f}(var {v}: RecordRef)\n    var\n        TH: Record \"LR H\";\n    begin\n        case {v}.Number of\n            Database::\"LR G\":\n                {v}.GetTable(TH);\n        end;\n    end;\n\n"
            )
        };
        let mut src = String::from(
            "table 50683 \"LR G\"\n{\n    fields { field(1; K; Integer) { } }\n}\n\ntable 50685 \"LR H\"\n{\n    fields { field(1; K; Integer) { } }\n}\n\ncodeunit 50686 \"LR Depth\"\n{\n",
        );
        src.push_str(
            "    procedure D1(var W: RecordRef)\n    var\n        V: RecordRef;\n    begin\n        L(V);\n        C2(V);\n        E2(W);\n        F2(W);\n    end;\n\n",
        );
        src.push_str(&leaf("L", "V"));
        for k in 2..=49 {
            let next = if k < 49 {
                format!("C{}", k + 1)
            } else {
                "L".to_string()
            };
            src.push_str(&format!(
                "    procedure C{k}(var V: RecordRef)\n    begin\n        {next}(V);\n    end;\n\n"
            ));
        }
        for k in 2..52 {
            src.push_str(&format!(
                "    procedure E{k}(var W: RecordRef)\n    begin\n        E{}(W);\n    end;\n\n",
                k + 1
            ));
        }
        src.push_str(&leaf("E52", "W"));
        for k in 2..31 {
            src.push_str(&format!(
                "    procedure F{k}(var W: RecordRef)\n    begin\n        F{}(W);\n    end;\n\n",
                k + 1
            ));
        }
        src.push_str(&leaf("F31", "W"));
        src.push_str("}\n");
        src
    }
}

/// ENG-691: a builtin's platform-event edge is keyed by the builtin's own call site (where the
/// call's guards are recorded), but the subscriber takes none of the call's arguments: it is no
/// target of the call. The real events' subscribers take a Decimal or a Text, never a RecordRef,
/// so a black-box G34 flow has nothing to carry; this pins the targets map itself.
#[cfg(test)]
mod eng691_tests {
    use super::*;

    const SOURCE: &str = r#"codeunit 2000000004 "UI Helper Triggers"
{
    [BusinessEvent(false)]
    procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal)
    begin
    end;
}

codeunit 2000000007 "Filter Helper Triggers"
{
    [BusinessEvent(false)]
    procedure MakeTextFilter(var TextFilterText: Text)
    begin
    end;
}

table 50691 "PE Log"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; Code) { } }
}

codeunit 50692 "PE Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"UI Helper Triggers", 'GetDefaultRoundingPrecision', '', false, false)]
    local procedure OnPrecision(var AmountRoundingPrecision: Decimal)
    begin
        AmountRoundingPrecision := 0.01;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Filter Helper Triggers", 'MakeTextFilter', '', false, false)]
    local procedure OnTextFilter(var TextFilterText: Text)
    begin
    end;
}

codeunit 50693 "PE Calls"
{
    procedure Go(var R: RecordRef): Decimal
    begin
        R.Open(50691);
        exit(Round(1.5));
    end;

    procedure Filter(var R: RecordRef)
    var
        L: Record "PE Log";
    begin
        R.Open(50691);
        L.SetFilter(Name, '%MYTOKEN');
    end;
}
"#;

    /// For each raising call (`Round(1.5)` in `Go`, the `%MYTOKEN` `SetFilter` in `Filter`): the
    /// model holds its platform-event edge at the call's site id (the precondition), and
    /// `RecRefFlow`'s targets of that site do not hold the subscriber.
    ///
    /// Discrimination (2026-12-19): removing the PlatformEvent/TestHandler skip in
    /// `RecRefFlow::new`'s targets loop fails it (`{site}: Some([2])`: the subscriber is a target
    /// of the call); restored, it passes.
    #[test]
    fn a_platform_event_subscriber_is_no_target_of_the_raising_call() {
        use crate::program::model::taxonomy::DispatchKind;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("app.json"),
            r#"{"id":"e6910691-0000-4000-8000-000000000691","name":"ENG691","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("src/Flow.al"), SOURCE).unwrap();
        let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
            tmp.path(),
            crate::engine::l4::cone_derived::WitnessScope::All,
        );
        let model = &base.resolved;
        let flow = RecRefFlow::new(
            model,
            &tree.typed_edges,
            tree.builtin_callsites(),
            KeptElsewhere::Nothing,
        );
        let routines = &model.workspace.routines;
        let row = |name: &str| {
            routines
                .iter()
                .position(|r| r.name == name)
                .unwrap_or_else(|| panic!("precondition: {name} is a model routine"))
        };
        // The raising site's id: `Round`'s call site; `L.SetFilter` is a record operation (no
        // call site), keyed by its operation id.
        let go = &routines[row("Go")];
        let round = go
            .call_sites
            .iter()
            .find(|c| c.callee_text == "Round")
            .expect("precondition: Go calls Round")
            .id
            .as_str();
        let filter = &routines[row("Filter")];
        let set_filter = filter
            .record_operations
            .iter()
            .find(|o| o.op == "SetFilter")
            .expect("precondition: Filter calls SetFilter")
            .id
            .as_str();
        for (site, subscriber) in [(round, "OnPrecision"), (set_filter, "OnTextFilter")] {
            let sub = row(subscriber);
            assert!(
                model.calls.kept_edges().iter().any(|e| {
                    e.dispatch_kind == DispatchKind::PlatformEvent
                        && e.callsite_id == site
                        && e.one() == Some(routines[sub].id.as_str())
                }),
                "precondition: {site} raises {subscriber}'s event at its site"
            );
            assert!(
                !flow.targets.get(site).is_some_and(|t| t.contains(&sub)),
                "{site}: {:?}",
                flow.targets.get(site)
            );
        }
    }
}

/// ENG-1056: a call that cannot rebind what it is given leaves the table known, and only that.
#[cfg(test)]
mod eng1056_tests {
    use super::*;

    /// The callees every case shares.
    const CALLEES: &str = r#"
    local procedure Middle(var F: RecordRef)
    var
        M: RecordRef;
    begin
        M.Open(2);
        Link(M, F);
        case F.Number of
            Database::"LT Doc":
                F.Open(1);
        end;
    end;

    local procedure Link(var M: RecordRef; var F: RecordRef)
    begin
        case F.Number of
            Database::"LT Entry":
                Look(M);
        end;
    end;

    local procedure Look(var M: RecordRef) begin end;
    local procedure Take(var F: RecordRef) begin end;
    local procedure AsText(B: Text) begin end;
    local procedure AsCode(B: Code[20]) begin end;
    local procedure FillText(var B: Text) begin B := 'x'; end;
    local procedure AsList(B: List of [Text]) begin end;
    local procedure AsDictionary(B: Dictionary of [Text, Text]) begin end;
    local procedure AsCodeunit(B: Codeunit "LT Flow") begin end;
    local procedure AsInterface(B: Interface "LT Face") begin end;
    local procedure Reopen(var F: RecordRef) begin F.Open(1); end;
    local procedure ReopenByValue(F: RecordRef) begin F.Open(1); end;
    local procedure ReopenVariant(B: Variant) var F: RecordRef; begin F := B; F.Open(1); end;
    local procedure TextAndRecord(B: Text; var F: RecordRef) begin F.Open(1); end;
}
"#;

    /// A codeunit of its own: where a procedure rebinds a global, every `var` RecordRef of the
    /// codeunit may be that global.
    const HELD: &str = r#"
    local procedure Take(var F: RecordRef) begin end;
    local procedure TextAndHeld(B: Text) begin Held.Open(1); end;
}
"#;

    /// What `R`, bound to the entry, holds after a call. Kept: a callee
    /// that hands its parameters on unchanged, and a by-value plain type, which is a copy.
    /// Anything: a real rebinding, the record reached another way beside the plain copy (a second
    /// argument, a global stored earlier), and every type that may share the handle.
    #[test]
    fn a_call_that_cannot_rebind_keeps_the_table() {
        // `""`: what the local `R` holds before its first bind.
        let entry = Some(vec!["", "lt entry"]);
        let cases = [
            ("V := R; Held := R; TextAndHeld(V)", None),
            ("M.Open(2); Link(M, R)", entry.clone()),
            ("Middle(R)", entry.clone()),
            ("FillText(T)", entry.clone()),
            ("V := R; AsText(V)", entry.clone()),
            ("V := R; AsCode(V)", entry),
            ("Reopen(R)", None),
            ("ReopenByValue(R)", None),
            ("V := R; ReopenVariant(V)", None),
            ("V := R; TextAndRecord(V, R)", None),
            ("V := R; AsList(V)", None),
            ("V := R; AsDictionary(V)", None),
            ("V := R; AsCodeunit(V)", None),
            ("V := R; AsInterface(V)", None),
        ];
        let mut src = String::from(
            "table 50101 \"LT Entry\" { fields { field(1; K; Integer) { } } }\ntable 50102 \"LT Doc\" { fields { field(1; K; Integer) { } } }\ninterface \"LT Face\" { }\ncodeunit 50112 \"LT Held\"\n{\n    var\n        Held: RecordRef;\n",
        );
        for (k, (call, _)) in cases.iter().enumerate() {
            src.push_str(&format!(
                "\n    procedure Case{k}()\n    var\n        Entry: Record \"LT Entry\";\n        R: RecordRef;\n        M: RecordRef;\n        V: Variant;\n        T: Text;\n    begin\n        R.GetTable(Entry);\n        {call};\n        Take(R);\n    end;\n"
            ));
            if k == 0 {
                src.push_str(HELD);
                src.push_str("codeunit 50111 \"LT Flow\"\n{\n");
            }
        }
        src.push_str(CALLEES);
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("app.json"),
            r#"{"id":"10561056-0000-4000-8000-000000001056","name":"ENG1056","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("src/Flow.al"), src).unwrap();
        let (base, tree) = crate::engine::l5::digest::wave2_index_tests::tree_over(
            tmp.path(),
            crate::engine::l4::cone_derived::WitnessScope::All,
        );
        let routines = &base.resolved.workspace.routines;
        let flow = RecRefFlow::new(
            &base.resolved,
            &tree.typed_edges,
            tree.builtin_callsites(),
            KeptElsewhere::Nothing,
        );
        let mut wrong = Vec::new();
        for (k, (call, want)) in cases.iter().enumerate() {
            let i = routines
                .iter()
                .position(|r| r.name == format!("Case{k}"))
                .unwrap_or_else(|| panic!("precondition: Case{k} is a model routine"));
            let cs = routines[i]
                .call_sites
                .iter()
                .find(|c| matches!(&c.callee, PCallee::Bare { name } if name == "Take"))
                .unwrap_or_else(|| panic!("precondition: Case{k} calls Take"));
            let got = flow.arg_tables(i, cs, 0, &[], &[]);
            let got = got
                .as_ref()
                .map(|s| s.iter().map(|t| &**t).collect::<Vec<_>>());
            if got != *want {
                wrong.push(format!("{call}: {got:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
