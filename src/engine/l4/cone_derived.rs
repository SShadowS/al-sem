//! C1 — the compact **derived** capability-cone substrate.
//!
//! `capability_cone`'s per-routine `capability_facts_inherited: Vec<CapabilityFact>`
//! is produced by `retag`-cloning one full `CapabilityFact` struct per (routine ×
//! reachable representative). On a 100,941-routine corpus that is ~27M struct
//! clones held live for the whole detector run (~10.9 GB). Every analyze-path
//! consumer of that Vec reads only a derived predicate off it — a presence
//! boolean, a table/event id-set, or (d44) an id-set tagged with which write ops
//! occurred. This module is that derived view, folded with zero clones. Since
//! #160 step 7b it does not fold the `retag` sites' representatives one by one:
//! a singleton folds memoized rows of its callees' closed sets (EVERY closed
//! entry of each callee cone, not one winner per key) and a recursive member
//! folds its SCC set's row. The rows agree with a per-representative fold
//! because the fold depends only on a fact's key (7b spec §4.1).
//!
//! ⟨Task 3⟩ It is no longer a parallel view: the analyze path composes under
//! a [`ConeScope`] with `raw: WitnessScope::None` and the raw Vec is not built at all. The only
//! survivors of the raw path are the projection/`prove`/`digest`/`policy`
//! surfaces, which ask for it explicitly.
//!
//! ## What one row summarizes
//!
//! A row is a fold over the routine's REACHABLE cone — `own direct ∪ inherited
//! representatives`, i.e. the sequence the retired `FullRoutineSummary::
//! reachable_iter` used to yield:
//!   - `flags` — presence bits OR-merged over the cone (table / commit / http / file,
//!     plus `TOUCHES_PHYSICAL_TABLE`, the table bit minus known-temp non-reads, which
//!     d2 prunes on, issue #100).
//!   - `table_writes_all` — insert|modify|delete|rename on `resource_kind == "table"`
//!     with a `resource_id`, INCLUDING known-temp. Backs `writes_tables_of`.
//!   - `physical_table_writes` — the same, EXCLUDING [`fact_is_known_temp`], each
//!     id carrying a `u16` op-mask. Backs `writes_physical_tables_of` and d44's
//!     per-table op-union.
//!   - `physical_table_reads` — `op == "read"` on a non-known-temp table with a
//!     `resource_id`. Backs d44's read set.
//!   - `event_publishes` — `op == "publish"` on `resource_kind == "event"` with a
//!     `resource_id`. Backs `publishes_events_of`.
//!
//! ENG-762: the cone is the fold's graph `G'`, with the configured-dispatch edges cut, so a
//! row is the routine's CODE cone. What it may reach only through a configured dispatch is
//! kept beside the rows, one conditional set per dispatcher plus a reach bit per row
//! ([`CONFIGURED_REACH`]), and subtracted from the code row on read
//! (`conditional_*_of`). Every accessor without `conditional` in its name means code.
//!
//! ## Why the fold is byte-identical to the raw path
//!
//! `retag` (`capability_cone.rs`) rewrites ONLY `subject` / `provenance` / `via` /
//! `witness_callsite_id` and the two first-hop ids (`witness_first_hop_operation_id`,
//! `witness_first_hop_event_id`). No derived predicate above reads any of them, so
//! folding the PRE-retag representative is equivalent by construction. For a
//! singleton (#160 step 7b) the raw half retags the key-winner `best.values()`,
//! while the derived row folds memoized rows of its callees' closed sets
//! (`ConeDerivedBuilder::fold_set` / `fold_row`) plus its substituted open
//! entries and its own entries. For a recursive member (step 7a) the raw half
//! retags the BFS walk's `seen`-deduped picks, while the derived row folds the
//! member's Cone-SCC set row plus its own producer-solve entries. The fold is a
//! function of the key and a union, so both equal the fold of the raw facts
//! (7a/7b spec §4.1; the T7'/T8' raw-fold oracle checks it). Every routine also
//! folds its own RAW direct facts.
//!
//! **The dedup asymmetry.** The cone dedups inherited facts by
//! `inherited_fact_key = op|resource_kind|resource_id or HTTP
//! method|confidence|tempClass`, so the fold runs over ONE representative per key, not over every reachable
//! fact. The self half is the mirror image: `capability_facts_direct` is stored
//! RAW (un-deduped) and the reachable sequence scans every one of them, so the
//! self half folds the raw Vec, not the key-deduped `direct` map.
//!
//! ⟨issue 33⟩ **That asymmetry is NO LONGER load-bearing, and this doc used to
//! claim it was.** It said so for a real reason: before the temp class went into
//! the key, two facts writing table T with identical `(op, kind, rid,
//! confidence)` but different `temp_state` became ONE representative; whichever
//! won decided whether the ancestor "writes a physical table"; so a nearer — or
//! lexicographically smaller — temp fact could hide a physical one outright, and
//! folding raw facts instead of key-winners would have given a DIFFERENT answer
//! from the cone's own.
//!
//! With the class in the key that is over. [`ConeDerivedBuilder::fold_fact`]
//! discriminates only on `(resource_kind, resource_id, op,
//! fact_is_known_temp)` and, for a write with no table, on `fact_is_known_physical`, all IN the key — so two facts sharing
//! a key contribute identically, the fold is dedup-INVARIANT on both halves, and
//! folding the raw Vec or the deduped map gives the same derived row either way.
//! The asymmetry is now purely a COST choice (one representative is cheaper than
//! every reachable fact), not a correctness one, and nothing guards it because
//! nothing can go wrong there any more. `writes_physical_tables_of` is exactly
//! the union over the reachable non-known-temp writes, pinned by the
//! `assert_physical_writes_equal_naive_union` oracle in this module's tests.
//!
//! Downstream, the two classes survive as two DISTINCT obligations and are
//! graded separately — the outcome the r4 fixture asserts. That is NOT quite
//! "the conservative merges finally see both facts": `digest::merge_temp_state`
//! fires only for facts sharing a `dedupe_key`, and `dedupe_key` is anchored on
//! the witness TERMINAL's operation id, so with issue 32's paired terminal guard
//! the two classes terminate at DIFFERENT operations and never meet there;
//! `ordering_engine`'s `known_temp_only` likewise keys on `occurrence_id` and
//! grades them apart. Those merges are the FALLBACK for the case where the two
//! DO share an anchor (the synthetic-anchor path, when no terminal was found),
//! where they conservatively degrade to non-temp — graded physical, which is the
//! right answer when a physical fact is present.
//!
//! ## Storage (pooled, not per-routine trees)
//!
//! Four `BTreeSet`/`BTreeMap` per routine would be ~404k tree allocations. Instead
//! the fold runs into reusable scratch `Vec`s, and each routine is frozen into
//! sorted slices kept in four shared pools (a slice equal to an earlier routine's shares
//! its window, ENG-122); the per-routine [`ConeDerivedRow`]
//! holds four `Range<u32>` + `flags` + `kinds` (40 B). Resource ids are interned once
//! workspace-wide ([`ResInterner`]) — the same CSR playbook `l4::effect_store`
//! uses for db-effects. Interning ORDER never reaches output: every query resolves
//! ids back to `String` and sorts by the resolved string, reproducing the
//! `BTreeSet<String>` ordering the raw helpers produce.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::mem::size_of;
use std::ops::Range;

use crate::engine::l4::capability_cone::{CapabilityExtra, CapabilityFact};

// ---------------------------------------------------------------------------
// Vocabularies — the closed sets the fold discriminates on.
// ---------------------------------------------------------------------------

/// Any reachable fact with `resource_kind == "table"` (regardless of op) — backs
/// `touches_db_of`.
pub const TOUCHES_TABLE: u16 = 1 << 0;
/// `op == "commit" && resource_kind == "transaction"`, a checked run's own
/// commit (`RUN_COMMIT`) left out — backs `may_commit` (d34, d35).
pub const MAY_COMMIT: u16 = 1 << 1;
/// `resource_kind == "http"` — half of d48's `routine_touches_external_io`.
pub const TOUCHES_HTTP: u16 = 1 << 2;
/// `resource_kind == "file"` — the other half. `{http, file}` is the COMPLETE IO
/// vocabulary — see [`io_kind_bit`], the ONE definition; `d48::is_io_resource_kind`
/// routes through it too.
pub const TOUCHES_FILE: u16 = 1 << 3;
/// ⟨issue 100⟩ A reachable `table` fact that may touch a PHYSICAL table — set
/// when [`fact_sets_physical_table_bit`] holds. d2's own pruning bit; d1 keeps
/// [`TOUCHES_TABLE`] (its temporary terminals are deliberate).
pub const TOUCHES_PHYSICAL_TABLE: u16 = 1 << 4;
/// ENG-24: a reachable `LockTable` ([`op_may_leave_write_pending`]).
pub const MAY_PENDING_LOCK: u16 = 1 << 5;
/// ENG-24: a reachable write, not known temporary, whose table does not
/// resolve ([`op_may_leave_write_pending`]).
pub const MAY_PENDING_UNRESOLVED_WRITE: u16 = 1 << 6;
/// ENG-464 (sol review10): a reachable IsolatedStorage write
/// ([`store_op_may_leave_write_pending`]).
pub const MAY_PENDING_STORE_WRITE: u16 = 1 << 7;
/// ENG-480: a reachable routine that may return with a table marked inconsistent
/// (`pending_writes::mark_open_at`). Not a fact: no capability fact stands for a mark, so
/// the fold never sets it; [`ConeDerivedStore::set_reach_flag`] sets it after the fold,
/// over the cone's own edges (`capability_cone::compose_cone_over_graph_retained`).
pub const MAY_PENDING_INCONSISTENT: u16 = 1 << 8;
/// The fact bits: what a capability fact can set ([`Scratch::add`]), the reach bits left out.
const FACT_FLAGS: u16 = MAY_PENDING_INCONSISTENT - 1;
/// ENG-762: bits 9-15, one per configured dispatcher in the store's order (an eighth and
/// later share bit 15, their sets unioned: an over-claim, sound for a conditional class).
/// Set on every row whose routine reaches the dispatcher in the fold's graph `G'`
/// ([`ConeDerivedStore::set_configured`]); like [`MAY_PENDING_INCONSISTENT`], no fact sets it.
pub const CONFIGURED_REACH: u16 = !(MAY_PENDING_INCONSISTENT | (MAY_PENDING_INCONSISTENT - 1));

/// ENG-762 stage (e): the effect types the row's other fields do not carry, one bit each
/// (bit `i` = `KIND_TYPES[i]`) in a row's `kinds`, so the conditional class covers every
/// effect type a prove or query question can ask about (UI, errors, isolated storage,
/// background tasks, telemetry). The type is `digest::effect_type_of_op`'s, the one decider.
///
/// [`UNRESOLVED_WRITE_KINDS`] are the last three: a write that names no table (a `RecordRef`'s),
/// not known to be temporary. It may be a write on any table; one that names its table is in
/// the row's `physical_table_writes`.
pub const KIND_TYPES: [&str; 15] = [
    "UI_MESSAGE",
    "UI_CONFIRM",
    "UI_ERROR",
    "UI_WINDOW_OPEN",
    "UI_FILE_DIALOG",
    "UI_HYPERLINK",
    "UI_PROGRESS",
    "ERROR_THROW",
    "ERROR_IMPLICIT",
    "ISOLATED_STORAGE",
    "BACKGROUND_TASK",
    "TELEMETRY",
    "DB_INSERT",
    "DB_MODIFY",
    "DB_DELETE",
];

/// The [`KIND_TYPES`] that mean a write on a table not resolved.
pub const UNRESOLVED_WRITE_KINDS: [&str; 3] = ["DB_INSERT", "DB_MODIFY", "DB_DELETE"];

/// The `kinds` bit past [`KIND_TYPES`]: a checked run's own commit (`RUN_COMMIT`), which
/// [`MAY_COMMIT`] leaves out (d34, d35). A digest and `prove … may-commit` count it, so the
/// conditional class must know it.
pub const RUN_COMMITS: u32 = 1 << 15;
const _: () = assert!(KIND_TYPES.len() <= 15);
/// The `kinds` bit of a read on a table not resolved (a `RecordRef`'s), not known to be
/// temporary; one that names its table is in the row's `physical_table_reads`. A bit of its own:
/// only a digest with `--include-reads` has such a code row, so it is no [`KIND_TYPES`] entry.
pub const UNRESOLVED_READS: u32 = 1 << 16;
/// ENG-949: the `kinds` bit of a write on a table not resolved whose record is surely not
/// temporary (`RecRef.Open(N)`), beside [`MAY_PENDING_UNRESOLVED_WRITE`]. It grades a code
/// write and is no effect of its own, so the conditional class leaves it out
/// ([`ArmsCone::x_kinds`]).
const UNRESOLVED_PHYSICAL_WRITE: u32 = 1 << 17;
/// ENG-1026: the `kinds` bit of a [`MAY_PENDING_UNRESOLVED_WRITE`] that is not on a record the
/// routine's own caller hands over. No effect of its own either.
const UNRESOLVED_OWN_WRITE: u32 = 1 << 18;

/// The [`UNRESOLVED_WRITE_KINDS`] bits.
fn unresolved_write_bits() -> u32 {
    KIND_TYPES
        .iter()
        .enumerate()
        .filter(|(_, k)| UNRESOLVED_WRITE_KINDS.contains(k))
        .fold(0, |bits, (i, _)| bits | 1 << i)
}

/// The [`KIND_TYPES`] bit of a fact, 0 for every other type.
fn kind_bit(f: &CapabilityFact) -> u32 {
    crate::engine::l5::digest::effect_type_of_op(f.op, f.resource_kind)
        .and_then(|t| KIND_TYPES.iter().position(|k| *k == t))
        .map_or(0, |i| 1 << i)
}

/// `op == "insert"`.
pub const OP_INSERT: u16 = 1 << 0;
/// `op == "modify"`.
pub const OP_MODIFY: u16 = 1 << 1;
/// `op == "delete"`.
pub const OP_DELETE: u16 = 1 << 2;
/// ENG-464: an `insert` whose key the platform generates fresh
/// (`capability_cone::fact_inserts_fresh_platform_key`). Decoded as `insert`; only d44 reads
/// it apart ([`CodeCone::fresh_key_insert_only_tables_of`]).
pub const OP_INSERT_FRESH: u16 = 1 << 3;
/// ENG-949: `op == "rename"`.
pub const OP_RENAME: u16 = 1 << 4;
/// ENG-1026: the ops above once more, [`OWN_SHIFT`] higher, each for a write of the table that is not
/// on a record the routine's own caller hands over.
/// Read by [`CodeCone::written_only_through_parameters`] and [`ArmsCone::x_physical_writes`].
const NOT_THROUGH_PARAMETER: u16 = 0b11111 << OWN_SHIFT;
const OWN_SHIFT: u32 = 5;

/// `ops` as [`NOT_THROUGH_PARAMETER`] bits; both kinds of insert are one there.
fn not_through_parameter(ops: u16) -> u16 {
    let insert = if ops & OP_INSERT_FRESH != 0 {
        OP_INSERT
    } else {
        0
    };
    ((ops & !OP_INSERT_FRESH | insert) << OWN_SHIFT) & NOT_THROUGH_PARAMETER
}

/// ENG-24: the ONE rule for "this operation may leave a write pending" (an
/// open write transaction a checked `Codeunit.Run` after it errors on), read
/// by the trap search (`LiteralReach`'s pending writes), d50's transaction
/// spans (`pending_writes`) and this fold's [`MAY_PENDING_LOCK`] /
/// [`MAY_PENDING_UNRESOLVED_WRITE`] bits. `op` is the folded operation family:
/// an `insert`, `modify`, `delete` or `rename` (ENG-949) that is not known temporary, whatever its
/// table (a RecordRef's, or one that does not resolve), and every `lock`
/// (ENG-22, measured: `LockTable` then a read opens a write transaction).
pub fn op_may_leave_write_pending(op: &str, known_temp: bool) -> bool {
    match op {
        "insert" | "modify" | "delete" | "rename" => !known_temp,
        "lock" => true,
        _ => false,
    }
}

/// ENG-464 (sol review10): the pending-write rule for an `isolated-storage`
/// operation (`capability_cone::isolated_storage_op`'s family), read by the
/// same three readers. Measured on BC 28.4 (`tests/bc-probes/eng232-p1`,
/// RESULTS.tsv): `IsolatedStorage.Set` opens a write transaction (Wtx06) and a
/// checked `Codeunit.Run` after it fails (Run07); `Delete`, also of a missing key, and `SetEncrypted`
/// too (ENG-949, `SetEncrypted` on Linux only). A read opens none. Of the other non-table
/// capabilities the probes measured, `Session.LogMessage` opens none (Wtx07,
/// Run08), so telemetry stays out.
pub fn store_op_may_leave_write_pending(op: &str) -> bool {
    matches!(op, "store-write" | "store-delete")
}

