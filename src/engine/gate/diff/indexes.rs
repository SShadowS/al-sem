//! `buildDiffIndexes` — the per-snapshot rename-normalized fact lookups + origin
//! tracking. Port of al-sem `src/diff/diff-indexes.ts`.
//!
//! Facts are kept as borrowed `&CborValue` references into the deserialized
//! snapshot trees (the passes read fields by key). The OLD side is rename-
//! normalized; the NEW side is keyed verbatim.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use crate::engine::gate::cbor::CborValue;
use crate::engine::l5::snapshot_full::EVENTS_BY_BUILD;

use super::passes::is_abi_surface;
use super::renames::{RenameTable, validate_overlay_against_snapshots};
use super::{DiffDiagnostic, Side, get_array, get_str, snapshot_array};

/// Origin tracking for one normalized subject id.
#[derive(Debug, Clone, Default)]
pub struct SubjectOrigin {
    pub old_original_stable_id: Option<String>,
    pub new_stable_id: Option<String>,
}

/// One id's contract. ENG-1202: the `#if` copies of a routine are a fact each under one id, and
/// their access can differ.
pub struct Contract<'a> {
    /// The fact of the last copy that is part of the ABI, or of the last copy.
    pub fact: &'a CborValue,
    /// Each copy's fact, in source order.
    pub copies: Vec<&'a CborValue>,
    /// Whether some copy is part of the ABI.
    pub abi: bool,
}

impl<'a> Contract<'a> {
    /// Each copy's access, in source order.
    pub(super) fn words(&self) -> Vec<&'a str> {
        (self.copies.iter())
            .map(|f| get_str(f, "visibility").unwrap_or(""))
            .collect()
    }
}

/// The contract facts of one snapshot by stable id.
pub(super) fn contracts_by_id(snap: &CborValue) -> IndexMap<&str, Contract<'_>> {
    let mut out: IndexMap<&str, Contract<'_>> = IndexMap::new();
    for fact in snapshot_array(snap, "contractFacts") {
        let Some(id) = get_str(fact, "stableId") else {
            continue;
        };
        let c = out.entry(id).or_insert_with(|| Contract {
            fact,
            copies: Vec::new(),
            abi: false,
        });
        let abi = is_abi_surface(fact);
        if abi || !c.abi {
            c.fact = fact;
        }
        c.copies.push(fact);
        c.abi |= abi;
    }
    out
}

pub struct DiffIndexes<'a> {
    pub old_display_by_stable_id: IndexMap<String, String>,
    pub new_display_by_stable_id: IndexMap<String, String>,
    pub origin_by_normalized: IndexMap<String, SubjectOrigin>,

    pub old_contracts_by_subject: IndexMap<String, Contract<'a>>,
    pub new_contracts_by_subject: IndexMap<String, Contract<'a>>,
    pub old_schema_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub new_schema_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub old_permissions_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub new_permissions_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub old_events_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub new_events_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub old_capability_facts_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub new_capability_facts_by_subject: IndexMap<String, Vec<&'a CborValue>>,
    pub old_coverage_by_subject: IndexMap<String, &'a CborValue>,
    pub new_coverage_by_subject: IndexMap<String, &'a CborValue>,

    /// ENG-1243: per side, a routine -> the routines it runs in some build only (at any depth).
    old_by_build: HashMap<String, HashSet<String>>,
    new_by_build: HashMap<String, HashSet<String>>,

    pub rename_diagnostics: Vec<DiffDiagnostic>,

    /// ENG-762: both snapshots mark what only a configured dispatch reaches. When one does
    /// not (a version 5 file), no finding says on which side of it an effect is.
    tells_configured: bool,

    /// The rename table the OLD side was normalized with (user overlay + #156
    /// signature pairs), for old ids read out of fact bodies.
    rename_table: RenameTable,
}

/// One hop by design (#237): an entry's target is a new-side id and is never looked
/// up again as an old id, so each old id lands on its own entry's target.
fn normalize(id: &str, table: &RenameTable) -> String {
    match table.get(id) {
        Some(e) => e.new_id.clone(),
        None => id.to_string(),
    }
}

