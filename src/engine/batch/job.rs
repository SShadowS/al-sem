//! #277 D1: a command cut into the parts the batch driver calls. A job names
//! the views it reads (`demands`), states per view what it needs from the one
//! prepared plan (`resolve`, after the build, D4.2), computes off the prepared
//! view (`compute`), and turns its sides into one document (`finalize`) and
//! that document into ordered writes (`serialize`, D2.3).

use std::any::Any;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use crate::engine::batch::output::JobOutput;
use crate::engine::gate::run::{AnalysisTarget, ModelFailure, TargetFailure};
use crate::engine::l5::digest_cli::DigestEffects;
use crate::engine::l5::registry::RunOutput;
use crate::engine::l5::routine_rollup::{RollupCx, RoutineNames};
use crate::engine::l5::snapshot::{SnapshotIdentityTable, derive_identity_table};
use crate::engine::session::{Cell, JobId, Plan, RunKey, TreeReadOut, View};
use crate::program::inputs::{WorkspaceInputs, WorkspaceNeeds};
use crate::program::model::workspace::Model;
use crate::program::resolve::full::FreshCoverage;
use crate::program::resolved::ResolvedProgram;

/// A job's side: its index among the job's demands (diff: old 0, new 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SideIx(pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ViewUniverse {
    CrossApp,
    SingleApp,
}

/// One view per key per batch (D4.1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewKey {
    /// `std::path::absolute`, not canonical: two spellings that absolutise
    /// differently are two views (stated).
    pub workspace: PathBuf,
    pub universe: ViewUniverse,
    pub no_roots_config: bool,
}

/// A workspace path as a view key and the reader spell it (D4.1):
/// `std::path::absolute`, never canonical.
fn absolute(workspace: &Path) -> PathBuf {
    std::path::absolute(workspace).unwrap_or_else(|_| workspace.to_path_buf())
}

impl ViewKey {
    pub fn new(workspace: &Path, single_app: bool, no_roots_config: bool) -> ViewKey {
        ViewKey {
            workspace: absolute(workspace),
            universe: if single_app {
                ViewUniverse::SingleApp
            } else {
                ViewUniverse::CrossApp
            },
            no_roots_config,
        }
    }
}

/// What a demand needs from its view's ONE builder (D4.1); a view's needs are
/// the union of its demands'.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewNeeds {
    /// `alsem analyze`'s extras: the program coverage (`fresh`), the physical
    /// rows and the object-fact census.
    pub analyze_extras: bool,
    /// The program, lent before the model is built (D9): `alsem graph`.
    pub graph: bool,
    /// The model: every job but graph.
    pub model: bool,
    /// Each routine's rules, built at model assembly from the IR
    /// (`ModelRoutine::rules`, intent-evidence spec §4.1b). `alsem explain`
    /// sets it; `analyze` does when a selected detector requires
    /// `substrate::RULES` ([`ViewNeeds::analyze_for`]). It changes what the model holds, not which
    /// workspace or universe it is, so it stays out of [`ViewKey`]: a view
    /// whose union has it builds rules for every demand on it.
    pub rules: bool,
    /// Each routine's evidence-card text (`ModelRoutine::card_text`: doc,
    /// object caption, page actions, a test's own asserts; spec §4.4), built at
    /// assembly from the IR. Only `alsem explain` sets it. Out of [`ViewKey`]
    /// for the same reason as `rules`.
    pub card_text: bool,
    /// The program's sited graph (agent-tasks design §1.2 M0-1/M0-2): a
    /// one-shot view builds it off the lent program (so `graph` is set with
    /// it); a resident revision serves its kept `ArtifactKey::Sited`. The
    /// job's side is [`Job::sited`].
    pub sited: bool,
    /// Each routine's guard arms (`ModelRoutine::site_guards`: the enclosing
    /// conditions of its sites, agent-tasks design §9.4), built at assembly
    /// from the IR. `alsem prove` with a filter and `alsem events contract` set it. Out of
    /// [`ViewKey`] for the same reason as `rules`.
    pub site_guards: bool,
    /// The per-table event inventory (`ProgramEvents::tables`, ENG-167),
    /// built at model assembly from the program graph: `alsem events table`
    /// and the global-trigger consumers set it. Out of [`ViewKey`] for the
    /// same reason as `rules`.
    pub table_events: bool,
    /// ENG-163: each object's declared field references
    /// (`ModelObject::declared_refs`), built at assembly by a pass of their own
    /// over each file's text: `query touches --field`, `explain --field` and
    /// the field census set it. Out of [`ViewKey`] for the same reason as
    /// `rules`.
    pub declared_refs: bool,
}