/// The table-write op bit for `op`, or `None` when `op` is not a write. The ONE definition of
/// "is this a table write": `capability_query` and the fold both route through it.
pub fn write_op_bit(op: &str) -> Option<u16> {
    match op {
        "insert" => Some(OP_INSERT),
        "modify" => Some(OP_MODIFY),
        "delete" => Some(OP_DELETE),
        "rename" => Some(OP_RENAME),
        _ => None,
    }
}

/// The IO-presence flag bit for `resource_kind`, or `None` when `kind` is not
/// an IO resource kind. `{http, file}` is the COMPLETE IO vocabulary — the ONE
/// definition of "is this IO". ⟨C1 Task 2 fix I1⟩ Before this fix, the fold's
/// `"http"`/`"file"` arms and `d48::is_io_resource_kind` each hardcoded the same
/// two-kind set independently; a fourth IO kind added to only one of them would
/// silently desync the pruning gate from the terminal producer. Both now route
/// through this function.
pub fn io_kind_bit(kind: &str) -> Option<u16> {
    match kind {
        "http" => Some(TOUCHES_HTTP),
        "file" => Some(TOUCHES_FILE),
        _ => None,
    }
}

fn only_fresh_inserts(mask: u16) -> bool {
    mask & !NOT_THROUGH_PARAMETER == OP_INSERT_FRESH
}

/// Decode an op-mask into op literals in **LEXICAL** order — `delete, insert,
/// modify, rename`. d44 unions its ops into a `BTreeSet<&str>` and renders
/// `op_union.join(", ")`, so the decoder must emit the `BTreeSet` iteration
/// order, NOT the mask's bit order.
pub fn decode_op_mask(mask: u16) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if mask & OP_DELETE != 0 {
        out.push("delete");
    }
    if mask & (OP_INSERT | OP_INSERT_FRESH) != 0 {
        out.push("insert");
    }
    if mask & OP_MODIFY != 0 {
        out.push("modify");
    }
    if mask & OP_RENAME != 0 {
        out.push("rename");
    }
    out
}

/// True when a capability fact is a write/read on a PROVABLY temporary record
/// (`extra == Table { temp_state: known/true }`). Such ops are in-memory — they
/// never touch the physical database, so they cannot create cross-routine /
/// cross-extension table conflicts or exposure. Suppression-direction safe: only
/// the exact `known/true` signal qualifies; `Unknown` / parameter-dependent /
/// absent temp_state keep counting.
///
/// This is the ONE implementation **over an L4 [`CapabilityFact`]** —
/// `l5::capability_query::fact_is_known_temp` re-exports it, and
/// `capability_cone::inherited_fact_key` calls it, so the key, the fold and the
/// raw helpers cannot drift apart.
///
/// The RULE itself lives once, in `l2::features::known_temp_suppresses` (#34):
/// this function, `digest::is_known_temp_state`, `ordering_engine`'s
/// physical-write classification, `detectors::is_known_temp` /
/// `is_known_temp_var`, d3 and the d39/d40 binding gates all project their own
/// carrier to `Option<bool>` and call it. `temp_rule_lives_once`
/// (`tests/l2_ir/temp_rule_lint.rs`) fails if a copy reappears. Projection-only
/// sites (`l3_workspace::temp_state_known_value`, `snapshot::snap_temp_state`)
/// and the proof / propagation / encoding sites that use tuple-enum spellings
/// (`TempStateKind::Known(true)`) are not copies of the decision.
pub fn fact_is_known_temp(f: &CapabilityFact) -> bool {
    match &f.extra {
        Some(CapabilityExtra::Table { temp_state, .. }) => {
            crate::program::body::features::temp_state_suppresses(temp_state.as_ref())
        }
        _ => false,
    }
}

/// ENG-949: a write/read on a record that is surely NOT temporary; an unknown state is neither.
pub(crate) fn fact_is_known_physical(f: &CapabilityFact) -> bool {
    matches!(&f.extra, Some(CapabilityExtra::Table { temp_state: Some(t), .. })
        if t.known_value() == Some(false))
}

/// ⟨issue 100⟩ The ONE rule for [`TOUCHES_PHYSICAL_TABLE`]: a `table` fact sets
/// it UNLESS it is known-temporary AND its op is not `read`. So every read sets
/// it, temporary or not, and only a known-temp insert/modify/delete/rename/lock
/// does not. Reads stay because a temporary host's FlowField is still computed
/// against the physical flow-target tables (`CalcFields`). The rule reads only
/// `op` and the temp class, both IN `inherited_fact_key`, so it is
/// dedup-invariant (an `op_subtype` test would not be: a shorter temp `Count`
/// can win the key over a `CalcFields`). The fold and the raw oracle
/// `capability_query::touches_physical_table_of` both go through
/// [`physical_table_bit`], the fold with its temp class already computed.
pub fn fact_sets_physical_table_bit(f: &CapabilityFact) -> bool {
    f.resource_kind == "table" && physical_table_bit(fact_is_known_temp(f), f.op)
}

/// The rule of [`fact_sets_physical_table_bit`] for a `table` fact whose temp
/// class the caller has already computed (the fold evaluates it once per fact).
fn physical_table_bit(is_known_temp: bool, op: &str) -> bool {
    !(is_known_temp && op != "read")
}

// ---------------------------------------------------------------------------
// Output mode — the cone seam's gate.
// ---------------------------------------------------------------------------

/// The routines whose RAW inherited `Vec<CapabilityFact>` a composition
/// materializes (#160 step 6 D1): the subjects. Internal routine ids (the cone
/// is string-keyed). The raw Vec is allocated *inside* the cone walk, so the
/// gate is threaded into the walk itself, per member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WitnessScope {
    /// No member gets raw.
    None,
    /// Every member gets raw (the diagnostic projections, the oracles).
    All,
    /// Only these members get raw.
    Subjects(BTreeSet<String>),
    /// ENG-1370: as `Subjects`, and each fact's other first steps beside its one row
    /// (`InheritedFacts::other_ways`).
    SubjectsByWay(BTreeSet<String>),
}

impl WitnessScope {
    /// Whether member `id`'s raw half runs.
    pub fn contains(&self, id: &str) -> bool {
        match self {
            WitnessScope::None => false,
            WitnessScope::All => true,
            WitnessScope::Subjects(s) | WitnessScope::SubjectsByWay(s) => s.contains(id),
        }
    }

    /// Whether the members with raw get [`WitnessScope::SubjectsByWay`]'s rows.
    pub fn by_way(&self) -> bool {
        matches!(self, WitnessScope::SubjectsByWay(_))
    }

    /// True for [`WitnessScope::None`].
    pub fn is_none(&self) -> bool {
        matches!(self, WitnessScope::None)
    }

    /// True when no member gets raw: [`WitnessScope::None`] or `Subjects` of
    /// an empty set (TLS-29: the walks that may run in parallel).
    pub fn names_none(&self) -> bool {
        match self {
            WitnessScope::None => true,
            WitnessScope::All => false,
            WitnessScope::Subjects(s) | WitnessScope::SubjectsByWay(s) => s.is_empty(),
        }
    }
}

/// What a cone composition PRODUCES: the derived rows (for every member, when
/// `derived`) and the raw Vecs of the `raw` subjects. Coverage is produced for
/// every member whatever the scope. A member outside both halves skips its walk
/// entirely; the fact and coverage cones are built as before, so the gate
/// changes no other member's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConeScope {
    pub derived: bool,
    pub raw: WitnessScope,
}

impl ConeScope {
    /// One member's mode: `(derived, raw.contains(id))`.
    pub(crate) fn member(&self, id: &str) -> MemberMode {
        MemberMode {
            derived: self.derived,
            raw: self.raw.contains(id),
        }
    }
}

/// One member's half of a [`ConeScope`]. [`MemberMode::wants_derived`] false is
/// a real skip, not build-then-drop: neither the per-representative `retag`
/// clone nor the `sort_inherited` allocation happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MemberMode {
    pub(crate) derived: bool,
    pub(crate) raw: bool,
}

impl MemberMode {
    /// True when the raw inherited `Vec<CapabilityFact>` must be materialized.
    pub(crate) fn wants_raw(self) -> bool {
        self.raw
    }

    /// True when the derived substrate must be folded.
    pub(crate) fn wants_derived(self) -> bool {
        self.derived
    }
}

// ---------------------------------------------------------------------------
// The resource-id interner.
// ---------------------------------------------------------------------------

/// An interned resource-id handle (TableId / EventId). Lossless — `resolve`
/// returns the exact original string.
pub type ResId = u32;

/// A dense set of [`ResId`]s over one store's resource-id universe.
///
/// Exists so a caller unioning many routines' id windows pays one word-OR per id
/// and no allocation per element. The alternative — accumulating the windows into
/// a `Vec<ResId>` and deduping at the end — would hold 261,772,789 `u32`s (1.05 GB)
/// for a single BC Base App run of `transaction_spans`, trading CPU for RSS on a
/// span that retains 73 MB today. This type is the reason that trade is not made.
///
/// [`Self::iter_ids`] yields ascending ID order, which is INTERN order, not
/// lexicographic. A caller reproducing a `BTreeSet<String>`'s output resolves and
/// then sorts by string.
#[derive(Debug, Default)]
pub struct ResBitset {
    words: Vec<u64>,
}

impl ResBitset {
    /// A bitset wide enough for `universe_len` ids (see
    /// [`ConeDerivedStore::res_universe_len`]). `insert_all` grows it anyway, so
    /// the width is an optimization, not a bound.
    pub fn new(universe_len: usize) -> Self {
        ResBitset {
            words: vec![0u64; universe_len.div_ceil(64)],
        }
    }

    pub fn insert_all(&mut self, ids: &[ResId]) {
        for &id in ids {
            let w = (id as usize) / 64;
            if w >= self.words.len() {
                self.words.resize(w + 1, 0);
            }
            self.words[w] |= 1u64 << ((id as usize) % 64);
        }
    }

    pub fn insert(&mut self, id: ResId) {
        self.insert_all(&[id]);
    }

    /// Number of ids in the set.
    pub fn len(&self) -> usize {
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|w| *w == 0)
    }

    /// Empty the set, KEEPING the allocation — the caller reuses one bitset across
    /// every span template in a run.
    pub fn clear(&mut self) {
        self.words.iter_mut().for_each(|w| *w = 0);
    }

    pub fn iter_ids(&self) -> impl Iterator<Item = ResId> + '_ {
        self.words.iter().enumerate().flat_map(|(wi, &w)| {
            let mut bits = w;
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let b = bits.trailing_zeros();
                bits &= bits - 1;
                Some((wi as u32) * 64 + b)
            })
        })
    }
}

/// Workspace-global, lossless `String → u32` interner for cone resource ids.
/// The serial cone walk interns as it folds; the parallel walk (TLS-29) fills
/// it before the walk and only looks ids up ([`Lookup`]). Interning ORDER is
/// irrelevant to any output: every query resolves to `String` and sorts by the
/// resolved string.
/// (A resident fold's builder starts from a clone of the previous fold's
/// interner, so the rows it copies keep their ids:
/// [`ConeDerivedBuilder::continuing`].)
#[derive(Debug, Default, Clone)]
pub struct ResInterner {
    /// ENG-98: Fx, not SipHash (0.53% of `alsem analyze`'s CPU hashed here);
    /// never iterated in an order that reaches output (only summed).
    by_str: crate::fxhash::FxHashMap<String, ResId>,
    strings: Vec<String>,
}

impl ResInterner {
    /// Intern `s`, returning its stable handle. Allocates only on first sight.
    pub fn intern(&mut self, s: &str) -> ResId {
        if let Some(id) = self.by_str.get(s) {
            return *id;
        }
        let id = self.strings.len();
        debug_assert!(id < u32::MAX as usize, "ResInterner exhausted");
        let id = id as ResId;
        self.strings.push(s.to_string());
        self.by_str.insert(s.to_string(), id);
        id
    }

    /// `s`'s id, when it is interned.
    pub fn get(&self, s: &str) -> Option<ResId> {
        self.by_str.get(s).copied()
    }

    /// The exact original string for `id`.
    ///
    /// # Panics
    /// Panics when `id` was not produced by this interner.
    pub fn resolve(&self, id: ResId) -> &str {
        &self.strings[id as usize]
    }

    /// Number of distinct interned ids.
    pub fn len(&self) -> usize {
        self.strings.len()
    }

    /// True when nothing has been interned.
    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    /// ⟨C1 census⟩ Total HEAP bytes owned by the interner's string storage —
    /// BOTH copies: the canonical `strings` Vec (index → string) AND the
    /// `by_str` reverse-lookup `HashMap`'s own `String` keys. Each interned
    /// resource id's text is therefore stored TWICE; this reports the true
    /// total, not an idealized single-copy count. `ALSEM_RETAINED_CENSUS`-only —
    /// not read by any production code path.
    pub fn census_heap_bytes(&self) -> u64 {
        let strings_bytes: u64 = self.strings.iter().map(|s| s.len() as u64).sum();
        let by_str_key_bytes: u64 = self.by_str.keys().map(|s| s.len() as u64).sum();
        strings_bytes + by_str_key_bytes
    }
}

// ---------------------------------------------------------------------------
// The per-routine row + the pooled store.
// ---------------------------------------------------------------------------

/// One routine's derived cone: presence flags + four `Range<u32>` windows into
/// the owning [`ConeDerivedStore`]'s pools. Meaningless without its store.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConeDerivedRow {
    /// OR-merged presence bits ([`TOUCHES_TABLE`] / [`MAY_COMMIT`] /
    /// [`TOUCHES_HTTP`] / [`TOUCHES_FILE`] / ...). ENG-480: a `u16`, as bits 0-7 were full;
    /// the row is 40 bytes (four `Range<u32>`, `kinds`, and this with its padding).
    pub flags: u16,
    /// ENG-762 stage (e): OR-merged [`KIND_TYPES`] bits, [`RUN_COMMITS`] and [`UNRESOLVED_READS`].
    pub kinds: u32,
    /// Window into `writes_all_pool` — sorted, deduped [`ResId`]s.
    pub table_writes_all: Range<u32>,
    /// Window into `phys_writes_pool` — sorted, deduped `(ResId, op-mask)`.
    pub physical_table_writes: Range<u32>,
    /// Window into `phys_reads_pool` — sorted, deduped [`ResId`]s.
    pub physical_table_reads: Range<u32>,
    /// Window into `events_pool` — sorted, deduped [`ResId`]s.
    pub event_publishes: Range<u32>,
}

/// The row every routine WITHOUT a folded row reads as: no flags, no ids. A
/// routine absent from the store is indistinguishable from one whose cone is
/// empty, which is exactly the raw path's behaviour (no facts ⇒ every presence
/// predicate falls through to the coverage arm).
static EMPTY_ROW: ConeDerivedRow = ConeDerivedRow {
    flags: 0,
    kinds: 0,
    table_writes_all: 0..0,
    physical_table_writes: 0..0,
    physical_table_reads: 0..0,
    event_publishes: 0..0,
};

/// The workspace-wide derived cone substrate: one row per routine plus the shared
/// id pools and the interner. Parked on `DetectorArtifacts` — never referenced
/// from inside a row.
#[derive(Debug, Default)]
pub struct ConeDerivedStore {
    interner: ResInterner,
    writes_all_pool: Vec<ResId>,
    phys_writes_pool: Vec<(ResId, u16)>,
    phys_reads_pool: Vec<ResId>,
    events_pool: Vec<ResId>,
    rows: HashMap<String, ConeDerivedRow>,
    /// ENG-1026: only of the routines that use a record of their caller.
    through: HashMap<String, Box<ThroughParams>>,
    /// ENG-762: each configured dispatcher's conditional set `X` (in this store's ids), by
    /// its reach bit; set whole after every fold ([`Self::set_configured`]).
    configured: Vec<ConfiguredSet>,
}

/// `Rec.CopyLinks(..)` writes this table, not `Rec`'s, so it counts as no write through a parameter:
/// the parameter's own table says nothing of it. Every write on it, as facts are merged without
/// their `op_subtype`: a write through a temporary `Record "Record Link"` is over-reported.
pub(super) static RECORD_LINK: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    crate::engine::ids::encode_table_id(
        crate::program::model::platform_natives::SYSTEM_APP,
        crate::record_ops::RECORD_LINK_TABLE_NUMBER,
    )
});

/// ENG-1026: what a routine's cone does to the records its caller hands over. Whether that touches a
/// stored table is the caller's to say, so the parameters are kept by index.
#[derive(Debug, Clone, Default)]
struct ThroughParams {
    /// The parameters some write goes through, sorted.
    writes: Box<[u32]>,
    /// The parameters some read of a named table goes through, sorted.
    reads: Box<[u32]>,
    /// The tables no other read is on.
    read_only: Box<[ResId]>,
}

/// ENG-762: one configured dispatcher's conditional set `X`, frozen: the union of its
/// configured targets' code rows (fact bits only) and its own configured direct facts.
#[derive(Debug)]
struct ConfiguredSet {
    /// The dispatcher's routine id (the first, when several share `bit`).
    dispatcher: String,
    /// Its bit in [`CONFIGURED_REACH`].
    bit: u16,
    x: FoldedRow,
}

