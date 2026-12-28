//! The **sited graph** (agent-tasks design §1.2 M0-1, §3.1): the may-execute
//! graph with one edge per site, before the export's collapse.
//!
//! The projection's builder ([`super::project`]) records every edge it adds
//! here, in the order it adds them. The exported `alsem graph` edges are the
//! COLLAPSE of these sites on `(from, to, kind)` ([`collapse`]): the strongest
//! confidence wins (its `via` and conditions with it), equal confidences keep
//! the first site's `via` and union their conditions, and the line is the
//! minimum over every site. The fold runs in site order, so the export is the
//! same bytes it was before the sited graph existed.
//!
//! Nodes, sites and source units are interned to `u32`; a node's strings live
//! once, in its [`Key`]. The graph holds no reference into the program, so a
//! resident revision keeps it after the program is dropped
//! (`ArtifactKey::Sited`).
//!
//! **Execution boundary.** Each site carries the boundary the graph alone can
//! state ([`Boundary`]); a static background start is its own,
//! [`Boundary::Background`] (F3). The finer boundaries the design names (a
//! checked against an unchecked `Codeunit.Run`, a trigger's temporary-record
//! state) come from body facts the program edges do not carry; their
//! consumers (R0, A) refine a [`Boundary::Run`] or [`Boundary::TriggerOf`]
//! site by its [`Anchor`].

use al_syntax::IdentifierFoldExt;
use std::collections::HashMap;

use super::project::{Conf, Hub, Key, Kind};
use crate::program::graph::ProgramGraph;
use crate::program::node::{AppRef, RoutineNodeId};

/// Every `via` the builder writes, by index ([`Site::via`]).
pub(crate) const VIAS: &[&str] = &[
    "call",
    "interface",
    "run",
    "implicitTrigger",
    "eventFlow",
    "lifecycle",
    "testRunner",
    "testHandler",
    "declaredRunnable",
    "parseRecovered",
    "coverageMiss",
    "hubExpansion",
    "opaqueBody",
    "dynamic",
    "unresolved",
    "dispatchingBuiltin",
    "backgroundStart",
    "clientEvent",
    "tableEvent",
    "codeLost",
    // ENG-691: a builtin raising a platform codeunit's event.
    "platformEvent",
    // ENG-828: a page shows another page as a `part`, which runs with it.
    "part",
];

/// Every route condition, in name order: a condition mask's bits, read low
/// to high, are the export's sorted `conditions`. `configuredDispatch` is the
/// projection's own (a catalogued configured-dispatch arm,
/// [`super::configured_dispatch`]); the others come from the resolver's
/// routes.
pub(crate) const CONDITIONS: &[&str] = &[
    "ambiguousDispatch",
    "configuredDispatch",
    "manualBinding",
    // ENG-691: a platform event a builtin may raise, depending on runtime text (a `SetFilter`
    // filter that may hold a `%` token).
    "mayRaise",
    "onTaskFailure",
    "runTriggerGuarded",
    "skipOnMissingLicense",
    "skipOnMissingPermission",
    "someBuilds",
];

/// The record operations a trigger boundary names.
pub(crate) const RECORD_OPS: &[&str] = &["insert", "modify", "delete", "rename", "validate"];

/// `via`'s index in [`VIAS`]. Panics on a `via` the table does not list: a
/// new rule adds its `via` there.
pub(crate) fn via_ix(via: &str) -> u8 {
    VIAS.iter()
        .position(|v| *v == via)
        .unwrap_or_else(|| panic!("via {via:?} is not in sited::VIAS")) as u8
}

/// The mask of `conditions` (names from [`CONDITIONS`]).
pub(crate) fn condition_mask<'a>(conditions: impl IntoIterator<Item = &'a str>) -> u16 {
    conditions.into_iter().fold(0u16, |m, c| {
        let i = CONDITIONS
            .iter()
            .position(|n| *n == c)
            .unwrap_or_else(|| panic!("condition {c:?} is not in sited::CONDITIONS"));
        m | (1 << i)
    })
}

/// The condition names of `mask`, sorted.
pub(crate) fn condition_names(mask: u16) -> impl Iterator<Item = &'static str> {
    CONDITIONS
        .iter()
        .enumerate()
        .filter(move |(i, _)| mask & (1 << i) != 0)
        .map(|(_, n)| *n)
}

/// What kind of execution a site enters (see the module doc for what is left
/// to the consumers).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Boundary {
    /// A call in the caller's own execution: a direct or interface call.
    Sync,
    /// A run of an object (`Codeunit.Run`, `Page.RunModal`, a typed-variable
    /// run, a declared runnable): checked or not is a body fact.
    Run,
    /// A static background start (`StartSession`, `TaskScheduler.CreateTask`,
    /// `CurrPage.EnqueueBackgroundTask` with a literal codeunit; F3): the
    /// target codeunit's object runs in a new session or task. No transaction
    /// is shared, the target has no UI, and its errors do not propagate back
    /// to the caller. A dynamic codeunit stays an `Open` site into the
    /// `run:codeunit` hub, whose anchor is the same call.
    Background,
    /// A publisher raising its subscribers.
    EventDispatch,
    /// A record operation firing a table trigger or a platform table event:
    /// the operation's index in [`RECORD_OPS`] when the graph names it.
    TriggerOf { op: Option<u8> },
    /// An object node running its triggers, parts and opened pages.
    Lifecycle,
    /// A test running a handler it lists.
    TestHandler,
    /// A test running its codeunit.
    TestRunner,
    /// An open site: into a hub, out of a hub, or out of an opaque body.
    Open,
}

/// A site's source anchor: its unit and span (0-based, the resolver's
/// [`crate::program::resolve::edge::CanonicalSpan`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Anchor {
    /// Index into [`SitedGraph::unit`].
    pub unit: u32,
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

impl Anchor {
    /// Where the site starts.
    #[must_use]
    pub fn start(&self) -> crate::program::resolve::edge::SourcePos {
        crate::program::resolve::edge::SourcePos {
            line: self.start_line,
            col: self.start_col,
        }
    }
}

/// A page action an action-run site stands for: the object declaring it and
/// its name as declared.
pub type RunAction = (crate::program::node::ObjectNodeId, Box<str>);

/// One site: one edge the builder added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    pub from: u32,
    pub to: u32,
    pub(crate) kind: Kind,
    pub(crate) conf: Conf,
    /// Index into [`VIAS`].
    pub(crate) via: u8,
    /// A [`CONDITIONS`] mask.
    pub(crate) conditions: u16,
    pub boundary: Boundary,
    /// `None` for an edge no call site makes (a rule, a hub expansion, a
    /// publisher's event flow).
    pub anchor: Option<Anchor>,
    /// Table-event dead dispatch ([`crate::program::table_event_guard`]), in
    /// `EntryExits` bits; 0 for every other site. On a platform publisher's
    /// `eventFlow` site: what the subscriber exits on first thing. On a
    /// `tableEvent` site: what the raising operation proves (its record
    /// temporary, RunTrigger false); on the `lifecycle` site from a page
    /// declared `SourceTableTemporary = true` into its source table's platform
    /// publishers: the record temporary. The reverse walk carries the first up
    /// to the publisher and does not cross a raising site that proves one of
    /// them ([`super::reverse`]). Not exported: the call-graph JSONL keeps the
    /// may-execute edge (one publisher node serves every raising site).
    pub(crate) guard: u8,
}

impl Site {
    #[must_use]
    pub fn via(&self) -> &'static str {
        VIAS[self.via as usize]
    }

    /// The export's 1-based line of this site.
    #[must_use]
    pub fn line(&self) -> Option<u32> {
        self.anchor.map(|a| a.start_line + 1)
    }

    /// [`SitedGraph::is_by_build_call`], for the graph's `nodes`.
    pub(crate) fn is_by_build_call(&self, nodes: &[Key]) -> bool {
        self.conf == super::project::Conf::Open
            && self.boundary == Boundary::Sync
            && matches!(self.via(), "call" | "interface")
            && matches!(nodes.get(self.to as usize), Some(Key::Routine(_)))
    }
}

