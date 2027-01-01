//! #160 step 2 (spec §4.4.3): the `View` a command builds its detector runs
//! and its L4 analysis on.
//!
//! A `View` owns its target and a few cells (`rel`, `caps`, `raw`, `l4`,
//! `det`, `ordering`), each filled at most once, by [`View::prepare`] alone,
//! from a [`Plan`] that only this module's factories build. No interior
//! mutability: every fill is on `&mut self`, every reader takes `&self` (rule 4).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::engine::gate::run::AnalysisTarget;
use crate::engine::l4::analysis::{
    CoreSummaries, L4Analysis, L4Request, build_l4, build_l4_controlled,
};
use crate::engine::l4::cone_derived::{ConeScope, WitnessScope};
use crate::engine::l4::exec_relation::ExecRelation;
use crate::engine::l4::inherited_facts::InheritedFacts;
use crate::engine::l4::summary_runner::{Cancelled, L4Control, SolveOutcome, SummarizeDiagnostic};
use crate::engine::l5::detector_context::{
    self as dc, CapabilityAnalysis, DetectorArtifacts, DetectorContext, OrderingFactsMap,
};
use crate::engine::l5::digest_cli::DigestEffects;
use crate::engine::l5::prove::ProveQuestion;
use crate::engine::l5::registry::{self, Detector, RunOutput, substrate};
use crate::engine::l5::rules_index::RulesIndex;
use crate::engine::l5::snapshot::CapabilitySnapshot;
use crate::engine::perf_trace as pt;
use crate::program::model::role::Role;
use crate::program::model::workspace::Model;

/// One command's model and the cells built over it (spec §4.4.3).
pub struct View {
    /// Private: the cells describe this target, so it never changes after
    /// `new` (read it through [`View::target`]). A served view (a resident
    /// revision's, [`View::served`]) shares the revision's target and never
    /// prepares.
    target: HeldTarget,
    /// One execution relation per view (#160 step 4): single-app built by
    /// `prepare`, cross-app `Arc::clone(&base.rel)`. It holds the SCC too, so
    /// single-app the SCC lives from the relation's build, before the det
    /// fill's cone, until `release(Cell::Rel)` (spec §4.4, bounded in §7).
    rel: Option<Arc<ExecRelation>>,
    /// The view's ONE composition over `rel.cone()` (#160 step 6 D2): filled
    /// right after `rel`, consumed by the det fill, released by `prepare`.
    caps: Option<CapabilityAnalysis>,
    /// The witness subjects' raw inherited facts, from the same composition;
    /// filled only under a [`WitnessRequest`].
    raw: Option<InheritedFacts>,
    /// The tree being read (#160 step 6 D4; #277 D6.5): one at a time, filled
    /// from `caps` and `raw`, released by `prepare` once its read is done.
    tree: Option<CapabilitySnapshot>,
    /// Each tree job's per-root effects (D7 (5); #277 D5.4), read by its
    /// query after the run.
    effects: BTreeMap<JobId, DigestEffects>,
    /// Each STREAMED tree job's tree and read ([`TreeDemand::stream`]),
    /// taken by [`View::take_effects_stream`].
    streams: BTreeMap<JobId, EffectsStream>,
    /// Each fingerprint tree job's owned read (#160 step 9 D5; #277 D5.4),
    /// read off its tree inside `prepare`; taken by [`View::take_tree_read`].
    tree_reads: BTreeMap<JobId, TreeReadOut>,
    /// `l4` and `det` behind an `Arc` (context-server design r3 §4.1): a
    /// view served off retained cells holds the revision's handles; a
    /// one-shot view's is the only one (one `Arc` allocation per cell).
    l4: Option<Arc<L4Analysis>>,
    det: Option<Arc<DetectorArtifacts>>,
    /// One bit per [`Cell`] released; a released cell is never refilled.
    released: u16,
    ordering: Option<OrderingFactsMap>,
    /// The per-field writer index (`substrate::RULES`), filled like
    /// `ordering`: once, before the runs.
    rules: Option<RulesIndex>,
    runs: BTreeMap<RunKey, Arc<RunOutput>>,
    /// Explain's indexes: a served view's are its revision's (plan
    /// 2026-11-03 W2); a one-shot view holds none.
    explain_indexes: Option<Arc<crate::engine::l5::explain::ExplainIndexes>>,
}

/// A view's target: its own (a one-shot view, which `prepare` may take parts
/// of), or a resident revision's, shared and never modified (context-server
/// design §4.3: "a `View` facade holding `Arc` clones of the revision's
/// cells").
enum HeldTarget {
    Owned(AnalysisTarget),
    /// A one-shot view's own, past its `prepare` ([`View::lend_target`]).
    Lent(Arc<AnalysisTarget>),
    Shared(Arc<AnalysisTarget>),
}

impl HeldTarget {
    fn get(&self) -> &AnalysisTarget {
        match self {
            HeldTarget::Owned(t) => t,
            HeldTarget::Lent(t) | HeldTarget::Shared(t) => t,
        }
    }

    /// The owned target, for `prepare`'s takes. A served view never
    /// prepares: its cells are the revision's.
    fn owned(&mut self) -> &mut AnalysisTarget {
        match self {
            HeldTarget::Owned(t) => t,
            HeldTarget::Lent(_) => panic!("a view never prepares after it lent its target"),
            HeldTarget::Shared(_) => panic!("a served view never prepares"),
        }
    }
}

/// A run's identity: its detectors, their mask and its scope.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunKey {
    pub detectors: Vec<String>,
    pub demanded: u32,
    pub scope_primary: bool,
}

/// What a command needs from its [`View`]. The fields are private: a plan is
/// built only by the factories below (spec §4.4.4).
pub struct Plan {
    /// Each run's detectors and its own scope (#277 D5.5): `true` keeps the
    /// primary app's findings only.
    runs: Vec<(Vec<Detector>, bool)>,
    need_l4: bool,
    /// The substrate bits a post-run projection reads off `det`: digest and
    /// prove `TRANSACTION_SPANS` (the tx map), events `SUMMARIES` (the fanout
    /// report's coverage read). [`Plan::union`] holds them, so `prepare` builds
    /// them though no detector of the run asks (no default one has asked for
    /// the spans since d9 is opt-in).
    after_run: u32,
    /// The substrate bits the command reads off the view itself, outside any
    /// detector run (rules-to-policy spec §2.6): `prepare` fills them as it
    /// fills a run's, before the runs, so a batch's runs and the command share
    /// one cell. Only the cells built from the model alone may be named
    /// (`RULES`: `policy check` with a pin reads [`View::rules`]).
    own: u32,
    /// Whose raw inherited facts the view's composition keeps (#160 step 6
    /// D3), fixed before it runs: the union of the jobs' requests (#277 D5).
    witness: WitnessRequest,
    /// The tree jobs (#277 D5.2), each composed over its own subjects and
    /// read inside `prepare`.
    trees: Vec<(JobId, TreeDemand)>,
    /// The command reads explain's indexes (plan 2026-11-03 W2): a resident
    /// revision serves them from its `ExplainIndexes` artifact
    /// ([`View::explain_indexes`]); a one-shot view fills nothing for it
    /// (explain builds them itself, as it always did).
    explain_indexes: bool,
}

/// A job's index in its batch (#277).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(pub u32);

/// One job's tree over the cone graph (#277 D5.2): composed over `subjects`,
/// read by `read`, then dropped, all inside `prepare`.
#[derive(Debug)]
pub struct TreeDemand {
    pub subjects: WitnessRequest,
    /// Digest's `--tests` (#254): the effects keep the tree's test-coverage
    /// graph.
    pub tests: bool,
    /// Prove's tree only (#160 step 9 final panel C1): each root's unresolved
    /// cone also counts the tree's analysis gaps it visits. Per job, so a
    /// digest on the same view never gets the count.
    pub gaps_in_cone: bool,
    /// Digest's `--include-reads` (#246): the effects also carry `DB_READ`.
    /// Per job, set by digest after [`digest_plan`].
    pub include_reads: bool,
    /// Prove's filters (agent-tasks E1, [`crate::engine::l5::prove_slice`]):
    /// each root's slice is read off the tree with the effects, into
    /// [`DigestEffects::slice`](crate::engine::l5::digest_cli::DigestEffects).
    /// Per job, set only by [`prove_slice_plan`]; a reader's slice depends on
    /// its own request alone, so it does not split a tree group.
    pub slice: Option<crate::engine::l5::prove_slice::SliceRequest>,
    /// ENG-1056: the questions this job answers from its entries as prove does (prove's own;
    /// explain's and digest's `--writes-table`). Only the rows they read are judged for resting on
    /// a record's lost table ([`crate::engine::l5::literal_reach::lost`]), a search of its own.
    /// Per job; the judgment holds for any reader, so it does not split a tree group.
    pub asks: Vec<ProveQuestion>,
    pub read: TreeRead,
    /// An `Effects` read left to its job to STREAM, in batches of this many
    /// roots ([`EffectsStream`]): the view keeps the tree and the job reads
    /// each batch's effects in turn, so no more than one batch's witnesses
    /// is alive at once. A read over hundreds of roots held every root's
    /// witnesses (5.6-7.9 MiB each on CDO: an impact over a large commit
    /// range peaked at 4.1 GB). `None`: the read runs in `prepare` and
    /// the job takes its effects whole.
    pub stream: Option<usize>,
}

/// What a job reads off its tree (#277 D5.2; #160 step 9 D5): the read runs
/// right after the tree's composition, before `det`, and only its owned
/// result outlives `prepare`.
pub enum TreeRead {
    /// Digest's (and prove's) per-root effects (#160 step 6 D7 (5)), into
    /// `Cell::Effects`.
    Effects,
    /// `fingerprint --routine`'s query result, into `Cell::TreeRead`.
    FingerprintQuery(QueryRead),
    /// `fingerprint --inventory-only`'s five keys, into `Cell::TreeRead`.
    Inventory(InventoryRead),
}

impl std::fmt::Debug for TreeRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            TreeRead::Effects => "Effects",
            TreeRead::FingerprintQuery(_) => "FingerprintQuery",
            TreeRead::Inventory(_) => "Inventory",
        })
    }
}

/// The routines a plan wants raw inherited facts for (#160 step 6 D3; #277
/// D5.1): every row whose stable id is in `ids`, plus every `Role::Primary`
/// row if `primary`. An empty request keeps no raw facts; it never means
/// "no composition" ([`Plan::composes`], D5.1a).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WitnessRequest {
    ids: BTreeSet<String>,
    primary: bool,
    /// ENG-762: also the facts only a configured dispatch reaches, apart and marked
    /// (`InheritedFacts::code_and_arms`). Not in [`Self::is_empty`]: it adds no subject.
    arms: bool,
    /// ENG-1370: also each fact's other first steps (`InheritedFacts::other_ways`), apart: who doesn't ask
    /// for them reads what it read before.
    ways: bool,
    /// The only primary routines (internal ids) `primary` stands for; `None`: every one.
    only: Option<BTreeSet<String>>,
}

impl WitnessRequest {
    /// Digest's changed roots, by stable id: every row of each id is a subject
    /// (a collided id's rows share its cone).
    pub fn roots(ids: BTreeSet<String>) -> Self {
        WitnessRequest {
            ids,
            ..WitnessRequest::default()
        }
    }

    /// Every `Role::Primary` routine (policy check).
    pub fn primary() -> Self {
        WitnessRequest {
            primary: true,
            ..WitnessRequest::default()
        }
    }

    /// The same subjects, with their arm facts (ENG-762). A declared need: it costs a second
    /// raw composition over what the subjects that reach a configured dispatch reach
    /// (`capability_cone::compose_arm_facts`), and nothing when the program has none.
    #[must_use]
    pub fn with_arms(self) -> Self {
        WitnessRequest { arms: true, ..self }
    }

    /// The same subjects, with their facts' other first steps (ENG-1370). A declared need: it costs a row
    /// for each, and in a circle of calls a walk per kind of step.
    #[must_use]
    pub fn with_ways(self) -> Self {
        WitnessRequest { ways: true, ..self }
    }

    pub fn empty() -> Self {
        WitnessRequest::default()
    }

    pub fn union(&self, other: &Self) -> Self {
        WitnessRequest {
            ids: self.ids.union(&other.ids).cloned().collect(),
            primary: self.primary || other.primary,
            arms: self.arms || other.arms,
            ways: self.ways || other.ways,
            only: match (self.primary, other.primary) {
                (true, true) => self
                    .only
                    .as_ref()
                    .zip(other.only.as_ref())
                    .map(|(a, b)| a | b),
                (true, false) => self.only.clone(),
                (false, _) => other.only.clone(),
            },
        }
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && !self.primary
    }

    /// The stable ids this request names (a resident revision's witness
    /// keys, one per root of an effects read).
    pub(crate) fn ids(&self) -> &BTreeSet<String> {
        &self.ids
    }

    /// Whether every subject `other` names is named here too, with its arms when `other`
    /// asks them.
    fn covers(&self, other: &Self) -> bool {
        other.ids.is_subset(&self.ids)
            && (self.primary || !other.primary)
            && (self.arms || !other.arms)
            && (self.ways || !other.ways)
            && (!other.primary
                || match (&self.only, &other.only) {
                    (None, _) => true,
                    (Some(mine), Some(theirs)) => theirs.is_subset(mine),
                    (Some(_), None) => false,
                })
    }

    /// The composition's raw scope over `model`. `pub(crate)` so the
    /// scoped-equals-unscoped tests (#160 step 9 T17) compose with the view's
    /// own mapping, not a copy of it.
    pub(crate) fn scope(&self, model: &Model) -> WitnessScope {
        let subjects = self.subjects(model);
        if self.ways {
            WitnessScope::SubjectsByWay(subjects)
        } else {
            WitnessScope::Subjects(subjects)
        }
    }

    /// The internal ids of every row this request names in `model`.
    pub(crate) fn subjects(&self, model: &Model) -> BTreeSet<String> {
        model
            .workspace
            .routines
            .iter()
            .filter(|r| {
                self.ids.contains(&r.stable_routine_id)
                    || (self.primary
                        && model.routine_role(r) == Role::Primary
                        && self.only.as_ref().is_none_or(|only| only.contains(&r.id)))
            })
            .map(|r| r.id.clone())
            .collect()
    }
}

/// The fingerprint query's tree-read inputs (#160 step 9 D3): its filters and
/// whether a `roots.config.json` was skipped. The roles come from the model.
pub struct QueryRead {
    pub filters: crate::engine::l5::fingerprint_query::FingerprintFilters,
    pub roots_config_ignored: bool,
}

/// The inventory's tree-read inputs (#160 step 9 D4): the snapshot options
/// `assemble_full_snapshot` takes, owned (the universe comes from the target).
pub struct InventoryRead {
    pub inputs: Arc<crate::program::inputs::WorkspaceInputs>,
    pub driver_version: String,
    pub deterministic: bool,
    pub roots_config_ignored: bool,
}

/// A fingerprint tree read's owned result: nothing in it borrows the tree.
pub enum TreeReadOut {
    FingerprintQuery(crate::engine::l5::fingerprint_query::FingerprintQueryResult),
    Inventory(indexmap::IndexMap<String, crate::engine::gate::cbor::CborValue>),
}

/// The fingerprint query's read off the tree (#160 step 9 D3): the query with
/// the model's owners and roles, over the pool (the plan's roots: the routines
/// the selectors named). Its result is owned (S9-16).
fn read_fingerprint_query(
    tree: &CapabilitySnapshot,
    read: &QueryRead,
    pool: &BTreeSet<String>,
    model: &Model,
    workers: &crate::engine::l5::digest_cli::ReachWorkers,
) -> crate::engine::l5::fingerprint_query::FingerprintQueryResult {
    let owners = crate::engine::l4::effect_query_cli::OwnerIndex::build(model);
    let primary = crate::engine::l5::fingerprint_query::primary_stable_ids(model);
    crate::engine::l5::fingerprint_query::fingerprint_query(
        tree,
        &read.filters,
        Some(pool),
        read.roots_config_ignored,
        &owners,
        &|id| primary.contains(id),
        workers,
    )
}