/// ENG-762: a routine's facts by CODE only ([`ConeDerivedStore::code_only`]): what a
/// configured dispatch may add is not in any answer here.
#[derive(Debug, Clone, Copy)]
pub struct CodeCone<'a> {
    store: &'a ConeDerivedStore,
}

/// ENG-762: what a routine may do ONLY through a configured dispatch. It is reached only as
/// the second part of [`CodeAndArms`], so it never reads as the whole answer.
#[derive(Debug, Clone, Copy)]
pub struct ArmsCone<'a> {
    store: &'a ConeDerivedStore,
}

/// ENG-762: both parts side by side ([`ConeDerivedStore::code_and_arms`]).
#[derive(Debug, Clone, Copy)]
pub struct CodeAndArms<'a> {
    pub code: CodeCone<'a>,
    pub arms: ArmsCone<'a>,
}

/// ENG-762: a routine's physical table effects, code and arms ([`CodeAndArms::union_of`]).
#[derive(Debug, Default, Clone)]
pub(crate) struct WithArms {
    /// Each table written, with whether every write of it is a fresh-key insert
    /// ([`CodeCone::fresh_key_insert_only_tables_of`]'s rule).
    pub physical_writes: BTreeMap<String, bool>,
    pub physical_reads: BTreeSet<String>,
}

/// ENG-1026: [`CodeCone::only_through_parameters`].
#[derive(Debug, Clone)]
pub(crate) struct OnlyThrough<'a> {
    /// The tables every write, and every read, reaches through a parameter.
    pub writes: BTreeSet<String>,
    pub reads: BTreeSet<String>,
    /// It has writes with no table to name, all through a parameter.
    pub unnamed_write: bool,
    /// The parameters written, and read, by index.
    pub written: &'a [u32],
    pub read: &'a [u32],
}

/// ENG-762: which side of a routine's code row a read of its conditional set `X` takes, at
/// effect identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XPart {
    /// `X \ code(r)`: what only a configured dispatch does.
    OnlyX,
    /// `X` and `code(r)`: what the subtraction takes out. A later pass may rule the code
    /// half out (`digest::promote_conditional`).
    AlsoCode,
}

impl XPart {
    fn keeps(self, in_code: bool) -> bool {
        in_code == (self == XPart::AlsoCode)
    }

    fn of_bits(self, x: u32, code: u32) -> u32 {
        match self {
            XPart::OnlyX => x & !code,
            XPart::AlsoCode => x & code,
        }
    }
}

/// ENG-762: what [`ConeDerivedStore::set_configured`] folds for one dispatcher, already
/// closed over the dispatchers its targets reach (`capability_cone::apply_configured_overlay`).
pub(crate) struct ConfiguredInput<'a> {
    pub(crate) dispatcher: String,
    /// The configured targets whose code rows `X` unions.
    pub(crate) targets: Vec<&'a str>,
    /// The dispatchers' own configured direct facts.
    pub(crate) own: Vec<&'a CapabilityFact>,
    /// Every routine that reaches the dispatcher in `G'`, the dispatcher included.
    pub(crate) reach: std::collections::HashSet<&'a str>,
}

/// ENG-122: a window's content hash -> the windows with that hash. FxHash (TLS-66): the ids
/// come from the workspace and its packages, and the map is never iterated, so its order
/// reaches nothing.
type Windows = crate::fxhash::FxHashMap<u64, Vec<Range<u32>>>;

/// ENG-122: rebuild `pool` with each distinct window once, at exact size, and point every
/// range in `ranges` at its window there. The ranges are visited in their old order (by
/// start), so the new layout is a function of the old. Runs once per store, in
/// [`ConeDerivedBuilder::finish`]: sharing while rows are added would put the lookups in the
/// parallel walk's merge, which runs under one lock (`cone_walk_par`; `cone.walk` was
/// measurably slower when it did).
fn compact_pool<T: Copy + Eq + std::hash::Hash>(
    pool: &mut Vec<T>,
    mut ranges: Vec<&mut Range<u32>>,
) {
    ranges.sort_by_key(|r| r.start);
    let mut new = Vec::new();
    let mut index = Windows::default();
    for r in ranges {
        *r = share_window(&mut new, &mut index, window(pool, r));
    }
    new.shrink_to_fit();
    *pool = new;
}

/// ENG-122: `ids`' window in `pool`: an earlier window with the same content, or `ids`
/// appended. Empty ids take `0..0` (as [`EMPTY_ROW`]). Every read goes through [`window`],
/// so two rows sharing one window answer exactly as two copies would.
fn share_window<T: Copy + Eq + std::hash::Hash>(
    pool: &mut Vec<T>,
    index: &mut Windows,
    ids: &[T],
) -> Range<u32> {
    use std::hash::{Hash, Hasher};
    if ids.is_empty() {
        return 0..0;
    }
    let mut h = crate::fxhash::FxHasher::default();
    ids.hash(&mut h);
    let same = index.entry(h.finish()).or_default();
    if let Some(w) = same.iter().find(|w| window(pool, w) == ids) {
        return w.clone();
    }
    let start = pool.len() as u32;
    pool.extend_from_slice(ids);
    let w = start..pool.len() as u32;
    same.push(w.clone());
    w
}

/// ENG-114: the store's byte census (`tools/census-probe resident`). Read-only; no behaviour.
#[doc(hidden)]
impl ConeDerivedStore {
    /// Counts taken before any drop: each pool's length and capacity, the rows, the interner.
    pub fn census_lines(&self) -> Vec<String> {
        let row_key_bytes: usize = self.rows.keys().map(String::capacity).sum();
        let row_key_text: std::collections::HashSet<&str> =
            self.rows.keys().map(String::as_str).collect();
        // ENG-122: how many rows' windows are distinct by content, and the ids those hold.
        fn distinct<'a, T: std::hash::Hash + Eq + 'a>(
            rows: impl Iterator<Item = &'a [T]>,
        ) -> (usize, usize, usize) {
            let mut seen = std::collections::HashSet::new();
            let (mut nonempty, mut ids) = (0, 0);
            for w in rows.filter(|w| !w.is_empty()) {
                nonempty += 1;
                if seen.insert(w) {
                    ids += w.len();
                }
            }
            (nonempty, seen.len(), ids)
        }
        let rows = || self.rows.values();
        let windows = [
            (
                "writes_all",
                distinct(rows().map(|r| window(&self.writes_all_pool, &r.table_writes_all))),
            ),
            (
                "phys_writes",
                distinct(rows().map(|r| window(&self.phys_writes_pool, &r.physical_table_writes))),
            ),
            (
                "phys_reads",
                distinct(rows().map(|r| window(&self.phys_reads_pool, &r.physical_table_reads))),
            ),
            (
                "events",
                distinct(rows().map(|r| window(&self.events_pool, &r.event_publishes))),
            ),
        ];
        let window_line = windows
            .iter()
            .map(|(name, (nonempty, d, ids))| {
                format!("{name} {nonempty} non-empty, {d} distinct ({ids} ids)")
            })
            .collect::<Vec<_>>()
            .join("; ");
        vec![
            format!(
                "    ENG-114 cone_derived: {} rows (size_of row {} B; key heap {:.2} MiB, {} distinct keys); \
                 interner {} strings ({:.2} MiB text, stored twice)",
                self.rows.len(),
                std::mem::size_of::<ConeDerivedRow>(),
                row_key_bytes as f64 / 1048576.0,
                row_key_text.len(),
                self.interner.len(),
                self.interner.census_heap_bytes() as f64 / 1048576.0,
            ),
            format!(
                "      pools (len / cap): writes_all {} / {}, phys_writes {} / {}, phys_reads {} / {}, events {} / {} \
                 (size_of ResId {} B, (ResId, u16) {} B)",
                self.writes_all_pool.len(),
                self.writes_all_pool.capacity(),
                self.phys_writes_pool.len(),
                self.phys_writes_pool.capacity(),
                self.phys_reads_pool.len(),
                self.phys_reads_pool.capacity(),
                self.events_pool.len(),
                self.events_pool.capacity(),
                std::mem::size_of::<ResId>(),
                std::mem::size_of::<(ResId, u16)>(),
            ),
            format!("      ENG-122 windows: {window_line}"),
        ]
    }

    /// The store's parts in the order a byte census drops them; every field named.
    pub fn into_census_parts(self) -> Vec<(&'static str, Box<dyn std::any::Any>)> {
        let ConeDerivedStore {
            interner,
            writes_all_pool,
            phys_writes_pool,
            phys_reads_pool,
            events_pool,
            rows,
            through,
            configured,
        } = self;
        vec![
            ("det.cone_derived.through", Box::new(through)),
            ("det.cone_derived.rows", Box::new(rows)),
            ("det.cone_derived.configured", Box::new(configured)),
            (
                "det.cone_derived.writes_all_pool",
                Box::new(writes_all_pool),
            ),
            (
                "det.cone_derived.phys_writes_pool",
                Box::new(phys_writes_pool),
            ),
            (
                "det.cone_derived.phys_reads_pool",
                Box::new(phys_reads_pool),
            ),
            ("det.cone_derived.events_pool", Box::new(events_pool)),
            ("det.cone_derived.interner", Box::new(interner)),
        ]
    }
}

fn window<'p, T>(pool: &'p [T], r: &Range<u32>) -> &'p [T] {
    &pool[r.start as usize..r.end as usize]
}

/// `ids` appended to `pool`: their window (shared with equal ones later, at
/// [`ConeDerivedBuilder::finish`]).
fn append<T: Copy>(pool: &mut Vec<T>, ids: &[T]) -> Range<u32> {
    let start = pool.len() as u32;
    pool.extend_from_slice(ids);
    start..pool.len() as u32
}

impl ConeDerivedStore {
    /// Append `row` (a [`RowFolder`]'s routine, already frozen) as
    /// `routine_id`'s row, in the layout `finish_routine` gives (TLS-29: the
    /// parallel walk's merge, in SCC order).
    pub(crate) fn push_row(&mut self, routine_id: String, row: &FoldedRow) {
        let table_writes_all = append(&mut self.writes_all_pool, &row.writes_all);
        let physical_table_writes = append(&mut self.phys_writes_pool, &row.phys_writes);
        let physical_table_reads = append(&mut self.phys_reads_pool, &row.phys_reads);
        let event_publishes = append(&mut self.events_pool, &row.events);
        if let Some(t) = &row.through {
            self.through.insert(routine_id.clone(), t.clone());
        }
        self.rows.insert(
            routine_id,
            ConeDerivedRow {
                flags: row.flags,
                kinds: row.kinds,
                table_writes_all,
                physical_table_writes,
                physical_table_reads,
                event_publishes,
            },
        );
    }

    /// A builder that continues this store, with `interner` as its interner
    /// (TLS-29: the parallel walk's, filled before the walk; the store's own
    /// is empty there).
    pub(crate) fn into_builder(mut self, interner: ResInterner) -> ConeDerivedBuilder {
        self.interner = interner;
        ConeDerivedBuilder {
            store: self,
            ..ConeDerivedBuilder::default()
        }
    }

    /// ENG-762: the facts by code only. THE rule for choosing: what a reader needs to HAPPEN is
    /// judged on this; what it needs NOT to happen, and any answer of "no" or "none", is judged
    /// on [`Self::code_and_arms`], because a configured dispatch may do it. The store itself
    /// answers no question about a routine's facts, so each reader states its choice.
    pub fn code_only(&self) -> CodeCone<'_> {
        CodeCone { store: self }
    }

    /// ENG-762: the facts by code and those only a configured dispatch adds, side by side.
    pub fn code_and_arms(&self) -> CodeAndArms<'_> {
        CodeAndArms {
            code: self.code_only(),
            arms: ArmsCone { store: self },
        }
    }

    /// This routine's CODE row, or the empty row when it has none.
    fn code_row(&self, routine_id: &str) -> &ConeDerivedRow {
        self.rows.get(routine_id).unwrap_or(&EMPTY_ROW)
    }

    /// Whether `routine_id` has a row (an empty one included).
    pub fn has_row(&self, routine_id: &str) -> bool {
        self.rows.contains_key(routine_id)
    }

    /// True when no row was folded (e.g. a `derived: false` composition).
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Every routine id that has a row, empty rows included (#160 step 7a
    /// §5.1: the accessors cannot tell an absent row from an empty one).
    #[cfg(test)]
    pub(crate) fn row_ids(&self) -> std::collections::BTreeSet<&str> {
        self.rows.keys().map(String::as_str).collect()
    }

    // ⟨T1⟩ `forget(routine_id)` — DELETED, not merely unused.
    //
    // It existed for exactly one caller and one reason: `build_detector_context`
    // drained its cone maps with `remove()`, so a LATER occurrence of a colliding
    // internal routine id (two same-name triggers in one object — gap G-18)
    // overwrote the real summary with a degenerate one, and the derived row then
    // had to be dropped to match. T1 made that builder skip the later occurrence
    // instead, so the real summary survives and the row it must match is the FULL
    // fold — the row `forget` used to delete.
    //
    // No path can reach it again as written. A store is produced in exactly three
    // places — `ConeDerivedBuilder::finish` (i.e. `compose_cone_over_graph`),
    // `Default`, and `l5::test_support::cone_store_of` (which folds the store FROM
    // the summaries, so it is consistent by construction) — and after T1 nothing
    // mutates a store after it is built. `build_detector_context_cross_app` reads
    // its cone with `get()` and never had the degeneracy at all.
    //
    // Its doc also carried the claim that the collapse hit "a handful of routines
    // per workspace". That was measured and is far too low:
    // it is 16.7 % of the BC Base App's routines.
    // See `.superpowers/sdd/scope-routine-id-collision.md`.

    /// ENG-480: set `bit` on every row of `reach` and clear it on every other row (a resident
    /// fold copies rows with their old bits, so the bit is recomputed whole). For a presence bit
    /// no capability fact stands for ([`MAY_PENDING_INCONSISTENT`]), set after the fold over the
    /// cone's own edges. A routine with no row stays without one.
    pub(crate) fn set_reach_flag(&mut self, bit: u16, reach: &std::collections::HashSet<&str>) {
        for (id, row) in &mut self.rows {
            if reach.contains(id.as_str()) {
                row.flags |= bit;
            } else {
                row.flags &= !bit;
            }
        }
    }

    /// ENG-762: set the configured dispatchers' conditional sets, replacing any (a resident
    /// fold copies rows with their old bits, so the bits are recomputed whole): each input's
    /// `X` is folded from its targets' rows (fact bits only) and its own facts, and its bit is
    /// set on every row of its reach and cleared on every other row. The rows themselves stay
    /// CODE ([`Self::code_only`]).
    pub(crate) fn set_configured(&mut self, inputs: Vec<ConfiguredInput<'_>>) {
        self.configured.clear();
        for row in self.rows.values_mut() {
            row.flags &= !CONFIGURED_REACH;
        }
        for (i, input) in inputs.into_iter().enumerate() {
            let bit = 1u16 << (9 + i.min(6));
            let mut x = Scratch::default();
            for t in &input.targets {
                let r = self.code_row(t);
                x.flags |= r.flags & FACT_FLAGS;
                x.kinds |= r.kinds;
                x.writes_all
                    .extend_from_slice(window(&self.writes_all_pool, &r.table_writes_all));
                x.phys_writes
                    .extend_from_slice(window(&self.phys_writes_pool, &r.physical_table_writes));
                x.phys_reads
                    .extend_from_slice(window(&self.phys_reads_pool, &r.physical_table_reads));
                x.events
                    .extend_from_slice(window(&self.events_pool, &r.event_publishes));
            }
            for f in &input.own {
                x.add(&mut self.interner, f);
            }
            // ENG-1026: its parameters are not those of the routines that reach the dispatcher.
            for (_, mask) in &mut x.phys_writes {
                *mask |= not_through_parameter(*mask);
            }
            if let Some(shared) = self.configured.iter_mut().find(|s| s.bit == bit) {
                x.or_row(&shared.x);
                shared.x = x.folded();
            } else {
                self.configured.push(ConfiguredSet {
                    dispatcher: input.dispatcher,
                    bit,
                    x: x.folded(),
                });
            }
            for (id, row) in &mut self.rows {
                if input.reach.contains(id.as_str()) {
                    row.flags |= bit;
                }
            }
        }
    }

    /// ENG-762: `X` for `routine_id`: the union of the conditional sets of the dispatchers it
    /// reaches (`cond(r) = reachD(r) ? X \ code(r) : {}`, before the subtraction). One
    /// dispatcher's set is borrowed; two or more are folded together.
    fn conditional_x(&self, routine_id: &str) -> Option<std::borrow::Cow<'_, FoldedRow>> {
        use std::borrow::Cow;
        let mut sets = self.sets_reached(routine_id);
        let first = sets.next()?;
        let Some(second) = sets.next() else {
            return Some(Cow::Borrowed(first));
        };
        let mut x = Scratch::default();
        for s in [first, second].into_iter().chain(sets) {
            x.or_row(s);
        }
        Some(Cow::Owned(x.folded()))
    }

    /// The conditional sets of the dispatchers `routine_id` reaches.
    fn sets_reached(&self, routine_id: &str) -> impl Iterator<Item = &FoldedRow> {
        let bits = self.code_row(routine_id).flags & CONFIGURED_REACH;
        self.configured
            .iter()
            .filter(move |s| bits & s.bit != 0)
            .map(|s| &s.x)
    }
}