impl ViewNeeds {
    pub const MODEL: ViewNeeds = ViewNeeds {
        analyze_extras: false,
        graph: false,
        model: true,
        rules: false,
        card_text: false,
        sited: false,
        site_guards: false,
        table_events: false,
        declared_refs: false,
    };
    /// `alsem events table`: the model with its table-event inventory.
    pub const TABLE_EVENTS: ViewNeeds = ViewNeeds {
        table_events: true,
        ..ViewNeeds::MODEL
    };
    /// `alsem events contract` (ENG-254): the model with its sites' guard arms
    /// (the conditions around each raise).
    pub const EVENTS_CONTRACT: ViewNeeds = ViewNeeds {
        site_guards: true,
        ..ViewNeeds::MODEL
    };
    pub const ANALYZE: ViewNeeds = ViewNeeds {
        analyze_extras: true,
        ..ViewNeeds::MODEL
    };
    pub const GRAPH: ViewNeeds = ViewNeeds {
        analyze_extras: false,
        graph: true,
        model: false,
        rules: false,
        card_text: false,
        sited: false,
        site_guards: false,
        table_events: false,
        declared_refs: false,
    };
    /// `alsem prove` with a filter (agent-tasks design §9, E1): the model with
    /// its rules (the error message texts) and its sites' guard arms.
    pub const PROVE_SLICE: ViewNeeds = ViewNeeds {
        rules: true,
        site_guards: true,
        ..ViewNeeds::MODEL
    };
    /// A job reading the sited graph alone (no model).
    pub const SITED: ViewNeeds = ViewNeeds {
        sited: true,
        ..ViewNeeds::GRAPH
    };
    /// A model job that also walks the sited graph ([`ViewCx::sited`]): the
    /// callers' context questions and explain --callers-context (agent-tasks
    /// design §6), `query touches --field --from` asked up (§7: R0 names the
    /// field's callers). Single-app, the workspace program is lent for the
    /// graph (`build_view_model`). One-shot, the
    /// graph is built off the lent program and kept for the compute; a
    /// resident revision serves its kept `ArtifactKey::Sited`.
    pub const MODEL_SITED: ViewNeeds = ViewNeeds {
        graph: true,
        sited: true,
        ..ViewNeeds::MODEL
    };
    /// `alsem explain`: the model with its rules and its card text.
    pub const EXPLAIN: ViewNeeds = ViewNeeds {
        rules: true,
        card_text: true,
        ..ViewNeeds::MODEL
    };

    /// `alsem analyze` running `detectors`: [`ViewNeeds::ANALYZE`], with
    /// `rules` iff a selected detector requires `substrate::RULES`
    /// (`registry::assembly_needs`). A default run selects none, so it builds
    /// no rules.
    #[must_use]
    pub fn analyze_for(detectors: &[crate::engine::l5::registry::Detector]) -> ViewNeeds {
        ViewNeeds {
            analyze_extras: true,
            ..ViewNeeds::detectors(detectors)
        }
    }

    /// The model the registry's default set runs on ([`ViewNeeds::detectors`]): every job
    /// whose plan runs `default_detectors()` (digest, prove, diff --strict, policy,
    /// fingerprint, events fanout/chains, impact) declares it.
    #[must_use]
    pub fn default_set() -> ViewNeeds {
        ViewNeeds::detectors(&crate::engine::l5::detectors::default_detectors())
    }

    /// A model that `detectors` run on (ENG-758): [`ViewNeeds::MODEL`] with the level-1
    /// facts their `requires` name (`registry::assembly_needs`). Every job whose plan runs
    /// detectors declares its model through this, so a detector never meets a model
    /// without its facts (the inventory and the rules panic when read unbuilt).
    #[must_use]
    pub fn detectors(detectors: &[crate::engine::l5::registry::Detector]) -> ViewNeeds {
        let a = crate::engine::l5::registry::assembly_needs(detectors);
        ViewNeeds {
            rules: a.rules,
            table_events: a.table_events,
            ..ViewNeeds::MODEL
        }
    }