/// The inventory's read off the tree (#160 step 9 D4): the assembly half of
/// the full snapshot over the tree, its five inventory keys only. The tree is
/// composed over an empty request, so it holds no raw facts and the
/// permission facts are empty (§4.4 item 3).
fn read_inventory(
    tree: CapabilitySnapshot,
    read: &InventoryRead,
    target: &AnalysisTarget,
) -> indexmap::IndexMap<String, crate::engine::gate::cbor::CborValue> {
    use crate::engine::l5::snapshot_full::{
        FullSnapshotOptions, SnapshotKeys, SnapshotUniverse, assemble_full_snapshot,
    };
    let opts = FullSnapshotOptions {
        inputs: &read.inputs,
        driver_version: &read.driver_version,
        deterministic: read.deterministic,
        roots_config_ignored: read.roots_config_ignored,
        universe: SnapshotUniverse::of(target),
    };
    assemble_full_snapshot(
        target.resolved(),
        tree,
        crate::engine::gate::cbor::CborValue::Array(vec![]),
        &opts,
        SnapshotKeys::Inventory,
    )
}

/// The cells [`View::release`] drops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cell {
    Det,
    L4,
    Ordering,
    Rel,
    Caps,
    Raw,
    Tree,
    Effects,
    TreeRead,
    /// The cross-app base's parts only `prepare` reads (#160 Task 27 I1,
    /// #277 R6-1): released after the view's one prepare, by a job that
    /// needs neither them nor the relation (`alsem query`). The model and
    /// `dependencies()` stay. Not in [`Cell::ALL`]: released only by name.
    /// After step 9's `TreeRead`: #277 merged second, so its cell takes the
    /// next free bit (spec §9).
    Base,
    /// The per-field writer index (`substrate::RULES`, intent-evidence step
    /// 6). Last, so every older cell keeps its bit.
    Rules,
}

impl Cell {
    /// Every cell a command can hold past `prepare` and `finish_default_run`
    /// drops: `Caps` and `Tree` never outlive `prepare`, and digest keeps
    /// `Effects` (with `L4`) for its query, then releases both. `TreeRead` is
    /// here as `Raw` is: released whether filled or not (a fingerprint tree
    /// read is usually taken, and so released, first).
    const ALL: [Cell; 7] = [
        Cell::Det,
        Cell::L4,
        Cell::Ordering,
        Cell::Rules,
        Cell::Rel,
        Cell::Raw,
        Cell::TreeRead,
    ];

    fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// `alsem analyze`: the selected detectors.
pub fn analyze_plan(detectors: Vec<Detector>, scope_primary: bool) -> Plan {
    Plan {
        runs: vec![(detectors, scope_primary)],
        need_l4: false,
        after_run: 0,
        own: 0,
        witness: WitnessRequest::empty(),
        trees: vec![],
        explain_indexes: false,
    }
}

/// `alsem digest` and `alsem prove`: the run, then the tx map off
/// `det.transaction_spans` and the query off `l4`. Digest passes its changed
/// roots (stable ids, resolved before the composition, #160 step 6 D3): the
/// view composes their raw facts, builds the tree over the cone graph and
/// keeps their effects ([`View::effects`]); prove passes its one root (#160
/// step 9 D2). No root (a digest or prove that resolved none): neither. `tests`
/// (`digest --tests`, #254): the effects also keep the tree's test-coverage
/// graph, which covers the whole workspace, so a tree is built even with no
/// root (an empty request: no raw facts; the tree demand composes, D5.1a).
/// Standalone, the tree is job 0's.
pub fn digest_plan(detectors: Vec<Detector>, roots: BTreeSet<String>, tests: bool) -> Plan {
    let witness = WitnessRequest::roots(roots);
    let trees = if tests || !witness.is_empty() {
        vec![(
            JobId(0),
            TreeDemand {
                subjects: witness.clone(),
                tests,
                gaps_in_cone: false,
                include_reads: false,
                slice: None,
                asks: Vec::new(),
                read: TreeRead::Effects,
                stream: None,
            },
        )]
    } else {
        vec![]
    };
    Plan {
        runs: vec![(detectors, true)],
        need_l4: true,
        after_run: substrate::TRANSACTION_SPANS,
        own: 0,
        witness,
        trees,
        explain_indexes: false,
    }
}

/// `alsem digest --include-reads` (#246): [`digest_plan`] whose tree's
/// effects also carry `DB_READ`.
pub fn digest_reads_plan(
    detectors: Vec<Detector>,
    roots: BTreeSet<String>,
    tests: bool,
    include_reads: bool,
) -> Plan {
    let mut plan = digest_plan(detectors, roots, tests);
    for (_, tree) in &mut plan.trees {
        tree.include_reads = include_reads;
    }
    plan
}

/// `alsem prove` (#160 step 9 D2): digest's plan over its one root, or none,
/// whose unresolved cone also counts the analysis gaps it visits (C1). `asks`: its question.
pub fn prove_plan(detectors: Vec<Detector>, root: Option<String>, asks: &[ProveQuestion]) -> Plan {
    let plan = digest_plan(detectors, root.into_iter().collect(), false);
    counting_cone_gaps(plan, asks)
}

/// `alsem prove` with a filter (agent-tasks E1): [`prove_plan`] whose tree
/// also reads the root's slice for `slice`
/// ([`crate::engine::l5::prove_slice::compute_slice`]). The view must hold
/// the rules and the guard arms (`ViewNeeds::PROVE_SLICE`).
pub fn prove_slice_plan(
    detectors: Vec<Detector>,
    root: Option<String>,
    asks: &[ProveQuestion],
    slice: crate::engine::l5::prove_slice::SliceRequest,
) -> Plan {
    let mut plan = prove_plan(detectors, root, asks);
    for (_, tree) in &mut plan.trees {
        tree.slice = Some(slice.clone());
    }
    plan
}

/// `plan` with every effects tree streamed in batches of `batch` roots
/// ([`TreeDemand::stream`]); `None` leaves it read whole.
#[must_use]
pub fn streaming(mut plan: Plan, batch: Option<usize>) -> Plan {
    for (_, tree) in &mut plan.trees {
        if matches!(tree.read, TreeRead::Effects) {
            tree.stream = batch;
        }
    }
    plan
}

/// `plan` with every tree counting its cones' analysis gaps and table
/// events: what a table answer reads (prove; explain's and digest's
/// `--writes-table`, W2-2 gap (a)). `asks`: the questions so answered ([`TreeDemand::asks`]).
#[must_use]
pub fn counting_cone_gaps(mut plan: Plan, asks: &[ProveQuestion]) -> Plan {
    for (_, tree) in &mut plan.trees {
        tree.gaps_in_cone = true;
        tree.asks = asks.to_vec();
    }
    plan
}

/// One run at primary scope, with nothing read after it: `diff --strict` and
/// the fingerprint tree reads.
fn run_only_plan(detectors: Vec<Detector>) -> Plan {
    Plan {
        runs: vec![(detectors, true)],
        need_l4: false,
        after_run: 0,
        own: 0,
        witness: WitnessRequest::empty(),
        trees: vec![],
        explain_indexes: false,
    }
}

/// [`run_only_plan`] with job 0's tree over `subjects`, read by `read`: the
/// fingerprint tree reads (#160 step 9 D3, D4).
fn run_and_tree_plan(detectors: Vec<Detector>, subjects: WitnessRequest, read: TreeRead) -> Plan {
    Plan {
        witness: subjects.clone(),
        trees: vec![(
            JobId(0),
            TreeDemand {
                subjects,
                tests: false,
                gaps_in_cone: false,
                include_reads: false,
                slice: None,
                asks: Vec::new(),
                read,
                stream: None,
            },
        )],
        ..run_only_plan(detectors)
    }
}

/// `alsem fingerprint`: the run, then (ENG-762) the conditional rows off `det.cone_derived`.
pub fn fingerprint_plan(detectors: Vec<Detector>) -> Plan {
    Plan {
        after_run: substrate::SUMMARIES,
        ..run_only_plan(detectors)
    }
}

/// `alsem fingerprint --routine` (#160 step 9 D3): fingerprint's run, the raw
/// facts of `pool` (the selectors' routines, stable ids), and the query read
/// off the view's tree inside `prepare`.
pub fn fingerprint_query_plan(
    detectors: Vec<Detector>,
    pool: BTreeSet<String>,
    read: QueryRead,
) -> Plan {
    run_and_tree_plan(
        detectors,
        WitnessRequest::roots(pool),
        TreeRead::FingerprintQuery(read),
    )
}

/// `alsem fingerprint --inventory-only` (#160 step 9 D4): fingerprint's run and
/// the inventory read off a tree over an empty request: a composition with no
/// raw facts (digest `--tests`' shape; the tree demand composes, #277 D5.1a).
pub fn fingerprint_inventory_plan(detectors: Vec<Detector>, read: InventoryRead) -> Plan {
    run_and_tree_plan(
        detectors,
        WitnessRequest::empty(),
        TreeRead::Inventory(read),
    )
}

/// `alsem diff`, per workspace side: `--strict` runs the default set; without
/// it nothing is filled.
pub fn diff_plan(detectors: Vec<Detector>, strict: bool) -> Plan {
    if strict {
        run_only_plan(detectors)
    } else {
        Plan::merge(std::iter::empty())
    }
}

/// `alsem events fanout` / `chains`: the run, then the report off
/// `det.summaries`.
pub fn events_plan(detectors: Vec<Detector>) -> Plan {
    Plan {
        runs: vec![(detectors, true)],
        need_l4: false,
        after_run: substrate::SUMMARIES,
        own: 0,
        witness: WitnessRequest::empty(),
        trees: vec![],
        explain_indexes: false,
    }
}

/// `alsem policy check`: the run, then the rule engine off `det.summaries`
/// and the view's raw facts of every primary routine (`View::raw`; #160
/// step 6 Task 3), which the job narrows to those its rules read
/// (`raw_only_for`). With no policy (`--no-policy`) no rule reads raw facts,
/// so the request is empty (#277 E12-C5). `pins` (a policy with a pin,
/// rules-to-policy spec §2.6): the view also fills the per-field writer
/// index (`substrate::RULES`, read through [`View::rules`]); without a pin it
/// does not, so such a policy costs what it did before pins.
pub fn policy_plan(detectors: Vec<Detector>, rules: bool, pins: bool) -> Plan {
    Plan {
        runs: vec![(detectors, true)],
        need_l4: false,
        after_run: substrate::SUMMARIES,
        own: if pins { substrate::RULES } else { 0 },
        // ENG-762: a rule forbids an effect, so it is judged on code plus arms.
        witness: if rules {
            WitnessRequest::primary().with_arms()
        } else {
            WitnessRequest::empty()
        },
        trees: vec![],
        explain_indexes: false,
    }
}

/// `plan` with its request for the primary routines' raw facts narrowed to `ids` (internal
/// ids) and widened by `also` (stable ids, any app): the reader must read those of no other routine.
#[must_use]
pub(crate) fn raw_only_for(mut plan: Plan, ids: BTreeSet<String>, also: BTreeSet<String>) -> Plan {
    plan.witness.only = Some(ids);
    plan.witness.ids.extend(also);
    plan
}

/// `plan` with every first step to a fact beside the one row ([`WitnessRequest::with_ways`]): policy
/// check, when a rule names `capability.via`.
#[must_use]
pub(crate) fn with_ways(mut plan: Plan) -> Plan {
    plan.witness = plan.witness.with_ways();
    plan
}

/// `alsem explain` (intent-evidence spec §4.4): one tree over the cards'
/// routines (stable ids), whose effects keep the test-coverage graph (the
/// card's `tests`), and `l4`. No detector run: the card reads no transaction
/// context and no analyzer diagnostics. `l4` (MCP output wave 2 W2-2, design
/// §3.1): the card states each write's class (physical, caller-dependent,
/// temporary) from digest's L4 temp-state join, so explain, digest and prove
/// give one answer to "does R write T". No routine: no tree and no `l4` (the
/// job answers with exit 2 and no card, or a field with no writer). Either
/// way the command reads its indexes (plan 2026-11-03 W2: a revision's
/// `ExplainIndexes`).
/// `plan` with the default detector run (its summaries and transaction
/// spans) beside it: explain `--callers-context` (agent-tasks §6.6), whose
/// callers' walk reads them as prove's callers' questions do.
#[must_use]
pub fn with_default_run(mut plan: Plan) -> Plan {
    plan.runs = vec![(crate::engine::l5::detectors::default_detectors(), true)];
    plan.after_run = substrate::TRANSACTION_SPANS;
    plan
}

pub fn explain_plan(roots: BTreeSet<String>) -> Plan {
    if roots.is_empty() {
        return Plan {
            explain_indexes: true,
            ..Plan::merge(std::iter::empty())
        };
    }
    let witness = WitnessRequest::roots(roots);
    Plan {
        runs: vec![],
        need_l4: true,
        after_run: 0,
        own: 0,
        explain_indexes: true,
        trees: vec![(
            JobId(0),
            TreeDemand {
                subjects: witness.clone(),
                tests: true,
                gaps_in_cone: false,
                include_reads: false,
                slice: None,
                asks: Vec::new(),
                read: TreeRead::Effects,
                stream: None,
            },
        )],
        witness,
    }
}

/// `alsem query effects` / `touches --from` (MCP output wave 3a): `l4` (the
/// per-operation rows, one routine into dependency code, unchanged) and one
/// tree over the root (stable id) read as effects, digest's and explain's
/// own read: the capability cone that states the may-persist writes beyond
/// each dependency entry point. No run, no test-coverage graph. With no
/// root (the selector failed, or `touches` without a down question):
/// [`query_plan`].
pub fn query_cone_plan(root: Option<String>) -> Plan {
    let Some(root) = root else {
        return query_plan();
    };
    let witness = WitnessRequest::roots(std::iter::once(root).collect());
    Plan {
        trees: vec![(
            JobId(0),
            TreeDemand {
                subjects: witness.clone(),
                tests: false,
                gaps_in_cone: false,
                include_reads: false,
                slice: None,
                asks: Vec::new(),
                read: TreeRead::Effects,
                stream: None,
            },
        )],
        witness,
        ..query_plan()
    }
}

/// `alsem query`: no run, `l4` alone.
pub fn query_plan() -> Plan {
    Plan {
        runs: vec![],
        need_l4: true,
        after_run: 0,
        own: 0,
        witness: WitnessRequest::empty(),
        trees: vec![],
        explain_indexes: false,
    }
}

/// `alsem query touches --field` without `--from` (agent-tasks design §7):
/// the model alone. The field scan reads its rows; nothing is computed over
/// them here, so no other command and no default query pays for it.
pub fn field_plan() -> Plan {
    Plan {
        runs: vec![],
        need_l4: false,
        after_run: 0,
        own: 0,
        witness: WitnessRequest::empty(),
        trees: vec![],
        explain_indexes: false,
    }
}

impl Plan {
    #[cfg(test)]
    pub(crate) fn for_test(
        runs: Vec<Vec<Detector>>,
        scope_primary: bool,
        need_l4: bool,
        after_run: u32,
    ) -> Plan {
        Plan {
            runs: runs.into_iter().map(|r| (r, scope_primary)).collect(),
            need_l4,
            after_run,
            own: 0,
            witness: WitnessRequest::empty(),
            trees: vec![],
            explain_indexes: false,
        }
    }