impl<'a> ArmsCone<'a> {
    /// ENG-762: whether `routine_id` reaches a configured dispatcher in `G'` (its conditional
    /// class may be non-empty).
    pub fn reaches_configured_dispatch(self, routine_id: &str) -> bool {
        self.store.code_row(routine_id).flags & CONFIGURED_REACH != 0
    }

    /// ENG-762: the configured dispatchers `routine_id` reaches in `G'`, by routine id.
    pub fn configured_dispatchers_of(self, routine_id: &str) -> Vec<&'a str> {
        let bits = self.store.code_row(routine_id).flags & CONFIGURED_REACH;
        self.store
            .configured
            .iter()
            .filter(|s| bits & s.bit != 0)
            .map(|s| s.dispatcher.as_str())
            .collect()
    }

    /// ENG-762: the presence bits ([`MAY_COMMIT`], [`TOUCHES_HTTP`], ...) `routine_id` may
    /// set only through a configured dispatch: `X`'s fact bits not in its code row. Never
    /// [`MAY_PENDING_INCONSISTENT`] (that reach is code-only on purpose).
    pub fn conditional_flags_of(self, routine_id: &str) -> u16 {
        self.x_flags(routine_id, XPart::OnlyX)
    }

    /// `X`'s fact bits for `routine_id` on one side of its code row ([`XPart`]).
    pub(crate) fn x_flags(self, routine_id: &str, part: XPart) -> u16 {
        let x = self
            .store
            .sets_reached(routine_id)
            .fold(0, |bits, x| bits | x.flags);
        let code = self.store.code_row(routine_id).flags;
        part.of_bits(u32::from(x & FACT_FLAGS), u32::from(code)) as u16
    }

    /// ENG-762 stage (e): the [`KIND_TYPES`] bits `routine_id` may set only through a
    /// configured dispatch: `X`'s kinds not in its code row (the subtraction is by effect
    /// type, the identity of a resource-less effect); or the other side ([`XPart`]). A write
    /// or read on a table not resolved is never subtracted: two of them need not touch the same
    /// table (a code one behind a field guard may be ruled out for the table asked about).
    pub(crate) fn x_kinds(self, routine_id: &str, part: XPart) -> u32 {
        let never = unresolved_write_bits() | UNRESOLVED_READS;
        let code = self.store.code_row(routine_id).kinds & !never;
        let x = self
            .store
            .sets_reached(routine_id)
            .fold(0, |bits, x| bits | x.kinds);
        part.of_bits(
            x & !(UNRESOLVED_PHYSICAL_WRITE | UNRESOLVED_OWN_WRITE),
            code,
        )
    }

    /// ENG-762: whether `routine_id` may write through a configured dispatch, whatever its code
    /// writes: a physical table, IsolatedStorage, or a table that is not known.
    pub(crate) fn may_write(self, routine_id: &str) -> bool {
        self.store.sets_reached(routine_id).any(|x| {
            !x.phys_writes.is_empty()
                || x.flags & (MAY_PENDING_STORE_WRITE | MAY_PENDING_UNRESOLVED_WRITE) != 0
        })
    }

    /// ENG-762: the PHYSICAL tables `routine_id` may write only through a configured dispatch,
    /// each with its conditional ops (d44's op order): the subtraction is at effect identity,
    /// op + table + temp class, never by table alone. A table the code writes physically by
    /// one op keeps the other ops conditional; a code write that is known temporary hides no
    /// physical conditional write, nor does one made only through a parameter (ENG-1026: its record is
    /// the caller's, the arm's is stored); an insert of any kind covers both insert kinds.
    pub fn conditional_physical_writes_of(
        self,
        routine_id: &str,
    ) -> BTreeMap<String, Vec<&'static str>> {
        self.x_physical_writes(routine_id, XPart::OnlyX)
    }

    /// `X`'s physical writes for `routine_id` on one side of its code row ([`XPart`]).
    pub(crate) fn x_physical_writes(
        self,
        routine_id: &str,
        part: XPart,
    ) -> BTreeMap<String, Vec<&'static str>> {
        let store = self.store;
        let Some(x) = store.conditional_x(routine_id) else {
            return BTreeMap::new();
        };
        let code = window(
            &store.phys_writes_pool,
            &store.code_row(routine_id).physical_table_writes,
        );
        const INSERTS: u16 = OP_INSERT | OP_INSERT_FRESH;
        x.phys_writes
            .iter()
            .filter_map(|&(id, mask)| {
                let mut code_mask = code
                    .binary_search_by_key(&id, |&(c, _)| c)
                    .map_or(0, |i| (code[i].1 & NOT_THROUGH_PARAMETER) >> OWN_SHIFT);
                if code_mask & INSERTS != 0 {
                    code_mask |= INSERTS;
                }
                let left = match part {
                    XPart::OnlyX => mask & !code_mask,
                    XPart::AlsoCode => mask & code_mask,
                } & !NOT_THROUGH_PARAMETER;
                (left != 0).then(|| (store.interner.resolve(id).to_string(), decode_op_mask(left)))
            })
            .collect()
    }

    /// ENG-762: the PHYSICAL tables `routine_id` may read only through a configured dispatch
    /// (`X`'s physical reads not in its code row, or there only through a parameter), sorted.
    pub fn conditional_physical_reads_of(self, routine_id: &str) -> Vec<String> {
        self.x_physical_reads(routine_id, XPart::OnlyX)
    }

    /// `X`'s physical reads for `routine_id` on one side of its code row ([`XPart`]).
    pub(crate) fn x_physical_reads(self, routine_id: &str, part: XPart) -> Vec<String> {
        let store = self.store;
        let Some(x) = store.conditional_x(routine_id) else {
            return Vec::new();
        };
        let code = window(
            &store.phys_reads_pool,
            &store.code_row(routine_id).physical_table_reads,
        );
        let through = store.through.get(routine_id);
        let handed = |id: &ResId| through.is_some_and(|t| t.read_only.contains(id));
        let left: Vec<ResId> = x
            .phys_reads
            .iter()
            .copied()
            .filter(|id| part.keeps(code.binary_search(id).is_ok() && !handed(id)))
            .collect();
        store.resolve_sorted(&left)
    }

    /// ENG-762: the events `routine_id` may publish only through a configured dispatch,
    /// sorted.
    pub fn conditional_events_of(self, routine_id: &str) -> Vec<String> {
        self.x_events(routine_id, XPart::OnlyX)
    }

    /// `X`'s published events for `routine_id` on one side of its code row ([`XPart`]).
    pub(crate) fn x_events(self, routine_id: &str, part: XPart) -> Vec<String> {
        let store = self.store;
        let Some(x) = store.conditional_x(routine_id) else {
            return Vec::new();
        };
        let code = window(
            &store.events_pool,
            &store.code_row(routine_id).event_publishes,
        );
        let left: Vec<ResId> = x
            .events
            .iter()
            .copied()
            .filter(|id| part.keeps(code.binary_search(id).is_ok()))
            .collect();
        store.resolve_sorted(&left)
    }
}

impl<'a> CodeAndArms<'a> {
    /// ENG-762: what `routine_id` may do by code OR through a configured dispatch (its code
    /// row and `X`), for a reader that needs a table NOT to be touched ("does not write", "no
    /// other writer"; the rule: [`ConeDerivedStore::code_only`]). ENG-1026: `buffers` are the tables
    /// its code writes, and reads, only in buffers of its callers. Its code's are left out, never an
    /// arm's.
    pub(crate) fn union_of(
        self,
        routine_id: &str,
        (written, read): (&BTreeSet<String>, &BTreeSet<String>),
    ) -> WithArms {
        let store = self.code.store;
        let code = window(
            &store.phys_writes_pool,
            &store.code_row(routine_id).physical_table_writes,
        );
        let named = |&(id, mask): &(ResId, u16)| (store.interner.resolve(id).to_string(), mask);
        let x = store.conditional_x(routine_id);
        let in_arms = x.iter().flat_map(|x| x.phys_writes.iter()).map(named);
        let mut masks: BTreeMap<String, u16> = BTreeMap::new();
        let by_code = code.iter().map(named).filter(|(t, _)| !written.contains(t));
        for (table, mask) in by_code.chain(in_arms) {
            *masks.entry(table).or_default() |= mask;
        }
        let mut physical_reads: BTreeSet<String> =
            (self.code.physical_table_reads_of(routine_id).into_iter())
                .filter(|t| !read.contains(t))
                .collect();
        physical_reads.extend(self.arms.conditional_physical_reads_of(routine_id));
        WithArms {
            physical_writes: masks
                .into_iter()
                .map(|(t, mask)| (t, only_fresh_inserts(mask)))
                .collect(),
            physical_reads,
        }
    }
}

impl<'a> CodeCone<'a> {
    /// ENG-1026: what `routine_id`'s code does only to records its caller hands over; `None`: it uses
    /// no such record.
    pub(crate) fn only_through_parameters(self, routine_id: &str) -> Option<OnlyThrough<'a>> {
        let store = self.store;
        let through = store.through.get(routine_id)?;
        let row = store.code_row(routine_id);
        let writes: Vec<ResId> = self.written_only_through_parameters(routine_id).collect();
        // Two writes that name no table are one bit, so an arm's keeps the code's.
        let in_an_arm =
            (store.sets_reached(routine_id)).any(|x| x.flags & MAY_PENDING_UNRESOLVED_WRITE != 0);
        Some(OnlyThrough {
            writes: store.resolve_sorted(&writes).into_iter().collect(),
            reads: (store.resolve_sorted(&through.read_only).into_iter()).collect(),
            unnamed_write: !in_an_arm
                && row.flags & MAY_PENDING_UNRESOLVED_WRITE != 0
                && row.kinds & UNRESOLVED_OWN_WRITE == 0,
            written: &through.writes,
            read: &through.reads,
        })
    }

    /// This routine's presence flags.
    pub fn flags_of(self, routine_id: &str) -> u16 {
        self.store.code_row(routine_id).flags
    }

    /// Any reachable `resource_kind == "table"` fact (the Yes arm of
    /// `touches_db_of`).
    pub fn touches_table(self, routine_id: &str) -> bool {
        self.flags_of(routine_id) & TOUCHES_TABLE != 0
    }

    /// ⟨issue 100⟩ Any reachable fact passing [`fact_sets_physical_table_bit`]
    /// (the Yes arm of `touches_physical_table_of`) — d2's pruning bit.
    pub fn touches_physical_table(self, routine_id: &str) -> bool {
        self.flags_of(routine_id) & TOUCHES_PHYSICAL_TABLE != 0
    }

    /// Any reachable `commit` on `transaction` (the Yes arm of `may_commit`).
    pub fn may_commit_flag(self, routine_id: &str) -> bool {
        self.flags_of(routine_id) & MAY_COMMIT != 0
    }

    /// [`Self::may_commit_flag`], or a checked run's own commit ([`RUN_COMMITS`]).
    pub fn may_commit_any(self, routine_id: &str) -> bool {
        self.may_commit_flag(routine_id) || self.store.code_row(routine_id).kinds & RUN_COMMITS != 0
    }

    /// Any reachable http/file fact — d48's `routine_touches_external_io`.
    pub fn touches_io(self, routine_id: &str) -> bool {
        self.flags_of(routine_id) & (TOUCHES_HTTP | TOUCHES_FILE) != 0
    }

    /// Sorted + deduped written TableIds, temp-INCLUSIVE (`writes_tables_of`).
    pub fn writes_tables_of(self, routine_id: &str) -> Vec<String> {
        self.store.resolve_sorted(window(
            &self.store.writes_all_pool,
            &self.store.code_row(routine_id).table_writes_all,
        ))
    }

    /// `writes_tables_of(routine_id).len()` without resolving or allocating a
    /// single `String` — the window is already sorted-and-deduped by
    /// `freeze_ids`, so its length IS the distinct-table count.
    /// ⟨C1 Task 2 fix M2⟩ For callers that only need the count.
    ///
    /// ⟨issue 23⟩ NO production caller remains: d50 was the last one and now
    /// reads `writes_physical_tables_count_of`, like d8. The invariant that
    /// replaced it — GATES read the PHYSICAL count (`d8.rs:41`, `d50.rs:82`),
    /// WITNESS sets read the INCLUSIVE one (`d2.rs:425`, and `transaction_spans`
    /// :160, which backs d50's `affectedTables`).
    pub fn writes_tables_count_of(self, routine_id: &str) -> usize {
        let r = &self.store.code_row(routine_id).table_writes_all;
        (r.end - r.start) as usize
    }

    /// Sorted + deduped PHYSICAL (non-known-temp) written TableIds
    /// (`writes_physical_tables_of`).
    pub fn writes_physical_tables_of(self, routine_id: &str) -> Vec<String> {
        let ids = window(
            &self.store.phys_writes_pool,
            &self.store.code_row(routine_id).physical_table_writes,
        );
        let mut out: Vec<String> = ids
            .iter()
            .map(|(id, _)| self.store.interner.resolve(*id).to_string())
            .collect();
        out.sort();
        out
    }

    /// `writes_physical_tables_of(routine_id).len()` without resolving or
    /// allocating a single `String` — the window is already sorted-and-deduped
    /// (`freeze_masked` merges masks for equal ids), so its length IS the
    /// distinct-table count. ⟨C1 Task 2 fix M2⟩ For callers (d8) that only
    /// need the count.
    pub fn writes_physical_tables_count_of(self, routine_id: &str) -> usize {
        let r = &self.store.code_row(routine_id).physical_table_writes;
        (r.end - r.start) as usize
    }

    /// Sorted + deduped PHYSICAL (non-known-temp) READ TableIds — d44's read set.
    pub fn physical_table_reads_of(self, routine_id: &str) -> Vec<String> {
        self.store.resolve_sorted(window(
            &self.store.phys_reads_pool,
            &self.store.code_row(routine_id).physical_table_reads,
        ))
    }

    /// Sorted + deduped published EventIds (`publishes_events_of`).
    pub fn publishes_events_of(self, routine_id: &str) -> Vec<String> {
        self.store.resolve_sorted(window(
            &self.store.events_pool,
            &self.store.code_row(routine_id).event_publishes,
        ))
    }

    /// The routine's written-TableId window as interned ids, BORROWED — the
    /// allocation-free half of [`Self::writes_tables_of`].
    ///
    /// The window is sorted and deduped BY ID (`freeze_ids`), which is NOT the
    /// order of the resolved strings, so a caller that needs string order must
    /// resolve and sort. A caller that unions MANY routines' windows should union
    /// the ids (see [`ResBitset`]) and resolve once — that is what this accessor
    /// exists for: `transaction_spans` was allocating 261,772,789 `String`s per BC
    /// Base App run through the `String` variant, one fresh `Vec<String>` per
    /// visited routine, every element of which went straight into a
    /// `BTreeSet<String>` and was dropped.
    pub fn writes_table_ids_of(self, routine_id: &str) -> &'a [ResId] {
        window(
            &self.store.writes_all_pool,
            &self.store.code_row(routine_id).table_writes_all,
        )
    }

    /// The routine's PHYSICAL written-TableId window as interned ids (the ids of
    /// [`Self::writes_physical_tables_of`], same interner as
    /// [`Self::writes_table_ids_of`]). For span-level physical unions.
    pub fn physical_write_ids_of(self, routine_id: &str) -> impl Iterator<Item = ResId> + use<'a> {
        window(
            &self.store.phys_writes_pool,
            &self.store.code_row(routine_id).physical_table_writes,
        )
        .iter()
        .map(|(id, _)| *id)
    }

    /// ENG-1026: those of [`Self::physical_write_ids_of`] that every write reaches through a
    /// parameter: whether one is physical depends on the record the routine's caller hands over.
    pub(crate) fn written_only_through_parameters(
        self,
        routine_id: &str,
    ) -> impl Iterator<Item = ResId> + use<'a> {
        window(
            &self.store.phys_writes_pool,
            &self.store.code_row(routine_id).physical_table_writes,
        )
        .iter()
        .filter(|(_, mask)| mask & NOT_THROUGH_PARAMETER == 0)
        .map(|(id, _)| *id)
    }

    /// ENG-1026: the parameters some write of the cone goes through, by index.
    pub(crate) fn written_parameters(self, routine_id: &str) -> &'a [u32] {
        let through = self.store.through.get(routine_id);
        through.map_or(&[], |t| &t.writes)
    }

    /// The row's [`ThroughParams`], for the same oracle.
    #[cfg(test)]
    pub(crate) fn through_of(self, routine_id: &str) -> (Vec<u32>, Vec<u32>, Vec<String>) {
        let t = self.store.through.get(routine_id);
        let t = t.map(|t| (**t).clone()).unwrap_or_default();
        let tables = self.store.resolve_sorted(&t.read_only);
        (t.writes.to_vec(), t.reads.to_vec(), tables)
    }

    /// [`Self::written_only_through_parameters`], named.
    #[cfg(test)]
    pub(crate) fn written_only_through_of(self, routine_id: &str) -> Vec<String> {
        let ids: Vec<ResId> = self.written_only_through_parameters(routine_id).collect();
        self.store.resolve_sorted(&ids)
    }

    /// The row's kind bits, for the oracle that compares two folds.
    #[cfg(test)]
    pub(crate) fn kinds_of(self, routine_id: &str) -> u32 {
        self.store.code_row(routine_id).kinds
    }

    /// ENG-949: what `routine_id` may write with no table to name, and whether it surely is such
    /// a write (`false`: its record may be temporary).
    pub(crate) fn unnamed_write_of(self, routine_id: &str) -> Option<(&'static str, bool)> {
        let row = self.store.code_row(routine_id);
        if row.flags & MAY_PENDING_STORE_WRITE != 0 {
            Some(("IsolatedStorage", true))
        } else {
            (row.flags & MAY_PENDING_UNRESOLVED_WRITE != 0).then_some((
                "a table that is not known",
                row.kinds & UNRESOLVED_PHYSICAL_WRITE != 0,
            ))
        }
    }

    /// The routine's published-EventId window as interned ids, BORROWED. Same
    /// contract as [`Self::writes_table_ids_of`].
    pub fn event_ids_of(self, routine_id: &str) -> &'a [ResId] {
        window(
            &self.store.events_pool,
            &self.store.code_row(routine_id).event_publishes,
        )
    }

    /// PHYSICAL written TableId → its op set, in d44's `BTreeSet<&str>` order
    /// (`delete, insert, modify, rename`) — d44's per-table op-union.
    pub fn physical_table_write_ops_of(
        self,
        routine_id: &str,
    ) -> BTreeMap<String, Vec<&'static str>> {
        let ids = window(
            &self.store.phys_writes_pool,
            &self.store.code_row(routine_id).physical_table_writes,
        );
        ids.iter()
            .map(|(id, mask)| {
                (
                    self.store.interner.resolve(*id).to_string(),
                    decode_op_mask(*mask),
                )
            })
            .collect()
    }

    /// Whether `table` is in [`Self::physical_table_reads_of`].
    pub(crate) fn reads_physical_table(self, routine_id: &str, table: &str) -> bool {
        self.store.interner.get(table).is_some_and(|t| {
            window(
                &self.store.phys_reads_pool,
                &self.store.code_row(routine_id).physical_table_reads,
            )
            .contains(&t)
        })
    }

    /// Whether `table` is in [`Self::physical_table_write_ops_of`].
    pub(crate) fn writes_physical_table(self, routine_id: &str, table: &str) -> bool {
        self.store
            .interner
            .get(table)
            .is_some_and(|t| self.physical_write_ids_of(routine_id).any(|w| w == t))
    }

    /// ENG-464: the PHYSICAL tables `routine_id`'s cone writes ONLY by fresh-key inserts
    /// ([`OP_INSERT_FRESH`]): each insert makes its own new row, so two of them never collide.
    /// d44 skips a write/write group made only of such writers; a reader or any other write
    /// still pairs with them.
    pub fn fresh_key_insert_only_tables_of(self, routine_id: &str) -> BTreeSet<String> {
        window(
            &self.store.phys_writes_pool,
            &self.store.code_row(routine_id).physical_table_writes,
        )
        .iter()
        .filter(|(_, mask)| only_fresh_inserts(*mask))
        .map(|(id, _)| self.store.interner.resolve(*id).to_string())
        .collect()
    }
}