/// Per-node flag bits ([`SitedGraph::flags`]).
pub mod flag {
    /// The node is in the workspace app or an app loaded from local source (a
    /// test universe's production app): a path of such nodes is `Local`.
    pub const LOCAL: u8 = 1;
    /// A hub (an open site's bounded stand-in).
    pub const HUB: u8 = 2;
    /// The universal hub `h:any`: a caller of every node.
    pub const UNIVERSAL: u8 = 4;
    /// A routine carrying `[Test]`.
    pub const TEST: u8 = 8;
    /// A `LOCAL` procedure apps outside the program may call: public access
    /// on an object that is not `Access = Internal`.
    pub const EXT_PUBLIC: u8 = 16;
    /// A `LOCAL` `protected` procedure on an object that is not internal: an
    /// extension object in an app outside the program may call it.
    pub const EXT_PROTECTED: u8 = 32;
    /// A `LOCAL` procedure only the app's `internalsVisibleTo` friends may call
    /// from outside (an `internal` procedure, or a public one on an internal
    /// object), in an app that names a friend.
    pub const EXT_FRIEND: u8 = 64;
    /// A symbol-only routine or object (no body; no source facts).
    pub const SYMBOL_ONLY: u8 = 128;
}

/// One routine's StableRoutineId, interned: its object part's index in
/// [`SitedGraph::stable_object`], the 32 bytes of its signature hash and the
/// `~` suffix of a split declaration (`split_decls`; 0: none).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct StableEntry {
    object: u32,
    hash: [u8; 32],
    suffix: u32,
    node: u32,
}

/// The program's sited graph (see the module doc). A site's id is its index
/// in [`SitedGraph::sites`].
pub struct SitedGraph {
    pub(crate) nodes: Vec<Key>,
    /// ENG-124: the node indexes sorted by their key, so a lookup is a binary search over
    /// `nodes` (4 bytes a node). It replaced a `HashMap<Key, u32>` that held a second copy of
    /// every key (20.4 MiB on CDO); the graph's lookups are per root or entry, not per edge.
    node_ix: Box<[u32]>,
    pub(crate) sites: Vec<Site>,
    units: Vec<Box<str>>,
    /// Each app's `(guid, name)`, for node ids.
    apps: HashMap<AppRef, (String, String)>,
    /// `hiddenCallers` flags per node, over the unpruned graph.
    pub(crate) hidden: HashMap<u32, Vec<&'static str>>,
    pub(crate) primary_app: AppRef,
    /// Per node: its root kinds from source, a mask over
    /// `root_classification::ROOT_KIND_VALUES` (0: none, or no source).
    root_kinds: Vec<u16>,
    /// Per node: [`flag`] bits.
    flags: Vec<u8>,
    /// The object parts of the stable ids, interned.
    stable_objects: Vec<Box<str>>,
    stable_object_ix: HashMap<Box<str>, u32>,
    /// Every routine node with a StableRoutineId, sorted (an unsuffixed id
    /// names every declaration of a split routine; see also
    /// [`SitedGraph::shared_stable_ids`]).
    stable: Vec<StableEntry>,
    /// Per node: its index in `stable`, `u32::MAX` for none.
    stable_of: Vec<u32>,
    /// The lifecycle sites a page's action makes (`RunObject`), sorted.
    action_run_sites: Vec<u32>,
    /// The lifecycle sites from a page into its source table's record
    /// triggers and table events that the page blocks only through
    /// `Editable = false` while code may set its editability at runtime
    /// ([`crate::program::page_ui`]), sorted: their relation is not
    /// established.
    ui_candidate_sites: Vec<u32>,
    /// [`Self::is_possible_call`], ascending.
    possible_call_sites: Vec<u32>,
    /// Per action-run site with named actions, sorted by site: the actions
    /// that run its target, each `(the object declaring it, its name)`
    /// (round-2 r2 §2.1 step 3).
    action_run_actions: Vec<(u32, Vec<RunAction>)>,
    /// The program's canonical entries (round-2 r2 §2.1 step 4), built once
    /// on first use ([`Self::entry_inventory`]).
    entry_inventory: std::sync::OnceLock<super::entries::EntryInventory>,
    /// The reverse index: the sites into node `n` are
    /// `rev_sites[rev_off[n]..rev_off[n + 1]]`, ascending.
    rev_off: Vec<u32>,
    rev_sites: Vec<u32>,
    /// The source-cased names of each local routine node (workspace and
    /// local-source apps): what a test-selection answer prints.
    local_names: HashMap<u32, LocalName>,
    /// Output validation V3 §2.2: each routine node's declared name (the
    /// node key holds it lowercased), `None` for a node the program graph
    /// has no routine for, and each object's declared name, so a dependency
    /// routine prints `Codeunit "Job Queue Dispatcher" (448)::HandleRequest`
    /// rather than its key.
    routine_names: Vec<Option<crate::program::str_pool::SharedStr>>,
    object_names: HashMap<crate::program::node::ObjectNodeId, crate::program::str_pool::SharedStr>,
    /// The declared enclosing member of a routine node with source (the key
    /// holds it lowercased).
    member_names: HashMap<u32, crate::program::str_pool::SharedStr>,
    /// The platform's table-event publishers (`OnAfterModifyEvent`, …: the
    /// synthetic publishers a subscriber binds to), ascending.
    platform_publishers: Vec<u32>,
    /// The publishers of isolated events
    /// ([`crate::program::node_extract::RoutineNode::publisher_isolated`]),
    /// source and symbol-only alike, ascending.
    isolated_publishers: Vec<u32>,
    /// The sites carrying `configuredDispatch`, ascending, with the catalog
    /// entry and arm that labelled each ([`super::configured_dispatch`]).
    configured_arms: Vec<(u32, ConfiguredArm)>,
    /// The configured-dispatch catalog's outcome in this program.
    catalog: super::configured_dispatch::CatalogReport,
    /// ENG-593: the files the parser lost code in, named
    /// ([`crate::snapshot::parse::name_recovered`]).
    pub(crate) parse_errors: Option<String>,
    /// ENG-1068: the rows of the program's apps that are not loaded
    /// ([`crate::engine::result_header::not_loaded`]).
    pub(crate) apps_not_loaded: Vec<serde_json::Value>,
    /// [`Self::rows_may_write_unseen`]'s object nodes, ascending.
    unseen_row_writes: Vec<u32>,
    /// [`Self::row_code`], ascending.
    row_code: Vec<(u32, u32, bool)>,
    /// [`Self::ignores_commits`], ascending.
    ignores_commits: Vec<u32>,
    /// [`Self::opens_page_modally`], ascending.
    modal_page_sites: Vec<u32>,
    /// [`Self::outside_entries`], ascending.
    outside_entries: Vec<u32>,
    /// [`Self::callable_from`], per app without source.
    callable_from: std::collections::BTreeMap<AppRef, std::collections::BTreeSet<AppRef>>,
    /// [`Self::calls_back`].
    calls_back: Vec<(AppRef, u32)>,
    /// [`Self::unread_page_openers`].
    unread_openers: Vec<(AppRef, String)>,
    /// [`Self::page_number_out`], ascending; `u32::MAX` for any page.
    page_numbers: Vec<(u32, (String, u32))>,
}

impl SitedGraph {
    /// ENG-1099: the loaded apps without source whose code may open a page
    /// ([`super::unread_page_openers`]), each with its name.
    #[must_use]
    pub fn unread_page_openers(&self) -> &[(AppRef, String)] {
        &self.unread_openers
    }

    /// ENG-1099: where (path, 1-based line) the source hands on the number of the page at node
    /// `page`, so that an [`Self::unread_page_openers`] may open it, and whether it names that page
    /// there: else it may be any page's ([`super::facts::SourceFacts::numbers_out`]).
    #[must_use]
    pub fn page_number_out(&self, page: u32) -> Option<(&(String, u32), bool)> {
        let out = |p| {
            let ix = self.page_numbers.binary_search_by_key(&p, |(n, _)| *n);
            ix.ok().map(|i| (&self.page_numbers[i].1, p == page))
        };
        out(page).or_else(|| out(u32::MAX))
    }