    /// The plan with `witness`.
    #[cfg(test)]
    pub(crate) fn with_witness(self, witness: WitnessRequest) -> Plan {
        Plan { witness, ..self }
    }

    /// The plan with `trees`.
    #[cfg(test)]
    pub(crate) fn with_trees(self, trees: Vec<(JobId, TreeDemand)>) -> Plan {
        Plan { trees, ..self }
    }

    /// Whether `prepare` composes `job`'s tree and fills `Cell::Effects`: the
    /// one answer a caller reads before `View::effects` (final panel F1-C5).
    pub fn has_tree(&self, job: JobId) -> bool {
        self.trees.iter().any(|(j, _)| *j == job)
    }

    /// A view's ONE plan from its jobs' plans (#277 D5): every distinct run
    /// once (two jobs with one `RunKey` share it, D5.5), the union of the
    /// requests (D5.1), `need_l4`, `after_run` and `own` ORed, and each job's tree
    /// (a factory files it under `JobId(0)`) filed under the job's own id.
    /// One part is that part's plan with its tree under `job`.
    pub fn merge(parts: impl IntoIterator<Item = (JobId, Plan)>) -> Plan {
        let mut out = Plan {
            runs: vec![],
            need_l4: false,
            after_run: 0,
            own: 0,
            witness: WitnessRequest::empty(),
            trees: vec![],
            explain_indexes: false,
        };
        for (job, part) in parts {
            assert!(part.trees.len() <= 1, "a job asks at most one tree");
            for run in part.runs {
                if !out.runs.iter().any(|r| key(r) == key(&run)) {
                    out.runs.push(run);
                }
            }
            out.need_l4 |= part.need_l4;
            out.after_run |= part.after_run;
            out.own |= part.own;
            out.explain_indexes |= part.explain_indexes;
            out.witness = out.witness.union(&part.witness);
            out.trees
                .extend(part.trees.into_iter().map(|(_, tree)| (job, tree)));
        }
        out
    }

    /// Whether the view's composition keeps raw facts: a request or a tree
    /// demand (a tree takes `raw`, empty under an empty request).
    pub(crate) fn keeps_raw(&self) -> bool {
        !self.witness.is_empty() || !self.trees.is_empty()
    }

    /// Whether `prepare` composes (#277 D5.1a): a request, a tree demand
    /// whatever its request's size, or a run that needs derived rows when
    /// `det` is not filled. Never inferred from an empty request alone.
    pub fn composes(&self, det_filled: bool) -> bool {
        self.keeps_raw() || (!det_filled && !self.runs.is_empty() && self.needs_derived())
    }

    /// The derived rows are the det fill's (TRANSACTION_SPANS folds over the
    /// summaries); the raw half is the witness request's.
    pub(crate) fn needs_derived(&self) -> bool {
        self.union() & (substrate::SUMMARIES | substrate::TRANSACTION_SPANS) != 0
    }

    /// Whether the composition makes the derived rows: for the runs, or (ENG-762) because a
    /// tree reads its roots' conditional rows off them (explain and query have no run that asks
    /// for them). A program with no configured site (`configured_sites` false) pays nothing.
    fn composes_derived(&self, configured_sites: bool) -> bool {
        self.needs_derived() || (configured_sites && !self.trees.is_empty())
    }

    /// The key of each run, in plan order.
    pub fn keys(&self) -> Vec<RunKey> {
        self.runs.iter().map(key).collect()
    }

    /// What `det` holds: the bits every run demands and the ones the command
    /// reads after its run.
    pub(crate) fn union(&self) -> u32 {
        self.runs
            .iter()
            .map(|(r, _)| mask(r))
            .fold(self.after_run, |a, m| a | m)
    }

    /// The substrate bits the command reads off the view itself
    /// ([`Plan::own`]).
    pub(crate) fn own_bits(&self) -> u32 {
        self.own
    }

    /// Whether a job of the plan reads explain's indexes
    /// ([`Plan::explain_indexes`]).
    pub(crate) fn reads_explain_indexes(&self) -> bool {
        self.explain_indexes
    }

    /// Each run's detectors and scope, in plan order.
    pub(crate) fn run_entries(&self) -> &[(Vec<Detector>, bool)] {
        &self.runs
    }

    /// The tree demands, each under its job.
    pub(crate) fn tree_demands(&self) -> &[(JobId, TreeDemand)] {
        &self.trees
    }

    /// Whether `prepare` solves `l4` for this plan (`prepare_inner`'s
    /// `need_l4`): a standalone run of it prints the solve's
    /// non-convergence line (#277 D7).
    pub fn builds_l4(&self) -> bool {
        self.need_l4 || self.union() & substrate::CORE_SUMMARIES != 0
    }

    /// The shared cells `prepare` fills for this plan on a fresh view, as
    /// `prepare_inner` derives them: a job reading the view through this plan
    /// is one of each cell's `job_refs` (#277 D11).
    pub fn fills(&self) -> Vec<Cell> {
        let (det, l4, raw) = (!self.runs.is_empty(), self.builds_l4(), self.keeps_raw());
        [
            (Cell::Rel, det || l4 || raw),
            (Cell::Raw, raw),
            (Cell::L4, l4),
            (Cell::Det, det),
        ]
        .into_iter()
        .filter_map(|(cell, filled)| filled.then_some(cell))
        .collect()
    }
}

/// A run's key, its scope its own (#277 D5.5).
pub(crate) fn key((run, scope_primary): &(Vec<Detector>, bool)) -> RunKey {
    RunKey {
        detectors: run.iter().map(|d| d.name.clone()).collect(),
        demanded: mask(run),
        scope_primary: *scope_primary,
    }
}

fn mask(run: &[Detector]) -> u32 {
    run.iter().fold(0, |a, d| a | d.requires)
}

/// The constant's name of one `substrate` bit, for panic messages.
fn substrate_bit_name(bit: u32) -> &'static str {
    match bit {
        substrate::SUMMARIES => "SUMMARIES",
        substrate::CORE_SUMMARIES => "CORE_SUMMARIES",
        substrate::TRANSACTION_SPANS => "TRANSACTION_SPANS",
        substrate::CLOSED_WORLD_TEMP => "CLOSED_WORLD_TEMP",
        substrate::DB_EFFECT_REVERSE_INDEX => "DB_EFFECT_REVERSE_INDEX",
        substrate::ORDERING_FACTS => "ORDERING_FACTS",
        substrate::RULES => "RULES",
        _ => "an unnamed substrate bit",
    }
}

/// Every set bit of `bits`, by name, `|`-joined.
fn bit_names(bits: u32) -> String {
    (0..u32::BITS)
        .map(|i| 1u32 << i)
        .filter(|b| bits & b != 0)
        .map(substrate_bit_name)
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Mark `cell` released: one `view.release` trace instant naming it, so a
/// CLI test can see when a command drops what.
fn note_release(released: &mut u16, cell: Cell) {
    pt::instant_lazy(
        "view",
        "view.release",
        || serde_json::json!({ "cell": format!("{cell:?}") }),
    );
    *released |= cell.bit();
}

// ── Phase functions (context-server design r3 §4.2, stage 1) ───────────────
//
// `View::prepare` sequences these for a one-shot view: owned inputs, its
// drain-and-release discipline, its asserts. The borrowed phase path (the
// resident revision of stage 2; `Prepared` in the stage-1 tests) calls the
// same functions with lent inputs and keeps what it fills. Each is a function
// of its arguments: no cell, no release, no fill state.

/// The relation phase: the `rel` cell's value. Single-app the view builds it
/// (counted in `ExecRelation::new`, its `rel.*` census buckets printed by
/// `single_app`); cross-app it is the base's, built, counted and
/// census-printed with the base.
pub(crate) fn relation_of(target: &AnalysisTarget) -> Arc<ExecRelation> {
    match target {
        AnalysisTarget::CrossApp(b) => Arc::clone(b.rel()),
        AnalysisTarget::SingleApp(_) => Arc::new(ExecRelation::single_app(target.resolved())),
    }
}

/// The composition phase (`compose_cone`): ONE composition over `rel.cone()`
/// with `scope`: every routine's direct facts and coverage, the derived rows
/// when `scope.derived`, the pd arena, and the raw facts of the members
/// `scope.raw` names (emitted during the fold, while the successor cones are
/// alive; the fold frees each cone after its last reader, so a one-shot
/// composition never retains them).
pub(crate) fn compose_cone(
    model: &Model,
    rel: &ExecRelation,
    scope: ConeScope,
) -> (CapabilityAnalysis, InheritedFacts) {
    let _s = pt::span("context", "context.capability_cones");
    // TLS-29: a one-shot walk with no raw member runs on the shared reach
    // worker count.
    dc::compose_capabilities(
        model,
        rel,
        dc::det_cone_inputs(model, rel),
        scope,
        crate::engine::l5::digest_cli::default_reach_workers().count(),
    )
}

/// [`compose_cone`] for a resident revision (context-server design §6.10,
/// stage 5): it also keeps the producer solve's per-routine inputs, and
/// reuses the previous revision's producer states `pd` names. Its analysis
/// and raw facts equal [`compose_cone`]'s.
pub(crate) fn compose_cone_retained(
    model: &Model,
    rel: &ExecRelation,
    scope: ConeScope,
    pd: crate::engine::l4::capability_cone::PdRetain<'_>,
) -> (CapabilityAnalysis, InheritedFacts, dc::PdRetained) {
    let _s = pt::span("context", "context.capability_cones");
    dc::compose_capabilities_retained(
        model,
        rel,
        dc::det_cone_inputs(model, rel),
        scope,
        pd,
        // A resident revision's walk is serial (TLS-22 rule).
        1,
    )
}

/// The raw facts of `subjects` (internal ids) alone, by a raw-only
/// composition (no derived rows), r3 §12's "scoped second composition". Its
/// entries equal the ones a composition over any scope containing them emits
/// (`prove_scoped_equals_unscoped`). A test oracle since plan 2026-11-03 L6:
/// a resident revision's `Raw` artifact is emitted from its fold's retained
/// cones (`ConeStore::emit_raw`), and these entries are what it must equal.
#[cfg(test)]
pub(crate) fn emit_raw_ids(
    model: &Model,
    rel: &ExecRelation,
    subjects: BTreeSet<String>,
) -> InheritedFacts {
    let _s = pt::span("context", "context.emit_raw");
    let scope = ConeScope {
        derived: false,
        raw: WitnessScope::Subjects(subjects),
    };
    dc::compose_capabilities(model, rel, dc::det_cone_inputs(model, rel), scope, 1).1
}

/// Rule B's app names and D9's source-less apps (#160 step 9) a tree reads;
/// none single-app.
pub(crate) fn tree_apps(
    cross_base: Option<&crate::engine::l4::capability_cone::R3a5CrossAppBase>,
) -> crate::engine::l5::snapshot::TreeApps {
    use crate::engine::l5::snapshot::TreeApps;
    cross_base.map_or_else(TreeApps::default, |b| TreeApps {
        names: b.loaded_app_names(),
        source_less: crate::engine::l5::snapshot::source_less_apps(&b.dependency_apps),
    })
}

/// The tree demands that share ONE tree (G16): consecutive `Effects` readers
/// with the same flags, over the union of their subjects. A reader's entries
/// and cones off it equal those off a tree over its own roots
/// (`prove_scoped_equals_unscoped`). Each tree is a whole-program snapshot,
/// so one per job cost a derive and its tables per job: 408 `prove` jobs over
/// a program with Base Application's source grew past 40 GB before the first
/// output. `--tests` (digest's, and every explain's) is a read parameter
/// (context-server design r3 §6.12): the coverage graph reads only the tree's
/// whole-program sections, so the group builds it once and shares it.
pub(crate) fn tree_groups(trees: &[(JobId, TreeDemand)]) -> Vec<Vec<usize>> {
    // A streamed read keeps its tree to its job (`TreeDemand::stream`), so
    // it shares none.
    let shares = |a: &TreeDemand, b: &TreeDemand| {
        matches!((&a.read, &b.read), (TreeRead::Effects, TreeRead::Effects))
            && a.stream.is_none()
            && b.stream.is_none()
            && a.tests == b.tests
            && a.gaps_in_cone == b.gaps_in_cone
            && a.include_reads == b.include_reads
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, (_, d)) in trees.iter().enumerate() {
        match groups.last_mut() {
            Some(g) if shares(&trees[g[0]].1, d) => g.push(i),
            _ => groups.push(vec![i]),
        }
    }
    groups
}

/// The questions of every reader of `group` ([`TreeDemand::asks`]).
pub(crate) fn asked_by(trees: &[(JobId, TreeDemand)], group: &[usize]) -> Vec<ProveQuestion> {
    let mut out: Vec<ProveQuestion> = Vec::new();
    for q in group.iter().flat_map(|&m| &trees[m].1.asks) {
        if !out.contains(q) {
            out.push(q.clone());
        }
    }
    out
}

/// A streamed effects read ([`TreeDemand::stream`]): the tree, kept for the
/// job, and what it reads off it. [`EffectsStream::for_each`] hands the job
/// each batch's [`DigestEffects`] in root order.
pub struct EffectsStream {
    tree: Arc<CapabilitySnapshot>,
    roots: Vec<String>,
    chunk: usize,
    tests: bool,
    gaps_in_cone: bool,
    include_reads: bool,
    asks: Vec<ProveQuestion>,
    /// TLS-22: the literal pass's worker count (1 under `--low-mem`).
    reach_workers: crate::engine::l5::digest_cli::ReachWorkers,
}

impl EffectsStream {
    /// The stream of `demand` (a streamed `Effects` read) off `tree`.
    pub(crate) fn of(
        tree: Arc<CapabilitySnapshot>,
        demand: &TreeDemand,
        reach_workers: crate::engine::l5::digest_cli::ReachWorkers,
    ) -> EffectsStream {
        EffectsStream {
            tree,
            roots: demand.subjects.ids.iter().cloned().collect(),
            chunk: demand.stream.unwrap_or(usize::MAX),
            tests: demand.tests,
            gaps_in_cone: demand.gaps_in_cone,
            include_reads: demand.include_reads,
            asks: demand.asks.clone(),
            reach_workers,
        }
    }

    /// The roots read (sorted, distinct).
    #[must_use]
    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    /// The batch size in roots.
    #[must_use]
    pub fn chunk(&self) -> usize {
        self.chunk
    }

    /// `f` over each batch's roots and effects, in root order (see
    /// [`crate::engine::l5::digest_cli::digest_effects_chunks`]).
    pub fn for_each(&self, model: &Model, f: impl FnMut(&[String], DigestEffects)) {
        crate::engine::l5::digest_cli::digest_effects_chunks(
            &self.tree,
            model,
            &self.roots,
            self.chunk,
            self.tests,
            self.gaps_in_cone,
            self.include_reads,
            self.reach_workers.clone(),
            &self.asks,
            f,
        );
    }
}

/// The tree-read phase: `group`'s reads off `tree`, filed per job into
/// `effects` or `tree_reads`. The inventory read consumes the tree (its key
/// classes filter it); the others leave it in place.
pub(crate) fn read_tree(
    tree: &mut Option<CapabilitySnapshot>,
    trees: &[(JobId, TreeDemand)],
    group: &[usize],
    target: &AnalysisTarget,
    effects: &mut BTreeMap<JobId, DigestEffects>,
    tree_reads: &mut BTreeMap<JobId, TreeReadOut>,
) {
    if let TreeRead::Inventory(read) = &trees[group[0]].1.read {
        let (job, _) = &trees[group[0]];
        let t = tree.take().expect("tree filled above");
        let out = read_inventory(t, read, target);
        tree_reads.insert(*job, TreeReadOut::Inventory(out));
        return;
    }
    read_tree_shared(
        tree.as_ref().expect("tree filled above"),
        trees,
        group,
        target,
        effects,
        tree_reads,
        None,
        // A one-shot run is never cancelled mid-read.
        &|| false,
        crate::engine::l5::digest_cli::default_reach_workers(),
    );
}

/// [`read_tree`] off a shared tree (a resident revision's tree store,
/// design §6.11): the reads leave it in place; the inventory read, which
/// consumes a tree, reads a copy. `entries`: an effects group's root entries
/// already in hand (a resident revision's memoized witnesses, owned copies
/// sorted by routine id, `root_entries` of the group's roots); `None`
/// computes them off the tree. `stop`: the request's cancellation, read by
/// a prove slice's route enumeration (agent-tasks E2); the caller checks it
/// again after the read, so a stopped read is never answered.
#[allow(clippy::too_many_arguments)]
pub(crate) fn read_tree_shared(
    tree: &CapabilitySnapshot,
    trees: &[(JobId, TreeDemand)],
    group: &[usize],
    target: &AnalysisTarget,
    effects: &mut BTreeMap<JobId, DigestEffects>,
    tree_reads: &mut BTreeMap<JobId, TreeReadOut>,
    entries: Option<Vec<crate::engine::l5::digest::DigestEntryResult>>,
    stop: &dyn Fn() -> bool,
    reach_workers: crate::engine::l5::digest_cli::ReachWorkers,
) {
    let model = target.resolved();
    // No tree read asks `primary`: digest, prove and the query ask their
    // roots, inventory nothing (#277 D5.1's table).
    for &m in group {
        assert!(!trees[m].1.subjects.primary, "no tree read asks primary");
    }
    let (job, demand) = &trees[group[0]];
    let roots = &demand.subjects.ids;
    match &demand.read {
        TreeRead::Effects => {
            let t = tree;
            let roots: Vec<Vec<String>> = group
                .iter()
                .map(|&m| trees[m].1.subjects.ids.iter().cloned().collect())
                .collect();
            let readers: Vec<&[String]> = roots.iter().map(Vec::as_slice).collect();
            use crate::engine::l5::digest_cli::{
                BoundaryMode, digest_effects_each, finish_effects, note_lost_tables,
            };
            let outs = match entries {
                Some(entries) => finish_effects(
                    t,
                    model,
                    &readers,
                    entries,
                    demand.tests,
                    demand.gaps_in_cone,
                ),
                None => digest_effects_each(
                    t,
                    model,
                    &readers,
                    demand.tests,
                    demand.gaps_in_cone,
                    demand.include_reads,
                    BoundaryMode::On,
                    reach_workers,
                    &asked_by(trees, group),
                ),
            };
            // The walks every slice of this group reads: they are the tree's, not the root's.
            let mut slices = None;
            for ((&m, mut out), own) in group.iter().zip(outs).zip(&roots) {
                note_lost_tables(t, model, &mut out.entries, &trees[m].1.asks);
                // Agent-tasks E1: a filtered prove's slice, off the tree it
                // read (its first root: prove asks one).
                if let (Some(req), Some(root)) = (&trees[m].1.slice, own.first()) {
                    use crate::engine::l5::prove_slice::{SliceWalks, compute_slice};
                    let walks = slices.get_or_insert_with(|| SliceWalks::new(t, model));
                    out.slice = Some(compute_slice(walks, root, req, stop));
                }
                effects.insert(trees[m].0, out);
            }
        }
        TreeRead::FingerprintQuery(read) => {
            let out = read_fingerprint_query(tree, read, roots, model, &reach_workers);
            tree_reads.insert(*job, TreeReadOut::FingerprintQuery(out));
        }
        TreeRead::Inventory(read) => {
            let out = read_inventory(tree.clone(), read, target);
            tree_reads.insert(*job, TreeReadOut::Inventory(out));
        }
    }
}

/// The run phase: one detector run over `det` (one context per run; its
/// borrowed maps print per construction). Rule 3: a run's summarize
/// diagnostics come from ITS mask, off `l4`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_once(
    model: &Model,
    det: &DetectorArtifacts,
    ordering: Option<&OrderingFactsMap>,
    rules: Option<&RulesIndex>,
    l4: Option<&L4Analysis>,
    (run, scope_primary): &(Vec<Detector>, bool),
    key: &RunKey,
    cross_base: Option<&crate::engine::l4::capability_cone::R3a5CrossAppBase>,
) -> RunOutput {
    // A job that runs detectors declares their model facts (`ViewNeeds::detectors`). Checked for
    // every run, not only where a detector reaches the read: the shipped build aborts there.
    debug_assert!(
        key.demanded & substrate::TABLE_EVENTS == 0 || model.events.table_events.is_some(),
        "a detector run needs the table-event inventory, and the job did not declare it"
    );
    let ctx: DetectorContext<'_> = dc::detector_context(model, det, ordering, rules);
    let summarize: &[SummarizeDiagnostic] = if key.demanded & substrate::CORE_SUMMARIES != 0 {
        &l4.expect("l4 filled with CORE_SUMMARIES")
            .summarize_diagnostics
    } else {
        &[]
    };
    // One run per distinct key, whatever the number of jobs (#277 D5.5).
    pt::instant_lazy("view", "view.run", || {
        serde_json::json!({ "detectors": key.detectors, "demanded": key.demanded,
                            "scopePrimary": key.scope_primary })
    });
    registry::finish_run(model, &ctx, run, cross_base, *scope_primary, summarize)
}

