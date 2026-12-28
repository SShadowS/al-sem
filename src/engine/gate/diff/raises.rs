//! ENG-253: the raise view on `alsem diff` — which events chosen entry points
//! can raise, old against new.
//!
//! Turned on by `--entry`, `--entry-kind` or `--raises`. It reads the diff
//! engine's own result and indexes ([`super::diff_with`]), so the pairing,
//! the rename overlay and the coverage policy are the plain diff's. Per entry
//! point E and event V each side is in one of three states (design §4):
//! raises (a `publish` fact of V), does not raise (no fact and E's coverage
//! record `complete`), unknown (no fact, the record not complete or absent).
//! Unknown is never a finding: a lost raise under a hole is `became-unknown`
//! (info), and the hole is named from the side's `callsiteResolutions`.
//!
//! Rows backed by a finding carry its id: dropped = `capability-lost`,
//! became-unknown = `capability-lost-under-coverage`, gained / became-known =
//! `capability-gained-event-publish` split by the old side's coverage. Every
//! other row (unchanged counts, unchanged-unknown, the raised-before / raised-now
//! lists of an entry on one side only) reads the indexes.

use std::collections::{BTreeMap, HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::engine::gate::cbor::CborValue;

use super::fingerprint::{DiffCategory, DiffKind};
use super::indexes::DiffIndexes;
use super::{DiffEngineResult, Severity, get_array, get_str, snapshot_array};

/// The view's flags (`alsem diff --entry/--entry-kind/--raises/--cross-app/
/// --all-events`).
#[derive(Debug, Clone, Default)]
pub struct RaiseArgs {
    /// `--entry`, each a selector or `<old selector>=<new selector>`.
    pub entries: Vec<String>,
    /// `--entry-kind`: root kinds (`rootClassifications`).
    pub entry_kinds: Vec<String>,
    /// `--raises`: every root-classified workspace routine.
    pub raises: bool,
    /// `--cross-app`: workspace sides built cross-app (the view only, v1).
    pub cross_app: bool,
    /// `--all-events`: list dependency events too (cross-app); they then count
    /// for `--fail-on`.
    pub all_events: bool,
}

/// What the view states about itself in its JSON (design §11).
const LIMITS: [&str; 2] = [
    "may-raise: literal-argument pruning is not applied, so a raise behind a branch that never \
     runs for this entry point still counts as raised",
    "reaching a routine that raises an event counts as raising it; a condition inside that \
     routine is not judged",
];

/// The third limit, stated only in a single-app payload.
const SINGLE_APP_LIMIT: &str = "single-app: a raise that happens only inside dependency code \
     is not seen; the call leaves a hole, so the state is unknown, never 'does not raise'";

/// How many holes a side's JSON coverage lists; `holesTotal` gives the count.
const JSON_HOLES_MAX: usize = 20;

impl RaiseArgs {
    /// Any of `--entry`, `--entry-kind`, `--raises`.
    pub fn is_view(&self) -> bool {
        !self.entries.is_empty() || !self.entry_kinds.is_empty() || self.raises
    }

    pub fn specs(&self) -> Vec<EntrySpec> {
        self.entries.iter().map(|e| EntrySpec::parse(e)).collect()
    }

    /// The refusals that need no model (exit 2), decided before either side
    /// is read. `files`: which sides (old, new) are snapshot files.
    pub fn refusal(
        &self,
        format: &str,
        strict_coverage: bool,
        fail_on: Option<Severity>,
        files: [bool; 2],
    ) -> Option<String> {
        if !self.is_view() {
            if self.cross_app {
                return Some(
                    "diff: --cross-app goes with the raise view (--entry, --entry-kind or \
                     --raises); the plain diff of cross-app snapshots is not offered"
                        .into(),
                );
            }
            if self.all_events {
                return Some("diff: --all-events goes with --cross-app and the raise view".into());
            }
            return None;
        }
        // The most `RowState::severity` and `EntryStatus::severity` give is `medium`.
        if let Some(level) = fail_on.filter(|l| l.rank() < Severity::Medium.rank()) {
            return Some(format!(
                "diff: the raise view reports 'medium' at most, so --fail-on {} would always pass; \
                 use --fail-on medium",
                level.as_str()
            ));
        }
        if strict_coverage {
            return Some(
                "diff: the raise view reports unknown reach as its own state; strict drops it; \
                 leave out --coverage-policy"
                    .into(),
            );
        }
        if format == "sarif" {
            return Some(
                "diff: the raise view has no sarif form; use --format human or json".into(),
            );
        }
        if self.all_events && !self.cross_app {
            return Some(
                "diff: --all-events goes with --cross-app (a single-app view lists every event)"
                    .into(),
            );
        }
        if self.cross_app && (files[0] || files[1]) {
            return Some(
                "diff: --cross-app needs two workspace sides; a persisted snapshot is single-app"
                    .into(),
            );
        }
        let valid = &crate::engine::root_classification::ROOT_KIND_VALUES;
        if let Some(k) = self
            .entry_kinds
            .iter()
            .find(|k| !valid.contains(&k.as_str()))
        {
            return Some(format!(
                "diff: unknown --entry-kind '{k}'; valid: {}",
                valid.join(", ")
            ));
        }
        for spec in self.specs() {
            if spec.old.is_empty() || spec.new.is_empty() {
                return Some(format!(
                    "diff: --entry '{}': give a selector on each side of '='",
                    spec.text
                ));
            }
            for (side, file) in files.iter().enumerate() {
                // A plain member form next to a workspace side is read there
                // and its id carried; any other member form on a file is refused.
                let resolved_here = *file && (spec.paired || files[1 - side]);
                let half = spec.half(side);
                if resolved_here && is_member_form(half) {
                    return Some(format!(
                        "diff: --entry '{half}': a member form cannot be read on a snapshot file \
                         (the member name is hashed into the stable id); pass the stable id \
                         (`alsem explain <ws> <selector>` prints it), or use a workspace side"
                    ));
                }
            }
        }
        None
    }
}

/// A member-form selector (`Page X.action(Y)::OnAction`), which a snapshot
/// file cannot read: the member name is hashed into the stable id.
pub fn is_member_form(selector: &str) -> bool {
    use crate::engine::l5::selector_index::{split_member, split_signature};
    split_member(split_signature(selector).0).is_some()
}

/// One `--entry`: a selector for both sides, or `<old>=<new>` (an entry point
/// that moved or was renamed; the pair goes into the rename overlay).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntrySpec {
    pub text: String,
    pub old: String,
    pub new: String,
    pub paired: bool,
}

impl EntrySpec {
    /// Split on the first `=` outside AL quotes.
    pub fn parse(text: &str) -> EntrySpec {
        let mut quoted = false;
        for (i, c) in text.char_indices() {
            match c {
                '"' => quoted = !quoted,
                '=' if !quoted => {
                    return EntrySpec {
                        text: text.to_string(),
                        old: text[..i].trim().to_string(),
                        new: text[i + 1..].trim().to_string(),
                        paired: true,
                    };
                }
                _ => {}
            }
        }
        EntrySpec {
            text: text.to_string(),
            old: text.trim().to_string(),
            new: text.trim().to_string(),
            paired: false,
        }
    }

    /// The selector side 0 (old) or 1 (new) reads.
    pub fn half(&self, side: usize) -> &str {
        if side == 0 { &self.old } else { &self.new }
    }
}

/// A selector's result on one side.
#[derive(Debug, Clone)]
pub enum Found {
    /// The stable routine id, as that side spells it.
    Id(String),
    /// Nothing matched: that side's near names (human lines, JSON).
    Missing {
        lines: Vec<String>,
        hints: Map<String, Value>,
    },
}