    pub fn union(self, other: ViewNeeds) -> ViewNeeds {
        ViewNeeds {
            analyze_extras: self.analyze_extras || other.analyze_extras,
            graph: self.graph || other.graph,
            model: self.model || other.model,
            rules: self.rules || other.rules,
            card_text: self.card_text || other.card_text,
            sited: self.sited || other.sited,
            site_guards: self.site_guards || other.site_guards,
            table_events: self.table_events || other.table_events,
            declared_refs: self.declared_refs || other.declared_refs,
        }
    }

    /// What the model assembly builds for these needs.
    #[must_use]
    pub fn assembly(self) -> crate::program::model::workspace::AssemblyNeeds {
        crate::program::model::workspace::AssemblyNeeds {
            rules: self.rules,
            card_text: self.card_text,
            site_guards: self.site_guards,
            table_events: self.table_events,
            declared_refs: self.declared_refs,
        }
    }
}

/// One view a job reads.
pub struct ViewDemand {
    pub key: ViewKey,
    pub side: SideIx,
    pub needs: ViewNeeds,
    /// The workspace's one read ([`WorkspaceReader`]); every demand on a view
    /// holds the same read.
    pub inputs: Arc<WorkspaceInputs>,
}

impl ViewDemand {
    pub fn new(
        key: ViewKey,
        side: SideIx,
        needs: ViewNeeds,
        inputs: Arc<WorkspaceInputs>,
    ) -> ViewDemand {
        ViewDemand {
            key,
            side,
            needs,
            inputs,
        }
    }

    /// The demands of a job of one side (#277 E12-C8): side 0 on the view of
    /// its workspace read, in its universe. The read is handed to the driver
    /// ([`WorkspaceRead::hand_off`]).
    pub fn one(
        inputs: &dyn WorkspaceRead,
        single_app: bool,
        no_roots_config: bool,
        needs: ViewNeeds,
    ) -> Vec<ViewDemand> {
        let inputs = inputs.hand_off();
        let key = ViewKey::new(&inputs.workspace, single_app, no_roots_config);
        vec![ViewDemand::new(key, SideIx(0), needs, inputs)]
    }
}

/// A job's hold on its workspace read (#277 R7-1, D6.3). A job derives what
/// it needs from the read when it is made ([`get`](Self::get)), hands the
/// read to the driver in `demands` ([`hand_off`](Self::hand_off)), and from
/// then on reads it only through [`ViewCx::inputs`]. The driver drops each
/// read after its last view, so in a batch over several workspaces a read
/// does not outlive its views.
pub trait WorkspaceRead {
    /// The read, while the job holds it.
    fn get(&self) -> Arc<WorkspaceInputs>;
    /// The read, for the job's demand.
    fn hand_off(&self) -> Arc<WorkspaceInputs>;
}

/// A library caller's read: the caller keeps its own `Arc`, as a standalone
/// run of one workspace may.
impl WorkspaceRead for Arc<WorkspaceInputs> {
    fn get(&self) -> Arc<WorkspaceInputs> {
        Arc::clone(self)
    }
    fn hand_off(&self) -> Arc<WorkspaceInputs> {
        Arc::clone(self)
    }
}

/// The binary's read: given up to the driver by `hand_off`, so nothing but
/// the driver holds it once the batch runs.
pub struct HandOff(RefCell<Option<Arc<WorkspaceInputs>>>);

impl HandOff {
    pub fn new(inputs: Arc<WorkspaceInputs>) -> HandOff {
        HandOff(RefCell::new(Some(inputs)))
    }
}

impl WorkspaceRead for HandOff {
    fn get(&self) -> Arc<WorkspaceInputs> {
        self.0
            .borrow()
            .clone()
            .expect("a job reads its workspace through ViewCx::inputs once the driver holds it")
    }
    fn hand_off(&self) -> Arc<WorkspaceInputs> {
        self.0
            .borrow_mut()
            .take()
            .expect("a job hands its read off once")
    }
}