impl View {
    pub fn new(target: AnalysisTarget) -> View {
        View::with_target(HeldTarget::Owned(target))
    }

    fn with_target(target: HeldTarget) -> View {
        View {
            target,
            rel: None,
            caps: None,
            raw: None,
            tree: None,
            effects: BTreeMap::new(),
            streams: BTreeMap::new(),
            tree_reads: BTreeMap::new(),
            l4: None,
            det: None,
            released: 0,
            ordering: None,
            rules: None,
            runs: BTreeMap::new(),
            explain_indexes: None,
        }
    }

    /// Fill every cell `plan` needs that is still empty, in order (#160 step 6
    /// D7): ordering, rel, ONE composition into `caps` and `raw`; per tree
    /// demand, in job order, its tree (#277 D5.3: its subjects' raw entries
    /// drained or borrowed, `caps.pd` lent or, for the last tree, taken; `Raw`
    /// is released after the last tree unless a later reader asks it) and its
    /// read off it, the effects or a `TreeRead` result (then `Tree` is
    /// released, step 9 D5); det (it
    /// consumes `caps`, then `l4`, then its harvest; `Caps` is released), then
    /// the runs. A plan with no run: rel, then `l4` alone. Rule 1's asserts
    /// (a), (b), (c) and the one-witness assertion
    /// hold in release builds too. A view composes once, so a witness request
    /// comes with its first composing `prepare` or not at all.
    pub fn prepare(&mut self, plan: &Plan) {
        self.prepare_inner(plan, vec![]);
    }

    /// [`View::prepare`] with `L4Request.extra_diagnostics = diags` (§8.4):
    /// no fixture makes the solver report one.
    #[cfg(test)]
    pub(crate) fn prepare_with_diagnostics(
        &mut self,
        plan: &Plan,
        diags: Vec<SummarizeDiagnostic>,
    ) {
        self.prepare_inner(plan, diags);
    }

    fn prepare_inner(&mut self, plan: &Plan, mut extra_diagnostics: Vec<SummarizeDiagnostic>) {
        // Rule 2: no fill from inside a detector.
        assert!(
            !registry::in_detector_loop(),
            "View::prepare inside the detector loop"
        );
        assert!(
            self.released & Cell::Base.bit() == 0,
            "the cross-app base was released past the view's prepare"
        );
        let union = plan.union();
        // The cells this prepare fills: one rule, `Plan::fills` (#277 R9-5).
        let fills = plan.fills();
        let [need_rel, need_raw, need_l4, need_det] =
            [Cell::Rel, Cell::Raw, Cell::L4, Cell::Det].map(|c| fills.contains(&c));
        // Only model-only cells may be a command's own read (`Plan::own`).
        assert!(
            plan.own & !(substrate::ORDERING_FACTS | substrate::RULES) == 0,
            "Plan::own names {}: only ORDERING_FACTS and RULES are built from the model alone",
            bit_names(plan.own & !(substrate::ORDERING_FACTS | substrate::RULES))
        );
        let need_ordering = (union | plan.own) & substrate::ORDERING_FACTS != 0;
        let need_rules = (union | plan.own) & substrate::RULES != 0;
        let configured = &self.target.get().resolved().calls.configured;
        let need_derived = plan.composes_derived(!configured.sites.is_empty());
        let need_caps = plan.composes(self.det.is_some());
        // D3: the subjects are fixed once, before the one composition: a
        // second request, or a request after the view composed without one.
        assert!(
            !need_raw
                || (self.raw.is_none()
                    && self.released & (Cell::Raw.bit() | Cell::Caps.bit()) == 0),
            "a View takes at most one witness request, in its one composing prepare"
        );
        assert!(
            plan.trees
                .iter()
                .all(|(_, t)| plan.witness.covers(&t.subjects)),
            "every tree demand's subjects are inside the view's request"
        );
        // (a) a released cell is never refilled: a refill after
        // `release(Det)` would find no `CoreSummaries`.
        for (cell, needed) in [
            (Cell::Ordering, need_ordering),
            (Cell::Rules, need_rules),
            (Cell::Rel, need_rel),
            (Cell::Det, need_det),
            (Cell::L4, need_l4),
            (Cell::Caps, need_caps),
        ] {
            // D2 (final panel F1-C3): every composition releases `Caps` in its
            // own prepare, so a second one (a det fill needing derived rows
            // after a raw-only composition) breaks the one-composition rule.
            assert!(
                !needed || self.released & cell.bit() == 0,
                "{}",
                if matches!(cell, Cell::Caps) {
                    "a View composes once, in its first composing prepare: a det fill that \
                     needs derived rows comes with that prepare"
                        .to_string()
                } else {
                    format!("{cell:?} released; a View fills each cell once")
                }
            );
        }
        // (b) a filled det covers the new plan, so output never depends on
        // fill state (A2.5).
        if let Some(det) = &self.det {
            let missing = union & !det.demanded;
            assert!(
                missing == 0,
                "Det was filled without {}; a View never widens a cell",
                bit_names(missing)
            );
        }

        let View {
            target,
            rel,
            caps,
            raw,
            tree,
            effects,
            streams,
            tree_reads,
            l4,
            det,
            released,
            ordering,
            rules,
            runs,
            explain_indexes: _,
        } = self;
        // Final panel F1-C2: the dependency calls (cross-app) are read only by
        // a tree; they leave the base in the first prepare and die at the
        // tree's composition below; a plan with no tree drops them here.
        let dependency_calls = match target.owned() {
            AnalysisTarget::CrossApp(b) => b.dependency_calls.take(),
            AnalysisTarget::SingleApp(_) => None,
        }
        .filter(|_| !plan.trees.is_empty());
        let target = target.get();
        let model = target.resolved();
        let cross_base = match target {
            AnalysisTarget::SingleApp(_) => None,
            AnalysisTarget::CrossApp(b) => Some(&**b),
        };
        // The det fill keeps the span the context build had before the View
        // (`run_detectors` / `run_detectors_cross_app`), so its unspanned
        // stretches stay out of the caller's self time.
        let fill_span = (need_det && det.is_none()).then(|| match cross_base {
            None => pt::span("context", "context.build_total"),
            Some(_) => pt::span("crossapp", "crossapp.context_build"),
        });
        // Ordering FIRST: it reads the model alone, and the deadlock rule
        // wants it before the runs.
        if need_ordering && ordering.is_none() {
            *ordering = Some(dc::fill_ordering(model));
        }
        // The rules index reads the model alone too: before the runs.
        if need_rules && rules.is_none() {
            *rules = Some(dc::fill_rules(model));
        }
        if need_rel && rel.is_none() {
            *rel = Some(relation_of(target));
        }
        // D2: ONE composition over `rel.cone()`, the det cone's inputs.
        if need_caps {
            let r = rel.as_ref().expect("rel filled above");
            let scope = ConeScope {
                derived: need_derived,
                raw: if need_raw {
                    plan.witness.scope(model)
                } else {
                    WitnessScope::None
                },
            };
            let (c, mut w) = compose_cone(model, r, scope);
            // ENG-762: a declared need (policy's rules); no other plan pays for it.
            if need_raw && plan.witness.arms {
                w.set_arms(crate::engine::l4::capability_cone::compose_arm_facts(
                    r.cone(),
                    &r.unknown_facts().platform,
                    &model.calls.configured,
                    &c.direct_full,
                    &model.workspace.routines,
                    &w,
                    true,
                ));
            }
            *caps = Some(c);
            if need_raw {
                *raw = Some(w);
            }
        }
        // D7 (4)-(5), #277 D5.3: per tree demand, in job order, its tree over
        // its own subjects, its read off it, then the tree is released (one
        // at a time, D6.5), all before `det` takes `caps`. A tree drains the
        // entries it is the last reader of; with a later reader (a later
        // tree, or policy's rule engine at (8)) it borrows them. The pd arena
        // is lent to every tree but the last; the dependency calls die after
        // the last.
        if !plan.trees.is_empty() {
            use crate::engine::l5::snapshot::{SubjectRaw, TreeRaw, compose_tree};
            use std::borrow::Cow;
            let mut dependency_calls = dependency_calls;
            let r = rel.as_ref().expect("rel filled above");
            let apps = tree_apps(cross_base);
            let mut map = raw.take().expect("raw filled above");
            // G16: groups of readers share one tree ([`tree_groups`]).
            let groups: Vec<Vec<usize>> = tree_groups(&plan.trees);
            let scopes: Vec<BTreeSet<String>> = groups
                .iter()
                .map(|g| {
                    g.iter()
                        .flat_map(|&i| plan.trees[i].1.subjects.subjects(model))
                        .collect()
                })
                .collect();
            // The raw readers after the trees: the part of the request no
            // tree asks. Policy, the one such reader, asks `primary` alone; no
            // tree asks `primary` (D5.1's table, asserted per tree below).
            let rest = WitnessRequest {
                ids: plan
                    .witness
                    .ids
                    .iter()
                    .filter(|id| !plan.trees.iter().any(|(_, t)| t.subjects.ids.contains(*id)))
                    .cloned()
                    .collect(),
                primary: plan.witness.primary,
                arms: plan.witness.arms,
                ways: plan.witness.ways,
                only: plan.witness.only.clone(),
            };
            let rest_scope = rest.subjects(model);
            for (i, (group, scope)) in groups.iter().zip(&scopes).enumerate() {
                let last_tree = i + 1 == groups.len();
                let later = |id: &str| {
                    rest_scope.contains(id) || scopes[i + 1..].iter().any(|s| s.contains(id))
                };
                let calls: &[crate::program::model::calls::CallEdge] =
                    match (cross_base, dependency_calls.as_deref()) {
                        (None, _) => &[],
                        (Some(_), Some(c)) => c,
                        (Some(_), None) => panic!(
                            "the dependency calls left the base in an earlier prepare: \
                             digest's tree composes in the view's first prepare"
                        ),
                    };
                let c = caps.as_mut().expect("caps filled above");
                let pd = if last_tree {
                    Cow::Owned(c.pd.take().unwrap_or_default())
                } else {
                    c.pd.as_ref()
                        .map_or_else(|| Cow::Owned(Default::default()), Cow::Borrowed)
                };
                let drain = scope.iter().all(|id| !map.contains_key(id) || !later(id));
                let (tree_raw, done) = if !drain {
                    let acc = SubjectRaw::new(&map, scope);
                    let done: Vec<String> = acc
                        .subjects()
                        .iter()
                        .filter(|id| !later(id))
                        .cloned()
                        .collect();
                    (TreeRaw::Borrow(acc), done)
                } else if map.keys().all(|id| scope.contains(id)) {
                    // A one-tree view with no later reader: the whole map, as
                    // a standalone digest always did.
                    (TreeRaw::Drain(std::mem::take(&mut map)), vec![])
                } else {
                    // Owned keys; the drained map shares the view's tables.
                    let own = map.take_subjects(scope.iter().map(String::as_str));
                    (TreeRaw::Drain(own), vec![])
                };
                *tree = Some(compose_tree(model, r.cone(), calls, c, tree_raw, pd, &apps));
                drop(map.take_subjects(done.iter().map(String::as_str)));
                if last_tree {
                    if rest.is_empty() {
                        note_release(released, Cell::Raw);
                    } else {
                        *raw = Some(std::mem::take(&mut map));
                    }
                    dependency_calls = None;
                }
                let (job, demand) = &plan.trees[group[0]];
                if demand.stream.is_some() {
                    // A streamed read: the job reads the tree in batches
                    // (`ViewCx::take_effects_stream`); it lives until then.
                    let t = tree.take().expect("tree filled above");
                    streams.insert(
                        *job,
                        EffectsStream::of(
                            Arc::new(t),
                            demand,
                            crate::engine::l5::digest_cli::default_reach_workers(),
                        ),
                    );
                } else {
                    read_tree(tree, &plan.trees, group, target, effects, tree_reads);
                }
                *tree = None;
                note_release(released, Cell::Tree);
            }
        }
        if need_det && det.is_none() {
            let r = rel.as_ref().expect("rel filled above");
            // (c) `CoreSummaries` is a local of the det fill's own solve, so a
            // det fill that needs `l4` builds it in the same call.
            assert!(
                !need_l4 || l4.is_none(),
                "L4 already filled; a det fill that needs l4 builds it in the same call"
            );
            // The owned arms (r3 §4.2): the harvest moves the composition's
            // payloads and drains the core summaries of its own solve.
            let l4_input = if need_l4 {
                dc::L4Input::Solve(L4Request {
                    extra_diagnostics: std::mem::take(&mut extra_diagnostics),
                    control: None,
                })
            } else {
                dc::L4Input::None
            };
            let (art, solved) = dc::harvest_detector_artifacts(
                model,
                union,
                r,
                caps.take().map(dc::CapsInput::Owned),
                l4_input,
                target.cross_app_inputs(),
            );
            *det = Some(Arc::new(art));
            if need_l4 {
                *l4 = solved.map(Arc::new);
            }
        }
        // D7 (6): nothing reads the composition past the det fill.
        if need_caps {
            *caps = None;
            note_release(released, Cell::Caps);
        }
        drop(fill_span);
        // A plan with no run (query) fills `l4` alone.
        if need_l4 && l4.is_none() {
            let r = rel.as_ref().expect("rel filled above");
            let req = L4Request {
                extra_diagnostics,
                control: None,
            };
            // The `CoreSummaries` die here: nothing harvests them.
            let (solved, _core) = build_l4(model, r, req, target.cross_app_inputs().as_ref());
            *l4 = Some(Arc::new(solved));
        }
        if !need_det {
            return;
        }
        let art = det.as_ref().expect("det filled above");
        // The live-cell checkpoint (spec §4.7, A6.18): what is alive at the
        // first run. No tree, no pd arena and no raw facts of digest's (D7).
        if plan.runs.iter().any(|run| !runs.contains_key(&key(run))) {
            let pd = caps.as_ref().is_some_and(|c| c.pd.is_some()) || tree.is_some();
            let live: Vec<&str> = [
                ("Rel", rel.is_some()),
                ("Caps", caps.is_some()),
                ("PdArena", pd),
                ("Raw", raw.is_some()),
                ("Tree", tree.is_some()),
                ("Effects", !effects.is_empty()),
                ("TreeRead", !tree_reads.is_empty()),
                ("L4", l4.is_some()),
                ("Det", true),
                ("Ordering", ordering.is_some()),
                ("Rules", rules.is_some()),
            ]
            .into_iter()
            .filter_map(|(name, filled)| filled.then_some(name))
            .collect();
            if crate::engine::census::enabled() {
                eprintln!("[retained-census] view.live cells={}", live.join(","));
            }
            pt::instant_lazy("view", "view.live", || serde_json::json!({ "cells": live }));
        }
        for entry in &plan.runs {
            let key = key(entry);
            if runs.contains_key(&key) {
                continue;
            }
            let out = run_once(
                model,
                art,
                ordering.as_ref(),
                rules.as_ref(),
                l4.as_deref(),
                entry,
                &key,
                cross_base,
            );
            runs.insert(key, Arc::new(out));
        }
    }