impl ConeDerivedStore {
    /// Resolve one interned resource id — for callers that union borrowed id
    /// windows and materialize the result themselves.
    pub fn resolve_res(&self, id: ResId) -> &str {
        self.interner.resolve(id)
    }

    /// Number of distinct interned resource ids — the width a [`ResBitset`] needs
    /// in order to hold any set this store can produce.
    pub fn res_universe_len(&self) -> usize {
        self.interner.len()
    }

    /// Resolve a pooled id run to sorted `String`s. The run is already deduped by
    /// [`ResId`] and interning is injective, so the resolved strings are distinct
    /// — identical to the raw helpers' `BTreeSet<String>` collect.
    fn resolve_sorted(&self, ids: &[ResId]) -> Vec<String> {
        let mut out: Vec<String> = ids
            .iter()
            .map(|id| self.interner.resolve(*id).to_string())
            .collect();
        out.sort();
        out
    }

    /// ⟨C1 census⟩ Pool/row sizes for the `ALSEM_RETAINED_CENSUS` diagnostic (see
    /// `cone_census.rs`'s module doc for the accounting convention). Every
    /// pool here stores plain `ResId`/`(ResId, u16)` values — no owned strings
    /// — so its `_bytes` fields are pure backing-buffer footprint
    /// (`len() * size_of::<T>()`); the interner is the ONLY owner of the
    /// actual id text, reported separately via [`ResInterner::census_heap_bytes`].
    pub fn census(&self) -> ConeDerivedCensus {
        ConeDerivedCensus {
            rows: self.rows.len(),
            rows_key_heap_bytes: self.rows.keys().map(|k| k.len() as u64).sum(),
            rows_struct_bytes: (self.rows.len() * size_of::<ConeDerivedRow>()) as u64,
            interner_strings: self.interner.len(),
            interner_heap_bytes: self.interner.census_heap_bytes(),
            writes_all_len: self.writes_all_pool.len(),
            writes_all_bytes: (self.writes_all_pool.len() * size_of::<ResId>()) as u64,
            phys_writes_len: self.phys_writes_pool.len(),
            phys_writes_bytes: (self.phys_writes_pool.len() * size_of::<(ResId, u16)>()) as u64,
            phys_reads_len: self.phys_reads_pool.len(),
            phys_reads_bytes: (self.phys_reads_pool.len() * size_of::<ResId>()) as u64,
            events_len: self.events_pool.len(),
            events_bytes: (self.events_pool.len() * size_of::<ResId>()) as u64,
        }
    }
}

/// ⟨C1 census⟩ Byte/row accounting for [`ConeDerivedStore::census`] — the
/// `ALSEM_RETAINED_CENSUS` diagnostic only, not used by any production query.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConeDerivedCensus {
    pub rows: usize,
    /// Heap bytes of the `rows` HashMap's owned `String` keys (routine ids).
    pub rows_key_heap_bytes: u64,
    /// `rows.len() * size_of::<ConeDerivedRow>()` — the rows table's own
    /// backing-buffer footprint (the routine-id keys' heap bytes are counted
    /// separately above).
    pub rows_struct_bytes: u64,
    pub interner_strings: usize,
    pub interner_heap_bytes: u64,
    pub writes_all_len: usize,
    pub writes_all_bytes: u64,
    pub phys_writes_len: usize,
    pub phys_writes_bytes: u64,
    pub phys_reads_len: usize,
    pub phys_reads_bytes: u64,
    pub events_len: usize,
    pub events_bytes: u64,
}

// ---------------------------------------------------------------------------
// The fold.
// ---------------------------------------------------------------------------

/// Folds reachable facts into per-routine [`ConeDerivedRow`]s. One builder per
/// cone composition; the scratch buffers are reused across routines so a
/// 100k-routine walk allocates the four pools and nothing else.
///
/// Protocol per routine: [`begin_routine`](Self::begin_routine) →
/// [`fold_fact`](Self::fold_fact)* → [`finish_routine`](Self::finish_routine).
#[derive(Debug, Default)]
pub struct ConeDerivedBuilder {
    store: ConeDerivedStore,
    /// The routine in progress.
    cur: Scratch,
    /// A [`FoldedRow`] in progress (#160 step 7b §4.2), so a row can be built
    /// while a routine is in progress.
    set: Scratch,
}

/// How the fold turns a resource id into a [`ResId`]: the serial walk interns
/// (`ResInterner`), the parallel walk looks up in an interner filled before
/// the walk ([`Lookup`]).
pub(crate) trait Intern {
    fn res_id(&mut self, s: &str) -> ResId;
}

impl Intern for ResInterner {
    fn res_id(&mut self, s: &str) -> ResId {
        self.intern(s)
    }
}

/// A read-only interner filled before the walk (TLS-29): every resource id
/// the walk folds is there, so a miss is an invariant break.
#[derive(Clone, Copy)]
pub(crate) struct Lookup<'i>(pub(crate) &'i ResInterner);

impl Intern for Lookup<'_> {
    fn res_id(&mut self, s: &str) -> ResId {
        self.0
            .get(s)
            .unwrap_or_else(|| panic!("cone walk: resource id {s:?} was not pre-interned"))
    }
}

/// What a cone walk folds into, the serial builder or a parallel task's
/// [`RowFolder`]: the three operations the per-member derived half uses.
pub(crate) trait DerivedFold {
    fn fold_fact(&mut self, f: &CapabilityFact);
    fn fold_set<'f>(&mut self, facts: impl IntoIterator<Item = &'f CapabilityFact>) -> FoldedRow;
    fn fold_row(&mut self, row: &FoldedRow);
}

/// Unfrozen fold output: presence flags plus the four id buffers.
#[derive(Debug, Default)]
struct Scratch {
    flags: u16,
    kinds: u32,
    writes_all: Vec<ResId>,
    phys_writes: Vec<(ResId, u16)>,
    /// The reads on no record of a caller; the others are in `param_reads` until the freeze.
    phys_reads: Vec<ResId>,
    events: Vec<ResId>,
    param_writes: Vec<u32>,
    param_reads: Vec<(ResId, u32)>,
}

impl Scratch {
    /// Ends the fold of the reads: they are all in `phys_reads` after it.
    fn take_through(&mut self) -> Option<Box<ThroughParams>> {
        if self.param_writes.is_empty() && self.param_reads.is_empty() {
            return None;
        }
        normalize_ids(&mut self.phys_reads);
        self.param_writes.sort_unstable();
        self.param_writes.dedup();
        let mut reads: Vec<u32> = self.param_reads.iter().map(|&(_, i)| i).collect();
        reads.sort_unstable();
        reads.dedup();
        let mut read_only: Vec<ResId> = self.param_reads.drain(..).map(|(id, _)| id).collect();
        read_only.retain(|id| self.phys_reads.binary_search(id).is_err());
        normalize_ids(&mut read_only);
        self.phys_reads.extend_from_slice(&read_only);
        Some(Box::new(ThroughParams {
            writes: self.param_writes.as_slice().into(),
            reads: reads.into(),
            read_only: read_only.into(),
        }))
    }

    fn clear(&mut self) {
        self.param_writes.clear();
        self.param_reads.clear();
        self.flags = 0;
        self.kinds = 0;
        self.writes_all.clear();
        self.phys_writes.clear();
        self.phys_reads.clear();
        self.events.clear();
    }

    /// What ONE fact contributes: the one classifier behind
    /// [`ConeDerivedBuilder::fold_fact`] and [`ConeDerivedBuilder::fold_set`]
    /// (and [`RowFolder`]'s, which looks ids up instead of interning).
    fn add(&mut self, interner: &mut impl Intern, f: &CapabilityFact) {
        // The fold's domain condition (#160 step 7b spec, Words): the key
        // writes `None` and `Some("")` alike, but this fold tells them apart,
        // so F would not be a function of the key. Checked on every fold.
        debug_assert!(
            f.resource_id.as_deref() != Some(""),
            "fold: a fact with resource_id Some(\"\")"
        );
        match f.resource_kind {
            "table" => {
                self.flags |= TOUCHES_TABLE;
                let is_temp = fact_is_known_temp(f);
                let writes = write_op_bit(f.op).is_some();
                let param = super::capability_cone::fact_pd_index(f)
                    .filter(|_| !(writes && f.resource_id.as_deref() == Some(&*RECORD_LINK)));
                if writes {
                    self.param_writes.extend(param);
                }
                // Before the unresolved-id return, like TOUCHES_TABLE.
                if physical_table_bit(is_temp, f.op) {
                    self.flags |= TOUCHES_PHYSICAL_TABLE;
                }
                // ENG-24: the pending-write rule's cases with no physical
                // table to name.
                if op_may_leave_write_pending(f.op, is_temp) {
                    if f.op == "lock" {
                        self.flags |= MAY_PENDING_LOCK;
                    } else if f.resource_id.is_none() {
                        self.flags |= MAY_PENDING_UNRESOLVED_WRITE;
                        if param.is_none() {
                            self.kinds |= UNRESOLVED_OWN_WRITE;
                        }
                    }
                }
                let Some(rid) = f.resource_id.as_deref() else {
                    // A write (a `rename` included) or a read; a lock has no bit.
                    if !is_temp {
                        self.kinds |= if f.op == "read" {
                            UNRESOLVED_READS
                        } else {
                            kind_bit(f)
                        };
                    }
                    if write_op_bit(f.op).is_some() && fact_is_known_physical(f) {
                        self.kinds |= UNRESOLVED_PHYSICAL_WRITE;
                    }
                    return;
                };
                if let Some(bit) = write_op_bit(f.op) {
                    let id = interner.res_id(rid);
                    self.writes_all.push(id);
                    if !is_temp {
                        let bit = if super::capability_cone::fact_inserts_fresh_platform_key(f) {
                            OP_INSERT_FRESH
                        } else {
                            bit
                        };
                        let own = match param {
                            Some(_) => 0,
                            None => not_through_parameter(bit),
                        };
                        self.phys_writes.push((id, bit | own));
                    }
                } else if f.op == "read" && !is_temp {
                    let id = interner.res_id(rid);
                    match param {
                        Some(i) => self.param_reads.push((id, i)),
                        None => self.phys_reads.push(id),
                    }
                }
            }
            "transaction" => {
                // ENG-09: a checked run's own commit is left out of `MAY_COMMIT`. Its readers
                // (d34, d35) ask about a `Commit()` that commits the caller's
                // work, which the run's commit never does (engine limits L28).
                if f.op == "commit" {
                    if f.resource_id.as_deref() == Some(super::capability_cone::RUN_COMMIT) {
                        self.kinds |= RUN_COMMITS;
                    } else {
                        self.flags |= MAY_COMMIT;
                    }
                }
            }
            "isolated-storage" => {
                if store_op_may_leave_write_pending(f.op) {
                    self.flags |= MAY_PENDING_STORE_WRITE;
                }
                self.kinds |= kind_bit(f);
            }
            "event" => {
                if f.op == "publish"
                    && let Some(rid) = f.resource_id.as_deref()
                {
                    let id = interner.res_id(rid);
                    self.events.push(id);
                }
            }
            // ⟨C1 Task 2 fix I1⟩ Routed through `io_kind_bit` — the ONE
            // definition of "is this IO" — instead of hardcoding `"http"` /
            // `"file"` arms here, so a future IO kind added there is
            // automatically visible to the fold too.
            kind => {
                if let Some(bit) = io_kind_bit(kind) {
                    self.flags |= bit;
                }
                // ENG-762: UI, error, background, telemetry (no table, commit or event).
                self.kinds |= kind_bit(f);
            }
        }
    }
}

impl Scratch {
    /// This scratch frozen into a [`FoldedRow`] (sorted, deduped, masks
    /// OR-merged).
    fn folded(&mut self) -> FoldedRow {
        let through = self.take_through();
        let ids = |scratch: &mut Vec<ResId>| {
            normalize_ids(scratch);
            Box::<[ResId]>::from(scratch.as_slice())
        };
        normalize_masked(&mut self.phys_writes);
        FoldedRow {
            flags: self.flags,
            kinds: self.kinds,
            writes_all: ids(&mut self.writes_all),
            phys_writes: Box::from(self.phys_writes.as_slice()),
            phys_reads: ids(&mut self.phys_reads),
            events: ids(&mut self.events),
            through,
        }
    }

    /// OR `row` into this scratch, but not its [`ThroughParams`]: the parameters are another
    /// routine's (a shared set's row has none).
    fn or_row(&mut self, row: &FoldedRow) {
        self.flags |= row.flags;
        self.kinds |= row.kinds;
        self.writes_all.extend_from_slice(&row.writes_all);
        self.phys_writes.extend_from_slice(&row.phys_writes);
        self.phys_reads.extend_from_slice(&row.phys_reads);
        self.events.extend_from_slice(&row.events);
    }
}

/// A parallel cone task's fold (TLS-29): [`ConeDerivedBuilder`]'s protocol
/// over its own two scratches, looking ids up in the pre-filled interner, and
/// freezing each routine into a [`FoldedRow`] the walk's merge appends to the
/// pools ([`ConeDerivedStore::push_row`]) in SCC order.
pub(crate) struct RowFolder<'i> {
    interner: Lookup<'i>,
    cur: Scratch,
    set: Scratch,
}