/// One `WorkspaceInputs` per workspace path (D3; plan Task 7 Step 2b): every
/// job of a batch reads its workspace through this, so jobs on one path share
/// one `Arc`, read with the union of every job's needs on that path, stated
/// before the first read. A read happens on the first ask, so a standalone
/// command reads where it always did. The reader keeps each read alive only
/// while the jobs are made, so a job that gives its read up early (one that
/// fails before its view) never makes the next job read it again (#277 final
/// r2 R2-5); after [`made`](Self::made) the jobs and then the driver hold
/// them, and the driver drops each after its last view (#277 E12-C2).
#[derive(Default)]
pub struct WorkspaceReader {
    planned: BTreeMap<PathBuf, WorkspaceNeeds>,
    read: RefCell<BTreeMap<PathBuf, (WorkspaceNeeds, Weak<WorkspaceInputs>)>>,
    making: RefCell<Vec<Arc<WorkspaceInputs>>>,
}

impl WorkspaceReader {
    /// A reader for the jobs that will read each `(workspace, needs)`.
    pub fn new(reads: impl IntoIterator<Item = (PathBuf, WorkspaceNeeds)>) -> WorkspaceReader {
        let mut planned = BTreeMap::new();
        for (path, needs) in reads {
            planned
                .entry(absolute(&path))
                .and_modify(|n: &mut WorkspaceNeeds| *n = n.union(needs))
                .or_insert(needs);
        }
        WorkspaceReader {
            planned,
            ..WorkspaceReader::default()
        }
    }

    /// Serve `inputs` as its workspace's read, made by the caller (a resident
    /// revision's, context-server design r3 §4.3): a job on that workspace
    /// reads nothing itself. The caller checked the job asks no more than the
    /// read holds (`WorkspaceInputs::holds`); a job that does trips the
    /// reader's own needs assertion.
    pub fn give(&self, inputs: Arc<WorkspaceInputs>) {
        let held = WorkspaceNeeds {
            build_only: inputs.build_only,
            fingerprint_rows: inputs.snapshot_inputs.is_some(),
        };
        self.read
            .borrow_mut()
            .insert(absolute(&inputs.workspace), (held, Arc::downgrade(&inputs)));
        self.making.borrow_mut().push(inputs);
    }

    /// Every job is made: the reader gives its reads up to them.
    pub fn made(&self) {
        self.making.borrow_mut().clear();
    }

    /// `workspace`'s one read with `injected`'s inputs too (a test
    /// universe's, agent-tasks §4.3). A read given by the caller (a resident
    /// test universe's pinned read) serves it when it took the same injected
    /// inputs; any other read of the workspace is not reused.
    pub fn read_scoped(
        &self,
        workspace: &Path,
        needs: WorkspaceNeeds,
        injected: &crate::program::inputs::Injected,
    ) -> Arc<WorkspaceInputs> {
        if injected.is_empty() {
            return self.read(workspace, needs);
        }
        let key = absolute(workspace);
        if let Some((_, inputs)) = self.read.borrow().get(&key)
            && let Some(inputs) = inputs.upgrade()
            && inputs.injected == *injected
        {
            return inputs;
        }
        let needs = self.planned.get(&key).map_or(needs, |p| p.union(needs));
        let inputs = WorkspaceInputs::read_scoped(workspace, &needs, injected);
        self.making.borrow_mut().push(Arc::clone(&inputs));
        inputs
    }

    /// `workspace`'s one read, holding at least `needs`.
    pub fn read(&self, workspace: &Path, needs: WorkspaceNeeds) -> Arc<WorkspaceInputs> {
        let key = absolute(workspace);
        let mut read = self.read.borrow_mut();
        if let Some((held, inputs)) = read.get(&key)
            && let Some(inputs) = inputs.upgrade()
        {
            assert_eq!(
                held.union(needs),
                *held,
                "a workspace read without a job's needs: {}",
                key.display()
            );
            return inputs;
        }
        let needs = self.planned.get(&key).map_or(needs, |p| p.union(needs));
        let inputs = WorkspaceInputs::read(workspace, &needs);
        read.insert(key, (needs, Arc::downgrade(&inputs)));
        self.making.borrow_mut().push(Arc::clone(&inputs));
        inputs
    }
}

/// What one demand needs from its view's ONE plan (D5): its own plan (a
/// factory's; `Plan::merge` merges the view's parts), the cells it reads after
/// `prepare` (D6.1: a cell a later demand reads is not released before it),
/// and what `resolve` hands to `compute`.
pub struct PlanPart {
    pub plan: Plan,
    pub reads: Vec<Cell>,
    pub carry: Option<Box<dyn Any + Send>>,
}