    /// Drop a cell for good: a later `prepare` that needs it panics. Each
    /// release is one `view.release` trace instant naming the cell, so a CLI
    /// test can see when a command drops what.
    pub fn release(&mut self, cell: Cell) {
        note_release(&mut self.released, cell);
        match cell {
            Cell::Det => self.det = None,
            Cell::L4 => self.l4 = None,
            Cell::Ordering => self.ordering = None,
            Cell::Rules => self.rules = None,
            Cell::Rel => self.rel = None,
            Cell::Caps => self.caps = None,
            Cell::Raw => self.raw = None,
            Cell::Tree => self.tree = None,
            Cell::Effects => {
                self.effects.clear();
                self.streams.clear();
            }
            Cell::TreeRead => self.tree_reads.clear(),
            // A served view's base is the revision's, and a lent one is read
            // beside the view: its release drops nothing of it.
            Cell::Base => {
                if let HeldTarget::Owned(AnalysisTarget::CrossApp(b)) = &mut self.target {
                    b.release_past_prepare();
                }
            }
        }
    }

    /// [`View::release`] every cell except `keep` and those already released:
    /// the one way a command drops what it no longer reads, so no cell
    /// (`Ordering` included) is kept alive by a forgotten line.
    pub fn release_all_but(&mut self, keep: &[Cell]) {
        for cell in Cell::ALL {
            if !keep.contains(&cell) && self.released & cell.bit() == 0 {
                self.release(cell);
            }
        }
    }

    /// `job`'s tree read, moved out (#160 step 9 D5; #277 D5.4); the cell is
    /// released once no job's read is left in it.
    pub fn take_tree_read(&mut self, job: JobId) -> TreeReadOut {
        let out = self
            .tree_reads
            .remove(&job)
            .expect("no tree read: the plan asked for none");
        if self.tree_reads.is_empty() {
            note_release(&mut self.released, Cell::TreeRead);
        }
        out
    }

    /// The output-time census (#160 step 9 §4.5): what is alive when a command
    /// serializes, printed under `ALSEM_RETAINED_CENSUS`.
    pub fn census_output(&self) {
        if crate::engine::census::enabled() {
            eprintln!("{}", self.census_output_line());
        }
    }

    /// The filled cells, the relation's strong count (the target's own handle
    /// included; once an earlier job released `Cell::Base`, the view cell's,
    /// else 0, #277 final r1 FR-4) and whether a tree is alive.
    fn census_output_line(&self) -> String {
        let cells: Vec<&str> = [
            ("Rel", self.rel.is_some()),
            ("Caps", self.caps.is_some()),
            ("Raw", self.raw.is_some()),
            ("Tree", self.tree.is_some()),
            ("Effects", !self.effects.is_empty()),
            ("TreeRead", !self.tree_reads.is_empty()),
            ("L4", self.l4.is_some()),
            ("Det", self.det.is_some()),
            ("Ordering", self.ordering.is_some()),
            ("Rules", self.rules.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, filled)| filled.then_some(name))
        .collect();
        let rel = match self.target.get() {
            AnalysisTarget::CrossApp(b) => b.held_rel().or(self.rel.as_ref()),
            AnalysisTarget::SingleApp(_) => self.rel.as_ref(),
        };
        let rel_strong = rel.map_or(0, Arc::strong_count);
        format!(
            "[retained-census] view.output cells={} rel_strong={rel_strong} tree={}",
            cells.join(","),
            u8::from(self.tree.is_some())
        )
    }

    pub fn target(&self) -> &AnalysisTarget {
        self.target.get()
    }

    /// A second handle on the target, for what is read off the model beside
    /// the view (`batch::job::TargetNames`). After the view's one `prepare`,
    /// which takes parts out of the target.
    pub(crate) fn lend_target(self) -> (View, Arc<AnalysisTarget>) {
        let HeldTarget::Owned(target) = self.target else {
            panic!("a view lends its own target, once")
        };
        let lent = Arc::new(target);
        let target = HeldTarget::Lent(Arc::clone(&lent));
        (View { target, ..self }, lent)
    }

    pub fn model(&self) -> &Model {
        self.target.get().resolved()
    }

    pub fn rel(&self) -> &Arc<ExecRelation> {
        self.rel.as_ref().expect("rel cell not filled")
    }

    pub fn l4(&self) -> &L4Analysis {
        self.l4.as_deref().expect("l4 cell not filled")
    }

    pub fn det(&self) -> &DetectorArtifacts {
        self.det.as_deref().expect("det cell not filled")
    }

    /// The witness subjects' raw inherited facts (#160 step 6 D2).
    pub fn raw(&self) -> &InheritedFacts {
        self.raw.as_ref().expect("raw cell not filled")
    }

    /// The per-field writer index, read by a command outside the runs
    /// (`policy check` with a pin, rules-to-policy spec §2.6): its plan names
    /// `substrate::RULES` in `Plan::own` (or a run requires it).
    pub fn rules(&self) -> &RulesIndex {
        self.rules
            .as_ref()
            .expect("rules cell not filled: declare substrate::RULES")
    }

    /// Explain's indexes (plan 2026-11-03 W2): `Some` on a view served off
    /// a resident revision whose plan reads them (the revision's artifact);
    /// `None` on a one-shot view, whose explain builds its own.
    pub fn explain_indexes(&self) -> Option<&crate::engine::l5::explain::ExplainIndexes> {
        self.explain_indexes.as_deref()
    }

    /// Whether the view is served off a resident revision ([`View::served`]).
    pub fn is_served(&self) -> bool {
        matches!(self.target, HeldTarget::Shared(_))
    }

    /// `job`'s effects (#160 step 6 D7 (5); #277 D5.4), read by its query at
    /// (8).
    pub fn effects(&self, job: JobId) -> &DigestEffects {
        self.effects
            .get(&job)
            .unwrap_or_else(|| panic!("effects of {job:?} not filled"))
    }

    /// `job`'s effects, moved out: digest's query consumes their unresolved
    /// cones (final panel F1-C6). The entry is gone after; the caller still
    /// `release`s `Cell::Effects` when it drops them.
    pub fn take_effects(&mut self, job: JobId) -> DigestEffects {
        self.effects
            .remove(&job)
            .unwrap_or_else(|| panic!("effects of {job:?} not filled"))
    }

    /// `job`'s streamed read ([`TreeDemand::stream`]), moved out: its tree
    /// dies with it.
    pub fn take_effects_stream(&mut self, job: JobId) -> EffectsStream {
        self.streams
            .remove(&job)
            .unwrap_or_else(|| panic!("the effects stream of {job:?} not filled"))
    }

    /// The stored output of a run `prepare` ran. An `Arc`: a caller may
    /// `release(..)` while it still holds the output.
    pub fn run(&self, key: &RunKey) -> Arc<RunOutput> {
        Arc::clone(
            self.runs
                .get(key)
                .unwrap_or_else(|| panic!("run {key:?} not prepared")),
        )
    }

    /// Remove a run's stored output, so it dies with the caller's `Arc`:
    /// digest, prove, fingerprint and `diff --strict` drop it before snapshot
    /// composition (§4.4.4).
    pub fn take_run(&mut self, key: &RunKey) -> Arc<RunOutput> {
        self.runs
            .remove(key)
            .unwrap_or_else(|| panic!("run {key:?} not prepared or already taken"))
    }

    /// #222 §4.1 step 4: the incremental host's one fill. `rel` as
    /// [`View::prepare`] fills it, then `l4` through the seeded solve under
    /// `control`; the core summaries and the solve's outcome are returned,
    /// not dropped. `L4` is filled once: a second call, or one after
    /// [`View::take_l4`], panics. `rel` stays filled on `Cancelled`; `l4`
    /// never is.
    pub fn prepare_l4_seeded(
        &mut self,
        control: L4Control<'_>,
    ) -> Result<(CoreSummaries, SolveOutcome), Cancelled> {
        assert!(
            !registry::in_detector_loop(),
            "View::prepare_l4_seeded inside the detector loop"
        );
        assert!(self.l4.is_none(), "L4 filled; a View fills each cell once");
        // The cells this fill reads or fills; a released one is never refilled
        // (final r1 FX-4, as `prepare`'s check (a)).
        for cell in [Cell::Base, Cell::Rel, Cell::L4] {
            assert!(
                self.released & cell.bit() == 0,
                "{cell:?} released; a View fills each cell once"
            );
        }
        // #160 F1-C2, as `prepare` does for a plan with no tree: only a tree
        // reads the dependency calls (final r1 FX-10).
        if let AnalysisTarget::CrossApp(b) = self.target.owned() {
            b.dependency_calls = None;
        }
        let target = self.target.get();
        let rel = Arc::clone(self.rel.get_or_insert_with(|| relation_of(target)));
        // §4.2: the host's third phase check, after the relation.
        if (control.cancel)() {
            return Err(Cancelled);
        }
        let req = L4Request {
            extra_diagnostics: vec![],
            control: Some(control),
        };
        let cross = target.cross_app_inputs();
        let (solved, core, outcome) =
            build_l4_controlled(target.resolved(), &rel, req, cross.as_ref())?;
        self.l4 = Some(Arc::new(solved));
        Ok((
            core,
            outcome.expect("a controlled solve reports its outcome"),
        ))
    }

    /// The `l4` cell, moved out; the cell is released (like
    /// [`View::take_run`], #222 §4.1 step 5).
    pub fn take_l4(&mut self) -> L4Analysis {
        let l4 = self.l4.take().expect("l4 cell not filled");
        note_release(&mut self.released, Cell::L4);
        Arc::try_unwrap(l4)
            .unwrap_or_else(|_| panic!("take_l4 on a view whose l4 another holder shares"))
    }

    /// A view over cells another holder filled (the resident revision's
    /// facade, context-server design §4.3; the stage-1 tests' borrowed phase
    /// path): `prepare` never runs on it, and every cell it holds is a shared
    /// handle or the request's own read. Its releases drop only the view's
    /// own handles.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn served(
        target: Arc<AnalysisTarget>,
        rel: Arc<ExecRelation>,
        l4: Option<Arc<L4Analysis>>,
        det: Option<Arc<DetectorArtifacts>>,
        effects: BTreeMap<JobId, DigestEffects>,
        streams: BTreeMap<JobId, EffectsStream>,
        tree_reads: BTreeMap<JobId, TreeReadOut>,
        runs: BTreeMap<RunKey, Arc<RunOutput>>,
        explain_indexes: Option<Arc<crate::engine::l5::explain::ExplainIndexes>>,
    ) -> View {
        View {
            rel: Some(rel),
            l4,
            det,
            effects,
            streams,
            tree_reads,
            runs,
            explain_indexes,
            // A served view composes nothing.
            released: Cell::Caps.bit() | Cell::Raw.bit() | Cell::Tree.bit(),
            ..View::with_target(HeldTarget::Shared(target))
        }
    }
}