impl<'i> RowFolder<'i> {
    pub(crate) fn new(interner: &'i ResInterner) -> RowFolder<'i> {
        RowFolder {
            interner: Lookup(interner),
            cur: Scratch::default(),
            set: Scratch::default(),
        }
    }

    pub(crate) fn begin_routine(&mut self) {
        self.cur.clear();
    }

    /// The routine in progress, frozen.
    pub(crate) fn finish_routine(&mut self) -> FoldedRow {
        self.cur.folded()
    }
}

impl DerivedFold for RowFolder<'_> {
    fn fold_fact(&mut self, f: &CapabilityFact) {
        self.cur.add(&mut self.interner, f);
    }

    fn fold_set<'f>(&mut self, facts: impl IntoIterator<Item = &'f CapabilityFact>) -> FoldedRow {
        self.set.clear();
        for f in facts {
            self.set.add(&mut self.interner, f);
        }
        self.set.folded()
    }

    fn fold_row(&mut self, row: &FoldedRow) {
        self.cur.or_row(row);
    }
}

impl DerivedFold for ConeDerivedBuilder {
    fn fold_fact(&mut self, f: &CapabilityFact) {
        ConeDerivedBuilder::fold_fact(self, f);
    }

    fn fold_set<'f>(&mut self, facts: impl IntoIterator<Item = &'f CapabilityFact>) -> FoldedRow {
        ConeDerivedBuilder::fold_set(self, facts)
    }

    fn fold_row(&mut self, row: &FoldedRow) {
        ConeDerivedBuilder::fold_row(self, row);
    }
}

/// F of a set of facts, frozen (sorted, deduped, masks OR-merged) by
/// [`ConeDerivedBuilder::fold_set`] (#160 step 7b §4.2). Its ids are that
/// builder's `ResId`s; meaningless with any other builder.
#[derive(Debug, Clone)]
pub(crate) struct FoldedRow {
    flags: u16,
    kinds: u32,
    writes_all: Box<[ResId]>,
    phys_writes: Box<[(ResId, u16)]>,
    phys_reads: Box<[ResId]>,
    events: Box<[ResId]>,
    through: Option<Box<ThroughParams>>,
}

impl ConeDerivedBuilder {
    /// A builder whose interner continues `old`'s (context-server design
    /// §6.10, stage 5): every id of `old` names the same resource here, so
    /// [`ConeDerivedBuilder::copy_row`] carries a row's ids over unchanged (into a window
    /// shared with equal content, ENG-122). New
    /// resources get new ids; interning order is irrelevant to every output
    /// ([`ResInterner`]).
    pub(crate) fn continuing(old: &ConeDerivedStore) -> Self {
        ConeDerivedBuilder {
            store: ConeDerivedStore {
                interner: old.interner.clone(),
                ..ConeDerivedStore::default()
            },
            ..ConeDerivedBuilder::default()
        }
    }

    /// Copy `routine_id`'s row from `old` (this builder was made
    /// [`ConeDerivedBuilder::continuing`] `old`): a resident fold's routine
    /// whose inputs did not change. `false` when `old` has no row for it.
    pub(crate) fn copy_row(&mut self, old: &ConeDerivedStore, routine_id: &str) -> bool {
        debug_assert!(
            self.store.interner.len() >= old.interner.len(),
            "copy_row from a store this builder does not continue"
        );
        let Some(r) = old.rows.get(routine_id) else {
            return false;
        };
        let s = &mut self.store;
        if let Some(t) = old.through.get(routine_id) {
            s.through.insert(routine_id.to_string(), t.clone());
        }
        let table_writes_all = append(
            &mut s.writes_all_pool,
            window(&old.writes_all_pool, &r.table_writes_all),
        );
        let physical_table_reads = append(
            &mut s.phys_reads_pool,
            window(&old.phys_reads_pool, &r.physical_table_reads),
        );
        let event_publishes = append(
            &mut s.events_pool,
            window(&old.events_pool, &r.event_publishes),
        );
        let physical_table_writes = append(
            &mut s.phys_writes_pool,
            window(&old.phys_writes_pool, &r.physical_table_writes),
        );
        s.rows.insert(
            routine_id.to_string(),
            ConeDerivedRow {
                flags: r.flags,
                kinds: r.kinds,
                table_writes_all,
                physical_table_writes,
                physical_table_reads,
                event_publishes,
            },
        );
        true
    }

    /// Start a fresh routine (clears the scratch buffers, keeping their capacity).
    pub fn begin_routine(&mut self) {
        self.cur.clear();
    }

    /// Fold ONE reachable fact into the routine in progress. Reads only fields
    /// `retag` does not rewrite (`op` / `resource_kind` / `resource_id` /
    /// `extra`), so a pre-retag representative folds identically to its retagged
    /// clone. Idempotent per distinct `(kind, op, resource_id, temp)` — folding a
    /// fact twice is a no-op after the freeze dedup.
    pub fn fold_fact(&mut self, f: &CapabilityFact) {
        self.cur.add(&mut self.store.interner, f);
    }

    /// F of `facts`, frozen into a [`FoldedRow`] (#160 step 7b §4.2). Uses the
    /// second scratch, so the routine in progress is untouched.
    pub(crate) fn fold_set<'f>(
        &mut self,
        facts: impl IntoIterator<Item = &'f CapabilityFact>,
    ) -> FoldedRow {
        self.set.clear();
        for f in facts {
            self.set.add(&mut self.store.interner, f);
        }
        self.set.folded()
    }

    /// OR a [`FoldedRow`] of this builder into the routine in progress.
    pub(crate) fn fold_row(&mut self, row: &FoldedRow) {
        self.cur.or_row(row);
    }

    /// Freeze the routine in progress into the pools and record its row.
    pub fn finish_routine(&mut self, routine_id: &str) {
        let c = &mut self.cur;
        let s = &mut self.store;
        if let Some(t) = c.take_through() {
            s.through.insert(routine_id.to_string(), t);
        }
        normalize_ids(&mut c.writes_all);
        normalize_masked(&mut c.phys_writes);
        normalize_ids(&mut c.phys_reads);
        normalize_ids(&mut c.events);
        let table_writes_all = append(&mut s.writes_all_pool, &c.writes_all);
        let physical_table_writes = append(&mut s.phys_writes_pool, &c.phys_writes);
        let physical_table_reads = append(&mut s.phys_reads_pool, &c.phys_reads);
        let event_publishes = append(&mut s.events_pool, &c.events);
        self.store.rows.insert(
            routine_id.to_string(),
            ConeDerivedRow {
                flags: c.flags,
                kinds: c.kinds,
                table_writes_all,
                physical_table_writes,
                physical_table_reads,
                event_publishes,
            },
        );
    }

    /// Fold ONE routine's complete reachable sequence in a single call
    /// (begin → fold each → finish).
    ///
    /// The production cone does NOT use this: its inherited half folds
    /// key-deduped representatives, not a flat reachable list (see the module
    /// docs' dedup-asymmetry note). It exists for callers that already hold the
    /// literal reachable sequence — hand-built fixture summaries, whose inherited
    /// facts ARE the input rather than a cone output — and for the T7'/T8'
    /// oracle (#160 step 7b), which folds each routine's streamed raw Vec (a
    /// `derived: false, raw: WitnessScope::All` composition)
    /// plus its raw direct facts (`capability_cone::raw_fold_hook`).
    ///
    /// ⟨fix M3⟩ `#[cfg(test)]` + `pub(crate)` keep that a STRUCTURAL guarantee
    /// rather than just a doc warning. ⟨issue 33⟩ Its original justification —
    /// that folding a flat reachable list in the production cone would reproduce
    /// the R3 dedup hazard — no longer holds: with the temp class in
    /// `inherited_fact_key` the fold is dedup-invariant, so raw and deduped
    /// inputs now agree. The confinement stays as a cost and clarity boundary
    /// (the production path must not pay for a flat reachable list), not as a
    /// correctness guard. Every caller (`l5::test_support::cone_store_of`, the
    /// capability cone's test oracle) is itself `#[cfg(test)]`-only.
    #[cfg(test)]
    pub(crate) fn fold_routine<'f>(
        &mut self,
        routine_id: &str,
        reachable: impl IntoIterator<Item = &'f CapabilityFact>,
    ) {
        self.begin_routine();
        for f in reachable {
            self.fold_fact(f);
        }
        self.finish_routine(routine_id);
    }

    /// Consume the builder, yielding the frozen store: each pool rebuilt with every distinct
    /// window once, at exact size (ENG-122, [`compact_pool`]).
    pub fn finish(self) -> ConeDerivedStore {
        let mut s = self.store;
        let rows = &mut s.rows;
        compact_pool(
            &mut s.writes_all_pool,
            rows.values_mut().map(|r| &mut r.table_writes_all).collect(),
        );
        compact_pool(
            &mut s.phys_writes_pool,
            rows.values_mut()
                .map(|r| &mut r.physical_table_writes)
                .collect(),
        );
        compact_pool(
            &mut s.phys_reads_pool,
            rows.values_mut()
                .map(|r| &mut r.physical_table_reads)
                .collect(),
        );
        compact_pool(
            &mut s.events_pool,
            rows.values_mut().map(|r| &mut r.event_publishes).collect(),
        );
        s.rows.shrink_to_fit();
        s.through.shrink_to_fit();
        s
    }
}

/// Sort + dedup.
fn normalize_ids(scratch: &mut Vec<ResId>) {
    scratch.sort_unstable();
    scratch.dedup();
}

/// Sort by id and OR-merge the masks of equal ids.
///
/// ENG-464: [`OP_INSERT_FRESH`] means "every insert on this table is a fresh-key insert", so
/// an ordinary [`OP_INSERT`] clears it (an AND, where the other bits OR).
fn normalize_masked(scratch: &mut Vec<(ResId, u16)>) {
    scratch.sort_unstable();
    // `dedup_by` hands (later, kept): a later entry with the kept one's id folds its mask in.
    scratch.dedup_by(|later, kept| {
        if later.0 == kept.0 {
            kept.1 |= later.1;
            true
        } else {
            false
        }
    });
    for (_, mask) in scratch.iter_mut() {
        if *mask & OP_INSERT != 0 {
            *mask &= !OP_INSERT_FRESH;
        }
    }
}

/// Hand-built facts and edges, shared by this module's tests and the
/// capability cone's (#160 step 7a §5.6).
#[cfg(test)]
pub(crate) mod test_facts {
    use super::*;
    use crate::engine::l4::combined_graph::TypedEdge;
    use crate::program::body::features::PTempState;

    pub(crate) fn fact(
        subject: &str,
        op: &'static str,
        kind: &'static str,
        rid: Option<&str>,
    ) -> CapabilityFact {
        CapabilityFact {
            subject: subject.to_string(),
            op,
            resource_kind: kind,
            resource_id: rid.map(|s| s.to_string()),
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        }
    }

    /// A table fact carrying an explicit `temp_state` (the physical/temp gate).
    pub(crate) fn temp_fact(
        subject: &str,
        op: &'static str,
        rid: &str,
        kind: &str,
        value: Option<bool>,
    ) -> CapabilityFact {
        let mut f = fact(subject, op, "table", Some(rid));
        f.extra = Some(CapabilityExtra::Table {
            record_variable_id: None,
            temp_state: Some(PTempState {
                kind: kind.into(),
                value,
                parameter_index: None,
            }),
            op_subtype: None,
        });
        f
    }

    pub(crate) fn call_edge(from: &str, to: &str, callsite: &str) -> TypedEdge {
        TypedEdge {
            kind: "direct-call".to_string(),
            from: from.to_string(),
            to: Some(to.to_string()),
            callsite_id: Some(callsite.to_string()),
            operation_id: None,
            event_id: None,
            receiver_type: None,
            interface_name: None,
            candidate_count: None,
            target_object: None,
            object_type: None,
            target_id_source: None,
            trigger_kind: None,
            fires: None,
            configured: false,
        }
    }
}

/// The pre-step-6 output modes as scopes, 1:1 (#160 step 6 spec §4.1), for
/// the parity tests written against them.
#[cfg(test)]
pub(crate) mod scope_of {
    use super::{ConeScope, WitnessScope};

    /// Was `DerivedOnly`.
    pub(crate) fn derived_only() -> ConeScope {
        ConeScope {
            derived: true,
            raw: WitnessScope::None,
        }
    }

    /// Was `RawOnly`.
    pub(crate) fn raw_only() -> ConeScope {
        ConeScope {
            derived: false,
            raw: WitnessScope::All,
        }
    }