    /// ENG-1095: whether the rows of the report or XMLport at node `ix` may write to the
    /// database where neither its triggers nor [`Self::row_code`] shows it, its extensions'
    /// included: an import that saves its elements, or an object not known whole.
    #[must_use]
    pub fn rows_may_write_unseen(&self, ix: u32) -> bool {
        self.unseen_row_writes.binary_search(&ix).is_ok()
    }

    /// ENG-1095: the routines the rows of the report or XMLport at node `ix` may run besides the
    /// object's triggers: what its expressions call, and what an import into a temporary record
    /// runs, the table's triggers and (`true`) the publishers of its events.
    pub fn row_code(&self, ix: u32) -> impl Iterator<Item = (u32, bool)> + '_ {
        let from = self.row_code.partition_point(|&(o, ..)| o < ix);
        self.row_code[from..]
            .iter()
            .take_while(move |&&(o, ..)| o == ix)
            .map(|&(_, r, event)| (r, event))
    }

    /// ENG-1095: the routine nodes that may declare a `CommitBehavior::Ignore`
    /// ([`super::facts::SourceFacts::ignores_commits`]), in every app with source.
    #[must_use]
    pub fn ignores_commits(&self) -> &[u32] {
        &self.ignores_commits
    }

    /// ENG-1095: whether site `s` opens a page with `RunModal`, so that the caller waits for it.
    #[must_use]
    pub fn opens_page_modally(&self, s: u32) -> bool {
        self.modal_page_sites.binary_search(&s).is_ok()
    }

    /// ENG-1095: the routine nodes with source that an app outside the program may enter and
    /// [`flag::EXT_PUBLIC`] and its kin do not say: a dependency's procedures it may call, and
    /// the triggers and platform events of tables, which its record operations run.
    #[must_use]
    pub fn outside_entries(&self) -> &[u32] {
        &self.outside_entries
    }

    /// ENG-1095: what an app without source calls back that has no [`Hub::Callbacks`], by the
    /// hub's rule: the app and the node.
    #[must_use]
    pub fn calls_back(&self) -> &[(AppRef, u32)] {
        &self.calls_back
    }

    /// ENG-1095: the apps loaded without source, ascending.
    pub fn unread_apps(&self) -> impl Iterator<Item = AppRef> + '_ {
        self.callable_from.keys().copied()
    }

    /// ENG-1095: whether code of `app`, loaded without source, may use what `of` declares.
    #[must_use]
    pub fn callable_from(&self, app: AppRef, of: AppRef) -> bool {
        self.callable_from
            .get(&app)
            .is_some_and(|c| c.contains(&of))
    }

    /// ENG-1097: whether an app loaded without source may use what another app declares, the one
    /// with the id `of` (`None`: any).
    pub fn unread_app_may_use(&self, of: Option<&str>) -> bool {
        (self.callable_from.iter()).any(|(app, uses)| {
            uses.iter().any(|used| {
                used != app && of.is_none_or(|of| self.app_identity(*used).0.eq_fold_identifier(of))
            })
        })
    }

    /// ENG-107: the graph's fields for a byte census (`tools/census-probe resident`), in
    /// declaration order. Every field is named, so a new one does not compile here unplaced.
    #[doc(hidden)]
    pub fn into_census_parts(self) -> Vec<(&'static str, Box<dyn std::any::Any>)> {
        let SitedGraph {
            nodes,
            node_ix,
            sites,
            units,
            apps,
            hidden,
            primary_app: _,
            root_kinds,
            flags,
            stable_objects,
            stable_object_ix,
            stable,
            stable_of,
            action_run_sites,
            ui_candidate_sites,
            possible_call_sites,
            action_run_actions,
            entry_inventory,
            rev_off,
            rev_sites,
            local_names,
            routine_names,
            object_names,
            member_names,
            platform_publishers,
            isolated_publishers,
            configured_arms,
            catalog,
            parse_errors: _,
            apps_not_loaded: _,
            unseen_row_writes,
            row_code,
            ignores_commits,
            modal_page_sites,
            outside_entries,
            callable_from,
            calls_back,
            unread_openers,
            page_numbers,
        } = self;
        vec![
            ("sited.nodes", Box::new(nodes)),
            ("sited.node_ix", Box::new(node_ix)),
            ("sited.sites", Box::new(sites)),
            ("sited.units", Box::new(units)),
            ("sited.apps", Box::new(apps)),
            ("sited.hidden", Box::new(hidden)),
            ("sited.root_kinds+flags", Box::new((root_kinds, flags))),
            (
                "sited.stable (objects, ix, entries, of)",
                Box::new((stable_objects, stable_object_ix, stable, stable_of)),
            ),
            (
                "sited.action/ui sites + actions",
                Box::new((action_run_sites, ui_candidate_sites, action_run_actions)),
            ),
            ("sited.possible_call_sites", Box::new(possible_call_sites)),
            ("sited.entry_inventory", Box::new(entry_inventory)),
            ("sited.rev (off + sites)", Box::new((rev_off, rev_sites))),
            ("sited.local_names", Box::new(local_names)),
            (
                "sited.routine/object/member names",
                Box::new((routine_names, object_names, member_names)),
            ),
            (
                "sited.publishers + arms + catalog",
                Box::new((
                    platform_publishers,
                    isolated_publishers,
                    configured_arms,
                    catalog,
                )),
            ),
            (
                "sited.rows + ignores_commits",
                Box::new((unseen_row_writes, row_code, ignores_commits)),
            ),
            (
                "sited.modal_page_sites + outside_entries + callable_from + calls_back",
                Box::new((modal_page_sites, outside_entries, callable_from, calls_back)),
            ),
            (
                "sited.unread_openers + page_numbers",
                Box::new((unread_openers, page_numbers)),
            ),
        ]
    }
}

/// The catalog entry and arm a `configuredDispatch` site lies in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredArm {
    /// The entry's index in [`super::configured_dispatch::CATALOG`].
    pub entry: u16,
    /// The arm's label as written (`PostDocumentCode()`, `else`).
    pub label: Box<str>,
}

impl ConfiguredArm {
    /// The entry's name.
    #[must_use]
    pub fn entry_name(&self) -> &'static str {
        super::configured_dispatch::CATALOG[self.entry as usize].name
    }
}

/// A local routine node's names as its source spells them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalName {
    pub object: Box<str>,
    pub routine: Box<str>,
    /// The file declaring it (its unit's virtual path).
    pub file: Box<str>,
    /// The routine is a trigger (`OnRun`, `OnAction`, …).
    pub trigger: bool,
    /// Its overload handle (`/1`, `/2[1: Integer]`, `/0#2`), empty when no
    /// other routine of its object has its name
    /// ([`crate::engine::l5::routine_rollup::overload_short`]).
    pub handle: Box<str>,
    /// Its parameter types (`(Integer, var Text)`), only when another
    /// routine of its object and member has its name (V3 §2.1: the one
    /// display prints an overloaded name's parameter list); empty otherwise.
    pub signature: Box<str>,
}

/// A routine node's names for the one routine display (output validation
/// V3, §2.2): the object's kind and declared name, its number, whether its
/// app is the workspace's, the enclosing member (declared for a node with
/// source, else lowercased: the key keeps no declared case), the routine's
/// declared name and, for an overloaded local routine, its parameter types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeName<'g> {
    pub object_kind: &'static str,
    pub object_name: &'g str,
    pub object_number: Option<i64>,
    pub primary: bool,
    pub member: Option<&'g str>,
    /// `member` is the declared spelling (not the key's lowercase).
    pub member_declared: bool,
    pub routine: &'g str,
    /// `(T1, T2)` when the name is overloaded, else empty.
    pub signature: &'g str,
    /// A request page's own trigger (ENG-20, `RoutineNodeId::request_page`): its member
    /// prints as `.requestpage`, whatever the trigger's name.
    pub request_page: bool,
}