/// What one side hands the view: per `--entry`, its half's result (`None`
/// when not resolved on this side: a plain selector carried from the
/// workspace side), and, on a workspace side, the model's display of every
/// root and every found routine (stable id -> display).
#[derive(Debug, Default)]
pub struct SideEntries {
    pub found: Vec<Option<Found>>,
    pub displays: HashMap<String, String>,
}

/// An ambiguous selector's error (exit 2), with every candidate.
fn ambiguous(selector: &str, candidates: &[String], side: &str) -> String {
    let mut lines = vec![format!(
        "diff: --entry '{selector}' matches {} routines on the {side} side; name one:",
        candidates.len()
    )];
    lines.extend(candidates.iter().map(|c| format!("  {c}")));
    lines.join("\n")
}

/// Resolve `selector` on a workspace side's model, with `query`'s resolver
/// and, on a miss, `query`'s near names. `Err`: ambiguous (exit 2).
pub fn resolve_on_model(
    model: &crate::program::model::workspace::Model,
    selector: &str,
    side: &str,
) -> Result<Found, String> {
    use crate::engine::l4::effect_query_cli::{OwnerIndex, Resolution, resolve_routine_selector};
    use crate::engine::l5::selector_index as si;
    let declaring =
        crate::program::model::declaring::DeclaringObjects::new(&model.workspace.objects);
    match resolve_routine_selector(model, &declaring, selector) {
        Resolution::Resolved(r) => Ok(Found::Id(r.stable_routine_id.clone())),
        Resolution::Ambiguous(c) => Err(ambiguous(selector, &c, side)),
        Resolution::Unmatched => {
            let names = crate::engine::l5::routine_rollup::RoutineNames::new(model, &[]);
            let owners = OwnerIndex::build(model);
            let hints = si::selector_hints(&names, |id| owners.object_key(id), selector);
            Ok(Found::Missing {
                lines: si::hint_lines(&hints, &[]),
                hints: si::hints_json(&hints),
            })
        }
    }
}

/// The model's display (the member form `explain` prints) of each of `ids`
/// that is a workspace routine.
pub fn model_displays<'i>(
    model: &crate::program::model::workspace::Model,
    ids: impl IntoIterator<Item = &'i str>,
) -> HashMap<String, String> {
    let wanted: HashSet<&str> = ids.into_iter().collect();
    let join = crate::engine::l4::effect_query_cli::RoutineJoin::build(model);
    let mut out = HashMap::new();
    for r in &model.workspace.routines {
        if wanted.contains(r.stable_routine_id.as_str()) && !out.contains_key(&r.stable_routine_id)
        {
            out.insert(r.stable_routine_id.clone(), join.of(r).canonical);
        }
    }
    out
}

/// The root routine ids a composed snapshot classifies.
pub fn root_ids(snap: &CborValue) -> Vec<&str> {
    snapshot_array(snap, "rootClassifications")
        .iter()
        .filter_map(|r| get_str(r, "routineId"))
        .collect()
}

/// The primary app's guid, lowercased (`apps[].role == primary`).
fn primary_app(snap: &CborValue) -> Option<String> {
    snapshot_array(snap, "apps")
        .iter()
        .find(|a| get_str(a, "role") == Some("primary"))
        .and_then(|a| get_str(a, "appGuid"))
        .map(str::to_ascii_lowercase)
}

/// `<app>:<Type>:<key>` of a routine id, and its type word.
pub(super) fn object_of(routine_id: &str) -> (&str, &str) {
    let object = routine_id.split('#').next().unwrap_or(routine_id);
    let ty = object.split(':').nth(1).unwrap_or("");
    (object, ty)
}

/// An object's display from a snapshot's identity table:
/// `Codeunit "Doc Send"`; the id when the table has no row for it.
fn object_display_of(display_of: impl Fn(&str) -> Option<String>, object_id: &str) -> String {
    let ty = object_id.split(':').nth(1).unwrap_or("");
    match display_of(object_id) {
        Some(name) => crate::engine::l4::effect_query_cli::object_display(ty, &name),
        None => object_id.to_string(),
    }
}

/// Resolve `selector` on a snapshot file with the identity cascade (the
/// workspace app's routines). A member form never reaches here
/// ([`RaiseArgs::refusal`]). `Err`: ambiguous (exit 2).
pub fn resolve_on_snapshot(snap: &CborValue, selector: &str, side: &str) -> Result<Found, String> {
    use crate::engine::l5::selector_index as si;
    let ids = super::indexes::identities_field(snap, "stableIds");
    let names = super::indexes::identities_field(snap, "displayNames");
    let text = |v: &CborValue| match v {
        CborValue::Text(s) => s.clone(),
        _ => String::new(),
    };
    let table = crate::engine::l5::snapshot::SnapshotIdentityTable {
        stable_ids: ids.iter().map(text).collect(),
        display_names: names.iter().map(text).collect(),
    };
    let by_id: HashMap<&str, &str> = table
        .stable_ids
        .iter()
        .map(String::as_str)
        .zip(table.display_names.iter().map(String::as_str))
        .collect();
    let display_of = |id: &str| by_id.get(id).map(|s| s.to_string());
    let primary = primary_app(snap);
    let idx = si::build_selector_indexes(&table, primary.as_deref());
    let (m, form) = si::resolve_selector(selector, &idx);
    let owner_key = |id: &str| {
        let (object, ty) = object_of(id);
        crate::engine::l4::effect_query_cli::object_key(ty, &display_of(object).unwrap_or_default())
    };
    let mut hits = si::narrow_to_owner(selector, form, m, owner_key);
    hits.sort();
    hits.dedup();
    match hits.len() {
        1 => Ok(Found::Id(hits.remove(0))),
        0 => {
            let is_primary = |id: &str| {
                crate::program::model::role::role_of_stable_id(primary.as_deref(), id)
                    == crate::program::model::role::Role::Primary
            };
            let rows = table
                .stable_ids
                .iter()
                .zip(&table.display_names)
                .filter(|(id, _)| id.contains('#') && is_primary(id.as_str()))
                .map(|(id, name)| {
                    (
                        object_display_of(display_of, object_of(id).0),
                        name.as_str(),
                    )
                });
            let hints = si::snapshot_selector_hints(rows, selector);
            Ok(Found::Missing {
                lines: si::hint_lines(&hints, &[]),
                hints: si::hints_json(&hints),
            })
        }
        _ => {
            let labels: Vec<String> = hits
                .iter()
                .map(|id| {
                    let name = display_of(id.as_str()).unwrap_or_default();
                    format!(
                        "{} (stable id {id})",
                        crate::engine::l4::effect_query_cli::owner_qualified(
                            &object_display_of(display_of, object_of(id).0),
                            &name
                        )
                    )
                })
                .collect();
            Err(ambiguous(selector, &labels, side))
        }
    }
}

/// The `--entry <old>=<new>` pairs whose halves both resolved, added to the
/// rename overlay. A pair the `--renames` file states otherwise (the same old
/// id to another new id, or another old id to the same new id) stops the run.
pub fn merge_pairs(
    overlay: &mut super::RenameOverlay,
    specs: &[EntrySpec],
    old: &SideEntries,
    new: &SideEntries,
) -> Result<(), String> {
    for (i, spec) in specs.iter().enumerate() {
        if !spec.paired {
            continue;
        }
        let (Some(Some(Found::Id(o))), Some(Some(Found::Id(n)))) =
            (old.found.get(i), new.found.get(i))
        else {
            continue;
        };
        if let Some(have) = overlay.get(o)
            && have != n
        {
            return Err(format!(
                "diff: --entry '{}' pairs {o} with {n}, but --renames pairs it with {have}",
                spec.text
            ));
        }
        if let Some((other, _)) = overlay.iter().find(|(k, v)| *v == n && *k != o) {
            return Err(format!(
                "diff: --entry '{}' pairs {o} with {n}, but --renames pairs {other} with it",
                spec.text
            ));
        }
        overlay.insert(o.clone(), n.clone());
    }
    Ok(())
}