    /// Was `Both`.
    pub(crate) fn both() -> ConeScope {
        ConeScope {
            derived: true,
            raw: WitnessScope::All,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scope_of;
    use super::test_facts::{call_edge, fact, temp_fact};
    use super::*;
    use crate::engine::l4::capability_cone::compose_cone_over_graph;
    use crate::engine::l4::combined_graph::{CombinedGraph, PrimaryGraph, TypedEdge};
    use crate::program::body::features::PTempState;
    use std::collections::HashMap;

    /// #160 step 7b: the fold's domain condition is checked in the shared
    /// classifier, so `fold_fact` (not only `fold_set`) refuses a
    /// `resource_id` of `Some("")` in a debug build.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "fold: a fact with resource_id Some(\"\")")]
    fn fold_fact_refuses_an_empty_resource_id() {
        let mut b = ConeDerivedBuilder::default();
        b.begin_routine();
        b.fold_fact(&fact("X", "insert", "table", Some("")));
    }

    /// ENG-464: the fresh-key bit is an AND over the table's inserts (`normalize_masked`): an
    /// ordinary insert beside a fresh one leaves the row's mask `OP_INSERT` alone, the mask a
    /// raw fold of the merged representative (never fresh then) gives. Break: drop the clear
    /// in `normalize_masked` -> `mixed`'s mask is `OP_INSERT | OP_INSERT_FRESH`.
    #[test]
    fn a_fresh_key_insert_bit_holds_only_when_every_insert_is_fresh() {
        let fresh = CapabilityFact {
            witness_operation_id: Some("cs1/media".into()),
            ..fact("X", "insert", "table", Some("t/M"))
        };
        let plain = CapabilityFact {
            witness_operation_id: Some("r/op1".into()),
            ..fact("X", "insert", "table", Some("t/M"))
        };
        let mut b = ConeDerivedBuilder::default();
        b.begin_routine();
        b.fold_fact(&fresh);
        b.fold_fact(&plain);
        b.finish_routine("mixed");
        b.begin_routine();
        b.fold_fact(&fresh);
        b.finish_routine("fresh");
        let s = b.finish();
        let mask = |r: &str| {
            window(&s.phys_writes_pool, &s.code_row(r).physical_table_writes)
                .iter()
                .map(|(_, m)| *m)
                .collect::<Vec<u16>>()
        };
        let own = not_through_parameter(OP_INSERT);
        assert_eq!(mask("mixed"), vec![OP_INSERT | own]);
        assert_eq!(mask("fresh"), vec![OP_INSERT_FRESH | own]);
        let code = s.code_only();
        assert!(code.fresh_key_insert_only_tables_of("mixed").is_empty());
        assert_eq!(
            code.fresh_key_insert_only_tables_of("fresh"),
            BTreeSet::from(["t/M".to_string()])
        );
    }

    // -- fixture constructors -------------------------------------------------

    fn graph_of(edges: Vec<TypedEdge>) -> CombinedGraph {
        CombinedGraph {
            primary: PrimaryGraph {
                nodes: Vec::new(),
                edges_by_from: HashMap::new(),
                edges_from_order: Vec::new(),
                uncertainty_edges: Vec::new(),
                collided_site_callee: HashMap::new(),
            },
            typed_edges: edges,
        }
    }

    // -- ⟨issue 33⟩ mixed temp/physical keys ----------------------------------

    /// Every node reachable from `start` over `graph.typed_edges`, including
    /// `start` itself.
    fn reachable_from(graph: &CombinedGraph, start: &str) -> std::collections::BTreeSet<String> {
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut queue = std::collections::VecDeque::new();
        seen.insert(start.to_string());
        queue.push_back(start.to_string());
        while let Some(cur) = queue.pop_front() {
            for e in &graph.typed_edges {
                if e.from != cur {
                    continue;
                }
                if let Some(to) = &e.to
                    && seen.insert(to.clone())
                {
                    queue.push_back(to.clone());
                }
            }
        }
        seen
    }

    /// ⟨issue 33 — A4b⟩ The oracle that replaces the two retired dedup-trap tests:
    /// for every routine in the graph handed to it, `writes_physical_tables_of` must
    /// equal the NAIVE union of physical (non-known-temp) table-write ids over the
    /// routine's whole reachable set — itself plus everything it can call,
    /// transitively.
    ///
    /// Before issue 33 this was FALSE by construction: `inherited_fact_key` omitted
    /// the temp class, so a known-temp representative could win a key outright and
    /// the physical fact hiding behind it never reached the fold. The derived answer
    /// was then a strict SUBSET of the naive union (the retired
    /// `temp_physical_dedup_trap_follows_the_winning_representative` pinned exactly
    /// that subsetting as intended behaviour). With the temp class in the key the two
    /// classes no longer collide, and the two answers coincide.
    ///
    /// **Stated limit on its reach.** The acceptance row this discharges is worded
    /// "for every routine in every fixture"; the delivery is narrower. It is called
    /// from THREE hand-built unit graphs in this module and never over
    /// `tests/r0-corpus/`. It is a genuine guard — all three fail on the un-widened
    /// key — but it is not a corpus-wide invariant. Widening it into the r3a3
    /// differential (compose with `scope_of::both()`, compare `out.derived` against
    /// the reachable-direct union) is cheap and is the honest way to earn that
    /// wording.
    ///
    /// It also cannot detect a raw↔key-deduped input swap any more, because after
    /// the key widening the two answers coincide by construction (see this module's
    /// docs). That is acceptable — it is coverage of something that can no longer go
    /// wrong — but it is not coverage the two retired tests used to provide.
    fn assert_physical_writes_equal_naive_union(
        label: &str,
        graph: &CombinedGraph,
        nodes: &[String],
        direct_in: &HashMap<String, Vec<CapabilityFact>>,
        derived: &ConeDerivedStore,
    ) {
        for n in nodes {
            let mut naive: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            for r in reachable_from(graph, n) {
                for f in direct_in.get(&r).map(|v| v.as_slice()).unwrap_or(&[]) {
                    if f.resource_kind != "table"
                        || write_op_bit(f.op).is_none()
                        || fact_is_known_temp(f)
                    {
                        continue;
                    }
                    if let Some(rid) = &f.resource_id {
                        naive.insert(rid.clone());
                    }
                }
            }
            let naive: Vec<String> = naive.into_iter().collect();
            assert_eq!(
                derived.code_only().writes_physical_tables_of(n),
                naive,
                "[{label}] writes_physical_tables_of({n}) != the naive union over {n}'s \
                 reachable direct facts — a physical obligation is being hidden by the \
                 cone's key collapse"
            );
        }
    }

    /// ⟨issue 33 — A1 + A8⟩ Two callees write table T with the same `(op,
    /// resource_kind, resource_id, confidence)` — one known-temp, one physical. The
    /// temp class is part of `inherited_fact_key`, so they no longer collide: BOTH
    /// survive as separate inherited facts and the ancestor's physical-write set
    /// contains T.
    ///
    /// A8 (additivity) is asserted here too: the representative the PRE-issue-33
    /// engine produced — the known-temp fact retagged through `cs/1`, which won the
    /// singleton path's `edge_sort_key` tie-break — is still present, field for
    /// field. The change only ADDS the physical fact beside it.
    #[test]
    fn a_mixed_temp_key_keeps_both_facts() {
        let graph = graph_of(vec![
            call_edge("r/root", "r/tempWriter", "cs/1"),
            call_edge("r/root", "r/physWriter", "cs/2"),
        ]);
        let nodes: Vec<String> = ["r/root", "r/tempWriter", "r/physWriter"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert("r/root".to_string(), Vec::new());
        direct_in.insert(
            "r/tempWriter".to_string(),
            vec![temp_fact(
                "r/tempWriter",
                "insert",
                "t/T",
                "known",
                Some(true),
            )],
        );
        direct_in.insert(
            "r/physWriter".to_string(),
            vec![temp_fact(
                "r/physWriter",
                "insert",
                "t/T",
                "known",
                Some(false),
            )],
        );
        let coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();

        let out = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );

        let root_inherited = out
            .raw
            .code_only()
            .get("r/root")
            .map(|s| s.materialize())
            .expect("root cone");
        assert_eq!(
            root_inherited.len(),
            2,
            "a known-temp and a physical write of the same table are DIFFERENT \
             obligations and must both survive the key collapse, got {root_inherited:#?}"
        );
        let temps: Vec<&CapabilityFact> = root_inherited
            .iter()
            .filter(|f| fact_is_known_temp(f))
            .collect();
        let phys: Vec<&CapabilityFact> = root_inherited
            .iter()
            .filter(|f| !fact_is_known_temp(f))
            .collect();
        assert_eq!(temps.len(), 1, "exactly one known-temp survivor");
        assert_eq!(phys.len(), 1, "exactly one physical survivor");

        // A8 — the PRE-change winner is unchanged, field for field. (`cs/1` is the
        // edge_sort_key winner, so this is the fact the old engine emitted alone.)
        let kept = temps[0];
        assert_eq!(kept.subject, "r/root");
        assert_eq!(kept.op, "insert");
        assert_eq!(kept.resource_kind, "table");
        assert_eq!(kept.resource_id.as_deref(), Some("t/T"));
        assert_eq!(kept.resource_arg_source, None);
        assert_eq!(kept.confidence, "static");
        assert_eq!(kept.provenance, "inherited");
        assert_eq!(kept.via, "call");
        assert_eq!(kept.witness_operation_id, None);
        assert_eq!(kept.witness_callsite_id.as_deref(), Some("cs/1"));
        assert_eq!(
            kept.extra,
            Some(CapabilityExtra::Table {
                record_variable_id: None,
                temp_state: Some(PTempState {
                    kind: "known".into(),
                    value: Some(true),
                    parameter_index: None,
                }),
                op_subtype: None,
            })
        );

        // The physical obligation is no longer hidden.
        assert_eq!(
            out.derived.code_only().writes_physical_tables_of("r/root"),
            vec!["t/T"]
        );
        // ...and temp-INCLUSIVE writes are untouched.
        assert_eq!(
            out.derived.code_only().writes_tables_of("r/root"),
            vec!["t/T"]
        );

        assert_physical_writes_equal_naive_union(
            "mixed-key",
            &graph,
            &nodes,
            &direct_in,
            &out.derived,
        );
    }

    /// ⟨issue 33 — A2⟩ The preference is NOT a distance tie-break. A known-temp
    /// write at distance 1 and a physical write of the same table at distance 2 are
    /// different keys, so the nearer temp fact cannot hide the farther physical one:
    /// `writes_physical_tables_of(root)` contains the table.
    ///
    /// Pre-issue-33 the shared key resolved by MIN DISTANCE, the temp fact at
    /// distance 1 won outright, and the root's physical-write set was EMPTY.
    #[test]
    fn a_physical_write_at_distance_2_survives_a_temp_write_at_distance_1() {
        let graph = graph_of(vec![
            call_edge("r/root", "r/tempWriter", "cs/1"),
            call_edge("r/root", "r/mid", "cs/2"),
            call_edge("r/mid", "r/physWriter", "cs/3"),
        ]);
        let nodes: Vec<String> = ["r/root", "r/tempWriter", "r/mid", "r/physWriter"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert("r/root".to_string(), Vec::new());
        direct_in.insert("r/mid".to_string(), Vec::new());
        direct_in.insert(
            "r/tempWriter".to_string(),
            vec![temp_fact(
                "r/tempWriter",
                "insert",
                "t/T",
                "known",
                Some(true),
            )],
        );
        direct_in.insert(
            "r/physWriter".to_string(),
            vec![temp_fact(
                "r/physWriter",
                "insert",
                "t/T",
                "known",
                Some(false),
            )],
        );
        let coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();

        let out = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );

        let root_inherited = out
            .raw
            .code_only()
            .get("r/root")
            .map(|s| s.materialize())
            .expect("root cone");
        assert_eq!(
            root_inherited.len(),
            2,
            "the nearer temp fact must not displace the farther physical one, \
             got {root_inherited:#?}"
        );
        assert_eq!(
            out.derived.code_only().writes_physical_tables_of("r/root"),
            vec!["t/T"],
            "the physical write at distance 2 must reach the root's physical-write set"
        );

        assert_physical_writes_equal_naive_union(
            "distance",
            &graph,
            &nodes,
            &direct_in,
            &out.derived,
        );
    }

    /// ⟨issue 33 — A4b⟩ The same oracle over a RECURSIVE SCC, which reaches the BFS
    /// reduction site (`inherited_facts_by_bfs`) rather than the singleton one. This
    /// is the fixture the retired `bfs_sibling_facts_use_the_key_deduped_direct_map`
    /// used; under the widened key both of each pair's classes survive, so the
    /// sibling half and the subject's own half agree with the naive union.
    #[test]
    fn a_mixed_temp_keys_in_a_recursive_scc_keep_both_classes() {
        let graph = graph_of(vec![
            call_edge("r/a", "r/b", "cs/ab"),
            call_edge("r/b", "r/a", "cs/ba"),
        ]);
        let nodes: Vec<String> = ["r/a", "r/b"].iter().map(|s| s.to_string()).collect();

        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert(
            "r/a".to_string(),
            vec![
                temp_fact("r/a", "modify", "t/Own", "known", Some(true)),
                temp_fact("r/a", "modify", "t/Own", "unknown", None),
            ],
        );
        direct_in.insert(
            "r/b".to_string(),
            vec![
                temp_fact("r/b", "insert", "t/Sib", "known", Some(true)),
                temp_fact("r/b", "insert", "t/Sib", "unknown", None),
            ],
        );
        let coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();

        let out = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );

        let a_inherited = out.raw.code_only().materialized("r/a");
        assert_eq!(
            a_inherited.len(),
            2,
            "the sibling's known-temp and unknown-temp facts are different keys and \
             must both arrive, got {a_inherited:#?}"
        );
        assert_eq!(
            a_inherited.iter().filter(|f| fact_is_known_temp(f)).count(),
            1
        );
        assert_eq!(
            out.derived.code_only().writes_physical_tables_of("r/a"),
            vec!["t/Own", "t/Sib"],
            "the sibling's non-known-temp write must no longer be hidden by its \
             known-temp twin"
        );
        assert_eq!(
            out.derived.code_only().writes_tables_of("r/a"),
            vec!["t/Own", "t/Sib"],
            "temp-INCLUSIVE writes are unaffected by the key widening"
        );

        assert_physical_writes_equal_naive_union(
            "recursive-scc",
            &graph,
            &nodes,
            &direct_in,
            &out.derived,
        );
    }

    // -- R7: d44's op order is lexical ----------------------------------------

    /// One routine writing ONE table with all three ops: the mask decoder must
    /// emit `delete, insert, modify` (and `rename` last) — the order d44's `BTreeSet<&str>` yields.
    #[test]
    fn d44_op_mask_decodes_in_lexical_order() {
        assert_eq!(
            decode_op_mask(OP_INSERT | OP_MODIFY | OP_DELETE),
            vec!["delete", "insert", "modify"]
        );

        let graph = graph_of(Vec::new());
        let nodes: Vec<String> = vec!["r/w".to_string()];
        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert(
            "r/w".to_string(),
            vec![
                fact("r/w", "insert", "table", Some("t/A")),
                fact("r/w", "modify", "table", Some("t/A")),
                fact("r/w", "delete", "table", Some("t/A")),
            ],
        );
        let coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();

        let out = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );
        let ops = out.derived.code_only().physical_table_write_ops_of("r/w");
        assert_eq!(ops.len(), 1);
        assert_eq!(ops["t/A"], vec!["delete", "insert", "modify"]);
    }

    // -- flags + the coverage tri-state arms -----------------------------------

    /// Flag presence is op/kind-exact, and the absent-fact tri-state is decided
    /// by `coverage.inherited_status`: complete ⇒ No, partial ⇒ Unknown.
    #[test]
    fn flags_and_coverage_tristate_arms() {
        let graph = graph_of(Vec::new());
        let nodes: Vec<String> = ["r/complete", "r/partial", "r/io"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert("r/complete".to_string(), Vec::new());
        direct_in.insert("r/partial".to_string(), Vec::new());
        direct_in.insert(
            "r/io".to_string(),
            vec![
                fact("r/io", "send", "http", None),
                fact("r/io", "write", "file", None),
                fact("r/io", "commit", "transaction", None),
                // A non-commit transaction op must NOT set MAY_COMMIT.
                fact("r/io", "rollback", "transaction", None),
            ],
        );
        let mut coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();
        coverage_in.insert("r/complete".to_string(), ("complete".to_string(), vec![]));
        coverage_in.insert("r/partial".to_string(), ("partial".to_string(), vec![]));

        let out = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );

        // No facts ⇒ no flags; the tri-state then reads coverage.
        assert!(!out.derived.code_only().touches_table("r/complete"));
        assert!(!out.derived.code_only().may_commit_flag("r/complete"));
        assert_eq!(
            out.coverage["r/complete"].inherited_status, "complete",
            "absent fact + complete ⇒ the No arm"
        );
        assert_eq!(
            out.coverage["r/partial"].inherited_status, "partial",
            "absent fact + partial ⇒ the Unknown arm"
        );

        // ⟨fix I1⟩ The two asserts above only pin the INGREDIENTS (absent flags,
        // the coverage string) — never an actual `EffectPresence`. Swapping the
        // two arms of `l5::capability_query::presence` (absent+complete ⇒
        // Unknown, everything else ⇒ No) would leave this test green without
        // these. Build a `FullRoutineSummary` per routine and call the derived
        // tri-state helpers directly so a swap is caught here.
        {
            use crate::engine::l4::capability_cone::CoverageRecord;
            use crate::engine::l5::capability_query::{
                EffectPresence, may_commit_derived, touches_db_derived,
            };
            use crate::engine::l5::full_summary::FullRoutineSummary;

            let cov = |status: &str| {
                Some(CoverageRecord {
                    subject: "r".to_string(),
                    direct_status: status.into(),
                    inherited_status: status.into(),
                    reasons: Vec::new(),
                    unknown_targets: Vec::new(),
                })
            };
            // ⟨C1 Task 3⟩ No inherited half — the DERIVED-ONLY shape production
            // builds. The two tri-states must resolve entirely off the store's
            // flags + the summary's coverage, never touching a raw Vec
            // (`inherited_raw()` would panic if they did).
            let complete_summary =
                FullRoutineSummary::new("r/complete".to_string(), Vec::new(), cov("complete"));
            let partial_summary =
                FullRoutineSummary::new("r/partial".to_string(), Vec::new(), cov("partial"));
            assert_eq!(
                touches_db_derived(&out.derived, &complete_summary),
                EffectPresence::No,
                "absent fact + complete coverage must resolve to the No arm"
            );
            assert_eq!(
                may_commit_derived(&out.derived, &complete_summary),
                EffectPresence::No,
                "absent fact + complete coverage must resolve to the No arm"
            );
            assert_eq!(
                touches_db_derived(&out.derived, &partial_summary),
                EffectPresence::Unknown,
                "absent fact + partial coverage must resolve to the Unknown arm"
            );
            assert_eq!(
                may_commit_derived(&out.derived, &partial_summary),
                EffectPresence::Unknown,
                "absent fact + partial coverage must resolve to the Unknown arm"
            );
        }

        assert!(out.derived.code_only().touches_io("r/io"));
        assert_eq!(
            out.derived.code_only().flags_of("r/io"),
            TOUCHES_HTTP | TOUCHES_FILE | MAY_COMMIT
        );
        assert!(!out.derived.code_only().touches_table("r/io"));
    }

    // -- the mode is a real skip ----------------------------------------------