// Context-server design r3 §4.2 (stage 1): the borrowed phase path.
#[cfg(test)]
#[path = "session_phase_tests.rs"]
mod phase_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l4::summary_runner::SummarizeDiagnostic;
    use crate::engine::l5::detector_context::DetectorContext;
    use crate::engine::l5::registry::{
        Detector, DetectorError, DetectorOutput, DetectorStats, Diagnostic, substrate,
    };
    use crate::program::model::workspace::Model;

    type RunFn = fn(&Model, &DetectorContext) -> Result<DetectorOutput, DetectorError>;

    fn probe(requires: u32, run: RunFn) -> Detector {
        Detector {
            name: "probe".to_string(),
            run,
            requires,
            rule_name: "Probe",
            short_description: "test probe",
            concern: crate::engine::l5::registry::Concern::Behaviour,
        }
    }

    fn noop(_: &Model, _: &DetectorContext) -> Result<DetectorOutput, DetectorError> {
        Ok(DetectorOutput::no_diag(
            vec![],
            DetectorStats::new("probe", 0, 0),
        ))
    }

    /// The registry tests' `ordering_output`: a state reported as a diagnostic.
    fn ordering_output(name: &str) -> DetectorOutput {
        DetectorOutput {
            findings: vec![],
            stats: DetectorStats::new(name, 0, 0),
            diagnostics: vec![Diagnostic {
                severity: "warning".to_string(),
                stage: "detect".to_string(),
                message: name.to_string(),
            }],
            d1_cohort_index: None,
        }
    }

    fn ordering_state(_: &Model, c: &DetectorContext) -> Result<DetectorOutput, DetectorError> {
        Ok(ordering_output(if c.ordering.is_some() {
            "filled"
        } else {
            "empty"
        }))
    }

    fn view() -> View {
        View::new(AnalysisTarget::SingleApp(Box::new(
            crate::engine::l5::test_support::empty_resolved(),
        )))
    }

    fn panic_text(what: &str, r: std::thread::Result<()>) -> String {
        let Err(err) = r else {
            panic!("{what}: expected a panic, none came")
        };
        err.downcast_ref::<String>()
            .cloned()
            .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    /// `det` holds what a command reads after its run, though no detector of the
    /// run (here one that asks for nothing) demands it. DISCRIMINATION:
    /// `Plan::union` folding from 0 fails every case; `after_run: 0` in
    /// `digest_plan`, separately in `with_default_run`, `events_plan`,
    /// `policy_plan` and `fingerprint_plan`, fails that case.
    #[test]
    fn command_plans_build_what_they_read_after_the_run() {
        // The default set would ask this empty model for facts it lacks.
        let mut explain = with_default_run(query_plan());
        explain.runs[0].0 = vec![probe(0, noop)];
        for (name, plan, bit) in [
            (
                "digest",
                digest_plan(vec![probe(0, noop)], BTreeSet::new(), false),
                substrate::TRANSACTION_SPANS,
            ),
            (
                "explain --callers-context",
                explain,
                substrate::TRANSACTION_SPANS,
            ),
            (
                "events",
                events_plan(vec![probe(0, noop)]),
                substrate::SUMMARIES,
            ),
            (
                "policy",
                policy_plan(vec![probe(0, noop)], true, false),
                substrate::SUMMARIES,
            ),
            (
                "fingerprint",
                fingerprint_plan(vec![probe(0, noop)]),
                substrate::SUMMARIES,
            ),
        ] {
            let mut v = view();
            v.prepare(&plan);
            assert!(v.det().demanded & bit != 0, "{name}");
        }
    }

    /// Rule 4 (A2.9). Stated limit: a lazy fill inside a type defined in
    /// another module is not caught here.
    #[test]
    fn no_lazy_fill_in_this_file() {
        let src: String = include_str!("session.rs")
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            concat!("Once", "Lock"),
            concat!("Once", "Cell"),
            concat!("Lazy", "Lock"),
            concat!("Lazy", "<"),
            concat!("Cell", "<"),
            concat!("Mut", "ex"),
            concat!("Rw", "Lock"),
            concat!("Ato", "mic"),
            concat!("thread", "_local"),
            concat!("static", " mut"),
            // A `use std::cell::RefCell as R;` alias hides `Cell<`.
            concat!("cell", "::"),
        ] {
            assert!(!src.contains(needle), "session.rs contains {needle}");
        }
    }

    /// The probe reads `c.ordering` from inside the detector loop.
    /// DISCRIMINATION: moving the ordering fill after the runs gives `["empty"]`.
    #[test]
    fn prepare_fills_ordering_before_the_runs() {
        let plan = Plan::for_test(
            vec![vec![probe(substrate::ORDERING_FACTS, ordering_state)]],
            true,
            false,
            0,
        );
        let mut v = view();
        v.prepare(&plan);
        let run = v.run(&plan.keys()[0]);
        let states: Vec<&str> = run.diagnostics.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(states, ["filled"]);
    }

    /// Rule 1 (a) and (b). DISCRIMINATION: deleting assert (a) fails the
    /// first case; deleting assert (b) the second.
    #[test]
    fn a_second_prepare_never_refills_or_widens() {
        let narrow = Plan::for_test(
            vec![vec![probe(substrate::SUMMARIES, noop)]],
            true,
            false,
            0,
        );
        let wide = Plan::for_test(
            vec![vec![probe(
                substrate::SUMMARIES | substrate::TRANSACTION_SPANS,
                noop,
            )]],
            true,
            false,
            0,
        );
        let msg = panic_text(
            "(a) refill after release",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut v = view();
                v.prepare(&narrow);
                v.release(Cell::Det);
                v.prepare(&narrow);
            })),
        );
        assert!(msg.contains("Det released"), "{msg}");
        let msg = panic_text(
            "(b) a wider plan",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut v = view();
                v.prepare(&narrow);
                v.prepare(&wide);
            })),
        );
        assert!(msg.contains("TRANSACTION_SPANS"), "{msg}");
    }

    /// Rule 1 (c): a det fill that needs `l4` while `l4` is filled panics,
    /// with CORE and without it (spec §4.4.3 rule 1). DISCRIMINATION:
    /// deleting assert (c) fails the CORE case (no panic); the non-CORE case
    /// was red against Task 22's narrower `!core || l4.is_none()`.
    #[test]
    fn a_det_fill_needing_l4_never_finds_l4_filled() {
        for (name, requires, need_l4) in [
            ("CORE", substrate::CORE_SUMMARIES, false),
            ("need_l4 without CORE", substrate::SUMMARIES, true),
        ] {
            let plan = Plan::for_test(vec![vec![probe(requires, noop)]], true, need_l4, 0);
            let msg = panic_text(
                name,
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut v = view();
                    v.prepare(&query_plan());
                    v.prepare(&plan);
                })),
            );
            assert!(msg.contains("L4 already filled"), "{name}: {msg}");
        }
    }

    /// #160 step 6 D2/D7: the view composes once, `det` consumes it and
    /// `prepare` releases `Caps`; `Raw` is filled only under a witness request.
    /// DISCRIMINATION: skipping the `Caps` release fails the first assertion;
    /// filling `Raw` whatever the request fails the second.
    #[test]
    fn caps_die_with_the_det_fill_and_raw_needs_a_witness_request() {
        let run = || vec![vec![probe(substrate::SUMMARIES, noop)]];
        let mut v = view();
        v.prepare(&Plan::for_test(run(), true, false, 0));
        assert!(
            v.caps.is_none() && v.released & Cell::Caps.bit() != 0,
            "Caps released after the det fill"
        );
        assert!(v.raw.is_none(), "no witness request, no raw");
        let mut v = view();
        v.prepare(&Plan::for_test(run(), true, false, 0).with_witness(WitnessRequest::primary()));
        assert!(v.raw().is_empty(), "the empty model's primary raw is empty");
    }

    /// #160 step 6 D3: one witness request per view. DISCRIMINATION: deleting
    /// the assertion fails this (no panic).
    #[test]
    #[should_panic(expected = "a View takes at most one witness request")]
    fn a_view_takes_one_witness_request() {
        let plan = || {
            Plan::for_test(
                vec![vec![probe(substrate::SUMMARIES, noop)]],
                true,
                false,
                0,
            )
            .with_witness(WitnessRequest::primary())
        };
        let mut v = view();
        v.prepare(&plan());
        v.prepare(&plan());
    }

    /// #160 step 6 D3 (Task 2b-1 review): a witness request after the view
    /// composed WITHOUT one names the witness rule, not the generic refill.
    /// DISCRIMINATION: dropping `Cell::Caps` from the assertion's released
    /// bits gives the refill loop's `Caps` text and fails this.
    #[test]
    fn a_witness_request_after_a_composition_names_the_rule() {
        let plain = Plan::for_test(
            vec![vec![probe(substrate::SUMMARIES, noop)]],
            true,
            false,
            0,
        );
        let msg = panic_text(
            "witness after a composition",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut v = view();
                v.prepare(&plain);
                let with =
                    Plan::for_test(vec![], true, false, 0).with_witness(WitnessRequest::primary());
                v.prepare(&with);
            })),
        );
        assert!(
            msg.contains("a View takes at most one witness request, in its one composing prepare"),
            "{msg}"
        );
    }

    /// Final panel F1-C3: a det fill that needs derived rows after a raw-only
    /// composition names the one-composition rule, not the generic refill.
    #[test]
    fn a_det_fill_after_a_raw_only_composition_names_the_rule() {
        let msg = panic_text(
            "det after a raw-only composition",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut v = view();
                v.prepare(
                    &Plan::for_test(vec![], true, false, 0).with_witness(WitnessRequest::primary()),
                );
                v.prepare(&Plan::for_test(
                    vec![vec![probe(substrate::SUMMARIES, noop)]],
                    true,
                    false,
                    0,
                ));
            })),
        );
        assert!(
            msg.contains("a View composes once, in its first composing prepare"),
            "{msg}"
        );
    }

    /// #160 step 6 D7 (Task 2b-1 review): a composition that only a witness
    /// request asked for (no det fill consumes it) still dies in `prepare`.
    /// DISCRIMINATION: deleting `*caps = None` fails the first assertion.
    #[test]
    fn a_raw_only_composition_is_released_by_prepare() {
        let mut v = view();
        v.prepare(&Plan::for_test(vec![], true, false, 0).with_witness(WitnessRequest::primary()));
        assert!(v.caps.is_none(), "Caps dropped");
        assert!(v.released & Cell::Caps.bit() != 0, "Caps released");
        assert!(v.raw.is_some(), "precondition: the raw half was filled");
    }

    /// Final panel C1: only prove's plan counts each cone's analysis gaps, read
    /// off the effects `prepare` leaves; digest's cone carries no count.
    /// Precondition: both cones exist. DISCRIMINATION: passing `true` in
    /// place of `plan.gaps_in_cone` at `prepare`'s `digest_effects` call
    /// fails the digest arm.
    #[test]
    fn only_proves_plan_counts_the_gaps_in_its_cone() {
        let root = "app:Codeunit:1#a".to_string();
        let run = || vec![probe(substrate::TRANSACTION_SPANS, noop)];
        for (name, plan, want) in [
            (
                "digest",
                digest_plan(run(), [root.clone()].into(), false),
                None,
            ),
            ("prove", prove_plan(run(), Some(root.clone()), &[]), Some(0)),
        ] {
            let mut v = view();
            v.prepare(&plan);
            let effects = v.take_effects(JobId(0));
            let cone = effects.unresolved.get(&root);
            assert!(cone.is_some(), "{name}: precondition, the root's cone");
            assert_eq!(cone.and_then(|c| c.gaps_in_cone), want, "{name}");
        }
    }

    /// #277 D5.1a: a tree demand composes whatever its request's size, with
    /// no run to force it (step 9's `--inventory-only` shape: an empty
    /// request and a tree). No standalone command shows this: digest's own
    /// run composes anyway. DISCRIMINATION: dropping the tree term from
    /// `Plan::composes` leaves the tree no composition, and `prepare` panics.
    #[test]
    fn a_tree_demand_composes_with_an_empty_request() {
        let plan = Plan::for_test(vec![], true, false, 0).with_trees(vec![(
            JobId(0),
            TreeDemand {
                subjects: WitnessRequest::empty(),
                tests: false,
                gaps_in_cone: false,
                include_reads: false,
                slice: None,
                asks: Vec::new(),
                read: TreeRead::Effects,
                stream: None,
            },
        )]);
        assert!(
            plan.witness.is_empty() && plan.runs.is_empty(),
            "precondition: no request, no run"
        );
        let mut v = view();
        v.prepare(&plan);
        assert!(
            v.effects.contains_key(&JobId(0)),
            "the tree was composed and read"
        );
        assert!(
            v.released & Cell::Caps.bit() != 0,
            "the one composition was released"
        );
    }

    fn effects_tree(subjects: WitnessRequest) -> TreeDemand {
        TreeDemand {
            subjects,
            tests: false,
            gaps_in_cone: false,
            include_reads: false,
            slice: None,
            asks: Vec::new(),
            read: TreeRead::Effects,
            stream: None,
        }
    }

    /// #277 R3-1: a tree demand naming a subject the view's request does not
    /// is refused. DISCRIMINATION: `|| true` on the assertion → no panic.
    #[test]
    #[should_panic(expected = "inside the view's request")]
    fn a_tree_outside_the_request_is_refused() {
        let plan = Plan::for_test(vec![], true, false, 0)
            .with_witness(WitnessRequest::primary())
            .with_trees(vec![(
                JobId(0),
                effects_tree(WitnessRequest::roots(["x".to_string()].into())),
            )]);
        view().prepare(&plan);
    }

    /// #277 R3-1, the passing half: a `primary` request covers a tree with
    /// no subject.
    #[test]
    fn a_primary_request_covers_an_empty_tree() {
        let plan = Plan::for_test(vec![], true, false, 0)
            .with_witness(WitnessRequest::primary())
            .with_trees(vec![(JobId(0), effects_tree(WitnessRequest::empty()))]);
        let mut v = view();
        v.prepare(&plan);
        assert!(v.effects.contains_key(&JobId(0)));
    }

    /// Every field of `e` as one comparable string.
    fn effects_text(e: &DigestEffects) -> String {
        let unresolved: Vec<String> = e
            .unresolved
            .iter()
            .map(|(k, c)| format!("{k}: {:?} {:?}", c.items, c.traversal))
            .collect();
        format!(
            "{:?}\n{unresolved:?}\n{:?}\n{:?}",
            e.entries, e.coverage, e.identities
        )
    }

    /// #277 Task 4 (D5.3, D5.4): two tree jobs with disjoint roots and a
    /// policy-shaped later raw reader (`primary`) on ONE view, off one
    /// composition. Each job's effects equal its one-tree plan's; the raw
    /// facts outlive the trees for the later reader. Rule B's fixture:
    /// `FillAndPost`'s temp `Fill` insert is a producer only a proof off the
    /// pd arena witnesses, so the second tree reads the arena.
    /// DISCRIMINATION: `caps.pd.take()` per tree (the first tree takes it) →
    /// job 1's effects differ.
    #[test]
    fn two_trees_one_pass() {
        let tmp = tempfile::tempdir().unwrap();
        crate::engine::l5::test_support::write_fixture_rule_b(tmp.path());
        let inputs = crate::program::inputs::WorkspaceInputs::read(tmp.path(), &Default::default());
        let new_view = || View::new(AnalysisTarget::build(&inputs, false, "digest").expect("base"));
        let root = |v: &View, name: &str| -> String {
            v.model()
                .workspace
                .routines
                .iter()
                .find(|r| r.name == name && v.model().routine_role(r) == Role::Primary)
                .unwrap_or_else(|| panic!("precondition: {name}"))
                .stable_routine_id
                .clone()
        };
        let probe_view = new_view();
        let (a, b) = (
            root(&probe_view, "CallWrite"),
            root(&probe_view, "FillAndPost"),
        );
        drop(probe_view);
        let tree = |id: &str| effects_tree(WitnessRequest::roots([id.to_string()].into()));
        let plan = |trees: Vec<(JobId, TreeDemand)>, policy: bool| {
            let mut w = trees
                .iter()
                .fold(WitnessRequest::empty(), |w, (_, t)| w.union(&t.subjects));
            if policy {
                w = w.union(&WitnessRequest::primary());
            }
            Plan::for_test(vec![], true, false, 0)
                .with_witness(w)
                .with_trees(trees)
        };
        let standalone = |id: &str| {
            let mut v = new_view();
            v.prepare(&plan(vec![(JobId(0), tree(id))], false));
            v.take_effects(JobId(0))
        };
        let (sa, sb) = (standalone(&a), standalone(&b));
        assert!(
            sb.entries.iter().flat_map(|e| &e.effects).any(|e| {
                e.detail
                    .iter()
                    .any(|(k, v)| k == "boundary" && v == "Codeunit Dep Rec Lib::Fill")
                    && crate::engine::l5::digest::is_known_temp_state(e.temp_state.as_ref())
            }),
            "precondition: FillAndPost's standalone effects carry the proof-witnessed Fill insert"
        );

        // R4-1, no later reader (run first, so its breaks fail here): (a)
        // disjoint roots, each tree drains its own entries out of the shared
        // map; (b) one root twice, the first tree borrows and the last
        // drains. DISCRIMINATION: (a) the first tree drains the whole map →
        // "(a) disjoint: job 1"; (b) the borrow tree removes every subject, a
        // later reader or not → "(b) same root: job 1".
        for (name, x, y, sx, sy) in [
            ("(a) disjoint", &a, &b, &sa, &sb),
            ("(b) same root", &b, &b, &sb, &sb),
        ] {
            let mut v = new_view();
            v.prepare(&plan(vec![(JobId(0), tree(x)), (JobId(1), tree(y))], false));
            assert_eq!(
                effects_text(v.effects(JobId(0))),
                effects_text(sx),
                "{name}: job 0"
            );
            assert_eq!(
                effects_text(v.effects(JobId(1))),
                effects_text(sy),
                "{name}: job 1"
            );
            assert!(
                v.raw.is_none() && v.released & Cell::Raw.bit() != 0,
                "{name}: raw released"
            );
        }

        // With a policy-shaped later reader both trees borrow.
        let mut v = new_view();
        v.prepare(&plan(
            vec![(JobId(0), tree(&a)), (JobId(1), tree(&b))],
            true,
        ));
        assert_eq!(
            effects_text(v.effects(JobId(0))),
            effects_text(&sa),
            "job 0"
        );
        assert_eq!(
            effects_text(v.effects(JobId(1))),
            effects_text(&sb),
            "job 1"
        );
        assert!(v.tree.is_none(), "no tree outlives prepare");
        assert!(
            v.released & Cell::Caps.bit() != 0,
            "the one composition was released"
        );
        let fill_and_post: Vec<&str> = v
            .model()
            .workspace
            .routines
            .iter()
            .filter(|r| r.stable_routine_id == b)
            .map(|r| r.id.as_str())
            .collect();
        assert!(
            !fill_and_post.is_empty() && fill_and_post.iter().all(|id| v.raw().contains_key(id)),
            "the later reader still finds the trees' primary subjects"
        );
    }

    /// #160 step 6 D3, #277 D5.2: digest's plan carries its roots as a
    /// request and job 0's tree demand over them; a digest with no root
    /// (prove, or none resolved) has neither. A roots request scopes every
    /// row of each stable id.
    /// `explain_plan` (intent evidence step 4; W2-2): one effects tree with
    /// the test-coverage graph over its routines, `l4` for the temp-state
    /// join, and no run; no routine, nothing at all.
    #[test]
    fn explain_plan_is_one_tests_tree_and_l4() {
        let roots: BTreeSet<String> = ["a:Codeunit:1#x".to_string()].into();
        let p = explain_plan(roots.clone());
        assert!(p.runs.is_empty() && p.need_l4 && p.after_run == 0);
        assert_eq!(p.witness, WitnessRequest::roots(roots.clone()));
        assert!(
            matches!(&p.trees[..], [(JobId(0), t)] if t.subjects == WitnessRequest::roots(roots)
                && t.tests && !t.gaps_in_cone && !t.include_reads
                && matches!(t.read, TreeRead::Effects)),
            "{:?}",
            p.trees
        );
        assert_eq!(p.fills(), vec![Cell::Rel, Cell::Raw, Cell::L4]);
        let p = explain_plan(BTreeSet::new());
        assert!(p.trees.is_empty() && p.runs.is_empty() && p.fills().is_empty());
    }

    /// #367 (plan item I(4)): the commands the resident host serves (prove,
    /// digest, explain, query), each built the way its job builds it (the
    /// default detectors), never demand the ordering cell. Its fill
    /// (`detector_context::fill_ordering`) composes a private whole-model
    /// snapshot; a served command that needs it must first get a fill that
    /// reads the revision's fold (see that function's doc). The analyze plan
    /// with d47 does demand it, so the predicate can fail.
    #[test]
    fn served_plans_never_demand_the_ordering_cell() {
        use crate::engine::l5::detectors::{default_detectors, opt_in_detectors};
        let demands = |p: &Plan| (p.union() | p.own_bits()) & substrate::ORDERING_FACTS != 0;
        let roots: BTreeSet<String> = ["a:Codeunit:1#x".to_string()].into();
        let served = [
            (
                "digest",
                digest_plan(default_detectors(), roots.clone(), false),
            ),
            (
                "digest --tests",
                digest_plan(default_detectors(), roots.clone(), true),
            ),
            (
                "digest --include-reads",
                digest_reads_plan(default_detectors(), roots.clone(), false, true),
            ),
            (
                "prove",
                prove_plan(default_detectors(), Some("a:Codeunit:1#x".to_string()), &[]),
            ),
            ("explain", explain_plan(roots)),
            ("query", query_plan()),
        ];
        for (name, plan) in &served {
            assert!(!demands(plan), "served `{name}` demands ORDERING_FACTS");
        }
        let d47: Vec<Detector> = opt_in_detectors()
            .into_iter()
            .filter(|d| d.name == "d47-io-unsafe-txn")
            .collect();
        assert_eq!(d47.len(), 1);
        assert!(demands(&analyze_plan(d47, true)));
    }

    #[test]
    fn digest_plan_asks_a_tree_only_for_roots() {
        let roots: BTreeSet<String> = ["a:Codeunit:1#x".to_string()].into();
        // Job 0's effects tree over `subjects`, with no gap count (`TreeRead`
        // carries no `PartialEq`: a query read's filters have none).
        let is_tree = |p: &Plan, subjects: WitnessRequest, tests: bool| {
            matches!(&p.trees[..], [(JobId(0), t)] if t.subjects == subjects
                && t.tests == tests
                && !t.gaps_in_cone
                && matches!(t.read, TreeRead::Effects))
        };
        let p = digest_plan(vec![probe(0, noop)], roots.clone(), false);
        assert_eq!(p.witness, WitnessRequest::roots(roots.clone()));
        assert!(
            is_tree(&p, WitnessRequest::roots(roots), false),
            "{:?}",
            p.trees
        );
        let p = digest_plan(vec![probe(0, noop)], BTreeSet::new(), false);
        assert!(p.witness.is_empty() && p.trees.is_empty());
        // `--tests` covers the workspace: a tree with no root (#254), over an
        // empty request (D5.1a).
        let p = digest_plan(vec![probe(0, noop)], BTreeSet::new(), true);
        assert!(p.witness.is_empty());
        assert!(is_tree(&p, WitnessRequest::empty(), true), "{:?}", p.trees);
        let mut m = crate::engine::l5::test_support::empty_resolved();
        for id in ["r1", "r2", "r3"] {
            let mut r = crate::engine::l5::test_support::routine(id, "procedure");
            r.stable_routine_id = if id == "r3" {
                "other#"
            } else {
                "a:Codeunit:1#x"
            }
            .into();
            m.workspace.routines.push(r);
        }
        assert_eq!(
            WitnessRequest::roots(["a:Codeunit:1#x".to_string()].into()).scope(&m),
            WitnessScope::Subjects(["r1".to_string(), "r2".to_string()].into())
        );
    }

    /// #277 T14 (D5.1): the union of two requests scopes exactly the union of
    /// their scopes. Rows stated by assignment: `p1`, `p2` in the primary app,
    /// `d1` in a dependency. DISCRIMINATION: `primary: a.primary && b.primary`
    /// in `union` fails the (roots, primary) case; `a & b` for `only` the
    /// (p1, p2) one.
    #[test]
    fn witness_request_union() {
        let mut m = crate::engine::l5::test_support::empty_resolved();
        m.primary_app = Some(crate::engine::gate::app_attribution::App {
            app_guid: "app".to_string(),
            publisher: String::new(),
            name: String::new(),
            version: String::new(),
        });
        for (id, app) in [("p1", "app"), ("p2", "app"), ("d1", "dep")] {
            let mut r = crate::engine::l5::test_support::routine(id, "procedure");
            r.app_guid = app.to_string();
            r.stable_routine_id = format!("s:{id}");
            m.workspace.routines.push(r);
        }
        let subjects = |w: &WitnessRequest| match w.scope(&m) {
            WitnessScope::Subjects(s) => s,
            _ => panic!("a request scopes its subjects"),
        };
        let ids = |xs: &[&str]| -> BTreeSet<String> { xs.iter().map(|x| x.to_string()).collect() };
        assert_eq!(
            subjects(&WitnessRequest::primary()),
            ids(&["p1", "p2"]),
            "precondition: primary scopes the primary rows only"
        );
        // A policy's request: `primary` narrowed to the routines its rules read.
        let only = |xs: &[&str]| WitnessRequest {
            only: Some(ids(xs)),
            ..WitnessRequest::primary()
        };
        assert_eq!(subjects(&only(&["p1", "d1"])), ids(&["p1"]));
        for (name, a, b) in [
            (
                "(roots, roots)",
                WitnessRequest::roots(ids(&["s:d1"])),
                WitnessRequest::roots(ids(&["s:p1"])),
            ),
            (
                "(roots, primary)",
                WitnessRequest::roots(ids(&["s:d1"])),
                WitnessRequest::primary(),
            ),
            (
                "(empty, primary)",
                WitnessRequest::empty(),
                WitnessRequest::primary(),
            ),
            (
                "(empty, empty)",
                WitnessRequest::empty(),
                WitnessRequest::empty(),
            ),
            ("(p1, p2)", only(&["p1"]), only(&["p2"])),
            ("(p1, none)", only(&["p1"]), only(&[])),
            ("(p1, primary)", only(&["p1"]), WitnessRequest::primary()),
            (
                "(p1, roots)",
                only(&["p1"]),
                WitnessRequest::roots(ids(&["s:p2"])),
            ),
        ] {
            let mut want = subjects(&a);
            want.extend(subjects(&b));
            for u in [a.union(&b), b.union(&a)] {
                assert_eq!(subjects(&u), want, "{name}");
                assert!(u.covers(&a) && u.covers(&b), "{name}");
            }
        }
        assert!(!only(&["p1"]).covers(&only(&["p2"])));
        assert!(!only(&["p1"]).covers(&WitnessRequest::primary()));
        assert!(
            WitnessRequest::empty()
                .union(&WitnessRequest::empty())
                .is_empty()
        );
    }

    /// #277 D5: `Plan::merge` keeps every distinct run once, ORs `need_l4`
    /// and `after_run`, unions the requests and files each job's tree under
    /// its own id; one part comes back as itself. DISCRIMINATION: dropping
    /// the run dedup (push every run) fails "one run per key".
    #[test]
    fn plan_union_of_parts() {
        let run = || vec![probe(substrate::TRANSACTION_SPANS, noop)];
        let roots =
            |xs: &[&str]| -> BTreeSet<String> { xs.iter().map(|x| x.to_string()).collect() };
        let digest = |r: &[&str]| digest_plan(run(), roots(r), false);
        assert_eq!(
            digest(&["a"]).keys(),
            analyze_plan(run(), true).keys(),
            "precondition: digest and analyze share the run key"
        );

        let one = Plan::merge([(JobId(3), digest(&["a"]))]);
        assert_eq!(one.keys(), digest(&["a"]).keys());
        assert!(one.has_tree(JobId(3)) && !one.has_tree(JobId(0)));
        assert_eq!(one.witness, WitnessRequest::roots(roots(&["a"])));
        assert!(one.need_l4);

        let u = Plan::merge([
            (JobId(0), analyze_plan(run(), true)),
            (JobId(1), digest(&["a"])),
            (JobId(2), analyze_plan(run(), false)),
            (JobId(3), digest(&["b"])),
            (
                JobId(4),
                policy_plan(vec![probe(substrate::SUMMARIES, noop)], true, false),
            ),
        ]);
        assert_eq!(u.runs.len(), 3, "one run per key");
        assert!(u.need_l4);
        assert_eq!(
            u.after_run,
            substrate::TRANSACTION_SPANS | substrate::SUMMARIES
        );
        assert_eq!(
            u.witness,
            WitnessRequest::roots(roots(&["a", "b"])).union(&WitnessRequest::primary().with_arms()),
            "a merged plan keeps policy's need for the arms"
        );
        let jobs: Vec<JobId> = u.trees.iter().map(|(j, _)| *j).collect();
        assert_eq!(jobs, [JobId(1), JobId(3)]);
    }

    /// ENG-762: the arm rows are a declared need. The same plan without it composes none, and
    /// reading them then panics: an absent part never reads as "no arms".
    #[test]
    fn a_plan_without_the_need_composes_no_arm_rows() {
        let mut plan = policy_plan(vec![probe(substrate::SUMMARIES, noop)], true, false);
        let mut asked = view();
        asked.prepare(&plan);
        assert!(asked.raw().composed_arms().is_some());

        plan.witness = WitnessRequest::primary();
        let mut not_asked = view();
        not_asked.prepare(&plan);
        assert!(not_asked.raw().composed_arms().is_none());
        let read = std::panic::AssertUnwindSafe(|| {
            not_asked.raw().code_and_arms();
        });
        let msg = panic_text("arms", std::panic::catch_unwind(read));
        assert!(msg.contains("the arm part was not composed"), "{msg}");
    }

    /// ENG-762: explain's and query's plans have a tree and no run: they compose the derived
    /// rows only in a program with a configured dispatch (the CLI's
    /// `cli_eng762_configured_renderers` reads those rows through both commands).
    #[test]
    fn a_tree_composes_derived_rows_only_for_a_configured_dispatch() {
        let explain = explain_plan(BTreeSet::from(["r".to_string()]));
        let query = query_cone_plan(Some("r".to_string()));
        for plan in [&explain, &query] {
            assert!(plan.composes_derived(true));
            assert!(!plan.composes_derived(false));
        }
        assert!(!query_plan().composes_derived(true), "no tree");
    }

    /// `take_run` removes the stored output: a second take, or a `run` of the
    /// key, panics naming it. DISCRIMINATION: `take_run` returning a clone
    /// (`self.run(key)`) without removing the entry fails both cases.
    #[test]
    fn a_taken_run_is_gone() {
        type After = fn(&mut View, &RunKey);
        let plan = Plan::for_test(vec![vec![probe(0, noop)]], true, false, 0);
        let key = plan.keys()[0].clone();
        let cases: [(&str, After); 2] = [
            ("a second take", |v, k| drop(v.take_run(k))),
            ("run", |v, k| drop(v.run(k))),
        ];
        for (name, after) in cases {
            let msg = panic_text(
                name,
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut v = view();
                    v.prepare(&plan);
                    drop(v.take_run(&key));
                    after(&mut v, &key);
                })),
            );
            assert!(msg.contains("\"probe\""), "{name}: {msg}");
        }
    }

    /// #222 Task 2: `prepare_l4_seeded` under a never-cancel control with
    /// nothing to reuse (the host's first refresh), never cancelled.
    fn prepare_l4_unseeded(v: &mut View) -> (CoreSummaries, SolveOutcome) {
        let never = || false;
        let control = L4Control {
            cancel: &never,
            reuse: None,
        };
        v.prepare_l4_seeded(control).expect("never cancelled")
    }

    /// #222 Task 2: with no baseline, `prepare_l4_seeded` leaves the `l4` that
    /// `prepare(&query_plan())` does (bundle projection, diagnostics, SCC,
    /// warnings) and returns the core summaries that `prepare`'s own
    /// `build_l4` call drops (rebuilt here off the same view's model,
    /// relation and cross-app inputs), on an r0 fixture single-app and on a
    /// dependency-publisher fixture in both universes. DISCRIMINATION:
    /// solving without the cross-app inputs (`None`) fails the cross-app
    /// case (its fixed roles reach the core summaries). Stated limit: an
    /// `l4` built over `ExecRelation::single_app` on a cross-app target stays
    /// GREEN, redundant: the cross-app base keeps only workspace callers'
    /// calls in `model.calls.kept_edges()`, so the Primary payload and SCC, all
    /// `build_l4` reads, are the same.
    #[test]
    fn prepare_l4_seeded_without_reuse_equals_query_plan() {
        use crate::engine::l4::summary_runner::summary_runner_seeded::l4_projection;
        let r0 = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-d1-multi-caller");
        let dep = tempfile::tempdir().unwrap();
        crate::engine::l5::test_support::write_fixture_step4(dep.path());
        for (name, dir, single_app) in [
            ("r0 single-app", r0.as_path(), true),
            ("dependency single-app", dep.path(), true),
            ("dependency cross-app", dep.path(), false),
        ] {
            let inputs = crate::program::inputs::WorkspaceInputs::read(dir, &Default::default());
            let new_view =
                || View::new(AnalysisTarget::build(&inputs, single_app, "query").expect("target"));
            let mut want = new_view();
            want.prepare(&query_plan());
            let mut got = new_view();
            let (got_core, outcome) = prepare_l4_unseeded(&mut got);
            assert!(
                outcome.full && outcome.seeded == 0,
                "{name}: a solve with no baseline re-solves everything"
            );
            let req = L4Request {
                extra_diagnostics: vec![],
                control: None,
            };
            let cross = want.target().cross_app_inputs();
            let (_, want_core) = build_l4(want.model(), want.rel(), req, cross.as_ref());
            let project = |v: &View, core: &CoreSummaries| {
                let l4 = v.l4();
                (
                    l4_projection(&l4.bundle, &core.0, &l4.summarize_diagnostics, &l4.scc),
                    l4.warnings.clone(),
                )
            };
            let (w, g) = (project(&want, &want_core), project(&got, &got_core));
            assert!(
                want.l4().bundle.routines_with_rows().next().is_some(),
                "precondition: {name} has a bundle row"
            );
            assert_eq!(g, w, "{name}: l4 differs from the query plan's");
        }
    }

    /// #222 Task 2 (Review Focus 5): `take_l4` moves the solve out and
    /// releases the cell: `l4()` then panics, and so does a second
    /// `prepare_l4_seeded`. DISCRIMINATION: dropping `note_release` from
    /// `take_l4` leaves the second prepare unrefused.
    #[test]
    fn take_l4_releases_the_cell() {
        let mut v = view();
        let _ = prepare_l4_unseeded(&mut v);
        let taken = v.take_l4();
        assert!(v.l4.is_none(), "the cell is empty after the take");
        drop(taken);
        let msg = panic_text(
            "l4()",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = v.l4();
            })),
        );
        assert!(msg.contains("l4 cell not filled"), "l4(): {msg}");
        let msg = panic_text(
            "a second prepare_l4_seeded",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = prepare_l4_unseeded(&mut v);
            })),
        );
        assert!(
            msg.contains("L4 released; a View fills each cell once"),
            "second prepare: {msg}"
        );
    }

    /// #222 review R2-1: a second `prepare_l4_seeded` with no `take_l4` in
    /// between panics on the "L4 filled" assert. DISCRIMINATION: deleting that
    /// assert lets the second fill run.
    #[test]
    fn second_prepare_l4_seeded_without_take_panics() {
        let mut v = view();
        let _ = prepare_l4_unseeded(&mut v);
        let msg = panic_text(
            "a second prepare_l4_seeded",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = prepare_l4_unseeded(&mut v);
            })),
        );
        assert!(
            msg.contains("L4 filled; a View fills each cell once"),
            "second prepare: {msg}"
        );
    }

    /// #222 final r1 FX-4: `prepare_l4_seeded` refuses a released `Rel` or
    /// `Base`, as `prepare` does, instead of refilling `rel`. DISCRIMINATION:
    /// checking only `Cell::L4` lets both fills run.
    #[test]
    fn prepare_l4_seeded_refuses_a_released_rel_or_base() {
        for cell in [Cell::Rel, Cell::Base] {
            let mut v = view();
            v.release(cell);
            let msg = panic_text(
                "prepare_l4_seeded after a release",
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = prepare_l4_unseeded(&mut v);
                })),
            );
            assert!(
                msg.contains(&format!("{cell:?} released; a View fills each cell once")),
                "{cell:?}: {msg}"
            );
            assert!(v.rel.is_none(), "{cell:?}: rel is not refilled");
        }
    }

    /// #222 final r1 FX-10: like `prepare` with no tree (#160 F1-C2),
    /// `prepare_l4_seeded` drops the cross-app base's dependency calls.
    /// Precondition: the base holds some. DISCRIMINATION: deleting the drop
    /// leaves them.
    #[test]
    fn prepare_l4_seeded_drops_the_dependency_calls() {
        let tmp = tempfile::tempdir().unwrap();
        crate::engine::l5::test_support::write_fixture_dep_ledger(tmp.path());
        let inputs = crate::program::inputs::WorkspaceInputs::read(tmp.path(), &Default::default());
        let mut v = View::new(AnalysisTarget::build(&inputs, false, "l4-host").expect("cross-app"));
        let calls = |v: &View| match v.target() {
            AnalysisTarget::CrossApp(b) => b.dependency_calls.as_ref().map(|c| c.len()),
            AnalysisTarget::SingleApp(_) => panic!("precondition: cross-app"),
        };
        assert!(
            calls(&v).is_some_and(|n| n > 0),
            "precondition: the base holds dependency calls"
        );
        let _ = prepare_l4_unseeded(&mut v);
        assert_eq!(calls(&v), None, "dropped by the seeded prepare");
    }

    /// `release_all_but` drops every filled cell but the kept ones, Ordering
    /// included. DISCRIMINATION: leaving `Cell::Ordering` out of `Cell::ALL`
    /// fails the ordering assertion.
    #[test]
    fn release_all_but_keeps_only_the_named_cells() {
        let plan = Plan::for_test(
            vec![vec![probe(substrate::ORDERING_FACTS, noop)]],
            true,
            true,
            0,
        );
        let mut v = view();
        v.prepare(&plan);
        assert!(
            v.ordering.is_some() && v.det.is_some() && v.l4.is_some() && v.rel.is_some(),
            "precondition: all four cells filled"
        );
        v.release_all_but(&[Cell::L4]);
        assert!(v.ordering.is_none(), "ordering released");
        assert!(v.det.is_none() && v.rel.is_none(), "det and rel released");
        assert!(v.l4.is_some(), "the kept cell stays");
        assert_eq!(
            v.released,
            Cell::Det.bit()
                | Cell::Ordering.bit()
                | Cell::Rules.bit()
                | Cell::Rel.bit()
                | Cell::Raw.bit()
                | Cell::TreeRead.bit()
        );
    }

    /// A query read with no filter (every root, witnesses off).
    fn query_read() -> QueryRead {
        QueryRead {
            filters: crate::engine::l5::fingerprint_query::FingerprintFilters {
                roots: None,
                routine_selectors: vec![],
                include_inherited: true,
                witness_limit: crate::engine::l5::fingerprint_query::WitnessLimit::Disabled,
            },
            roots_config_ignored: false,
        }
    }

    /// An inventory read over an empty workspace's input set.
    fn inventory_read() -> InventoryRead {
        let tmp = tempfile::tempdir().unwrap();
        InventoryRead {
            inputs: crate::program::inputs::WorkspaceInputs::read(tmp.path(), &Default::default()),
            driver_version: "t".to_string(),
            deterministic: true,
            roots_config_ignored: false,
        }
    }

    /// A det-running plan with job 0's tree, read by `read`, over an empty
    /// request.
    fn tree_plan(read: TreeRead) -> Plan {
        Plan::for_test(
            vec![vec![probe(substrate::SUMMARIES, noop)]],
            true,
            false,
            0,
        )
        .with_trees(vec![(
            JobId(0),
            TreeDemand {
                subjects: WitnessRequest::empty(),
                tests: false,
                gaps_in_cone: false,
                include_reads: false,
                slice: None,
                asks: Vec::new(),
                read,
                stream: None,
            },
        )])
    }

    /// #160 step 9 T20 (spec §5): the tree-read lifecycle. (a) a
    /// `FingerprintQuery` read leaves a result `take_tree_read` returns once;
    /// (b) a `TreeRead` cell, filled and untaken or never filled, dies in
    /// `release_all_but(&[])`;
    /// (c) after `prepare` with any tree read the tree is gone, though `det`
    /// ran after it (E18); (d) `take_tree_read` after an `Effects` plan panics
    /// with its message; (e) `Effects` still fills the effects; (f) every
    /// `Cell` bit is non-zero and distinct (the `u16` mask). The output-time
    /// census line is read field by field beside (b).
    /// DISCRIMINATION: B1, skipping the tree drop after a `FingerprintQuery`
    /// read, fails (c); B2, giving `Cell::TreeRead` the bit of `Cell::Det`,
    /// fails (f).
    #[test]
    fn tree_read_lifecycle() {
        // (a) and (c), FingerprintQuery.
        let mut v = view();
        v.prepare(&tree_plan(TreeRead::FingerprintQuery(query_read())));
        assert!(
            v.det.is_some(),
            "(c) precondition: det ran in the same prepare"
        );
        assert!(
            v.tree.is_none() && v.released & Cell::Tree.bit() != 0,
            "(c) the FingerprintQuery tree died inside prepare"
        );
        assert!(v.effects.is_empty(), "(a) a query read fills no effects");
        let TreeReadOut::FingerprintQuery(r) = v.take_tree_read(JobId(0)) else {
            panic!("(a) a FingerprintQuery read leaves a query result")
        };
        assert!(r.blocks.is_empty() && r.diagnostics.is_empty());
        assert!(
            v.tree_reads.is_empty() && v.released & Cell::TreeRead.bit() != 0,
            "(a) the take empties and releases the cell"
        );
        let msg = panic_text(
            "(a) a second take",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                drop(v.take_tree_read(JobId(0)))
            })),
        );
        assert!(msg.contains("no tree read"), "(a) {msg}");

        // (c) Inventory, then (b) and the census line.
        let mut v = view();
        v.prepare(&tree_plan(TreeRead::Inventory(inventory_read())));
        assert!(
            v.tree.is_none() && v.released & Cell::Tree.bit() != 0,
            "(c) the Inventory tree died inside prepare"
        );
        assert!(
            matches!(v.tree_reads.get(&JobId(0)), Some(TreeReadOut::Inventory(_))),
            "(b) precondition: an Inventory result is filled"
        );
        assert_eq!(
            v.census_output_line(),
            "[retained-census] view.output cells=Rel,TreeRead,Det rel_strong=1 tree=0"
        );
        v.release_all_but(&[]);
        assert!(v.tree_reads.is_empty(), "(b) the untaken result is dropped");
        assert!(v.released & Cell::TreeRead.bit() != 0, "(b) and released");
        assert_eq!(
            v.census_output_line(),
            "[retained-census] view.output cells= rel_strong=0 tree=0"
        );

        // (d) and (e), Effects.
        let mut v = view();
        let plan = tree_plan(TreeRead::Effects);
        assert!(
            plan.has_tree(JobId(0)),
            "(e) an Effects plan has job 0's tree"
        );
        v.prepare(&plan);
        assert!(v.tree.is_none(), "(e) the Effects tree died inside prepare");
        assert!(
            v.tree_reads.is_empty(),
            "(e) Effects fills no TreeRead cell"
        );
        drop(v.take_effects(JobId(0)));
        v.release_all_but(&[]);
        assert_ne!(
            v.released & Cell::TreeRead.bit(),
            0,
            "(b) an unfilled TreeRead is released too, as an unfilled Raw is"
        );
        let msg = panic_text(
            "(d) take_tree_read after Effects",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                drop(v.take_tree_read(JobId(0)))
            })),
        );
        assert!(
            msg.contains("no tree read: the plan asked for none"),
            "(d) {msg}"
        );
        // (e)'s converse, that only `Effects` fills the effects, is (a)'s "a
        // query read fills no effects" (#277: no `TreeRead::None`; no tree
        // demand is no tree).

        // (f) Every variant, listed by an exhaustive match so a new one is listed too.
        let all = [
            Cell::Det,
            Cell::L4,
            Cell::Ordering,
            Cell::Rel,
            Cell::Caps,
            Cell::Raw,
            Cell::Tree,
            Cell::Effects,
            Cell::TreeRead,
            Cell::Base,
            Cell::Rules,
        ];
        for c in all {
            match c {
                Cell::Det
                | Cell::L4
                | Cell::Ordering
                | Cell::Rel
                | Cell::Caps
                | Cell::Raw
                | Cell::Tree
                | Cell::Effects
                | Cell::TreeRead
                | Cell::Base
                | Cell::Rules => assert_ne!(c.bit(), 0, "(f) {c:?} has a bit"),
            }
        }
        let mask = all.iter().fold(0u16, |m, c| m | c.bit());
        assert_eq!(
            mask.count_ones() as usize,
            all.len(),
            "(f) every Cell bit is distinct"
        );
    }

    /// A2.10's "naming the missing bit" for every bit. DISCRIMINATION:
    /// deleting one arm of `substrate_bit_name` fails this.
    #[test]
    fn every_substrate_bit_has_a_name() {
        let all = substrate::ALL
            | substrate::DB_EFFECT_REVERSE_INDEX
            | substrate::ORDERING_FACTS
            | substrate::RULES;
        assert_eq!(all.count_ones(), 7, "precondition: seven bits");
        for i in 0..u32::BITS {
            let bit = 1u32 << i;
            if all & bit != 0 {
                let name = substrate_bit_name(bit);
                assert!(!name.contains("unnamed"), "bit {i}: {name}");
            }
        }
    }

    /// Rule 3. `d` is hand-stated: no fixture makes the solver cap (§4.4.7),
    /// so a real solve would leave both lists empty. DISCRIMINATION: taking
    /// the run's diagnostics from `det.demanded` instead of the key fails the
    /// empty assertion.
    #[test]
    fn run_diagnostics_follow_the_run_mask() {
        let d = SummarizeDiagnostic {
            severity: "warning".to_string(),
            stage: "summarize".to_string(),
            message: "x".to_string(),
        };
        let plan = Plan::for_test(
            vec![
                vec![probe(substrate::CORE_SUMMARIES, noop)],
                vec![probe(substrate::SUMMARIES, noop)],
            ],
            true,
            false,
            0,
        );
        let mut v = view();
        v.prepare_with_diagnostics(&plan, vec![d.clone()]);
        let k = plan.keys();
        let converted = Diagnostic {
            severity: d.severity,
            stage: d.stage,
            message: d.message,
        };
        // The seam reached the run (non-vacuity).
        assert_eq!(v.run(&k[0]).summarize_diagnostics, [converted]);
        assert!(v.run(&k[1]).summarize_diagnostics.is_empty());
    }
}