/// A job's failure on one side: the writes (a stderr line) and the exit it
/// ends with, a [`JobOutput`] (#277 E12-C7: one shape, not two).
pub type JobFailure = JobOutput;

/// One side's computed document; only its job reads it (no shared shape
/// across commands). `bytes`: what it holds, for the `batch.held` census
/// (D6.3); only a side that can wait for a later view (diff's) states it.
pub struct SideDoc {
    doc: Box<dyn Any + Send>,
    bytes: u64,
}

impl SideDoc {
    pub fn new<T: Any + Send>(doc: T) -> SideDoc {
        SideDoc::held(doc, 0)
    }

    /// A side document of `bytes` bytes.
    pub fn held<T: Any + Send>(doc: T, bytes: u64) -> SideDoc {
        SideDoc {
            doc: Box::new(doc),
            bytes,
        }
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn take<T: Any>(self) -> T {
        *self.doc.downcast().expect("a side document of its own job")
    }
}

/// A finished job's document, before it is serialized.
pub struct Doc(Box<dyn Any + Send>);

impl Doc {
    pub fn new<T: Any + Send>(doc: T) -> Doc {
        Doc(Box::new(doc))
    }

    pub fn take<T: Any>(self) -> T {
        *self.0.downcast().expect("a document of its own job")
    }

    /// A one-side job's document ([`Job::finalize`]'s default): its side, or
    /// the side's failure.
    pub fn one<T: Any>(self) -> Result<T, JobFailure> {
        self.take::<Result<SideDoc, JobFailure>>()
            .map(SideDoc::take)
    }
}

/// What `resolve` reads: the view's model and workspace read, and its
/// identity table, derived once per view on the first ask and dropped when
/// the resolve step ends (D4.2 (3)).
pub struct ResolveCx<'a> {
    model: &'a Model,
    inputs: &'a Arc<WorkspaceInputs>,
    ids: OnceCell<SnapshotIdentityTable>,
}

impl<'a> ResolveCx<'a> {
    pub(crate) fn new(model: &'a Model, inputs: &'a Arc<WorkspaceInputs>) -> ResolveCx<'a> {
        ResolveCx {
            model,
            inputs,
            ids: OnceCell::new(),
        }
    }

    pub fn model(&self) -> &'a Model {
        self.model
    }

    /// The view's workspace read (#277 R7-1: the job handed its own off).
    pub fn inputs(&self) -> &'a Arc<WorkspaceInputs> {
        self.inputs
    }

    pub fn ids(&self) -> &SnapshotIdentityTable {
        self.ids.get_or_init(|| derive_identity_table(self.model))
    }
}

/// Why a view built no model; each job words it as its own command does
/// (D4.1): `target` as `AnalysisTarget`'s callers word it, `analyze` as
/// `alsem analyze` classifies it, with its program coverage (`Some` on a view
/// with analyze's extras). `inputs`: the view's read, which analyze's empty
/// report reads (the job handed its own off, #277 R7-1).
pub struct ViewFailure {
    pub target: TargetFailure,
    pub analyze: Option<Box<(Result<FreshCoverage, String>, ModelFailure)>>,
    pub inputs: Arc<WorkspaceInputs>,
}

impl std::fmt::Debug for ViewFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewFailure")
            .field("target", &self.target)
            .field("analyze", &self.analyze)
            .field("workspace", &self.inputs.workspace)
            .finish()
    }
}

/// Where on a view each cell and run is last read: the position of the last
/// demand whose plan reads it. A demand at position `k` must keep what a later
/// demand reads, which is exactly what is last read after `k`. Built once per
/// view in one pass, so each question is one lookup. It replaces handing every
/// demand copies of all later demands' reads, which made a view of n demands
/// cost O(n²): 5,488 `query effects` jobs on one view ran for over ten minutes
/// (G14).
#[derive(Default)]
pub(crate) struct LastReads {
    cells: HashMap<Cell, usize>,
    runs: HashMap<RunKey, usize>,
}