/// #237: the ids a snapshot holds: every identity row plus every fact subject the
/// indexes key by (the subjects `normalize` re-keys on the old side). Field and key
/// ids have schema facts but no identity row (`derive_identity_table` writes
/// objects, tables and routines only).
fn live_ids(snap: &CborValue, identity_ids: &[CborValue]) -> HashSet<String> {
    let mut ids: HashSet<String> = identity_ids
        .iter()
        .filter_map(|v| match v {
            CborValue::Text(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    for (array, key) in [
        ("contractFacts", "stableId"),
        ("schemaFacts", "stableId"),
        ("eventDeclarations", "routine"),
        ("capabilityFacts", "subject"),
        ("coverage", "subject"),
    ] {
        let subjects = snapshot_array(snap, array)
            .iter()
            .filter_map(|f| get_str(f, key));
        ids.extend(subjects.map(str::to_string));
    }
    let permissions = snapshot_array(snap, "permissionFacts")
        .iter()
        .filter_map(permission_fact_subject);
    ids.extend(permissions.map(str::to_string));
    ids
}

fn push_by_key<'a>(
    map: &mut IndexMap<String, Vec<&'a CborValue>>,
    key: String,
    value: &'a CborValue,
) {
    map.entry(key).or_default().push(value);
}

/// Extract the primary subject id of a PermissionFact: declared→permissionSet,
/// required→subject.
fn permission_fact_subject(fact: &CborValue) -> Option<&str> {
    match get_str(fact, "kind") {
        Some("required") => get_str(fact, "subject"),
        _ => get_str(fact, "permissionSet"),
    }
}

pub fn build_diff_indexes<'a>(
    old_snap: &'a CborValue,
    new_snap: &'a CborValue,
    rename_table: &RenameTable,
) -> DiffIndexes<'a> {
    let mut old_display_by_stable_id: IndexMap<String, String> = IndexMap::new();
    let mut new_display_by_stable_id: IndexMap<String, String> = IndexMap::new();
    let mut origin_by_normalized: IndexMap<String, SubjectOrigin> = IndexMap::new();

    // Old identities — normalize.
    let old_ids_arr = identities_field(old_snap, "stableIds");
    let old_names_arr = identities_field(old_snap, "displayNames");
    for (i, id_v) in old_ids_arr.iter().enumerate() {
        let id = match id_v {
            CborValue::Text(s) => s.as_str(),
            _ => "",
        };
        if id.is_empty() {
            continue;
        }
        let display = old_names_arr
            .get(i)
            .and_then(|v| match v {
                CborValue::Text(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let normalized = normalize(id, rename_table);
        old_display_by_stable_id.insert(normalized.clone(), display);
        // A #156 signature pair is the same routine, not a rename.
        let rename_applied = rename_table.get(id).is_some_and(|e| !e.auto);
        origin_by_normalized.insert(
            normalized,
            SubjectOrigin {
                old_original_stable_id: if rename_applied {
                    Some(id.to_string())
                } else {
                    None
                },
                new_stable_id: None,
            },
        );
    }

    // New identities — never renamed; populate display + fold into origin.
    let new_ids_arr = identities_field(new_snap, "stableIds");
    let new_names_arr = identities_field(new_snap, "displayNames");
    for (i, id_v) in new_ids_arr.iter().enumerate() {
        let id = match id_v {
            CborValue::Text(s) => s.as_str(),
            _ => "",
        };
        if id.is_empty() {
            continue;
        }
        let display = new_names_arr
            .get(i)
            .and_then(|v| match v {
                CborValue::Text(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default();
        new_display_by_stable_id.insert(id.to_string(), display);
        match origin_by_normalized.get_mut(id) {
            Some(origin) => origin.new_stable_id = Some(id.to_string()),
            None => {
                origin_by_normalized.insert(
                    id.to_string(),
                    SubjectOrigin {
                        old_original_stable_id: None,
                        new_stable_id: Some(id.to_string()),
                    },
                );
            }
        }
    }

    // ContractFacts — keyed by stableId.
    let old_contracts_by_subject = contracts_by_id(old_snap)
        .into_iter()
        .map(|(id, c)| (normalize(id, rename_table), c))
        .collect();
    let new_contracts_by_subject = contracts_by_id(new_snap)
        .into_iter()
        .map(|(id, c)| (id.to_string(), c))
        .collect();

    // SchemaFacts — keyed by stableId.
    // A field fact's `name` (#156) is its display name; identities still win.
    let mut old_schema_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for fact in snapshot_array(old_snap, "schemaFacts") {
        if let Some(sid) = get_str(fact, "stableId") {
            let normalized = normalize(sid, rename_table);
            if let Some(name) = get_str(fact, "name") {
                old_display_by_stable_id
                    .entry(normalized.clone())
                    .or_insert_with(|| name.to_string());
            }
            push_by_key(&mut old_schema_by_subject, normalized, fact);
        }
    }
    let mut new_schema_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for fact in snapshot_array(new_snap, "schemaFacts") {
        if let Some(sid) = get_str(fact, "stableId") {
            if let Some(name) = get_str(fact, "name") {
                new_display_by_stable_id
                    .entry(sid.to_string())
                    .or_insert_with(|| name.to_string());
            }
            push_by_key(&mut new_schema_by_subject, sid.to_string(), fact);
        }
    }

    // PermissionFacts — keyed by permission_fact_subject.
    let mut old_permissions_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for fact in snapshot_array(old_snap, "permissionFacts") {
        if let Some(sub) = permission_fact_subject(fact) {
            push_by_key(
                &mut old_permissions_by_subject,
                normalize(sub, rename_table),
                fact,
            );
        }
    }
    let mut new_permissions_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for fact in snapshot_array(new_snap, "permissionFacts") {
        if let Some(sub) = permission_fact_subject(fact) {
            push_by_key(&mut new_permissions_by_subject, sub.to_string(), fact);
        }
    }

    // EventDeclarations — keyed by routine.
    let mut old_events_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for decl in snapshot_array(old_snap, "eventDeclarations") {
        if let Some(routine) = get_str(decl, "routine") {
            push_by_key(
                &mut old_events_by_subject,
                normalize(routine, rename_table),
                decl,
            );
        }
    }
    let mut new_events_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for decl in snapshot_array(new_snap, "eventDeclarations") {
        if let Some(routine) = get_str(decl, "routine") {
            push_by_key(&mut new_events_by_subject, routine.to_string(), decl);
        }
    }

    // CapabilityFacts — keyed by subject.
    let mut old_capability_facts_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for fact in snapshot_array(old_snap, "capabilityFacts") {
        if let Some(sub) = get_str(fact, "subject") {
            push_by_key(
                &mut old_capability_facts_by_subject,
                normalize(sub, rename_table),
                fact,
            );
        }
    }
    let mut new_capability_facts_by_subject: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for fact in snapshot_array(new_snap, "capabilityFacts") {
        if let Some(sub) = get_str(fact, "subject") {
            push_by_key(&mut new_capability_facts_by_subject, sub.to_string(), fact);
        }
    }

    // CoverageRecords — keyed by subject.
    let mut old_coverage_by_subject: IndexMap<String, &CborValue> = IndexMap::new();
    for rec in snapshot_array(old_snap, "coverage") {
        if let Some(sub) = get_str(rec, "subject") {
            old_coverage_by_subject.insert(normalize(sub, rename_table), rec);
        }
    }
    let mut new_coverage_by_subject: IndexMap<String, &CborValue> = IndexMap::new();
    for rec in snapshot_array(new_snap, "coverage") {
        if let Some(sub) = get_str(rec, "subject") {
            new_coverage_by_subject.insert(sub.to_string(), rec);
        }
    }

    // Stale-rename and collision diagnostics now that snapshot membership is known.
    let rename_diagnostics = validate_overlay_against_snapshots(
        rename_table,
        &live_ids(old_snap, old_ids_arr),
        &live_ids(new_snap, new_ids_arr),
    );

    DiffIndexes {
        tells_configured: super::preflight::tells_configured(old_snap)
            && super::preflight::tells_configured(new_snap),
        old_display_by_stable_id,
        new_display_by_stable_id,
        origin_by_normalized,
        old_contracts_by_subject,
        new_contracts_by_subject,
        old_schema_by_subject,
        new_schema_by_subject,
        old_permissions_by_subject,
        new_permissions_by_subject,
        old_events_by_subject,
        new_events_by_subject,
        old_capability_facts_by_subject,
        new_capability_facts_by_subject,
        old_coverage_by_subject,
        new_coverage_by_subject,
        old_by_build: runs_by_build(old_snap, |id| normalize(id, rename_table)),
        new_by_build: runs_by_build(new_snap, str::to_string),
        rename_diagnostics,
        rename_table: rename_table.clone(),
    }
}

/// [`DiffIndexes::old_by_build`] of one snapshot: up from the call sites marked `buildChooses` and from the
/// table events of [`EVENTS_BY_BUILD`].
fn runs_by_build(
    snap: &CborValue,
    key_of: impl Fn(&str) -> String,
) -> HashMap<String, HashSet<String>> {
    let chosen: Vec<(&str, Vec<&str>)> = (snapshot_array(snap, "callsiteResolutions").iter())
        .filter(|r| {
            matches!(r, CborValue::Map(m) if matches!(m.get("buildChooses"), Some(CborValue::Bool(true))))
        })
        .chain(snapshot_array(snap, EVENTS_BY_BUILD))
        .filter_map(|r| {
            let ids = get_array(r, "candidates")?.iter();
            let ids = ids.filter_map(|c| match c {
                CborValue::Text(s) => Some(s.as_str()),
                _ => None,
            });
            Some((get_str(r, "from")?, ids.collect()))
        })
        .collect();
    if chosen.is_empty() {
        return HashMap::new();
    }
    let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in snapshot_array(snap, "typedEdges") {
        if let (Some(from), Some(to)) = (get_str(e, "from"), get_str(e, "to")) {
            callers.entry(to).or_default().push(from);
        }
    }
    let callers_of = |id: &str| callers.get(id).cloned().unwrap_or_default();
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    for (routine, runs) in crate::program::model::calls::runs_by_build(&chosen, callers_of) {
        // Two old ids may have one new name.
        let runs = runs.into_iter().map(&key_of);
        out.entry(key_of(routine)).or_default().extend(runs);
    }
    out
}

/// Read `identities.<field>` as an array slice (empty when absent).
pub(super) fn identities_field<'a>(snap: &'a CborValue, field: &str) -> &'a [CborValue] {
    match snap {
        CborValue::Map(m) => match m.get("identities") {
            Some(ident) => get_array(ident, field).unwrap_or(&[]),
            None => &[],
        },
        _ => &[],
    }
}

impl<'a> DiffIndexes<'a> {
    /// ENG-1243: whether some routine that `routine` runs in some build only, on `side`, has a fact in
    /// `facts` (that side's) that `is` takes.
    pub(super) fn some_build_has(
        &self,
        side: Side,
        routine: &str,
        facts: &IndexMap<String, Vec<&CborValue>>,
        is: impl Fn(&CborValue) -> bool,
    ) -> bool {
        let runs = match side {
            Side::Old => &self.old_by_build,
            Side::New => &self.new_by_build,
        };
        (runs.get(routine).into_iter().flatten())
            .filter_map(|id| facts.get(id))
            .flatten()
            .any(|f| is(f))
    }

    /// ENG-762: whether `fact` (a capability or permission row of either side) is there only
    /// through a configured dispatch. False when a side does not tell.
    pub(super) fn only_configured(&self, fact: &CborValue) -> bool {
        self.tells_configured
            && get_str(fact, "condition")
                == Some(crate::program::impact_graph::configured_dispatch::CONDITION)
    }

    /// The display name for a normalized subject id (new ?? old ?? id), mirroring
    /// the `makeFinding` display lookup shared by all passes.
    pub fn display_for(&self, subject_id: &str) -> String {
        self.new_display_by_stable_id
            .get(subject_id)
            .or_else(|| self.old_display_by_stable_id.get(subject_id))
            .cloned()
            .unwrap_or_else(|| subject_id.to_string())
    }

    /// An OLD-side id read from a fact body (e.g. an event declaration's
    /// `routine`), normalized the way the index keys are.
    pub fn normalize_old(&self, id: &str) -> String {
        normalize(id, &self.rename_table)
    }

    /// The origin (oldOriginalStableId / newStableId) for a normalized subject.
    pub fn origin_for(&self, subject_id: &str) -> SubjectOrigin {
        self.origin_by_normalized
            .get(subject_id)
            .cloned()
            .unwrap_or_default()
    }
}