// ── the view ────────────────────────────────────────────────────────────────

/// A row's state (design §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowState {
    Dropped,
    BecameUnknown,
    Gained,
    BecameKnown,
    /// An entry on the old side only (removed, or the new side's selector
    /// missed): an event it raised there. Never "dropped".
    RaisedBefore,
    /// An entry on the new side only: an event it raises. Never "gained".
    RaisedNow,
}

impl RowState {
    pub fn as_str(self) -> &'static str {
        match self {
            RowState::Dropped => "dropped",
            RowState::BecameUnknown => "became-unknown",
            RowState::Gained => "gained",
            RowState::BecameKnown => "became-known",
            RowState::RaisedBefore => "raised-before",
            RowState::RaisedNow => "raised-now",
        }
    }

    /// The view's own severity, which `--fail-on` reads (design §5). Unknown
    /// is not a finding.
    pub fn severity(self) -> Option<Severity> {
        match self {
            RowState::Dropped => Some(Severity::Medium),
            RowState::Gained => Some(Severity::Low),
            RowState::BecameUnknown | RowState::BecameKnown => Some(Severity::Info),
            RowState::RaisedBefore | RowState::RaisedNow => None,
        }
    }
}

/// A capability finding's row state: the loose policy's kind, and for a gain
/// the old side's coverage (a gain over an unknown old side became known).
pub fn row_state(kind: DiffKind, old_coverage: &str) -> Option<RowState> {
    match kind {
        DiffKind::CapabilityLost => Some(RowState::Dropped),
        DiffKind::CapabilityLostUnderCoverage => Some(RowState::BecameUnknown),
        DiffKind::CapabilityGainedEventPublish if old_coverage == "complete" => {
            Some(RowState::Gained)
        }
        DiffKind::CapabilityGainedEventPublish => Some(RowState::BecameKnown),
        _ => None,
    }
}

/// Whether a capability fact (or a finding's details) is a raise.
fn is_raise(op: Option<&str>, resource_kind: Option<&str>) -> bool {
    op == Some("publish") && resource_kind == Some("event")
}

/// Where an entry point stands after pairing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    Present,
    Added,
    Removed,
    MissingOld,
    MissingNew,
    /// ENG-1237: on one side only, and the other has an object that is not read: it may be in it.
    NotKnown,
}

impl EntryStatus {
    fn as_str(self) -> &'static str {
        match self {
            EntryStatus::Present => "present",
            EntryStatus::Added => "added",
            EntryStatus::Removed => "removed",
            EntryStatus::MissingOld => "missing-old",
            EntryStatus::MissingNew => "missing-new",
            EntryStatus::NotKnown => "not-known",
        }
    }

    fn row(self) -> &'static str {
        match self {
            EntryStatus::Present => "",
            EntryStatus::Added => "entry-added",
            EntryStatus::Removed => "entry-removed",
            EntryStatus::MissingOld => "entry-missing-old",
            EntryStatus::MissingNew => "entry-missing-new",
            EntryStatus::NotKnown => "entry-not-known",
        }
    }

    /// Removed or missing may hide drops (medium); an added entry point's
    /// raises are new (low, as a gain).
    pub fn severity(self) -> Option<Severity> {
        match self {
            EntryStatus::Present | EntryStatus::NotKnown => None,
            EntryStatus::Added => Some(Severity::Low),
            EntryStatus::Removed | EntryStatus::MissingOld | EntryStatus::MissingNew => {
                Some(Severity::Medium)
            }
        }
    }
}

/// An event, named from the declarations.
#[derive(Debug, Clone)]
struct EventName {
    /// The fact's `resourceId`.
    id: String,
    name: String,
    publisher: String,
    in_workspace: bool,
    /// Declared on the old side and not on the new one.
    publisher_removed: bool,
}

#[derive(Debug, Clone)]
struct Row {
    state: RowState,
    event: EventName,
    finding_id: Option<String>,
}

/// One side's coverage of an entry.
#[derive(Debug, Clone)]
struct SideCoverage {
    status: String,
    reasons: Vec<String>,
    holes: Vec<String>,
}

#[derive(Debug, Clone)]
struct EntryView {
    subject: Option<String>,
    selector: Option<String>,
    display: String,
    anchor: Option<String>,
    status: EntryStatus,
    hint_lines: Vec<String>,
    hints: Option<Map<String, Value>>,
    coverage: [Option<SideCoverage>; 2],
    rows: Vec<Row>,
    unchanged: usize,
    /// A present entry whose coverage is incomplete on either side: which
    /// (`old`, `new`, `both`). An event not listed may then be raised there, so
    /// the entry never reads "no change" (Fable r1 P2-2).
    unchanged_unknown: Option<&'static str>,
    /// Dependency events left out (cross-app without `--all-events`), per state.
    dependency: Option<BTreeMap<&'static str, usize>>,
}

/// The computed view.
pub struct RaiseView {
    universe: String,
    fatal: bool,
    diagnostics: Vec<super::DiffDiagnostic>,
    entries: Vec<EntryView>,
    dependency_counted: bool,
}

/// What the view is asked, besides the two snapshots.
pub struct RaiseRequest<'a> {
    pub args: &'a RaiseArgs,
    pub specs: &'a [EntrySpec],
    pub old: &'a SideEntries,
    pub new: &'a SideEntries,
}

/// One side's indexes over its snapshot that `DiffIndexes` does not keep.
struct SideSnap<'a> {
    /// The fact's event key (`encode_event_id` of the publisher object) -> the
    /// name as declared.
    decls: HashMap<String, String>,
    /// `callsiteResolutions` by `from`.
    sites: HashMap<&'a str, Vec<&'a CborValue>>,
    /// (routine, call site) -> every `callsiteIndex` row marks it unreachable
    /// (#288, as `DeadSites` reads the model).
    /// shortcut: `callsiteIndex` has no row for an unresolved call, so a dead
    /// unresolved call (after `exit`) is still named as a hole here, as `prove`
    /// lists it as a blocker; upgrade when the snapshot carries the control
    /// context of every ledger row (ENG-302).
    dead: HashMap<(&'a str, &'a str), bool>,
}