    /// `DerivedOnly` must produce a fully-populated derived row AND an empty raw
    /// Vec; `RawOnly` the mirror image; and the derived rows must be identical
    /// under `DerivedOnly` and `Both` (one traversal, two guarded emissions).
    #[test]
    fn cone_output_mode_skips_the_raw_vec_without_perturbing_the_fold() {
        let graph = graph_of(vec![call_edge("r/root", "r/callee", "cs/1")]);
        let nodes: Vec<String> = ["r/root", "r/callee"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert(
            "r/root".to_string(),
            vec![fact("r/root", "publish", "event", Some("e/E"))],
        );
        direct_in.insert(
            "r/callee".to_string(),
            vec![
                fact("r/callee", "insert", "table", Some("t/A")),
                fact("r/callee", "read", "table", Some("t/B")),
            ],
        );
        let coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();

        let both = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );
        let derived_only = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::derived_only(),
        );
        let raw_only = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::raw_only(),
        );

        // DerivedOnly: the raw Vec is never built...
        assert!(
            derived_only.raw.is_empty(),
            "DerivedOnly must not materialize the raw inherited Vec"
        );
        // ...but the row is fully populated, and identical to `Both`'s.
        assert_eq!(
            derived_only.derived.code_only().writes_tables_of("r/root"),
            vec!["t/A"]
        );
        assert_eq!(
            derived_only
                .derived
                .code_only()
                .physical_table_reads_of("r/root"),
            vec!["t/B"]
        );
        assert_eq!(
            derived_only
                .derived
                .code_only()
                .publishes_events_of("r/root"),
            vec!["e/E"]
        );
        for id in &nodes {
            assert_eq!(
                derived_only.derived.code_only().writes_tables_of(id),
                both.derived.code_only().writes_tables_of(id),
                "{id}: DerivedOnly and Both must fold identically"
            );
            assert_eq!(
                derived_only.derived.code_only().flags_of(id),
                both.derived.code_only().flags_of(id),
                "{id}: flags diverged between modes"
            );
            assert_eq!(
                derived_only
                    .derived
                    .code_only()
                    .physical_table_write_ops_of(id),
                both.derived.code_only().physical_table_write_ops_of(id),
                "{id}: op masks diverged between modes"
            );
        }
        // `Both` still returns the raw Vec unchanged.
        let raw_of = |o: &crate::engine::l4::capability_cone::ConeOutcome| {
            o.raw.code_only().get("r/root").map(|s| s.materialize())
        };
        assert_eq!(raw_of(&both).map(|v| v.len()), Some(2));

        // RawOnly: the raw Vec is byte-identical to `Both`'s; no row is folded.
        assert_eq!(raw_of(&raw_only), raw_of(&both));
        assert!(raw_only.derived.is_empty());
    }

    // -- N-A: the count helpers must equal the resolved Vec's length ----------

    /// `writes_tables_count_of`/`writes_physical_tables_count_of` return the
    /// frozen window's length directly, without resolving a single `String` —
    /// that only holds because `freeze_ids`/`freeze_masked` dedup by [`ResId`]
    /// and interning is injective, so the window's length IS the resolved
    /// Vec's length. Nothing else asserts that equality, and it now carries
    /// d8's and d50's `>= 3`-distinct-table gates: a future change to
    /// `freeze_masked` that ever left a duplicate id in a window would move
    /// those gates with no named cause. The retired `cone_parity` oracle would
    /// NOT have caught it either (it compared the resolved Vec against the raw
    /// helper, and both would have carried the same duplicate) — which is why
    /// this test, not that one, was always the right home for the pin. ⟨Task 3⟩
    /// The oracle is now gone; this invariant is not.
    ///
    /// The fixture writes THREE distinct tables and repeats one exact
    /// `(table, op)` pair (`insert t/A` twice, straight in the RAW direct
    /// Vec — the self half is un-deduped by construction, see the module
    /// docs' dedup-asymmetry note) so a window of length 0 or 1 can never
    /// accidentally satisfy this.
    #[test]
    fn count_helpers_equal_the_resolved_vecs_length() {
        let graph = graph_of(Vec::new());
        let nodes: Vec<String> = vec!["r/multi".to_string()];
        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert(
            "r/multi".to_string(),
            vec![
                fact("r/multi", "insert", "table", Some("t/A")),
                // An exact duplicate of the fact above — pins that a repeated
                // (table, op) pair collapses to ONE window entry, not two.
                fact("r/multi", "insert", "table", Some("t/A")),
                fact("r/multi", "modify", "table", Some("t/B")),
                // A known-temp write: counts toward the temp-INCLUSIVE window
                // but not the physical one, so the two counts genuinely differ.
                temp_fact("r/multi", "insert", "t/C", "known", Some(true)),
            ],
        );
        let coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();

        let out = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );

        // Fixture preconditions: multiple distinct tables, and the two windows
        // are of different (non-0/1) lengths.
        assert_eq!(
            out.derived.code_only().writes_tables_of("r/multi"),
            vec!["t/A", "t/B", "t/C"]
        );
        assert_eq!(
            out.derived.code_only().writes_physical_tables_of("r/multi"),
            vec!["t/A", "t/B"]
        );

        // The discriminating assertions.
        assert_eq!(
            out.derived.code_only().writes_tables_count_of("r/multi"),
            out.derived.code_only().writes_tables_of("r/multi").len(),
            "writes_tables_count_of must equal writes_tables_of(...).len()"
        );
        assert_eq!(
            out.derived
                .code_only()
                .writes_physical_tables_count_of("r/multi"),
            out.derived
                .code_only()
                .writes_physical_tables_of("r/multi")
                .len(),
            "writes_physical_tables_count_of must equal writes_physical_tables_of(...).len()"
        );

        // Also hold for the absent-row case (an id the store never folded).
        assert_eq!(
            out.derived.code_only().writes_tables_count_of("r/absent"),
            0
        );
        assert_eq!(
            out.derived
                .code_only()
                .writes_physical_tables_count_of("r/absent"),
            0
        );
    }

    // -- the drop rules -------------------------------------------------------

    /// ⟨C1 Task 3⟩ RELOCATED PINS. `l5::capability_query`'s raw
    /// `writes_tables_of` / `writes_physical_tables_of` / `publishes_events_of`
    /// are deleted with the raw Vec (R6), and their unit tests went with them.
    /// The drop rules those tests pinned are properties of the FOLD now, so they
    /// are re-pinned here against the store:
    ///   - a fact with NO `resource_id` is dropped from every id-set (its
    ///     resource identity is unresolved);
    ///   - a table READ is not a table WRITE;
    ///   - a foreign `resource_kind` never enters the table sets, and a
    ///     non-`publish` op never enters the event set;
    ///   - a known-temp write counts in the temp-INCLUSIVE set but not the
    ///     physical one, while `unknown`/absent temp_state stays physical
    ///     (suppression-direction safe).
    #[test]
    fn fold_drops_unresolved_ids_foreign_kinds_and_known_temp_writes() {
        let graph = graph_of(Vec::new());
        let nodes: Vec<String> = vec!["r/x".to_string()];
        let mut direct_in: HashMap<String, Vec<CapabilityFact>> = HashMap::new();
        direct_in.insert(
            "r/x".to_string(),
            vec![
                fact("r/x", "insert", "table", Some("t/B")), // write, kept
                fact("r/x", "modify", "table", Some("t/A")), // write, kept
                fact("r/x", "modify", "table", Some("t/A")), // dup → deduped
                fact("r/x", "delete", "table", None),        // no resource_id → dropped
                fact("r/x", "read", "table", Some("t/C")),   // read → not a write
                fact("r/x", "insert", "event", Some("e/X")), // foreign kind → no table
                fact("r/x", "publish", "event", Some("e/B")),
                fact("r/x", "publish", "event", Some("e/A")),
                fact("r/x", "publish", "event", Some("e/A")), // dup
                fact("r/x", "publish", "event", None),        // no resource_id → dropped
                fact("r/x", "subscribe", "event", Some("e/Z")), // wrong op → dropped
                fact("r/x", "publish", "table", Some("t/Q")), // publish on a table: not an event
                temp_fact("r/x", "insert", "t/Temp", "known", Some(true)), // temp
                temp_fact("r/x", "insert", "t/Phys", "known", Some(false)), // physical
                temp_fact("r/x", "insert", "t/Unk", "unknown", None), // physical (unknown)
            ],
        );
        let coverage_in: HashMap<String, (String, Vec<String>)> = HashMap::new();

        let out = compose_cone_over_graph(
            &graph.typed_edges,
            &Default::default(),
            &nodes,
            &direct_in,
            &coverage_in,
            &[],
            scope_of::both(),
        );

        // `t/C` is a read, `t/Q`'s op is `publish` (not a write op) — neither is a
        // write. `e/X`'s kind is `event`, so it never reaches the table sets.
        assert_eq!(
            out.derived.code_only().writes_tables_of("r/x"),
            vec!["t/A", "t/B", "t/Phys", "t/Temp", "t/Unk"]
        );
        // The known-temp write is the ONLY one dropped from the physical set.
        assert_eq!(
            out.derived.code_only().writes_physical_tables_of("r/x"),
            vec!["t/A", "t/B", "t/Phys", "t/Unk"]
        );
        // Reads: only the genuine `read` on a non-temp table.
        assert_eq!(
            out.derived.code_only().physical_table_reads_of("r/x"),
            vec!["t/C"]
        );
        // Events: `publish` + `event` + a resource_id, deduped and sorted.
        assert_eq!(
            out.derived.code_only().publishes_events_of("r/x"),
            vec!["e/A", "e/B"]
        );
    }

    // -- ENG-122 shared windows -------------------------------------------------

    /// ENG-122: rows with equal ids share one window, and each still reads its own ids.
    /// `r/a` and `r/b` publish the same two events, `r/c` a third: the events pool holds
    /// three ids, not five, and every row answers as before.
    /// DISCRIMINATION: `share_window` appending always (no lookup) leaves five ids.
    #[test]
    fn equal_windows_are_stored_once_and_each_row_reads_its_own() {
        let mut b = ConeDerivedBuilder::default();
        for (rid, events) in [
            ("r/a", &["e/B", "e/A"][..]),
            ("r/b", &["e/A", "e/B"][..]),
            ("r/c", &["e/C"][..]),
        ] {
            b.begin_routine();
            for e in events {
                b.fold_fact(&fact("X", "publish", "event", Some(e)));
            }
            b.finish_routine(rid);
        }
        let s = b.finish();
        let code = s.code_only();
        assert_eq!(code.publishes_events_of("r/a"), vec!["e/A", "e/B"]);
        assert_eq!(code.publishes_events_of("r/b"), vec!["e/A", "e/B"]);
        assert_eq!(code.publishes_events_of("r/c"), vec!["e/C"]);
        assert!(code.publishes_events_of("r/none").is_empty());
        assert_eq!(s.events_pool.len(), 3, "the shared window once, then e/C");
    }

    /// ENG-122: a window is shared only when its content is equal, never on the hash alone.
    /// The index is hand-stated to hold, under `[7, 8]`'s hash, a window whose content is
    /// `[1, 2]` (as a hash collision would): `[7, 8]` must get its own window.
    /// DISCRIMINATION: dropping the content check (`find(|_| true)`) returns `[1, 2]`'s window.
    #[test]
    fn a_window_is_shared_on_equal_content_not_on_the_hash() {
        use std::hash::{Hash, Hasher};
        let mut pool: Vec<ResId> = vec![1, 2];
        let want: Vec<ResId> = vec![7, 8];
        let mut h = crate::fxhash::FxHasher::default();
        want.as_slice().hash(&mut h);
        let mut index = Windows::default();
        // One window, `0..2` (a `Vec` of ranges, not the range's numbers).
        let held: Vec<Range<u32>> = std::iter::once(0..2).collect();
        index.insert(h.finish(), held);
        let w = share_window(&mut pool, &mut index, &want);
        assert_eq!(window(&pool, &w), &want[..]);
        assert_eq!(w, 2..4);
        assert_eq!(
            index.len(),
            1,
            "precondition: the lookup hit the planted bucket (the hash is the one planted)"
        );
        assert_eq!(index[&h.finish()], vec![0..2, 2..4]);
        assert_eq!(
            share_window(&mut pool, &mut index, &want),
            2..4,
            "now shared"
        );
    }

    /// ENG-122: the other two row paths are shared too (at `finish`, like `finish_routine`'s),
    /// and a window is content-equal only with its masks. `push_row` (the parallel walk's
    /// merge, whose store goes through a builder to `finish`) and `copy_row` (a refresh
    /// carrying a routine over) end with one window for an equal event set; two rows writing
    /// table `t/A` with different ops (insert, modify) keep two physical-write windows.
    /// DISCRIMINATION: `finish` not compacting leaves 4 ids; matching windows on their length
    /// alone, in the hash and the compare, leaves one physical-write window. (The compare
    /// alone could not merge them: the hash covers the masks, so insert and modify on `t/A`
    /// never meet in one bucket.)
    #[test]
    fn push_row_and_copy_row_share_and_masks_keep_windows_apart() {
        let ev = |e| fact("X", "publish", "event", Some(e));
        let mut b = ConeDerivedBuilder::default();
        let r1 = b.fold_set([&ev("e/A"), &ev("e/B")]);
        let r2 = b.fold_set([&ev("e/B"), &ev("e/A")]);
        let ins = b.fold_set([&fact("X", "insert", "table", Some("t/A"))]);
        let modi = b.fold_set([&fact("X", "modify", "table", Some("t/A"))]);
        // ENG-1026: what goes through a parameter comes along on both paths.
        // Break (2026-12-24): `push_row` or `copy_row` leaves it out -> `through` below.
        let par = b.fold_set([&temp_fact("X", "read", "t/P", "parameter-dependent", None)]);
        let mut store = b.finish();
        store.push_row("r/1".into(), &r1);
        store.push_row("r/2".into(), &r2);
        store.push_row("r/ins".into(), &ins);
        store.push_row("r/mod".into(), &modi);
        store.push_row("r/par".into(), &par);
        assert_eq!(
            store.events_pool.len(),
            4,
            "push_row appends; the merge's lock stays short"
        );
        let store = ConeDerivedBuilder {
            store,
            ..ConeDerivedBuilder::default()
        }
        .finish();
        assert_eq!(
            store.events_pool.len(),
            2,
            "finish shares r/1's window with r/2"
        );
        assert_eq!(
            store.phys_writes_pool.len(),
            2,
            "insert and modify on t/A: two windows"
        );
        assert_eq!(
            store.code_only().publishes_events_of("r/2"),
            vec!["e/A", "e/B"]
        );
        let old = store;
        let mut c = ConeDerivedBuilder::continuing(&old);
        for rid in ["r/1", "r/2", "r/ins", "r/mod", "r/par"] {
            assert!(c.copy_row(&old, rid), "{rid} carried over");
        }
        let new = c.finish();
        let through = (vec![], vec![0], vec!["t/P".to_string()]);
        assert_eq!(old.code_only().through_of("r/par"), through);
        assert_eq!(new.code_only().through_of("r/par"), through);
        assert_eq!(
            new.events_pool.len(),
            2,
            "copy_row shares r/1's window with r/2"
        );
        assert_eq!(new.phys_writes_pool.len(), 2);
        for rid in ["r/1", "r/2", "r/ins", "r/mod"] {
            let (new, old) = (new.code_only(), old.code_only());
            assert_eq!(new.publishes_events_of(rid), old.publishes_events_of(rid));
            assert_eq!(
                new.writes_physical_tables_of(rid),
                old.writes_physical_tables_of(rid)
            );
        }
    }

    // -- interner invariants ---------------------------------------------------

    #[test]
    fn interner_is_lossless_and_stable() {
        let mut i = ResInterner::default();
        assert!(i.is_empty());
        let a = i.intern("t/A");
        let b = i.intern("t/B");
        assert_eq!(i.intern("t/A"), a, "re-interning must be stable");
        assert_ne!(a, b);
        assert_eq!(i.resolve(a), "t/A");
        assert_eq!(i.resolve(b), "t/B");
        assert_eq!(i.len(), 2);
    }

    // -- borrowed id windows (the allocation-free half of the query surface) ---

    /// The id accessors expose exactly the ids the `String` accessors resolve.
    /// Stated over TWO routines with DIFFERENT windows so an accessor that
    /// ignores the row and returns the whole pool cannot pass.
    #[test]
    fn id_accessors_agree_with_the_string_accessors() {
        let mut b = ConeDerivedBuilder::default();
        // `t/B` is declared BEFORE `t/A`, so intern order is not string order —
        // an accessor that skipped the resolve-then-sort would show here too.
        b.fold_routine(
            "r/one",
            [
                fact("r/one", "insert", "table", Some("t/B")),
                fact("r/one", "insert", "table", Some("t/A")),
                fact("r/one", "publish", "event", Some("e/Z")),
            ]
            .iter(),
        );
        b.fold_routine(
            "r/two",
            [fact("r/two", "insert", "table", Some("t/A"))].iter(),
        );
        let store = b.finish();
        let code = store.code_only();

        for rid in ["r/one", "r/two"] {
            let mut via_ids: Vec<String> = code
                .writes_table_ids_of(rid)
                .iter()
                .map(|id| store.resolve_res(*id).to_string())
                .collect();
            via_ids.sort();
            assert_eq!(
                via_ids,
                code.writes_tables_of(rid),
                "writes mismatch for {rid}"
            );

            let mut ev: Vec<String> = code
                .event_ids_of(rid)
                .iter()
                .map(|id| store.resolve_res(*id).to_string())
                .collect();
            ev.sort();
            assert_eq!(
                ev,
                code.publishes_events_of(rid),
                "events mismatch for {rid}"
            );
        }
        // The two rows are genuinely different — otherwise the loop above proves
        // nothing about windowing.
        assert_ne!(
            code.writes_table_ids_of("r/one").len(),
            code.writes_table_ids_of("r/two").len()
        );
    }

    #[test]
    fn res_bitset_dedupes_and_iterates_ascending() {
        let mut bs = ResBitset::new(8);
        bs.insert_all(&[5, 1, 5, 3]);
        bs.insert_all(&[3, 7]);
        assert_eq!(bs.iter_ids().collect::<Vec<ResId>>(), vec![1, 3, 5, 7]);
        bs.clear();
        assert_eq!(bs.iter_ids().collect::<Vec<ResId>>(), Vec::<ResId>::new());
    }

    /// A set wider than one 64-bit word — the boundary an off-by-one word index
    /// would silently cross.
    #[test]
    fn res_bitset_spans_word_boundaries() {
        let mut bs = ResBitset::new(200);
        bs.insert_all(&[0, 63, 64, 65, 127, 128, 199]);
        assert_eq!(
            bs.iter_ids().collect::<Vec<ResId>>(),
            vec![0, 63, 64, 65, 127, 128, 199]
        );
    }
}