impl LastReads {
    /// Record that the demand at `pos` reads `cells` and `runs`. Called in
    /// increasing `pos` order, so the last call for a key wins.
    pub(crate) fn record(&mut self, pos: usize, cells: &[Cell], runs: &[RunKey]) {
        for c in cells {
            self.cells.insert(*c, pos);
        }
        for r in runs {
            match self.runs.get_mut(r) {
                Some(last) => *last = pos,
                None => {
                    self.runs.insert(r.clone(), pos);
                }
            }
        }
    }

    /// The reads of the demands after `pos`.
    pub(crate) fn after(&self, pos: usize) -> LaterReads<'_> {
        LaterReads {
            last: Some(self),
            pos,
            everything: false,
        }
    }
}

/// What the demands after one position on a view read ([`LastReads::after`]).
#[derive(Clone, Copy)]
pub(crate) struct LaterReads<'a> {
    last: Option<&'a LastReads>,
    pos: usize,
    /// Every cell and run is read later: a view served off retained cells
    /// (context-server design r3 §4.3 step 8), whose releases drop nothing.
    everything: bool,
}

impl LaterReads<'_> {
    /// No later demand: a test's one-demand run (`run_on_target`).
    #[cfg(test)]
    pub(crate) const NONE: LaterReads<'static> = LaterReads {
        last: None,
        pos: 0,
        everything: false,
    };

    /// Everything is read later (a resident revision's served views).
    pub(crate) const EVERYTHING: LaterReads<'static> = LaterReads {
        last: None,
        pos: 0,
        everything: true,
    };

    fn reads_cell(&self, cell: Cell) -> bool {
        self.everything
            || self
                .last
                .is_some_and(|l| l.cells.get(&cell).is_some_and(|&last| last > self.pos))
    }

    fn reads_run(&self, key: &RunKey) -> bool {
        self.everything
            || self
                .last
                .is_some_and(|l| l.runs.get(key).is_some_and(|&last| last > self.pos))
    }

    fn cells(&self) -> impl Iterator<Item = Cell> + '_ {
        self.last
            .into_iter()
            .flat_map(|l| &l.cells)
            .filter(|(_, last)| **last > self.pos)
            .map(|(cell, _)| *cell)
    }
}

/// One demand's access to its prepared view. Releases go through the driver
/// (D6.1, D6.2): a cell or run that a later demand on the view reads stays.
pub struct ViewCx<'a> {
    pub(crate) view: &'a mut View,
    pub(crate) inputs: &'a Arc<WorkspaceInputs>,
    pub(crate) fresh: Option<&'a Result<FreshCoverage, String>>,
    pub(crate) job: JobId,
    pub(crate) keys: Vec<RunKey>,
    pub(crate) has_tree: bool,
    pub(crate) later: LaterReads<'a>,
    pub(crate) carry: Option<Box<dyn Any + Send>>,
    /// Every run handed to a job on the view, under `ALSEM_RETAINED_CENSUS=1`
    /// only (D11): `Weak`, so the allocation's address stays unique while the
    /// view's census counts each distinct one once.
    pub(crate) handed: &'a mut Vec<HandedRun>,
    /// The view's sited graph, for a model demand that also declares
    /// [`ViewNeeds::sited`] ([`ViewNeeds::MODEL_SITED`]: the callers' context
    /// questions and explain --callers-context, agent-tasks design §6; `query
    /// touches --field --from`'s callers, §7): `Some(None)` when its build
    /// did not finish. `None` for every other demand (not declared).
    pub(crate) sited: Option<Option<&'a crate::program::impact_graph::SitedGraph>>,
    /// The routine names of the view's model, for a job that declares
    /// [`Job::reads_names`]; `None` when no job on the view does.
    pub(crate) names: Option<&'a dyn ViewNames>,
}

/// The tables of the view's routine names. They depend on nothing but the
/// model, so every job on the view reads the same ones. A trait: a `OnceCell`
/// of borrowed tables would make [`ViewCx`] invariant in `'a`.
pub(crate) trait ViewNames {
    /// `RollupCx::new` over the model and the loaded apps.
    fn rollup(&self) -> &RollupCx<'_>;
    /// `RoutineNames::new(model, &[])`: no app label.
    fn bare(&self) -> &RoutineNames<'_>;
}