impl SitedGraph {
    /// A routine node's declared names (V3 §2.2); `None` for an object or a
    /// hub node, or a routine the program graph does not hold.
    #[must_use]
    pub fn node_name(&self, ix: u32) -> Option<NodeName<'_>> {
        let Key::Routine(r) = self.nodes.get(ix as usize)? else {
            return None;
        };
        let routine = self.routine_names.get(ix as usize)?.as_deref()?;
        Some(NodeName {
            object_kind: crate::program::graphify_export::object_kind_str(r.object.kind),
            object_name: self.object_names.get(&r.object).map_or("", |s| &**s),
            object_number: match r.object.key {
                crate::program::node::ObjKey::Id(n) => Some(n),
                crate::program::node::ObjKey::Name(_) => None,
            },
            primary: r.object.app == self.primary_app,
            member: self
                .member_names
                .get(&ix)
                .map(|s| &**s)
                .or(r.enclosing_member_lc.as_deref()),
            member_declared: self.member_names.contains_key(&ix),
            routine,
            signature: self.local_names.get(&ix).map_or("", |l| &*l.signature),
            request_page: r.request_page,
        })
    }

    /// An object node's `(kind, declared name, number, primary)` (V3 §2.2);
    /// `None` for a routine or a hub node, or an object with no declared
    /// name in the graph.
    #[must_use]
    pub fn object_node_name(&self, ix: u32) -> Option<(&'static str, &str, Option<i64>, bool)> {
        let o = self.nodes.get(ix as usize)?.object()?;
        let name = self.object_names.get(o)?;
        Some((
            crate::program::graphify_export::object_kind_str(o.kind),
            &**name,
            match o.key {
                crate::program::node::ObjKey::Id(n) => Some(n),
                crate::program::node::ObjKey::Name(_) => None,
            },
            o.app == self.primary_app,
        ))
    }

    /// A local routine's source-cased names ([`LocalName`]).
    #[must_use]
    pub fn local_name(&self, ix: u32) -> Option<&LocalName> {
        self.local_names.get(&ix)
    }

    /// Whether site `s` carries condition `name` (one of [`CONDITIONS`]).
    #[must_use]
    pub fn has_condition(&self, s: u32, name: &str) -> bool {
        let mask = self.sites[s as usize].conditions;
        condition_names(mask).any(|n| n == name)
    }

    /// The catalog entry and arm of a `configuredDispatch` site.
    #[must_use]
    pub fn configured_arm(&self, s: u32) -> Option<&ConfiguredArm> {
        self.configured_arms
            .binary_search_by_key(&s, |(x, _)| *x)
            .ok()
            .map(|i| &self.configured_arms[i].1)
    }

    /// The configured-dispatch catalog's outcome in this program.
    #[must_use]
    pub fn catalog(&self) -> &super::configured_dispatch::CatalogReport {
        &self.catalog
    }

    /// Whether `ix` is a platform table-event publisher (`OnAfterModifyEvent`
    /// and the like, raised by the platform on a record operation).
    #[must_use]
    pub fn is_platform_publisher(&self, ix: u32) -> bool {
        self.platform_publishers.binary_search(&ix).is_ok()
    }

    /// Whether `ix` publishes an isolated event: the platform runs each of
    /// its subscribers in a transaction of its own and catches a
    /// subscriber's error, unless the raising transaction has a write
    /// pending (Microsoft Learn, "Isolated events in AL").
    #[must_use]
    pub fn is_isolated_publisher(&self, ix: u32) -> bool {
        self.isolated_publishers.binary_search(&ix).is_ok()
    }

    /// Every loaded app's `(guid, name)` (the apps the node table names).
    pub fn apps(&self) -> impl Iterator<Item = &(String, String)> {
        self.apps.values()
    }

    /// A node's [`flag`] bits.
    #[must_use]
    pub fn flags(&self, ix: u32) -> u8 {
        self.flags[ix as usize]
    }

    /// A node's root kinds from source (a `root_classification` mask).
    #[must_use]
    pub fn root_kinds(&self, ix: u32) -> u16 {
        self.root_kinds[ix as usize]
    }

    /// The sites into `ix` (ids), ascending.
    #[must_use]
    pub fn sites_into(&self, ix: u32) -> &[u32] {
        let (a, b) = (
            self.rev_off[ix as usize] as usize,
            self.rev_off[ix as usize + 1] as usize,
        );
        &self.rev_sites[a..b]
    }

    /// `true` when a [`Boundary::Background`] site enters `ix`: a static
    /// background start's target (F3).
    #[must_use]
    pub fn is_background_target(&self, ix: u32) -> bool {
        self.sites_into(ix)
            .iter()
            .any(|&s| self.sites[s as usize].boundary == Boundary::Background)
    }

    /// `true` when site `s` is a page action's `RunObject` run.
    #[must_use]
    pub fn is_action_run(&self, s: u32) -> bool {
        self.action_run_sites.binary_search(&s).is_ok()
    }

    /// Whether site `s` is a page's lifecycle into a record trigger or table
    /// event that the page may block (`Editable = false`, set at runtime
    /// somewhere): a candidate step ([`crate::program::page_ui`]).
    #[must_use]
    pub fn is_ui_candidate(&self, s: u32) -> bool {
        self.ui_candidate_sites.binary_search(&s).is_ok()
    }

    /// Whether site `s` is a call that isn't decided, into a procedure it may run: what a reader marks.
    /// Only [`Self::has_hub_beside`] says that a reader may leave it out.
    #[must_use]
    pub fn is_possible_call(&self, s: u32) -> bool {
        self.has_hub_beside(s) || self.is_by_build_call(s)
    }

    /// ENG-1222: whether site `s` is such a call into an own procedure (`OpenBound::Own`). The hub of
    /// the callee's name stands beside it, so a reader may leave it out.
    #[must_use]
    pub fn has_hub_beside(&self, s: u32) -> bool {
        self.possible_call_sites.binary_search(&s).is_ok()
    }

    /// ENG-1243: whether site `s` is a call into one of several procedures of which the build chooses.
    /// It stands alone: who leaves it out loses the caller. It is `Conf::Open`, so to a reader that
    /// doesn't ask here it is neither lost nor certain.
    #[must_use]
    pub fn is_by_build_call(&self, s: u32) -> bool {
        self.sites[s as usize].is_by_build_call(&self.nodes)
    }

    /// Whether the graph has a possible call at all.
    #[must_use]
    pub fn has_possible_calls(&self) -> bool {
        !self.possible_call_sites.is_empty()
            || (0..self.sites.len() as u32).any(|s| self.is_by_build_call(s))
    }

    /// Whether `from` calls `to`, and only by such calls.
    #[must_use]
    pub fn only_possible_calls(&self, from: u32, to: u32) -> bool {
        let mut joining = (self.sites_into(to).iter())
            .filter(|&&s| self.sites[s as usize].from == from)
            .peekable();
        joining.peek().is_some() && joining.all(|&s| self.is_possible_call(s))
    }

    /// The actions an action-run site stands for, each `(the object
    /// declaring it, its name as declared)`; empty for any other site, and
    /// for an action-run site whose actions the facts do not name.
    #[must_use]
    pub fn action_run_actions(&self, s: u32) -> &[(crate::program::node::ObjectNodeId, Box<str>)] {
        self.action_run_actions
            .binary_search_by_key(&s, |(x, _)| *x)
            .map_or(&[], |i| self.action_run_actions[i].1.as_slice())
    }

    /// Whether node `ix` is a routine (not an object or a hub); no
    /// allocation, for a walk's per-site test.
    #[must_use]
    pub fn is_routine(&self, ix: u32) -> bool {
        matches!(self.nodes.get(ix as usize), Some(Key::Routine(_)))
    }

    /// Whether site `s` carries `configuredDispatch` (a mask test).
    #[must_use]
    pub fn is_configured_dispatch(&self, s: u32) -> bool {
        static MASK: std::sync::LazyLock<u16> =
            std::sync::LazyLock::new(|| condition_mask(["configuredDispatch"]));
        self.sites[s as usize].conditions & *MASK != 0
    }

    /// Every action-run site, ascending.
    #[must_use]
    pub fn action_run_sites(&self) -> &[u32] {
        &self.action_run_sites
    }

    /// The program's canonical entries, built on first use and kept with the
    /// graph.
    #[must_use]
    pub fn entry_inventory(&self) -> &super::entries::EntryInventory {
        self.entry_inventory
            .get_or_init(|| super::entries::EntryInventory::of(self))
    }

    /// The universal hub's node, when an edge names it.
    #[must_use]
    pub fn universal_hub(&self) -> Option<u32> {
        self.node_of(&Key::Hub(Hub::Any))
    }

    /// The hubs of a page chosen at run time (ENG-322): `Page.Run(Id)`, and a run of any kind.
    pub fn page_run_hubs(&self) -> Vec<u32> {
        [Some(al_syntax::ir::ObjectKind::Page), None]
            .into_iter()
            .filter_map(|k| self.node_of(&Key::Hub(Hub::Run(k))))
            .collect()
    }

    pub fn is_page_run_hub(&self, n: u32) -> bool {
        use al_syntax::ir::ObjectKind;
        matches!(
            self.nodes[n as usize],
            Key::Hub(Hub::Run(None | Some(ObjectKind::Page)))
        )
    }

    /// ENG-124: `k`'s node, by binary search of the sorted index.
    pub(crate) fn node_of(&self, k: &Key) -> Option<u32> {
        self.node_ix
            .binary_search_by(|&i| self.nodes[i as usize].cmp(k))
            .ok()
            .map(|p| self.node_ix[p])
    }

    /// The StableRoutineId of a routine node with source.
    #[must_use]
    pub fn stable_id(&self, ix: u32) -> Option<String> {
        let i = *self.stable_of.get(ix as usize)?;
        let e = self.stable.get(i as usize)?;
        let hex: String = e.hash.iter().map(|b| format!("{b:02x}")).collect();
        let object = &self.stable_objects[e.object as usize];
        Some(if e.suffix == 0 {
            format!("{object}#{hex}")
        } else {
            format!("{object}#{hex}~{:08x}", e.suffix)
        })
    }

    /// The nodes whose StableRoutineId is `id` (more than one for `#if` arms
    /// the program keeps apart), ascending; empty when none has it. The test
    /// universe's lookup of a production routine (agent-tasks design §4.3).
    /// A routine's id without a suffix also names every declaration of the
    /// routine when the graph split it (`split_decls`).
    #[must_use]
    pub fn nodes_with_stable_id(&self, id: &str) -> Vec<u32> {
        let Some((object, hash, suffix)) = split_stable_id(id) else {
            return Vec::new();
        };
        let Some(&object) = self.stable_object_ix.get(object) else {
            return Vec::new();
        };
        let lo = self
            .stable
            .partition_point(|e| (e.object, e.hash) < (object, hash));
        self.stable[lo..]
            .iter()
            .take_while(|e| (e.object, e.hash) == (object, hash))
            .filter(|e| suffix == 0 || e.suffix == suffix)
            .map(|e| e.node)
            .collect()
    }

    /// Every StableRoutineId that more than one node carries, with its nodes
    /// (ascending). Two such nodes are answered as one routine by every
    /// reader that joins on the id (ENG-90). Empty on every corpus workspace
    /// and on CDO (`impact_graph::stable_id_tests`, the CDO harness). The id
    /// and the node id fold names with one function, the compiler's
    /// (`al_syntax::fold_identifier`, ENG-131), so no fold difference can make two
    /// nodes share one.
    #[must_use]
    pub fn shared_stable_ids(&self) -> Vec<(String, Vec<u32>)> {
        self.stable
            .chunk_by(|a, b| (a.object, a.hash, a.suffix) == (b.object, b.hash, b.suffix))
            .filter(|run| run.len() > 1)
            .map(|run| {
                let id = self.stable_id(run[0].node).unwrap_or_default();
                (id, run.iter().map(|e| e.node).collect())
            })
            .collect()
    }

    /// A node's display name: `Codeunit Name::Routine` for a routine,
    /// `Codeunit Name` for an object, the hub id for a hub.
    #[must_use]
    pub fn display(&self, ix: u32) -> String {
        let object = |o: &crate::program::node::ObjectNodeId| {
            let key = match &o.key {
                crate::program::node::ObjKey::Id(n) => n.to_string(),
                crate::program::node::ObjKey::Name(s) => s.to_string(),
            };
            format!(
                "{} {key}",
                crate::program::graphify_export::object_kind_str(o.kind)
            )
        };
        match &self.nodes[ix as usize] {
            Key::Routine(r) => match &r.enclosing_member_lc {
                Some(m) => format!("{}::{m}::{}", object(&r.object), r.name_lc),
                None => format!("{}::{}", object(&r.object), r.name_lc),
            },
            Key::Object(o) => object(o),
            Key::Start(o, m) => format!("{} ({m})", object(o)),
            Key::Hub(_) => self.node_id(ix),
        }
    }

    /// The app of a routine or object node.
    #[must_use]
    pub fn node_app(&self, ix: u32) -> Option<AppRef> {
        match &self.nodes[ix as usize] {
            Key::Routine(r) => Some(r.object.app),
            Key::Object(o) | Key::Start(o, _) => Some(o.app),
            Key::Hub(Hub::Callbacks(a)) => Some(*a),
            Key::Hub(_) => None,
        }
    }

    /// An app's `(guid, name)`.
    #[must_use]
    pub fn app_identity(&self, app: AppRef) -> (String, String) {
        self.apps.get(&app).cloned().unwrap_or_default()
    }
    /// The workspace app the graph was built for.
    #[must_use]
    pub fn primary_app(&self) -> AppRef {
        self.primary_app
    }

    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    #[must_use]
    pub fn site_count(&self) -> usize {
        self.sites.len()
    }

    #[must_use]
    pub fn sites(&self) -> &[Site] {
        &self.sites
    }

    /// Tests only: the sites, to state a precondition (a table-event guard) literally.
    #[cfg(test)]
    pub(crate) fn sites_mut(&mut self) -> &mut [Site] {
        &mut self.sites
    }

    /// Tests only: makes every site out of `from` a candidate step ([`SitedGraph::is_ui_candidate`]).
    #[cfg(test)]
    pub(crate) fn make_ui_candidates(&mut self, from: u32) {
        let out = (0u32..).zip(&self.sites).filter(|(_, s)| s.from == from);
        self.ui_candidate_sites.extend(out.map(|(i, _)| i));
        self.ui_candidate_sites.sort_unstable();
    }

    /// A unit's name.
    #[must_use]
    pub fn unit(&self, ix: u32) -> &str {
        &self.units[ix as usize]
    }

    /// A node's wire id (the export's `id`).
    #[must_use]
    pub fn node_id(&self, ix: u32) -> String {
        super::key_id_with(&self.nodes[ix as usize], &|a| {
            self.apps.get(&a).cloned().unwrap_or_default()
        })
    }

    /// The node of a routine, if the graph has it.
    #[must_use]
    pub fn routine_node(&self, r: &RoutineNodeId) -> Option<u32> {
        self.node_of(&Key::Routine(r.clone()))
    }

    /// The sites out of `from` to `to` (ids), in site order.
    #[must_use]
    pub fn sites_between(&self, from: u32, to: u32) -> Vec<u32> {
        (0..self.sites.len() as u32)
            .filter(|i| {
                let s = &self.sites[*i as usize];
                s.from == from && s.to == to
            })
            .collect()
    }

    /// The object of a routine node.
    #[must_use]
    pub fn routine_object(&self, ix: u32) -> Option<crate::program::node::ObjectNodeId> {
        match self.nodes.get(ix as usize)? {
            Key::Routine(r) => Some(r.object.clone()),
            _ => None,
        }
    }

    /// The object an object node, or a start node of it (TLS-52), stands for
    /// (`None` for a routine or a hub).
    #[must_use]
    pub fn object_node(&self, ix: u32) -> Option<crate::program::node::ObjectNodeId> {
        self.nodes.get(ix as usize)?.object().cloned()
    }

    /// The routine nodes whose (folded) name is `name_lc`.
    #[must_use]
    pub fn routines_named(&self, name_lc: &str) -> Vec<u32> {
        (0..self.nodes.len() as u32)
            .filter(|i| {
                matches!(&self.nodes[*i as usize], Key::Routine(r) if r.name_lc.as_str() == name_lc)
            })
            .collect()
    }

    /// Every site, one line each in site order: its ends' ids, kind,
    /// confidence, `via`, line, conditions and boundary (the cold-equality
    /// comparisons' text).
    #[must_use]
    pub fn text(&self) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        for s in &self.sites {
            let conds: Vec<&str> = condition_names(s.conditions).collect();
            let anchor = s.anchor.map(|a| {
                format!(
                    "{}:{}:{}-{}:{}",
                    self.unit(a.unit),
                    a.start_line,
                    a.start_col,
                    a.end_line,
                    a.end_col
                )
            });
            let _ = writeln!(
                out,
                "{} {} {:?} {:?} {} {:?} {:?} {:?}",
                self.node_id(s.from),
                self.node_id(s.to),
                s.kind,
                s.conf,
                s.via(),
                anchor,
                conds,
                s.boundary
            );
        }
        out
    }

    /// The `hiddenCallers` flags of a node.
    #[must_use]
    pub fn hidden_callers(&self, ix: u32) -> &[&'static str] {
        self.hidden.get(&ix).map_or(&[], Vec::as_slice)
    }

    /// The graph's resident bytes, estimated from its tables' capacities.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        use std::mem::size_of;
        let key_heap: usize = self
            .nodes
            .iter()
            .map(|k| match k {
                Key::Routine(r) => {
                    r.name_lc.len()
                        + r.enclosing_member_lc.as_ref().map_or(0, |m| m.len())
                        + object_key_heap(&r.object)
                }
                Key::Object(o) => object_key_heap(o),
                Key::Start(o, m) => object_key_heap(o) + m.len(),
                Key::Hub(Hub::Name { name_lc, .. }) => name_lc.len(),
                Key::Hub(_) => 0,
            })
            .sum();
        // The keys once (ENG-124: the index holds node numbers only), the index's slots.
        let nodes = self.nodes.capacity() * size_of::<Key>()
            + self.node_ix.len() * size_of::<u32>()
            + key_heap;
        let sites = self.sites.capacity() * size_of::<Site>();
        let units: usize = self.units.iter().map(|u| u.len() + 16).sum();
        let tables = self.root_kinds.capacity() * size_of::<u16>()
            + self.flags.capacity()
            + self.stable.capacity() * size_of::<StableEntry>()
            + self.stable_of.capacity() * size_of::<u32>()
            + self.action_run_sites.capacity() * size_of::<u32>()
            + self.ui_candidate_sites.capacity() * size_of::<u32>()
            + self.possible_call_sites.capacity() * size_of::<u32>()
            + self.modal_page_sites.capacity() * size_of::<u32>()
            + self.outside_entries.capacity() * size_of::<u32>()
            + self.page_numbers.capacity() * size_of::<(u32, (String, u32))>()
            + (self.page_numbers.iter())
                .map(|(_, (path, _))| path.capacity())
                .sum::<usize>()
            + self.calls_back.capacity() * size_of::<(AppRef, u32)>()
            + self
                .action_run_actions
                .iter()
                .map(|(_, a)| {
                    size_of::<(u32, Vec<()>)>()
                        + a.iter()
                            .map(|(_, n)| {
                                size_of::<(crate::program::node::ObjectNodeId, Box<str>)>()
                                    + n.len()
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
            + (self.rev_off.capacity() + self.rev_sites.capacity()) * size_of::<u32>()
            + self
                .stable_objects
                .iter()
                .map(|s| 2 * s.len() + 16 + size_of::<u32>() + 8)
                .sum::<usize>();
        let names: usize = self
            .local_names
            .values()
            .map(|n| {
                n.object.len() + n.routine.len() + n.file.len() + size_of::<(u32, LocalName)>() + 8
            })
            .sum::<usize>()
            + self.platform_publishers.capacity() * size_of::<u32>()
            + self.isolated_publishers.capacity() * size_of::<u32>();
        let configured: usize = self
            .configured_arms
            .iter()
            .map(|(_, a)| a.label.len() + size_of::<(u32, ConfiguredArm)>())
            .sum();
        (nodes + sites + units + tables + names + configured) as u64
    }
}

/// A StableRoutineId's object part and hash bytes (`None` when it is not
/// `{object}#{64 hex}`).
fn split_stable_id(id: &str) -> Option<(&str, [u8; 32], u32)> {
    let (object, rest) = id.rsplit_once('#')?;
    let (hex, suffix) = match rest.split_once('~') {
        Some((hex, suffix)) if suffix.len() == 8 => (hex, u32::from_str_radix(suffix, 16).ok()?),
        Some(_) => return None,
        None => (rest, 0),
    };
    if hex.len() != 64 {
        return None;
    }
    let mut hash = [0u8; 32];
    for (i, b) in hash.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some((object, hash, suffix))
}

fn object_key_heap(o: &crate::program::node::ObjectNodeId) -> usize {
    match &o.key {
        crate::program::node::ObjKey::Name(s) => s.len(),
        crate::program::node::ObjKey::Id(_) => 0,
    }
}

/// The sited graph under construction (the projection's builder owns it).
pub(crate) struct SitedBuilder {
    pub(crate) nodes: Vec<Key>,
    pub(crate) node_ix: HashMap<Key, u32>,
    pub(crate) sites: Vec<Site>,
    units: Vec<Box<str>>,
    unit_ix: HashMap<Box<str>, u32>,
    /// The lifecycle sites a page action's `RunObject` makes.
    pub(crate) action_run_sites: Vec<u32>,
    /// The candidate page-lifecycle sites ([`SitedGraph::is_ui_candidate`]).
    pub(crate) ui_candidate_sites: Vec<u32>,
    /// [`SitedGraph::is_possible_call`]'s sites, in site order.
    pub(crate) possible_call_sites: Vec<u32>,
    /// Per action-run site with named actions: those actions.
    pub(crate) action_run_actions: Vec<(u32, Vec<RunAction>)>,
    /// The sites the projection labelled `configuredDispatch`, in site order.
    pub(crate) configured_arms: Vec<(u32, ConfiguredArm)>,
    /// [`SitedGraph::rows_may_write_unseen`]'s object nodes.
    pub(crate) unseen_row_writes: Vec<u32>,
    /// [`SitedGraph::row_code`], with its object node first.
    pub(crate) row_code: Vec<(u32, u32, bool)>,
    /// [`SitedGraph::ignores_commits`].
    pub(crate) ignores_commits: Vec<u32>,
    /// [`SitedGraph::opens_page_modally`]'s sites, in site order.
    pub(crate) modal_page_sites: Vec<u32>,
    /// [`SitedGraph::calls_back`].
    pub(crate) calls_back: Vec<(AppRef, u32)>,
    /// [`SitedGraph::page_number_out`], in no order.
    pub(crate) page_numbers: Vec<(u32, (String, u32))>,
}

impl SitedBuilder {
    /// A builder whose node table starts with every routine of `graph`.
    pub(crate) fn new(graph: &ProgramGraph) -> SitedBuilder {
        let mut b = SitedBuilder {
            nodes: Vec::with_capacity(graph.routines.len()),
            node_ix: HashMap::with_capacity(graph.routines.len()),
            sites: Vec::new(),
            units: Vec::new(),
            unit_ix: HashMap::new(),
            action_run_sites: Vec::new(),
            ui_candidate_sites: Vec::new(),
            possible_call_sites: Vec::new(),
            action_run_actions: Vec::new(),
            configured_arms: Vec::new(),
            unseen_row_writes: Vec::new(),
            row_code: Vec::new(),
            ignores_commits: Vec::new(),
            modal_page_sites: Vec::new(),
            calls_back: Vec::new(),
            page_numbers: Vec::new(),
        };
        for r in graph.routines.iter() {
            b.node(&Key::Routine(r.id.clone()));
        }
        b
    }

    pub(crate) fn node(&mut self, k: &Key) -> u32 {
        if let Some(i) = self.node_ix.get(k) {
            return *i;
        }
        let i = self.nodes.len() as u32;
        self.nodes.push(k.clone());
        self.node_ix.insert(k.clone(), i);
        i
    }

    pub(crate) fn ix(&self, k: &Key) -> Option<u32> {
        self.node_ix.get(k).copied()
    }

    pub(crate) fn unit(&mut self, unit: &str) -> u32 {
        if let Some(i) = self.unit_ix.get(unit) {
            return *i;
        }
        let i = self.units.len() as u32;
        self.units.push(unit.into());
        self.unit_ix.insert(unit.into(), i);
        i
    }

    /// The graph, with its node table's facts: root kinds, [`flag`] bits and
    /// StableRoutineIds, from `inp`; and its reverse index.
    pub(crate) fn finish(
        self,
        inp: &super::project::Inputs<'_>,
        hidden: HashMap<u32, Vec<&'static str>>,
        friended: &std::collections::HashSet<AppRef>,
    ) -> SitedGraph {
        use crate::snapshot::TrustTier;
        let graph = inp.graph;
        let primary_app = inp.edges.primary_app_ref;
        // The apps a `Local` path may cross: the workspace and every app
        // loaded from local source.
        let mut local_apps: std::collections::HashSet<AppRef> = graph
            .objects
            .iter()
            .filter(|o| {
                matches!(
                    o.tier,
                    TrustTier::Workspace
                        | TrustTier::LocalSourceVerified
                        | TrustTier::LocalSourceApproximate
                )
            })
            .map(|o| o.id.app)
            .collect();
        local_apps.insert(primary_app);
        let obj_of = |o: &crate::program::node::ObjectNodeId| {
            graph
                .objects
                .binary_search_by(|x| x.id.cmp(o))
                .ok()
                .map(|i| &graph.objects[i])
        };
        let n = self.nodes.len();
        let mut root_kinds = vec![0u16; n];
        let mut flags = vec![0u8; n];
        let mut stable_objects: Vec<Box<str>> = Vec::new();
        let mut stable_object_ix: HashMap<Box<str>, u32> = HashMap::new();
        let mut stable: Vec<StableEntry> = Vec::new();
        let mut local_names: HashMap<u32, LocalName> = HashMap::new();
        let mut platform_publishers: Vec<u32> = Vec::new();
        let mut isolated_publishers: Vec<u32> = Vec::new();
        let mut outside_entries: Vec<u32> = Vec::new();
        let mut routine_names: Vec<Option<crate::program::str_pool::SharedStr>> = vec![None; n];
        let mut member_names: HashMap<u32, crate::program::str_pool::SharedStr> = HashMap::new();
        let mut object_names: HashMap<
            crate::program::node::ObjectNodeId,
            crate::program::str_pool::SharedStr,
        > = HashMap::new();
        for (i, k) in self.nodes.iter().enumerate() {
            let f = &mut flags[i];
            // V3 §2.2: the declared names, for every routine and object node.
            let named = match k {
                Key::Routine(r) => Some(&r.object),
                Key::Object(o) | Key::Start(o, _) => Some(o),
                Key::Hub(_) => None,
            };
            if let Some(o) = named
                && !object_names.contains_key(o)
                && let Some(x) = obj_of(o)
            {
                object_names.insert(o.clone(), x.name.clone());
            }
            match k {
                Key::Hub(h) => {
                    *f |= flag::HUB;
                    if matches!(h, Hub::Any) {
                        *f |= flag::UNIVERSAL;
                    }
                }
                Key::Object(o) | Key::Start(o, _) => {
                    if local_apps.contains(&o.app) {
                        *f |= flag::LOCAL;
                        if let Some(x) = obj_of(o) {
                            local_names.insert(
                                i as u32,
                                LocalName {
                                    object: Box::from(&*x.name),
                                    ..LocalName::default()
                                },
                            );
                        }
                    }
                    if obj_of(o).is_some_and(|x| x.tier == TrustTier::SymbolOnly) {
                        *f |= flag::SYMBOL_ONLY;
                    }
                }
                Key::Routine(r) => {
                    let local = local_apps.contains(&r.object.app);
                    if local {
                        *f |= flag::LOCAL;
                    }
                    let facts = inp.facts.routines.get(r);
                    root_kinds[i] = facts.map_or(0, |x| x.root_kinds);
                    if facts.is_some_and(|x| x.test) {
                        *f |= flag::TEST;
                    }
                    let Some(node) = graph
                        .routines
                        .binary_search_by(|x| x.id.cmp(r))
                        .ok()
                        .map(|j| &graph.routines[j])
                    else {
                        continue;
                    };
                    routine_names[i] = Some(node.name.clone());
                    if matches!(
                        node.publisher_kind,
                        Some(crate::program::resolve::event::PublisherKind::Platform)
                    ) {
                        platform_publishers.push(i as u32);
                    }
                    if node.publisher_isolated {
                        isolated_publishers.push(i as u32);
                    }
                    if node.tier == TrustTier::SymbolOnly {
                        *f |= flag::SYMBOL_ONLY;
                        continue;
                    }
                    let table = matches!(
                        r.object.kind,
                        al_syntax::ir::ObjectKind::Table
                            | al_syntax::ir::ObjectKind::TableExtension
                    );
                    if table && (node.is_trigger || platform_publishers.last() == Some(&(i as u32)))
                    {
                        outside_entries.push(i as u32);
                    }
                    if local {
                        local_names.insert(
                            i as u32,
                            LocalName {
                                object: obj_of(&r.object)
                                    .map(|o| Box::from(&*o.name))
                                    .unwrap_or_default(),
                                routine: Box::from(&*node.name),
                                trigger: node.is_trigger,
                                file: inp
                                    .surface
                                    .get_with_path(r)
                                    .map(|(_, p)| Box::from(p))
                                    .unwrap_or_default(),
                                handle: Box::default(),
                                signature: Box::default(),
                            },
                        );
                    }
                    if !node.is_trigger && r.object.kind != al_syntax::ir::ObjectKind::Interface {
                        use crate::program::node_extract::Access;
                        let internal_obj = obj_of(&r.object).is_some_and(|o| o.internal);
                        let outside = match (node.access, internal_obj) {
                            (Access::Local, _) => 0,
                            (Access::Public | Access::Varies(_), false) => flag::EXT_PUBLIC,
                            (Access::Protected, false) => flag::EXT_PROTECTED,
                            (Access::Internal, _) | (_, true) => {
                                if friended.contains(&r.object.app) {
                                    flag::EXT_FRIEND
                                } else {
                                    0
                                }
                            }
                        };
                        if local {
                            *f |= outside;
                        } else if outside != 0 {
                            outside_entries.push(i as u32);
                        }
                    }
                    if let Some((m, _)) = inp.surface.get_with_path(r) {
                        if let Some(member) = &m.enclosing_member {
                            member_names.insert(i as u32, member.clone());
                        }
                        let id = super::stable_routine_id(graph, r, node, m);
                        let parts = split_stable_id(&id);
                        debug_assert!(parts.is_some(), "a stable id is object#hex: {id}");
                        if let Some((object, hash, suffix)) = parts {
                            let next = stable_objects.len() as u32;
                            let object =
                                *stable_object_ix.entry(object.into()).or_insert_with(|| {
                                    stable_objects.push(object.into());
                                    next
                                });
                            stable.push(StableEntry {
                                object,
                                hash,
                                suffix,
                                node: i as u32,
                            });
                        }
                    }
                }
            }
        }
        // Output validation F9: each local overload's short handle, by the
        // rule `RollupCx::handle` prints (`/n`, `/n[position: type]`,
        // `/n#k`), so a test path never prints two overloads alike.
        {
            use crate::engine::l5::routine_rollup::{OverloadShape, overload_short};
            // The request-page flag is part of the group (ENG-20, sol): a request page's own
            // trigger and a dataitem `RequestPage`'s trigger of one name are not overloads.
            type Group<'k> = (
                &'k crate::program::node::ObjectNodeId,
                &'k str,
                Option<&'k str>,
                bool,
            );
            let mut groups: HashMap<Group<'_>, Vec<u32>> = HashMap::new();
            for (&i, l) in &local_names {
                if let (false, Key::Routine(r)) = (l.routine.is_empty(), &self.nodes[i as usize]) {
                    groups
                        .entry((
                            &r.object,
                            r.name_lc.as_str(),
                            r.enclosing_member_lc.as_deref(),
                            r.request_page,
                        ))
                        .or_default()
                        .push(i);
                }
            }
            let mut handles: Vec<(u32, String)> = Vec::new();
            let mut signatures: Vec<(u32, String)> = Vec::new();
            for members in groups.values().filter(|m| m.len() > 1) {
                let shapes: Vec<(u32, OverloadShape<'_>)> = members
                    .iter()
                    .filter_map(|&i| {
                        let Key::Routine(r) = &self.nodes[i as usize] else {
                            return None;
                        };
                        let (m, path) = inp.surface.get_with_path(r)?;
                        // V3 §2.1: the parameter list the one display prints,
                        // as `selector_index::signature_text` writes it.
                        let types: Vec<String> = m
                            .params
                            .iter()
                            .map(|p| {
                                let ty = p.ty.as_deref().unwrap_or("");
                                if p.by_ref {
                                    format!("var {ty}")
                                } else {
                                    ty.to_string()
                                }
                            })
                            .collect();
                        signatures.push((i, format!("({})", types.join(", "))));
                        Some((
                            i,
                            OverloadShape {
                                types: m
                                    .params
                                    .iter()
                                    .map(|p| p.ty.as_deref().unwrap_or(""))
                                    .collect(),
                                order: (path, m.origin.start.row, m.origin.start.column),
                            },
                        ))
                    })
                    .collect();
                for (k, (i, me)) in shapes.iter().enumerate() {
                    let others: Vec<OverloadShape<'_>> = shapes
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != k)
                        .map(|(_, (_, o))| OverloadShape {
                            types: o.types.clone(),
                            order: o.order,
                        })
                        .collect();
                    handles.push((*i, overload_short(me, &others).0));
                }
            }
            for (i, h) in handles {
                if let Some(l) = local_names.get_mut(&i) {
                    l.handle = h.into();
                }
            }
            for (i, s) in signatures {
                if let Some(l) = local_names.get_mut(&i) {
                    l.signature = s.into();
                }
            }
        }
        stable.sort_unstable();
        let mut stable_of = vec![u32::MAX; n];
        for (j, e) in stable.iter().enumerate() {
            stable_of[e.node as usize] = j as u32;
        }
        stable.shrink_to_fit();
        // The reverse index (counting sort by target, sites ascending).
        let mut rev_off = vec![0u32; n + 1];
        for s in &self.sites {
            rev_off[s.to as usize + 1] += 1;
        }
        for j in 0..n {
            rev_off[j + 1] += rev_off[j];
        }
        let mut fill = rev_off.clone();
        let mut rev_sites = vec![0u32; self.sites.len()];
        for (j, s) in self.sites.iter().enumerate() {
            let slot = &mut fill[s.to as usize];
            rev_sites[*slot as usize] = j as u32;
            *slot += 1;
        }
        let mut action_run_sites = self.action_run_sites;
        action_run_sites.sort_unstable();
        action_run_sites.dedup();
        action_run_sites.shrink_to_fit();
        let mut ui_candidate_sites = self.ui_candidate_sites;
        ui_candidate_sites.sort_unstable();
        ui_candidate_sites.dedup();
        ui_candidate_sites.shrink_to_fit();
        let mut possible_call_sites = self.possible_call_sites;
        possible_call_sites.shrink_to_fit();
        let mut action_run_actions = self.action_run_actions;
        action_run_actions.sort();
        action_run_actions.dedup_by_key(|(s, _)| *s);
        action_run_actions.shrink_to_fit();
        let mut unseen_row_writes = self.unseen_row_writes;
        unseen_row_writes.sort_unstable();
        unseen_row_writes.shrink_to_fit();
        let mut row_code = self.row_code;
        row_code.sort_unstable();
        row_code.dedup();
        row_code.shrink_to_fit();
        let mut ignores_commits = self.ignores_commits;
        ignores_commits.sort_unstable();
        ignores_commits.shrink_to_fit();
        let mut modal_page_sites = self.modal_page_sites;
        modal_page_sites.shrink_to_fit();
        outside_entries.dedup();
        outside_entries.shrink_to_fit();
        let mut page_numbers = self.page_numbers;
        page_numbers.sort_unstable();
        page_numbers.shrink_to_fit();
        let unread_openers = (super::unread_page_openers(graph).into_iter())
            .map(|a| (a, graph.apps.resolve(a).name.clone()))
            .collect();
        let callable_from: std::collections::BTreeMap<_, _> = (super::apps_without_source(graph)
            .into_iter())
        .map(|app| {
            let mut of = graph.topology.closure(app);
            of.insert(app);
            (app, of)
        })
        .collect();
        // Also an app that no node is of: `unread_app_may_use` asks for it by its id.
        let mut apps: HashMap<AppRef, _> = (callable_from.values().flatten())
            .map(|&a| (a, super::app_identity(graph, a)))
            .collect();
        for k in &self.nodes {
            let app = match k {
                Key::Routine(r) => Some(r.object.app),
                Key::Object(o) | Key::Start(o, _) => Some(o.app),
                Key::Hub(Hub::Callbacks(a)) => Some(*a),
                Key::Hub(_) => None,
            };
            if let Some(a) = app {
                apps.entry(a)
                    .or_insert_with(|| super::app_identity(graph, a));
            }
        }
        let mut sites = self.sites;
        sites.shrink_to_fit();
        let mut nodes = self.nodes;
        nodes.shrink_to_fit();
        // ENG-124: the builder's map is dropped; the graph keeps node numbers sorted by key
        // (keys are unique: the map gave each one node).
        drop(self.node_ix);
        let mut node_ix: Vec<u32> =
            (0..u32::try_from(nodes.len()).expect("nodes fit u32")).collect();
        node_ix.sort_unstable_by(|&a, &b| nodes[a as usize].cmp(&nodes[b as usize]));
        let node_ix = node_ix.into_boxed_slice();
        SitedGraph {
            nodes,
            node_ix,
            sites,
            units: self.units,
            apps,
            hidden,
            primary_app,
            root_kinds,
            flags,
            stable_objects,
            stable_object_ix,
            stable,
            stable_of,
            action_run_sites,
            ui_candidate_sites,
            possible_call_sites,
            action_run_actions,
            entry_inventory: std::sync::OnceLock::new(),
            rev_off,
            rev_sites,
            local_names,
            routine_names,
            object_names,
            member_names,
            platform_publishers,
            isolated_publishers,
            configured_arms: self.configured_arms,
            catalog: inp.facts.catalog.clone(),
            parse_errors: None,
            apps_not_loaded: Vec::new(),
            unseen_row_writes,
            row_code,
            ignores_commits,
            modal_page_sites,
            outside_entries,
            callable_from,
            calls_back: self.calls_back,
            unread_openers,
            page_numbers,
        }
    }
}

/// One collapsed edge (the export's row before its ids).
#[derive(Clone, Debug)]
pub(crate) struct Collapsed {
    pub(crate) conf: Conf,
    pub(crate) via: u8,
    pub(crate) line: Option<u32>,
    pub(crate) conditions: u16,
}

impl Collapsed {
    pub(crate) fn of(s: &Site) -> Collapsed {
        Collapsed {
            conf: s.conf,
            via: s.via,
            line: s.line(),
            conditions: s.conditions,
        }
    }

    /// The export's merge rule (see the module doc).
    pub(crate) fn merge(&mut self, new: Collapsed) {
        let line = match (self.line, new.line) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if new.conf < self.conf {
            *self = new;
        } else if new.conf == self.conf {
            self.conditions |= new.conditions;
        }
        self.line = line;
    }

    pub(crate) fn via(&self) -> &'static str {
        VIAS[self.via as usize]
    }
}

/// The export's edges: `sites` collapsed on `(from, to, kind)`, folded in
/// site order.
pub(crate) fn collapse(sites: impl Iterator<Item = Site>) -> HashMap<(u32, u32, Kind), Collapsed> {
    let mut out: HashMap<(u32, u32, Kind), Collapsed> = HashMap::new();
    for s in sites {
        let s = &s;
        match out.entry((s.from, s.to, s.kind)) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(Collapsed::of(s));
            }
            std::collections::hash_map::Entry::Occupied(mut o) => {
                o.get_mut().merge(Collapsed::of(s))
            }
        }
    }
    out
}