impl<'a> SideSnap<'a> {
    fn of(snap: &'a CborValue) -> SideSnap<'a> {
        let mut decls = HashMap::new();
        for d in snapshot_array(snap, "eventDeclarations") {
            if get_str(d, "kind") != Some("publisher") {
                continue;
            }
            let Some(event_id) = get_str(d, "eventId") else {
                continue;
            };
            // `<app>:<Type>:<id>::<Name>::<signature>`
            let Some((object, rest)) = event_id.split_once("::") else {
                continue;
            };
            let name = rest.rsplit_once("::").map_or(rest, |(n, _)| n);
            // The fact's own key (`encode_event_id`: the name in the identifier fold).
            let key =
                crate::program::model::events::encode_event_id(&object.replace(':', "/"), name);
            decls.insert(key, name.to_string());
        }
        let mut sites: HashMap<&str, Vec<&CborValue>> = HashMap::new();
        for r in snapshot_array(snap, "callsiteResolutions") {
            if let Some(from) = get_str(r, "from") {
                sites.entry(from).or_default().push(r);
            }
        }
        let mut dead: HashMap<(&str, &str), bool> = HashMap::new();
        for c in snapshot_array(snap, "callsiteIndex") {
            let (Some(routine), Some(site)) = (get_str(c, "routine"), get_str(c, "callsiteId"))
            else {
                continue;
            };
            let unreachable = get_str(c, "controlContext") == Some("unreachable");
            *dead.entry((routine, site)).or_insert(true) &= unreachable;
        }
        SideSnap { decls, sites, dead }
    }

    /// The listed, live call-site rows of `routine` (`unresolved_cone::is_listed`).
    fn holes_of(&self, routine: &str) -> Vec<&'a CborValue> {
        let listed = |r: &CborValue| {
            let open_world = match r {
                CborValue::Map(m) => match m.get("openWorld") {
                    Some(CborValue::Bool(b)) => Some(*b),
                    _ => None,
                },
                _ => None,
            };
            crate::engine::l5::unresolved_cone::is_listed_parts(
                get_str(r, "status").unwrap_or(""),
                open_world,
                get_array(r, "unresolvedCandidates").is_none_or(<[CborValue]>::is_empty),
            )
        };
        let dead = |r: &CborValue| {
            get_str(r, "callsiteId")
                .and_then(|s| self.dead.get(&(routine, s)))
                .copied()
                .unwrap_or(false)
        };
        self.sites
            .get(routine)
            .map(|rows| {
                rows.iter()
                    .copied()
                    .filter(|r| listed(r) && !dead(r))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The text for a hole routine with no listed call site, from its own
/// record's reasons (holes keyed by operation, or no body).
fn fallback_hole(reasons: &[String]) -> String {
    for (reason, text) in [
        ("opaque-dependency", "no body"),
        ("parse-incomplete", "parse failed"),
        (
            crate::engine::l4::combined_graph::RECORD_TABLE_UNRESOLVED,
            "record operation on an unknown table",
        ),
        (
            crate::engine::l4::combined_graph::UNREADABLE_SUBSCRIBER,
            "subscriber that cannot be read",
        ),
        (
            crate::engine::l4::combined_graph::SOURCE_LOST,
            "code lost to a parse error",
        ),
        (
            crate::engine::l4::combined_graph::EXPRESSION_NOT_FOLLOWED,
            "object run with expressions not followed",
        ),
        (
            crate::engine::l4::combined_graph::CALL_VARIES_BY_BUILD,
            "call that varies by build",
        ),
        (
            crate::engine::l4::combined_graph::STATEMENT_VARIES_BY_BUILD,
            "statement that varies by build",
        ),
        (
            crate::engine::l4::combined_graph::PAGE_SAVE_UNDECIDED,
            "page save of a row that may have no change",
        ),
    ] {
        if reasons.iter().any(|r| r == reason) {
            return text.to_string();
        }
    }
    let varies = |r: &String| crate::program::model::workspace::NamesVary::of_reason(r);
    if let Some(why) = reasons.iter().find_map(varies) {
        return why.text().to_string();
    }
    reasons.join(", ")
}

fn strings(v: Option<&[CborValue]>) -> Vec<String> {
    v.unwrap_or(&[])
        .iter()
        .filter_map(|x| match x {
            CborValue::Text(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// The capability findings that are raises, by (normalized subject, event id):
/// each one's row state and id. Indexed once, so `--raises` on a large app
/// does not scan every finding per (entry, event) (Fable r1 P3-2).
fn raise_findings(result: &DiffEngineResult) -> HashMap<(&str, &str), (RowState, &str)> {
    let mut out = HashMap::new();
    for f in &result.findings {
        if f.category != DiffCategory::Capabilities {
            continue;
        }
        let detail = |k: &str| {
            f.details.iter().find_map(|(key, v)| match v {
                CborValue::Text(s) if key == k => Some(s.as_str()),
                _ => None,
            })
        };
        let (Some(resource_id), true) = (
            detail("resourceId"),
            is_raise(detail("op"), detail("resourceKind")),
        ) else {
            continue;
        };
        let old = f
            .coverage_state
            .as_ref()
            .map_or("unknown", |c| c.0.as_str());
        if let Some(state) = row_state(f.kind, old) {
            out.insert(
                (f.subject.normalized_stable_id.as_str(), resource_id),
                (state, f.id.as_str()),
            );
        }
    }
    out
}

/// The view's context: the engine's result and indexes, each side's extra
/// indexes, and the request.
struct Cx<'a, 'ix> {
    /// The raise findings by (normalized subject, event id), built once
    /// ([`raise_findings`]).
    findings: HashMap<(&'a str, &'a str), (RowState, &'a str)>,
    ix: &'a DiffIndexes<'ix>,
    sides: [SideSnap<'a>; 2],
    primary: Option<String>,
    req: &'a RaiseRequest<'a>,
    /// Old-side displays and root anchors keyed by the normalized id.
    old_displays: HashMap<String, String>,
    anchors: HashMap<String, String>,
    /// Each side's root rows as that side spells the id: (id, kinds).
    root_rows: [Vec<(String, Vec<String>)>; 2],
    /// [`super::passes::not_comparable`].
    not_comparable: std::collections::BTreeSet<String>,
}

impl Cx<'_, '_> {
    /// A side's routine display from its identity table (the bare routine
    /// name), or the id when there is no row.
    fn routine_name(&self, side: usize, id: &str) -> String {
        let got = if side == 1 {
            self.ix.new_display_by_stable_id.get(id)
        } else {
            self.ix
                .old_display_by_stable_id
                .get(&self.ix.normalize_old(id))
        };
        got.cloned().unwrap_or_else(|| id.to_string())
    }

    fn coverage(&self, side: usize, subject: &str) -> Option<&CborValue> {
        if side == 1 {
            self.ix.new_coverage_by_subject.get(subject).copied()
        } else {
            self.ix.old_coverage_by_subject.get(subject).copied()
        }
    }

    fn present(&self, side: usize, subject: &str) -> bool {
        if side == 1 {
            self.ix.new_display_by_stable_id.contains_key(subject)
                || self.ix.new_coverage_by_subject.contains_key(subject)
        } else {
            self.ix.old_display_by_stable_id.contains_key(subject)
                || self.ix.old_coverage_by_subject.contains_key(subject)
        }
    }

    /// The side's coverage of `subject` (a normalized id), its holes named.
    fn side_coverage(&self, side: usize, subject: &str) -> SideCoverage {
        let Some(rec) = self.coverage(side, subject) else {
            return SideCoverage {
                status: "unknown".into(),
                reasons: vec!["no coverage record".into()],
                holes: Vec::new(),
            };
        };
        let status = get_str(rec, "inheritedStatus")
            .unwrap_or("unknown")
            .to_string();
        let reasons = strings(get_array(rec, "reasons"));
        let mut holes = Vec::new();
        for target in strings(get_array(rec, "unknownTargets")) {
            let name = self.routine_name(side, &target);
            let rows = self.sides[side].holes_of(&target);
            if rows.is_empty() {
                let key = if side == 1 {
                    target.clone()
                } else {
                    self.ix.normalize_old(&target)
                };
                let own = self
                    .coverage(side, &key)
                    .map(|r| strings(get_array(r, "reasons")))
                    .unwrap_or_default();
                holes.push(format!("{name}: {}", fallback_hole(&own)));
            }
            for r in rows {
                holes.push(format!(
                    "{} in {name} ({})",
                    get_str(r, "calleeDisplay").unwrap_or("?"),
                    get_str(r, "status").unwrap_or("?")
                ));
            }
        }
        SideCoverage {
            status,
            reasons,
            holes,
        }
    }

    /// `subject`'s raises on a side: the `resourceId`s of its publish facts,
    /// in fact order.
    fn raises(&self, side: usize, subject: &str) -> IndexMap<String, ()> {
        let facts = if side == 1 {
            self.ix.new_capability_facts_by_subject.get(subject)
        } else {
            self.ix.old_capability_facts_by_subject.get(subject)
        };
        let mut out = IndexMap::new();
        for f in facts.map(Vec::as_slice).unwrap_or(&[]) {
            if is_raise(get_str(f, "op"), get_str(f, "resourceKind"))
                && let Some(id) = get_str(f, "resourceId")
            {
                out.insert(id.to_string(), ());
            }
        }
        out
    }

    fn event(&self, resource_id: &str) -> EventName {
        let key = resource_id;
        let (object_part, lower_name) = resource_id
            .rsplit_once("/event/")
            .unwrap_or((resource_id, ""));
        let mut parts = object_part.splitn(3, '/');
        let (app, ty, num) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        let object_id = format!("{app}:{ty}:{num}");
        let declared_new = self.sides[1].decls.get(key);
        let declared_old = self.sides[0].decls.get(key);
        let ix = self.ix;
        let display_of = |id: &str| {
            ix.new_display_by_stable_id
                .get(id)
                .or_else(|| ix.old_display_by_stable_id.get(id))
                .cloned()
        };
        EventName {
            id: resource_id.to_string(),
            name: declared_new
                .or(declared_old)
                .cloned()
                .unwrap_or_else(|| lower_name.to_string()),
            publisher: object_display_of(display_of, &object_id),
            in_workspace: self
                .primary
                .as_deref()
                .is_none_or(|p| app.eq_ignore_ascii_case(p)),
            publisher_removed: declared_new.is_none() && declared_old.is_some(),
        }
    }

    /// The display of an entry: the model's (either workspace side), else
    /// `<object>::<routine>` from the identities.
    fn entry_display(&self, subject: &str) -> (String, Option<String>) {
        let anchor = self.anchors.get(subject).cloned();
        if let Some(d) = self
            .req
            .new
            .displays
            .get(subject)
            .or_else(|| self.old_displays.get(subject))
        {
            return (d.clone(), anchor);
        }
        let (object, _) = object_of(subject);
        let ix = self.ix;
        let display_of = |id: &str| {
            ix.new_display_by_stable_id
                .get(id)
                .or_else(|| ix.old_display_by_stable_id.get(id))
                .cloned()
        };
        let display = crate::engine::l4::effect_query_cli::owner_qualified(
            &object_display_of(display_of, object),
            &ix.display_for(subject),
        );
        match anchor {
            Some(a) => (display, Some(a)),
            // Without an anchor two member triggers would print alike.
            None => (format!("{display} ({subject})"), None),
        }
    }

    /// The row state and finding id for (subject, event), if a finding backs it.
    fn finding(&self, subject: &str, resource_id: &str) -> Option<(RowState, String)> {
        self.findings
            .get(&(subject, resource_id))
            .map(|(s, id)| (*s, id.to_string()))
    }

    fn entry(
        &self,
        subject: Option<&str>,
        status: EntryStatus,
        selector: Option<&str>,
        missing: Option<&Found>,
    ) -> EntryView {
        let (display, anchor) = match subject {
            Some(s) => self.entry_display(s),
            None => (selector.unwrap_or_default().to_string(), None),
        };
        let (hint_lines, hints) = match missing {
            Some(Found::Missing { lines, hints }) => (lines.clone(), Some(hints.clone())),
            _ => (Vec::new(), None),
        };
        let mut view = EntryView {
            subject: subject.map(str::to_string),
            selector: selector.map(str::to_string),
            display,
            anchor,
            status,
            hint_lines,
            hints,
            coverage: [None, None],
            rows: Vec::new(),
            unchanged: 0,
            unchanged_unknown: None,
            dependency: None,
        };
        let Some(subject) = subject else {
            return view;
        };
        let on = |side: usize| self.present(side, subject);
        for side in 0..2 {
            if on(side) {
                view.coverage[side] = Some(self.side_coverage(side, subject));
            }
        }
        let (old, new) = (self.raises(0, subject), self.raises(1, subject));
        let mut rows: Vec<Row> = Vec::new();
        let mut unchanged: Vec<String> = Vec::new();
        match status {
            EntryStatus::Present => {
                for v in old
                    .keys()
                    .chain(new.keys().filter(|k| !old.contains_key(*k)))
                {
                    if old.contains_key(v) && new.contains_key(v) {
                        unchanged.push(v.clone());
                        continue;
                    }
                    let found = self.finding(subject, v);
                    // The capabilities pass makes a finding for every one-sided
                    // publish fact; without one the event would vanish silently.
                    // ENG-1237: `take_not_comparable` took it, so the change is not known.
                    let taken = !self.not_comparable.is_empty();
                    debug_assert!(
                        found.is_some() || taken,
                        "a one-sided raise with no finding: {v}"
                    );
                    let (state, finding_id) = match found {
                        Some((state, id)) => (state, Some(id)),
                        None if !taken => continue,
                        None if old.contains_key(v) => (RowState::BecameUnknown, None),
                        None => (RowState::BecameKnown, None),
                    };
                    rows.push(Row {
                        state,
                        event: self.event(v),
                        finding_id,
                    });
                }
                let complete = |s: usize| {
                    view.coverage[s]
                        .as_ref()
                        .is_some_and(|c| c.status == "complete")
                };
                view.unchanged_unknown = match (complete(0), complete(1)) {
                    (true, true) => None,
                    (false, true) => Some("old"),
                    (true, false) => Some("new"),
                    (false, false) => Some("both"),
                };
            }
            _ => {
                // One side only: its events are listed, never dropped/gained.
                for v in old.keys().filter(|_| on(0)) {
                    rows.push(Row {
                        state: RowState::RaisedBefore,
                        event: self.event(v),
                        finding_id: None,
                    });
                }
                for v in new
                    .keys()
                    .filter(|_| on(1) && status != EntryStatus::Removed)
                {
                    rows.push(Row {
                        state: RowState::RaisedNow,
                        event: self.event(v),
                        finding_id: None,
                    });
                }
            }
        }
        // Cross-app without --all-events: dependency events are counted, not listed.
        if self.req.args.cross_app && !self.req.args.all_events {
            let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
            rows.retain(|r| {
                if r.event.in_workspace {
                    return true;
                }
                *counts.entry(r.state.as_str()).or_default() += 1;
                false
            });
            unchanged.retain(|v| {
                if self.event(v).in_workspace {
                    return true;
                }
                *counts.entry("unchanged").or_default() += 1;
                false
            });
            view.dependency = Some(counts);
        }
        rows.sort_by(|a, b| {
            (a.state, &a.event.name, &a.event.id).cmp(&(b.state, &b.event.name, &b.event.id))
        });
        view.rows = rows;
        view.unchanged = unchanged.len();
        view
    }

    /// The `--entry` entries, then the root-kind entries, each subject once.
    fn entries(&self) -> Vec<EntryView> {
        let ix = self.ix;
        let req = self.req;
        let mut out: Vec<EntryView> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let status_of = |s: &str| match (self.present(0, s), self.present(1, s)) {
            (true, true) => EntryStatus::Present,
            _ if self.not_comparable.contains(object_of(s).0) => EntryStatus::NotKnown,
            (true, false) => EntryStatus::Removed,
            _ => EntryStatus::Added,
        };
        for (i, spec) in req.specs.iter().enumerate() {
            let old = req.old.found.get(i).and_then(Option::as_ref);
            let new = req.new.found.get(i).and_then(Option::as_ref);
            let old_id = match old {
                Some(Found::Id(x)) => Some(ix.normalize_old(x)),
                _ => None,
            };
            let new_id = match new {
                Some(Found::Id(y)) => Some(y.clone()),
                _ => None,
            };
            // A selector that misses on one side is never read as an entry
            // point that was added or removed.
            let missing = match (old, new) {
                (Some(m @ Found::Missing { .. }), _) => Some((EntryStatus::MissingOld, m)),
                (_, Some(m @ Found::Missing { .. })) => Some((EntryStatus::MissingNew, m)),
                _ => None,
            };
            if let Some((status, m)) = missing {
                let subject = new_id.as_deref().or(old_id.as_deref());
                seen.extend(subject.map(str::to_string));
                out.push(self.entry(subject, status, Some(&spec.text), Some(m)));
                continue;
            }
            // Mixed mode: a member form is read on the workspace side only and
            // its id carried. Absent on the snapshot side, the entry is not
            // known to be new or gone there: missing, never added or removed.
            let carried = match (old, new, &old_id, &new_id) {
                (None, Some(_), _, Some(s)) if !self.present(0, s) => {
                    Some((EntryStatus::MissingOld, s.clone()))
                }
                (Some(_), None, Some(s), _) if !self.present(1, s) => {
                    Some((EntryStatus::MissingNew, s.clone()))
                }
                _ => None,
            };
            if let Some((status, s)) = carried {
                let m = Found::Missing {
                    lines: vec![
                        "the member form could not be looked up on the snapshot side; pass the \
                         stable id, or use a workspace side"
                            .to_string(),
                    ],
                    hints: Map::new(),
                };
                seen.insert(s.clone());
                out.push(self.entry(Some(&s), status, Some(&spec.text), Some(&m)));
                continue;
            }
            for s in [old_id, new_id].into_iter().flatten() {
                if seen.insert(s.clone()) {
                    out.push(self.entry(Some(&s), status_of(&s), Some(&spec.text), None));
                }
            }
        }
        if !req.args.entry_kinds.is_empty() || req.args.raises {
            // The union of both sides' roots, old ids normalized first.
            let mut roots: Vec<(String, String)> = Vec::new();
            for side in [0usize, 1] {
                let snap_roots = &self.root_rows[side];
                for (id, kinds) in snap_roots {
                    let id = if side == 0 {
                        ix.normalize_old(id)
                    } else {
                        id.to_string()
                    };
                    let kind_ok = req.args.raises
                        || kinds
                            .iter()
                            .any(|k| req.args.entry_kinds.iter().any(|w| w == k));
                    let primary = crate::program::model::role::role_of_stable_id(
                        self.primary.as_deref(),
                        &id,
                    ) == crate::program::model::role::Role::Primary;
                    if kind_ok && primary && !seen.contains(&id) {
                        seen.insert(id.clone());
                        roots.push((self.entry_display(&id).0, id));
                    }
                }
            }
            roots.sort();
            for (_, id) in roots {
                out.push(self.entry(Some(&id), status_of(&id), None, None));
            }
        }
        out
    }
}

/// Build the view inside the diff engine call ([`super::diff_with`]).
pub fn build_view(
    result: &DiffEngineResult,
    ix: &DiffIndexes<'_>,
    old_snap: &CborValue,
    new_snap: &CborValue,
    req: &RaiseRequest<'_>,
) -> RaiseView {
    let mut anchors: HashMap<String, String> = HashMap::new();
    let mut root_rows: [Vec<(String, Vec<String>)>; 2] = [Vec::new(), Vec::new()];
    for (side, snap) in [old_snap, new_snap].into_iter().enumerate() {
        for r in snapshot_array(snap, "rootClassifications") {
            let Some(id) = get_str(r, "routineId") else {
                continue;
            };
            root_rows[side].push((id.to_string(), strings(get_array(r, "kinds"))));
            let key = if side == 0 {
                ix.normalize_old(id)
            } else {
                id.to_string()
            };
            let anchor = match r {
                CborValue::Map(m) => m.get("sourceAnchor"),
                _ => None,
            };
            let unit = anchor.and_then(|a| get_str(a, "sourceUnitId"));
            let line = anchor.and_then(|a| match a {
                CborValue::Map(m) => match m.get("range") {
                    Some(CborValue::Map(rg)) => match rg.get("startLine") {
                        Some(CborValue::Int(n)) => Some(*n),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            });
            if let (Some(unit), Some(line)) = (unit, line) {
                let unit = unit.strip_prefix("ws:").unwrap_or(unit);
                // New side first: insert only when absent, new before old.
                if side == 1 || !anchors.contains_key(&key) {
                    anchors.insert(key, format!("{unit}:{line}"));
                }
            }
        }
    }
    let old_displays = req
        .old
        .displays
        .iter()
        .map(|(id, d)| (ix.normalize_old(id), d.clone()))
        .collect();
    let cx = Cx {
        findings: raise_findings(result),
        ix,
        not_comparable: super::passes::not_comparable(ix, [old_snap, new_snap]),
        sides: [SideSnap::of(old_snap), SideSnap::of(new_snap)],
        primary: primary_app(new_snap).or_else(|| primary_app(old_snap)),
        req,
        old_displays,
        anchors,
        root_rows,
    };
    let entries = cx.entries();
    let universe = get_str(new_snap, "analysisUniverse")
        .unwrap_or("single-app")
        .to_string();
    RaiseView {
        universe,
        fatal: false,
        diagnostics: result.diagnostics.clone(),
        entries,
        dependency_counted: !req.args.cross_app || req.args.all_events,
    }
}

impl RaiseView {
    /// A fatal preflight: the diagnostics only, exit 1.
    pub fn of_fatal(result: &DiffEngineResult) -> RaiseView {
        RaiseView {
            universe: String::new(),
            fatal: true,
            diagnostics: result.diagnostics.clone(),
            entries: Vec::new(),
            dependency_counted: true,
        }
    }

    /// Every severity `--fail-on` reads: rows, entry statuses, and the
    /// unchanged-unknown note (info). Dependency events left out of the list
    /// are not counted (their line says so).
    fn severities(&self) -> impl Iterator<Item = Severity> + '_ {
        self.entries.iter().flat_map(|e| {
            e.rows
                .iter()
                .filter_map(|r| r.state.severity())
                .chain(e.status.severity())
                .chain(e.unchanged_unknown.map(|_| Severity::Info))
        })
    }

    pub fn exit_code(&self, fail_on: Option<Severity>) -> u8 {
        if self.fatal {
            return 1;
        }
        let Some(t) = fail_on else {
            return 0;
        };
        u8::from(self.severities().any(|s| s.rank() <= t.rank()))
    }

    pub fn render(&self, format: &str, driver_version: &str, deterministic: bool) -> String {
        match format {
            "json" => self.render_json(driver_version, deterministic),
            _ => self.render_human(),
        }
    }

    fn render_human(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        if !self.diagnostics.is_empty() {
            lines.push("diagnostics:".to_string());
            for d in &self.diagnostics {
                lines.push(format!(
                    "  {}: {}",
                    d.kind,
                    super::format::diagnostic_json_inline(d)
                ));
            }
            lines.push(String::new());
        }
        if self.fatal {
            lines.push("the diff did not run (fatal preflight); no raise is compared".into());
            return format!("{}\n", lines.join("\n"));
        }
        if self.entries.is_empty() {
            lines.push("no entry point selected".into());
        }
        for e in &self.entries {
            render_entry(e, &mut lines);
            lines.push(String::new());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        format!("{}\n", lines.join("\n"))
    }

    fn render_json(&self, driver_version: &str, deterministic: bool) -> String {
        let diagnostics: Vec<Value> = self
            .diagnostics
            .iter()
            .map(|d| {
                let text = crate::engine::l5::snapshot_full::to_sorted_json(
                    &super::format::diagnostic_to_cbor(d),
                );
                serde_json::from_str(&text).unwrap_or(Value::Null)
            })
            .collect();
        let entries: Vec<Value> = self.entries.iter().map(entry_json).collect();
        let universe = (!self.fatal).then(|| self.universe.clone());
        let mut limits: Vec<&str> = LIMITS.to_vec();
        if self.universe == "single-app" {
            limits.push(SINGLE_APP_LIMIT);
        }
        let payload = json!({
            "analysisUniverse": universe,
            "fatal": self.fatal,
            "limits": limits,
            "diagnostics": diagnostics,
            "dependencyEventsCountedByFailOn": self.dependency_counted,
            "entries": entries,
        });
        let env = json!({
            "kind": "diff-raises",
            "schemaVersion": "1.0.0",
            "alsemVersion": driver_version,
            "deterministic": deterministic,
            "generatedAt": crate::engine::gate::format_json::pinned_or_now_iso8601(deterministic),
            "diagnostics": [],
            "payload": payload,
        });
        crate::engine::gate::format_json::serialize_document_value(env)
    }
}

/// The hole lines a human row shows: up to 3, then "+N more".
fn hole_text(holes: &[String]) -> String {
    let mut shown: Vec<String> = holes.iter().take(3).cloned().collect();
    if holes.len() > 3 {
        shown.push(format!("+{} more", holes.len() - 3));
    }
    shown.join("; ")
}

fn event_label(r: &Row, width: usize) -> String {
    let mut s = format!(
        "{:<width$}  ({})",
        r.event.name,
        r.event.publisher,
        width = width
    );
    if r.state == RowState::Dropped && r.event.publisher_removed {
        s.push_str(" (publisher removed)");
    }
    if !r.event.in_workspace {
        s.push_str(" (declared outside the workspace)");
    }
    s
}

fn render_entry(e: &EntryView, lines: &mut Vec<String>) {
    let head = match &e.anchor {
        Some(a) => format!("{} @ {a}", e.display),
        None => e.display.clone(),
    };
    lines.push(head);
    // The longest state words (`entry-missing-old`, `unchanged-unknown`) are 17.
    let state = |s: &str| format!("  {s:<17} ");
    let indent = " ".repeat(20);
    match e.status {
        EntryStatus::Present => {}
        EntryStatus::NotKnown => lines.push(format!(
            "{}on one side only; the other has an object that is not read, because `#if` cuts its header",
            state(e.status.row())
        )),
        EntryStatus::Removed => lines.push(format!(
            "{}not on the new side; if it moved, pair it: --entry '{}=<new selector>'",
            state(e.status.row()),
            e.selector.as_deref().unwrap_or(&e.display)
        )),
        EntryStatus::Added => lines.push(format!(
            "{}not on the old side; if it moved, pair it: --entry '<old selector>={}'",
            state(e.status.row()),
            e.selector.as_deref().unwrap_or(&e.display)
        )),
        EntryStatus::MissingOld | EntryStatus::MissingNew => {
            let side = if e.status == EntryStatus::MissingOld {
                "old"
            } else {
                "new"
            };
            lines.push(format!(
                "{}'{}' matches no routine on the {side} side",
                state(e.status.row()),
                e.selector.as_deref().unwrap_or_default()
            ));
            lines.extend(e.hint_lines.iter().map(|l| format!("{indent}{l}")));
        }
    }
    let width = e.rows.iter().map(|r| r.event.name.len()).max().unwrap_or(0);
    let holes = |side: usize| e.coverage[side].as_ref().map_or(&[][..], |c| &c.holes[..]);
    let mut last: Option<RowState> = None;
    let flush = |last: Option<RowState>, lines: &mut Vec<String>| match last {
        Some(RowState::BecameUnknown) if !holes(1).is_empty() => lines.push(format!(
            "{indent}may still be raised through: {}",
            hole_text(holes(1))
        )),
        Some(RowState::BecameKnown) if !holes(0).is_empty() => lines.push(format!(
            "{indent}was unknown through: {}",
            hole_text(holes(0))
        )),
        _ => {}
    };
    for r in &e.rows {
        if last.is_some() && last != Some(r.state) {
            flush(last, lines);
        }
        lines.push(format!(
            "{}{}",
            state(r.state.as_str()),
            event_label(r, width)
        ));
        last = Some(r.state);
    }
    flush(last, lines);
    if e.status == EntryStatus::Present {
        let only_unchanged = e.rows.is_empty() && e.unchanged_unknown.is_none();
        if only_unchanged && e.dependency.as_ref().is_none_or(BTreeMap::is_empty) {
            lines.push(match e.unchanged {
                0 => "  no change: raises no event".to_string(),
                1 => "  no change: raises the same 1 event".to_string(),
                n => format!("  no change: raises the same {n} events"),
            });
        } else if e.unchanged > 0 {
            let noun = if e.unchanged == 1 { "event" } else { "events" };
            lines.push(format!("{}{} {noun}", state("unchanged"), e.unchanged));
        }
        if let Some(sides) = e.unchanged_unknown {
            let (text, side) = match sides {
                "old" => ("the old side", 0),
                "new" => ("the new side", 1),
                _ => ("both sides", 1),
            };
            lines.push(format!(
                "{}coverage is incomplete on {text}; an event not listed may be raised there",
                state("unchanged-unknown")
            ));
            // Holes a became-unknown / became-known row already named are not repeated.
            let shown = match side {
                1 => RowState::BecameUnknown,
                _ => RowState::BecameKnown,
            };
            if !e.rows.iter().any(|r| r.state == shown) && !holes(side).is_empty() {
                lines.push(format!(
                    "{indent}unknown through: {}",
                    hole_text(holes(side))
                ));
            }
        }
    }
    if let Some(dep) = e.dependency.as_ref().filter(|d| !d.is_empty()) {
        let each: Vec<String> = dep.iter().map(|(s, n)| format!("{n} {s}")).collect();
        let total: usize = dep.values().sum();
        lines.push(format!(
            "  +{total} dependency events: {} (not counted by --fail-on; pass --all-events)",
            each.join(", ")
        ));
    }
}

fn coverage_json(c: &Option<SideCoverage>) -> Value {
    match c {
        None => Value::Null,
        // The list is capped (a `--raises` payload on a large app); the count is not.
        Some(c) => json!({
            "status": c.status,
            "reasons": c.reasons,
            "holes": c.holes.iter().take(JSON_HOLES_MAX).collect::<Vec<_>>(),
            "holesTotal": c.holes.len(),
        }),
    }
}

fn entry_json(e: &EntryView) -> Value {
    let mut rows: Vec<Value> = e
        .rows
        .iter()
        .map(|r| {
            json!({
                "state": r.state.as_str(),
                "severity": r.state.severity().map(Severity::as_str),
                "eventId": r.event.id,
                "eventName": r.event.name,
                "publisherObject": r.event.publisher,
                "declaredInWorkspace": r.event.in_workspace,
                "publisherRemoved": (r.state == RowState::Dropped && r.event.publisher_removed)
                    .then_some(true),
                "findingId": r.finding_id,
            })
        })
        .collect();
    if let Some(sides) = e.unchanged_unknown {
        rows.push(json!({"state": "unchanged-unknown", "severity": "info", "sides": sides}));
    }
    json!({
        "entry": {
            "stableId": e.subject,
            "display": e.display,
            "anchor": e.anchor,
            "selector": e.selector,
        },
        "status": e.status.as_str(),
        "severity": e.status.severity().map(Severity::as_str),
        "selectorHints": e.hints,
        "coverage": {"old": coverage_json(&e.coverage[0]), "new": coverage_json(&e.coverage[1])},
        "rows": rows,
        "unchanged": e.unchanged,
        "dependencyEvents": e.dependency.as_ref().map(|d| json!(d)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_spec_splits_on_the_first_unquoted_equals() {
        let s = EntrySpec::parse(r#"Codeunit "A=B"::Send=Codeunit New::Send"#);
        assert!(s.paired);
        assert_eq!(s.old, r#"Codeunit "A=B"::Send"#);
        assert_eq!(s.new, "Codeunit New::Send");
        let p = EntrySpec::parse(r#"Codeunit "A=B"::Send"#);
        assert!(!p.paired);
        assert_eq!(
            (p.old.as_str(), p.new.as_str()),
            (p.text.as_str(), p.text.as_str())
        );
    }

    /// The state table (design §5): a loss is dropped only under a complete
    /// new side (the policy's kind), and a gain over an unknown old side is
    /// became-known. Breaks: map `CapabilityLostUnderCoverage` to `Dropped`
    /// (proof 1), or drop the `old_coverage` guard (proof 2).
    #[test]
    fn row_state_reads_the_policy_kind_and_old_coverage() {
        use DiffKind::*;
        assert_eq!(
            row_state(CapabilityLost, "complete"),
            Some(RowState::Dropped)
        );
        assert_eq!(
            row_state(CapabilityLostUnderCoverage, "complete"),
            Some(RowState::BecameUnknown)
        );
        assert_eq!(
            row_state(CapabilityGainedEventPublish, "complete"),
            Some(RowState::Gained)
        );
        for old in ["partial", "unknown"] {
            assert_eq!(
                row_state(CapabilityGainedEventPublish, old),
                Some(RowState::BecameKnown)
            );
        }
        assert_eq!(row_state(CapabilityGainedWrite, "complete"), None);
        // ENG-762: both sides still raise it.
        for moved in [CapabilityMovedToConfiguredDispatch, CapabilityMovedToCode] {
            assert_eq!(row_state(moved, "complete"), None);
        }
    }

    /// The view's severity table (design §5): `--fail-on medium` fails on a
    /// dropped event or an unpaired entry point, never on an unknown.
    #[test]
    fn severities_are_the_views_own() {
        assert_eq!(RowState::Dropped.severity(), Some(Severity::Medium));
        assert_eq!(RowState::Gained.severity(), Some(Severity::Low));
        assert_eq!(RowState::BecameUnknown.severity(), Some(Severity::Info));
        assert_eq!(RowState::BecameKnown.severity(), Some(Severity::Info));
        assert_eq!(RowState::RaisedBefore.severity(), None);
        for s in [
            EntryStatus::Removed,
            EntryStatus::MissingOld,
            EntryStatus::MissingNew,
        ] {
            assert_eq!(s.severity(), Some(Severity::Medium));
        }
        assert_eq!(EntryStatus::Present.severity(), None);
    }

    /// The event join: a fact's `resourceId` (slashes, lowercased name) finds
    /// its declaration's `eventId` (colons, declared name, signature).
    #[test]
    fn side_snap_keys_declarations_by_the_fact_id() {
        let snap = crate::engine::gate::snapshot_deserialize::json_to_cbor(&json!({
            "eventDeclarations": [
                {"kind": "publisher", "routine": "r",
                 "eventId": "22222222-0000-0000-0000-000000000253:Codeunit:50100::OnBeforeSend::abc"},
                {"kind": "subscriber", "routine": "s",
                 "eventId": "22222222-0000-0000-0000-000000000253:Codeunit:50100::OnOther::abc"}
            ]
        }));
        let side = SideSnap::of(&snap);
        // A fact's id as written (its name already in the identifier fold).
        let fact = "22222222-0000-0000-0000-000000000253/Codeunit/50100/event/onbeforesend";
        assert_eq!(
            side.decls.get(fact).map(String::as_str),
            Some("OnBeforeSend")
        );
        assert_eq!(side.decls.len(), 1, "a subscriber row is no declaration");
    }

    /// `--entry old=new` and `--renames` must agree (exit 2 otherwise).
    #[test]
    fn merge_pairs_refuses_a_pair_the_overlay_states_otherwise() {
        let spec = EntrySpec::parse("A=B");
        let side = |id: &str| SideEntries {
            found: vec![Some(Found::Id(id.into()))],
            displays: HashMap::new(),
        };
        let (old, new) = (side("o"), side("n"));
        let mut overlay = super::super::RenameOverlay::new();
        overlay.insert("o".into(), "x".into());
        assert!(merge_pairs(&mut overlay, std::slice::from_ref(&spec), &old, &new).is_err());
        let mut overlay = super::super::RenameOverlay::new();
        overlay.insert("z".into(), "n".into());
        assert!(merge_pairs(&mut overlay, std::slice::from_ref(&spec), &old, &new).is_err());
        let mut overlay = super::super::RenameOverlay::new();
        merge_pairs(&mut overlay, std::slice::from_ref(&spec), &old, &new).expect("agrees");
        assert_eq!(overlay.get("o").map(String::as_str), Some("n"));
    }

    /// Fable r1 P2-4: under `--cross-app` a dependency event is counted, not
    /// listed, and does not count for `--fail-on`; `--all-events` lists it and
    /// it counts. Two hand-stated snapshots through the real engine: `Send`
    /// (workspace app A) raised the dependency event `B/.../ondep` before and
    /// not now, with complete coverage on both sides, so it is a `dropped`
    /// (medium) finding. Break: in `Cx::entry` drop the `rows.retain` (keep
    /// every row) -> the first exit is 1 and this fails.
    #[test]
    fn dependency_events_are_counted_unless_all_events() {
        const A: &str = "aaaaaaaa-0000-0000-0000-000000000001";
        const B: &str = "bbbbbbbb-0000-0000-0000-000000000002";
        let send = format!("{A}:Codeunit:1#s");
        let snap = |facts: Value| {
            crate::engine::gate::snapshot_deserialize::json_to_cbor(&json!({
                "schemaVersion": crate::engine::l5::snapshot_full::SNAPSHOT_SCHEMA_VERSION,
                "alsemVersion": "t",
                "analysisUniverse": "cross-app",
                "apps": [{"appGuid": A, "role": "primary"}],
                "identities": {
                    "stableIds": [format!("{A}:Codeunit:1"), send],
                    "displayNames": ["Send CU", "Send"],
                },
                "capabilityFacts": facts,
                "coverage": [{"subject": send, "directStatus": "complete",
                              "inheritedStatus": "complete", "reasons": [], "unknownTargets": []}],
            }))
        };
        let dep_event = format!("{B}/Codeunit/9/event/ondep");
        let old = snap(
            json!([{"subject": send, "op": "publish", "resourceKind": "event",
                                "resourceId": dep_event}]),
        );
        let new = snap(json!([]));
        let side = SideEntries {
            found: vec![Some(Found::Id(send.clone()))],
            displays: HashMap::new(),
        };
        let run = |all_events: bool| {
            let args = RaiseArgs {
                entries: vec!["Send".into()],
                cross_app: true,
                all_events,
                ..RaiseArgs::default()
            };
            let specs = args.specs();
            let req = RaiseRequest {
                args: &args,
                specs: &specs,
                old: &side,
                new: &side,
            };
            let opts = super::super::DiffEngineOptions {
                coverage_policy: super::super::CoveragePolicy::Loose,
                deterministic: true,
                rename_overlay: None,
            };
            let (_, view) = super::super::diff_with(&old, &new, &opts, |r, ix| {
                build_view(r, ix, &old, &new, &req)
            });
            let view = view.expect("no fatal preflight");
            (
                view.exit_code(Some(Severity::Medium)),
                view.render("human", "t", true),
            )
        };
        let (exit, text) = run(false);
        assert_eq!(exit, 0, "a dependency event is not counted:\n{text}");
        assert!(text.contains("+1 dependency events: 1 dropped"), "{text}");
        let (exit, text) = run(true);
        assert_eq!(exit, 1, "--all-events counts it:\n{text}");
        assert!(text.contains("(declared outside the workspace)"), "{text}");
    }
}