/// [`ViewNames`] over a view's target, each table built on first use. It
/// borrows the target, so it can't outlive the model it describes.
pub(crate) struct TargetNames<'t> {
    target: &'t AnalysisTarget,
    rollup: OnceCell<RollupCx<'t>>,
    bare: OnceCell<RoutineNames<'t>>,
}

impl<'t> TargetNames<'t> {
    pub(crate) fn new(target: &'t AnalysisTarget) -> TargetNames<'t> {
        TargetNames {
            target,
            rollup: OnceCell::new(),
            bare: OnceCell::new(),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many rollup and bare tables [`TargetNames`] built on this thread.
    pub(super) static NAME_BUILDS: std::cell::Cell<(usize, usize)> =
        const { std::cell::Cell::new((0, 0)) };
}

impl ViewNames for TargetNames<'_> {
    fn rollup(&self) -> &RollupCx<'_> {
        self.rollup.get_or_init(|| {
            #[cfg(test)]
            NAME_BUILDS.with(|n| n.set((n.get().0 + 1, n.get().1)));
            RollupCx::new(self.target.resolved(), &self.target.dependencies().apps)
        })
    }

    fn bare(&self) -> &RoutineNames<'_> {
        self.bare.get_or_init(|| {
            #[cfg(test)]
            NAME_BUILDS.with(|n| n.set((n.get().0, n.get().1 + 1)));
            RoutineNames::new(self.target.resolved(), &[])
        })
    }
}

/// One run handed to a job (D11): the job, the allocation, its bytes.
pub(crate) type HandedRun = (JobId, Weak<RunOutput>, usize);

impl<'a> ViewCx<'a> {
    pub fn view(&self) -> &View {
        self.view
    }

    /// The view's workspace read.
    pub fn inputs(&self) -> &Arc<WorkspaceInputs> {
        self.inputs
    }

    /// The sited graph a model demand declared with [`ViewNeeds::sited`]:
    /// `None` only when its build did not finish (cancelled). Reading it
    /// without the declaration panics: "not built" never reads as "no
    /// graph". The reference outlives this borrow of the context, so a job
    /// can walk it while it releases cells.
    pub fn sited(&self) -> Option<&'a crate::program::impact_graph::SitedGraph> {
        self.sited.expect(
            "the sited graph was read without its declaration: set ViewNeeds::sited on the demand",
        )
    }

    /// The view's routine names. As [`ViewCx::sited`], the reference outlives
    /// this borrow of the context.
    pub(crate) fn names(&self) -> &'a dyn ViewNames {
        self.names
            .expect("the routine names were read without their declaration: Job::reads_names")
    }

    /// The program coverage of an analyze view.
    pub fn fresh(&self) -> &Result<FreshCoverage, String> {
        self.fresh.expect("the analyze builder's view")
    }

    /// This demand's run keys, in its plan's order.
    pub fn keys(&self) -> &[RunKey] {
        &self.keys
    }

    /// Whether `prepare` composed this job's tree.
    pub fn has_tree(&self) -> bool {
        self.has_tree
    }

    /// What this job's `resolve` handed on.
    pub fn take_carry<T: Any>(&mut self) -> T {
        *self
            .carry
            .take()
            .expect("resolve's carry")
            .downcast()
            .expect("the carry of its own job")
    }

    /// This job's tree effects (D5.4).
    pub fn take_effects(&mut self) -> DigestEffects {
        self.view.take_effects(self.job)
    }

    /// This job's streamed tree read (a tree demand with
    /// `TreeDemand::stream`): its effects batch by batch.
    pub fn take_effects_stream(&mut self) -> crate::engine::session::EffectsStream {
        self.view.take_effects_stream(self.job)
    }

    /// This job's tree read (#160 step 9 D5; #277 D5.4).
    pub fn take_tree_read(&mut self) -> TreeReadOut {
        self.view.take_tree_read(self.job)
    }

    /// The run's output; the view's own copy is dropped unless a later demand
    /// reads it. Always the view's one allocation, never a copy (D11).
    pub fn take_run(&mut self, key: &RunKey) -> Arc<RunOutput> {
        let run = if self.later.reads_run(key) {
            self.view.run(key)
        } else {
            self.view.take_run(key)
        };
        if crate::engine::census::enabled() {
            let bytes = run.census_tally().bytes;
            self.handed.push((self.job, Arc::downgrade(&run), bytes));
        }
        run
    }

    /// [`View::release`], unless a later demand reads `cell`.
    pub fn release(&mut self, cell: Cell) {
        if !self.later.reads_cell(cell) {
            self.view.release(cell);
        }
    }

    /// [`View::release_all_but`], keeping what a later demand reads too.
    pub fn release_all_but(&mut self, keep: &[Cell]) {
        if self.later.everything {
            return;
        }
        let keep: Vec<Cell> = keep.iter().copied().chain(self.later.cells()).collect();
        self.view.release_all_but(&keep);
    }
}

/// A command as the driver runs it (D1).
pub trait Job {
    /// The command, for the job's trace spans (`job.<i>.<name>`, D10).
    fn name(&self) -> &'static str;
    /// A span a standalone run opens around its whole driver run (analyze's
    /// `analyze.total`, which `scripts/trace_summary.py` reads); none in a
    /// batch, where it would cover the other jobs.
    fn standalone_span(&self) -> Option<&'static str> {
        None
    }
    /// One per view the job reads; empty for a job with no view.
    fn demands(&self) -> Vec<ViewDemand>;
    /// Whether `compute` reads [`ViewCx::names`].
    fn reads_names(&self) -> bool {
        false
    }
    /// Per view, after its build (D4.2): this demand's part of the plan.
    fn resolve(&self, side: SideIx, cx: &ResolveCx<'_>) -> Result<PlanPart, JobFailure>;
    /// Off the prepared view.
    fn compute(&self, side: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure>;
    /// The view did not build: this command's own text and exit.
    fn view_failed(&self, side: SideIx, failure: &ViewFailure) -> Result<SideDoc, JobFailure>;
    /// A graph demand (D9): off the view's program, or its build error, lent
    /// before the model is built. Its side is done here.
    fn program(
        &self,
        _side: SideIx,
        _program: Result<&ResolvedProgram, &str>,
    ) -> Result<SideDoc, JobFailure> {
        unreachable!("a job that reads no program")
    }
    /// A sited-graph demand ([`ViewNeeds::sited`]): off the program's sited
    /// graph (built from the lent program one-shot, kept by a resident
    /// revision), or the program's build error. Its side is done here.
    /// `workers`: how many roots a job that walks per root may walk at once,
    /// stated by the route (TLS-21): the one-shot batch runner passes
    /// [`crate::engine::l5::digest_cli::default_reach_workers`], a resident
    /// revision serial.
    fn sited(
        &self,
        _side: SideIx,
        _graph: Result<&crate::program::impact_graph::SitedGraph, &str>,
        _workers: &crate::engine::l5::digest_cli::ReachWorkers,
    ) -> Result<SideDoc, JobFailure> {
        unreachable!("a job that reads no sited graph")
    }
    /// After the job's last view. The default: a job of at most one side.
    fn finalize(&self, sides: Vec<Result<SideDoc, JobFailure>>) -> Doc {
        let mut sides = sides.into_iter();
        let side = sides.next().expect("a one-side job's side");
        assert!(sides.next().is_none(), "a one-side job");
        Doc::new(side)
    }
    fn serialize(&self, doc: Doc) -> JobOutput;
    /// The exit of a failed write (analyze 2, every other command 1).
    fn write_failure_exit(&self) -> u8 {
        1
    }
}

/// A job that failed its own validation: no view, its output already made,
/// and its command's write-failure exit (analyze 2, every other command 1).
pub struct Failed {
    pub output: JobOutput,
    pub write_failure_exit: u8,
}

impl Job for Failed {
    fn name(&self) -> &'static str {
        "failed"
    }
    fn demands(&self) -> Vec<ViewDemand> {
        vec![]
    }
    fn resolve(&self, _: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        unreachable!("a job with no view")
    }
    fn compute(&self, _: SideIx, _: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        unreachable!("a job with no view")
    }
    fn view_failed(&self, _: SideIx, _: &ViewFailure) -> Result<SideDoc, JobFailure> {
        unreachable!("a job with no view")
    }
    fn finalize(&self, _: Vec<Result<SideDoc, JobFailure>>) -> Doc {
        Doc::new(())
    }
    fn serialize(&self, _: Doc) -> JobOutput {
        self.output.clone()
    }
    fn write_failure_exit(&self) -> u8 {
        self.write_failure_exit
    }
}
