//! The 5 diff passes. Port of al-sem `diff-abi.ts`, `diff-schema.ts`,
//! `diff-events.ts`, `diff-capabilities.ts`, `diff-permissions.ts`.
//!
//! Each pass iterates the index maps in INSERTION order, builds findings, and
//! sorts its OWN output by `id` (the engine re-sorts the union by severity /
//! category / kind / id afterward — but each pass's internal id-sort is kept for
//! byte-faithful ordering of equal-rank findings).

use std::collections::{BTreeMap, BTreeSet};

use indexmap::{IndexMap, IndexSet};

use crate::engine::gate::cbor::CborValue;
use crate::engine::ids::PARAMETER_EVENT_ATTRIBUTES;
use crate::engine::l4::cone_derived::write_op_bit;
use crate::program::impact_graph::configured_dispatch::CONDITION;

use super::fingerprint::{DiffCategory, DiffKind, compute_diff_fingerprint};
use super::indexes::{Contract, DiffIndexes};
use super::{DiffDiagnostic, DiffFinding, DiffSubject, Severity, Side, get_array, get_str};

// ── shared finding construction ─────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn make_finding(
    category: DiffCategory,
    kind: DiffKind,
    severity: Severity,
    subject_id: &str,
    secondary_key: Option<&str>,
    comparison_cone: Vec<String>,
    details: Vec<(String, CborValue)>,
    indexes: &DiffIndexes,
) -> DiffFinding {
    let origin = indexes.origin_for(subject_id);
    let display = indexes.display_for(subject_id);
    DiffFinding {
        id: compute_diff_fingerprint(category, kind, subject_id, secondary_key),
        category,
        kind,
        severity,
        subject: DiffSubject {
            normalized_stable_id: subject_id.to_string(),
            old_original_stable_id: origin.old_original_stable_id,
            new_stable_id: origin.new_stable_id,
            display_name: display,
        },
        comparison_cone,
        details,
        coverage_state: None,
        lacking: None,
    }
}

/// A `details` map with just `{kind}`.
fn details_kind(kind: DiffKind) -> Vec<(String, CborValue)> {
    vec![("kind".into(), CborValue::Text(kind.as_str().into()))]
}

fn sort_by_id(findings: &mut [DiffFinding]) {
    findings.sort_by(|a, b| a.id.cmp(&b.id));
}

// ===========================================================================
// ABI (diff-abi.ts)
// ===========================================================================

const VISIBILITY_ORDER: [&str; 4] = ["local", "internal", "protected", "public"];

fn visibility_index(v: &str) -> i32 {
    VISIBILITY_ORDER
        .iter()
        .position(|x| *x == v)
        .map(|i| i as i32)
        .unwrap_or(-1)
}

fn is_narrowed(old_v: &str, new_v: &str) -> bool {
    let o = visibility_index(old_v);
    let n = visibility_index(new_v);
    o > n && n >= 0
}

fn is_procedure_like(fact: &CborValue) -> bool {
    matches!(
        get_str(fact, "kind"),
        Some("routine") | Some("event-publisher")
    )
}

fn abi_severity(kind: DiffKind) -> Severity {
    match kind {
        DiffKind::ObjectRemoved
        | DiffKind::ObjectAccessibilityNarrowed
        | DiffKind::ProcedureRemoved
        | DiffKind::ProcedureSignatureChanged
        | DiffKind::ProcedureVarDirectionChanged => Severity::Critical,
        DiffKind::ProcedureObsoletionRegressed => Severity::High,
        DiffKind::ProcedureObsoletionProgressed
        | DiffKind::ObjectAdded
        | DiffKind::ProcedureAdded => Severity::Info,
        _ => Severity::Medium,
    }
}

/// Event attributes whose publisher other apps (or, for `ExternalBusinessEvent`,
/// Power Automate / Dataverse) subscribe to, even when the procedure is `local`.
const EXTERNAL_EVENT_ATTRIBUTES: [&str; 3] =
    ["IntegrationEvent", "BusinessEvent", "ExternalBusinessEvent"];

/// #156: whether a contract fact is part of the app's ABI — callable or
/// subscribable from another app. Not ABI: triggers, and `local` / `internal`
/// routines that publish no external event. A `local` or `internal` publisher
/// stays ABI: dependent extensions can subscribe to it (AppSourceCop AS0025: the
/// access modifier only limits raising the event). Shortcut: `internal` is
/// treated as in-app although `internalsVisibleTo` friend apps can call it; a
/// fact without `routineKind` (an older snapshot) counts as not a trigger.
pub(super) fn is_abi_surface(fact: &CborValue) -> bool {
    if get_str(fact, "kind") != Some("routine") {
        return true;
    }
    if get_str(fact, "routineKind") == Some("trigger") {
        return false;
    }
    carries_attribute(fact, &EXTERNAL_EVENT_ATTRIBUTES)
        || !matches!(get_str(fact, "visibility"), Some("local" | "internal"))
}

/// Whether the fact carries one of `names` (case-insensitive).
fn carries_attribute(fact: &CborValue, names: &[&str]) -> bool {
    get_array(fact, "attributes").is_some_and(|attrs| {
        attrs.iter().any(|a| {
            get_str(a, "name").is_some_and(|n| names.iter().any(|e| n.eq_ignore_ascii_case(e)))
        })
    })
}

/// #236: how a routine's signature changed. The one decision both `diff_abi`
/// and `diff_events` read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SignatureChange {
    Unchanged,
    /// Not a break: no `abi` finding, the `events` finding is Low.
    NonBreakingAppend,
    /// Critical in both passes.
    Breaking,
}

/// #236: the change between two facts of one routine. The fingerprint holds no
/// parameter names, so a pure rename or a same-type reorder of a publisher's
/// parameters shows only in `parameters`; AS0025 says both break subscribers.
pub(super) fn signature_change(old: &CborValue, new: &CborValue) -> SignatureChange {
    let old_sig = get_str(old, "signatureFingerprint").unwrap_or("");
    let new_sig = get_str(new, "signatureFingerprint").unwrap_or("");
    let sig_changed = !old_sig.is_empty() && !new_sig.is_empty() && old_sig != new_sig;
    let params_changed = match (get_array(old, "parameters"), get_array(new, "parameters")) {
        (Some(o), Some(n)) => !texts_eq(o, n),
        _ => false,
    };
    if !sig_changed && !params_changed {
        SignatureChange::Unchanged
    } else if is_non_breaking_event_append(old, new) {
        SignatureChange::NonBreakingAppend
    } else {
        SignatureChange::Breaking
    }
}

/// Two arrays of text values, equal element by element.
fn texts_eq(a: &[CborValue], b: &[CborValue]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|p| matches!(p, (CborValue::Text(o), CborValue::Text(n)) if o == n))
}

/// The `(name, argsHash)` of each attribute as a sorted set. AL names are
/// case-insensitive and attribute order carries no meaning (F5).
fn attribute_keys(fact: &CborValue) -> BTreeSet<(Option<String>, Option<&str>)> {
    get_array(fact, "attributes")
        .unwrap_or(&[])
        .iter()
        .map(|a| {
            (
                get_str(a, "name").map(str::to_lowercase),
                get_str(a, "argsHash"),
            )
        })
        .collect()
}

/// #236: a `local` / `internal` `[IntegrationEvent]` / `[BusinessEvent]`
/// publisher, with the same attributes and arguments on both sides, whose old
/// `parameters` list is a strict prefix of the new one. AppSourceCop AS0025:
/// "For `local` or `internal` events, it is allowed to add parameters to the
/// event" (its own example is a `local [BusinessEvent]`); subscribers bind by
/// name and need not take every parameter. Removing, renaming, retyping or
/// flipping `var` breaks them, and so does an attribute argument change (e.g.
/// `IncludeSender`). Stricter than AS0025 on purpose: a middle insertion or a
/// reorder is not an append here and stays breaking. A fact without
/// `parameters` (an older snapshot) is never an append. Known risk, accepted as
/// AS0025 does: an `internalsVisibleTo` friend app may RAISE an `internal`
/// event, and an append breaks that call (see `is_abi_surface`'s shortcut).
pub(super) fn is_non_breaking_event_append(old: &CborValue, new: &CborValue) -> bool {
    let eligible = |f: &CborValue| {
        get_str(f, "kind") == Some("routine")
            && matches!(get_str(f, "visibility"), Some("local" | "internal"))
            && carries_attribute(f, &PARAMETER_EVENT_ATTRIBUTES)
    };
    let (Some(old_params), Some(new_params)) =
        (get_array(old, "parameters"), get_array(new, "parameters"))
    else {
        return false;
    };
    eligible(old)
        && eligible(new)
        && attribute_keys(old) == attribute_keys(new)
        && old_params.len() < new_params.len()
        && texts_eq(old_params, &new_params[..old_params.len()])
}

/// [`signature_change`] of two contracts: an appended event parameter also breaks the callers of a
/// copy that other apps can call.
fn contract_signature_change(old: &Contract<'_>, new: &Contract<'_>) -> SignatureChange {
    let callable = |c: &Contract<'_>| c.words().iter().any(|w| callable_elsewhere(w));
    match signature_change(old.fact, new.fact) {
        SignatureChange::NonBreakingAppend if callable(old) || callable(new) => {
            SignatureChange::Breaking
        }
        change => change,
    }
}

/// Whether another app can call a routine with this access.
fn callable_elsewhere(word: &str) -> bool {
    matches!(word, "protected" | "public")
}

/// ENG-1202: the old and the new access when a build lost some. A snapshot does not say which build
/// a copy belongs to. As many copies as before are taken to be the same ones, in source order, and
/// only those of the ABI count. Otherwise the widest words are compared and then the narrowest; the
/// narrowest counts only where every old copy is part of the ABI.
fn narrowing<'a>(old: &Contract<'a>, new: &Contract<'a>) -> Option<(&'a str, &'a str)> {
    let widest = |c: &Contract<'a>| c.words().into_iter().max_by_key(|w| visibility_index(w));
    let narrowest = |c: &Contract<'a>| c.words().into_iter().min_by_key(|w| visibility_index(w));
    let lost = |(o, n): &(&str, &str)| is_narrowed(o, n);
    let same_count = old.copies.len() == new.copies.len();
    (old.copies.iter())
        .zip(old.words().into_iter().zip(new.words()))
        .filter(|(o, _)| same_count && is_abi_surface(o))
        .map(|(_, words)| words)
        .find(lost)
        .or_else(|| widest(old).zip(widest(new)).filter(lost))
        .or_else(|| {
            narrowest(old)
                .zip(narrowest(new))
                .filter(|_| old.copies.iter().all(|f| is_abi_surface(f)))
                .filter(lost)
        })
}

/// Whether, with as many copies as before, one of them came into the ABI.
fn a_copy_became_abi(old: &Contract<'_>, new: &Contract<'_>) -> bool {
    let same_count = old.copies.len() == new.copies.len();
    (old.copies.iter().zip(&new.copies))
        .any(|(o, n)| same_count && !is_abi_surface(o) && is_abi_surface(n))
}

/// Whether the copies hold the same words in another order.
fn words_changed_places<'a>(old: &Contract<'a>, new: &Contract<'a>) -> bool {
    let sorted = |c: &Contract<'a>| {
        let mut words = c.words();
        words.sort_unstable();
        words
    };
    old.words() != new.words() && sorted(old) == sorted(new)
}

/// The kind of [`undecided_copies`]' note.
pub(crate) const IF_COPIES_UNDECIDED: &str = "if-copies-undecided";

/// ENG-1202: the routines of the ABI that got more or fewer `#if` copies, where the snapshots do not
/// settle whether a build lost the routine or some of its access. One note for the whole diff.
pub(super) fn undecided_copies(indexes: &DiffIndexes) -> Option<DiffDiagnostic> {
    let mut names: Vec<String> = (indexes.old_contracts_by_subject.iter())
        .filter_map(|(id, old)| {
            let new = indexes.new_contracts_by_subject.get(id)?;
            let same_count = old.copies.len() == new.copies.len();
            let routine = get_str(old.fact, "kind") == Some("routine");
            if !routine || !old.abi || same_count || narrowing(old, new).is_some() {
                return None;
            }
            let object = id.rsplit_once('#').map_or(id.as_str(), |(o, _)| o);
            Some(format!(
                "{}.{}",
                indexes.display_for(object),
                indexes.display_for(id)
            ))
        })
        .collect();
    if names.is_empty() {
        return None;
    }
    names.sort_unstable();
    let kind = IF_COPIES_UNDECIDED;
    Some(DiffDiagnostic {
        kind: kind.into(),
        fields: vec![
            ("kind".into(), CborValue::Text(kind.into())),
            ("count".into(), CborValue::Int(names.len() as i64)),
            (
                "message".into(),
                CborValue::Text(
                    "The number of #if copies of these procedures changed. The snapshots do not say whether \
                     a build lost one of them or can no longer call it from another app."
                        .into(),
                ),
            ),
            (
                "procedures".into(),
                CborValue::Array(names.into_iter().map(CborValue::Text).collect()),
            ),
        ],
    })
}

/// ENG-1201: whether one of these rows is a field or key of an extension that may extend several tables
/// (`derive_schema`). A table of the app may have the same id, so an id can have rows of both. An older
/// snapshot marks none.
fn open_base(rows: &[&CborValue]) -> bool {
    rows.iter().any(|r| get_array(r, "mayExtend").is_some())
}

/// The rows of tables that aren't compared: an extension has the field or key on both sides, and only one
/// side leaves its table open, so only the other can have it on the table. A row doesn't say whether it is
/// the extension's or a field of the table itself with that number.
fn uncompared(indexes: &DiffIndexes) -> BTreeSet<String> {
    let (old, new) = (
        &indexes.old_schema_by_subject,
        &indexes.new_schema_by_subject,
    );
    let mut out = BTreeSet::new();
    for (open, certain, is_old) in [(old, new, true), (new, old, false)] {
        for (id, rows) in open {
            let Some((extension, part)) = id.split_once('#') else {
                continue;
            };
            if certain.get(id).is_none_or(|rows| open_base(rows)) {
                continue;
            }
            let part = match part.strip_prefix('K') {
                Some(index) => format!("Kext/{}/{index}", extension.replacen(":Table:", "/", 1)),
                None => part.to_string(),
            };
            for table in (rows.iter()).flat_map(|r| get_array(r, "mayExtend").unwrap_or_default()) {
                if let CborValue::Text(table) = table {
                    let old_id = is_old.then(|| indexes.normalize_old(table));
                    out.insert(format!("{}#{part}", old_id.as_ref().unwrap_or(table)));
                }
            }
        }
    }
    out
}

/// Whether the rows of an extension's key can't be compared: it names a field of the extended table, and
/// only one side knows which table that is.
fn hides_key(old: &[&CborValue], new: &[&CborValue]) -> bool {
    let names = |rows: &[&CborValue]| {
        (rows.first())
            .is_some_and(|r| matches!(r, CborValue::Map(m) if m.contains_key("namesBaseField")))
    };
    (names(old) || names(new)) && open_base(old) != open_base(new)
}

/// The kind of [`undecided_bases`]' note.
pub(crate) const EXTENSION_BASE_UNDECIDED: &str = "extension-base-undecided";

/// One note for the whole diff that names the extensions whose table a side leaves open ([`open_base`]).
pub(super) fn undecided_bases(indexes: &DiffIndexes) -> Option<DiffDiagnostic> {
    let sides = [
        &indexes.old_schema_by_subject,
        &indexes.new_schema_by_subject,
    ];
    let open = (sides.into_iter().flatten()).filter(|(_, rows)| open_base(rows));
    let all: BTreeSet<&str> = open.filter_map(|(id, _)| id.split('#').next()).collect();
    if all.is_empty() {
        return None;
    }
    let names: Vec<CborValue> = (all.iter())
        .map(|id| id.replacen(":Table:", ":TableExtension:", 1))
        .map(|id| CborValue::Text(indexes.display_for(&id)))
        .collect();
    let kind = EXTENSION_BASE_UNDECIDED;
    Some(DiffDiagnostic {
        kind: kind.into(),
        fields: vec![
            ("kind".into(), CborValue::Text(kind.into())),
            ("count".into(), CborValue::Int(names.len() as i64)),
            (
                "message".into(),
                CborValue::Text(
                    "It isn't known which table these table extensions extend, in one of the snapshots or in \
                     both. When only one side leaves it open, their fields and keys are compared at the \
                     extension, not at the tables. Not compared then: a field of such a table that has the number of an \
                     extension's field, and an extension's key that names a field of the table."
                        .into(),
                ),
            ),
            ("objects".into(), CborValue::Array(names)),
        ],
    })
}

/// The kind of [`take_not_comparable`]'s note.
pub(crate) const OBJECTS_NOT_COMPARABLE: &str = "objects-not-comparable";

/// Where a snapshot has an object that was not read, because `#if` cuts its header.
fn cut_headers(snap: &CborValue) -> &[CborValue] {
    super::snapshot_array(snap, crate::engine::l5::snapshot_full::CUT_HEADERS)
}

/// ENG-1237: the ids of the objects that one side has and the other lacks, where the other side has
/// an object that was not read. Each may be that object: al-sem doesn't know the unread one's name.
pub(super) fn not_comparable(
    indexes: &DiffIndexes,
    snaps: [&CborValue; 2],
) -> std::collections::BTreeSet<String> {
    let cut = snaps.map(|s| !cut_headers(s).is_empty());
    if cut == [false, false] {
        return Default::default();
    }
    let [old, new] = [
        (
            &indexes.old_display_by_stable_id,
            &indexes.old_contracts_by_subject,
        ),
        (
            &indexes.new_display_by_stable_id,
            &indexes.new_contracts_by_subject,
        ),
    ]
    .map(|(names, contracts)| {
        (names.keys().chain(contracts.keys()))
            .map(|id| super::raises::object_of(id).0.to_string())
            .collect::<std::collections::BTreeSet<_>>()
    });
    let gone = old.difference(&new).filter(|_| cut[1]);
    let come = new.difference(&old).filter(|_| cut[0]);
    gone.chain(come).cloned().collect()
}

/// Takes out what [`not_comparable`] objects may explain, and says so in one note: their own
/// findings, and in the other objects what goes through them (an effect, a permission, a field or
/// key that a table extension adds).
pub(super) fn take_not_comparable(
    findings: &mut Vec<DiffFinding>,
    indexes: &DiffIndexes,
    snaps: [&CborValue; 2],
) -> Option<DiffDiagnostic> {
    let objects = not_comparable(indexes, snaps);
    if objects.is_empty() {
        return None;
    }
    findings.retain(|f| {
        let through = matches!(
            f.category,
            DiffCategory::Capabilities | DiffCategory::Permissions
        ) || matches!(
            f.kind,
            DiffKind::EventSubscriberInducedCapabilityGained
                | DiffKind::EventSubscriberInducedCapabilityLost
                | DiffKind::TableFieldAdded
                | DiffKind::TableFieldRemoved
                | DiffKind::TableKeyAdded
                | DiffKind::TableKeyRemoved
                | DiffKind::TableKeyFieldsChanged
        );
        let own = super::raises::object_of(&f.subject.normalized_stable_id).0;
        !through && !objects.contains(own)
    });
    let names: std::collections::BTreeSet<String> =
        objects.iter().map(|id| indexes.display_for(id)).collect();
    let kind = OBJECTS_NOT_COMPARABLE;
    Some(DiffDiagnostic {
        kind: kind.into(),
        fields: vec![
            ("kind".into(), CborValue::Text(kind.into())),
            ("count".into(), CborValue::Int(names.len() as i64)),
            (
                "message".into(),
                CborValue::Text(
                    "One side has these objects, and the other has an object that al-sem did not read, \
                     because `#if` cuts its header. It may be one of these, so they are not reported \
                     as removed or added. Nor are, in any object, changed effects (capabilities), \
                     changed permissions, added or removed table fields, and changed table keys: \
                     they may come from it. `--fail-on` did not judge any of these."
                        .into(),
                ),
            ),
            (
                "objects".into(),
                CborValue::Array(names.into_iter().map(CborValue::Text).collect()),
            ),
            (
                "notRead".into(),
                CborValue::Array(snaps.map(cut_headers).concat()),
            ),
        ],
    })
}

pub fn diff_abi(indexes: &DiffIndexes) -> Vec<DiffFinding> {
    let mut out: Vec<DiffFinding> = Vec::new();

    for (subject, old) in &indexes.old_contracts_by_subject {
        let old_fact = old.fact;
        let Some(new) = indexes.new_contracts_by_subject.get(subject) else {
            if !old.abi {
                continue;
            }
            // Removal — object vs procedure-like.
            let removal_kind = if is_procedure_like(old_fact) {
                DiffKind::ProcedureRemoved
            } else {
                DiffKind::ObjectRemoved
            };
            out.push(make_finding(
                DiffCategory::Abi,
                removal_kind,
                abi_severity(removal_kind),
                subject,
                None,
                vec![subject.clone()],
                details_kind(removal_kind),
                indexes,
            ));
            continue;
        };

        let new_fact = new.fact;

        let narrowed = old.abi.then(|| narrowing(old, new)).flatten();
        // Becoming ABI is new surface, also in one build only.
        let added = if old.abi {
            narrowed.is_none() && a_copy_became_abi(old, new) && !a_copy_became_abi(new, old)
        } else {
            new.abi
        };
        if added {
            let kind = DiffKind::ProcedureAdded;
            out.push(make_finding(
                DiffCategory::Abi,
                kind,
                abi_severity(kind),
                subject,
                None,
                vec![subject.clone()],
                details_kind(kind),
                indexes,
            ));
        }
        if !old.abi {
            continue;
        }

        // Visibility narrowing.
        if let Some((old_vis, new_vis)) = narrowed {
            let kind = DiffKind::ObjectAccessibilityNarrowed;
            let mut details = vec![
                ("kind".into(), CborValue::Text(kind.as_str().into())),
                ("oldAccessibility".into(), CborValue::Text(old_vis.into())),
                ("newAccessibility".into(), CborValue::Text(new_vis.into())),
            ];
            if words_changed_places(old, new) {
                let note = "if the #if condition was turned round too, or the copies only moved, nothing changed";
                details.push(("note".into(), CborValue::Text(note.into())));
            }
            out.push(make_finding(
                DiffCategory::Abi,
                kind,
                abi_severity(kind),
                subject,
                None,
                vec![subject.clone()],
                details,
                indexes,
            ));
        }

        // Obsoletion transition (flat obsoleteState).
        let old_obs = get_str(old_fact, "obsoleteState");
        let new_obs = get_str(new_fact, "obsoleteState");
        if old_obs != new_obs {
            let rank = |s: Option<&str>| match s {
                Some("Pending") => 1,
                Some("Removed") => 2,
                _ => 0,
            };
            let old_rank = rank(old_obs);
            let new_rank = rank(new_obs);
            if new_rank > old_rank {
                let kind = DiffKind::ProcedureObsoletionProgressed;
                out.push(make_finding(
                    DiffCategory::Abi,
                    kind,
                    abi_severity(kind),
                    subject,
                    None,
                    vec![subject.clone()],
                    obsoletion_details(kind, old_obs, new_obs),
                    indexes,
                ));
            } else if new_rank < old_rank {
                let kind = DiffKind::ProcedureObsoletionRegressed;
                out.push(make_finding(
                    DiffCategory::Abi,
                    kind,
                    abi_severity(kind),
                    subject,
                    None,
                    vec![subject.clone()],
                    obsoletion_details(kind, old_obs, new_obs),
                    indexes,
                ));
            }
        }

        // Signature change (fingerprint, or a publisher's parameter list).
        let old_sig = get_str(old_fact, "signatureFingerprint").unwrap_or("");
        let new_sig = get_str(new_fact, "signatureFingerprint").unwrap_or("");
        if contract_signature_change(old, new) == SignatureChange::Breaking {
            let kind = DiffKind::ProcedureSignatureChanged;
            out.push(make_finding(
                DiffCategory::Abi,
                kind,
                abi_severity(kind),
                subject,
                None,
                vec![subject.clone()],
                [
                    ("kind".into(), CborValue::Text(kind.as_str().into())),
                    ("oldSignatureHash".into(), CborValue::Text(old_sig.into())),
                    ("newSignatureHash".into(), CborValue::Text(new_sig.into())),
                ]
                .into_iter()
                .chain(parameter_details(old_fact, new_fact))
                .collect(),
                indexes,
            ));
        }
    }

    // Additions.
    for (subject, new) in &indexes.new_contracts_by_subject {
        if indexes.old_contracts_by_subject.contains_key(subject) || !new.abi {
            continue;
        }
        let add_kind = if is_procedure_like(new.fact) {
            DiffKind::ProcedureAdded
        } else {
            DiffKind::ObjectAdded
        };
        out.push(make_finding(
            DiffCategory::Abi,
            add_kind,
            abi_severity(add_kind),
            subject,
            None,
            vec![subject.clone()],
            details_kind(add_kind),
            indexes,
        ));
    }

    sort_by_id(&mut out);
    out
}

fn obsoletion_details(
    kind: DiffKind,
    old_obs: Option<&str>,
    new_obs: Option<&str>,
) -> Vec<(String, CborValue)> {
    let mut d = vec![("kind".into(), CborValue::Text(kind.as_str().into()))];
    // al-sem sets `oldObsoleteState: oldObs` / `newObsoleteState: newObs`; when the
    // value is undefined the JSON serializer drops the key. So only emit when Some.
    if let Some(o) = old_obs {
        d.push(("oldObsoleteState".into(), CborValue::Text(o.into())));
    }
    if let Some(n) = new_obs {
        d.push(("newObsoleteState".into(), CborValue::Text(n.into())));
    }
    d
}

// ===========================================================================
// Schema (diff-schema.ts)
// ===========================================================================

fn data_class_rank(dc: &str) -> i32 {
    match dc {
        "SystemMetadata" => 0,
        "AccountData" => 1,
        "OrganizationIdentifiableInformation" => 2,
        "EndUserPseudonymousIdentifiers" => 3,
        "EndUserIdentifiableInformation" => 4,
        "CustomerContent" => 5,
        _ => 0,
    }
}

fn schema_severity(kind: DiffKind) -> Severity {
    match kind {
        DiffKind::TableFieldRemoved
        | DiffKind::TableFieldTypeNarrowed
        | DiffKind::EnumValueRemoved
        | DiffKind::EnumValueRenumbered => Severity::Critical,
        DiffKind::TableFieldDataClassificationTightened | DiffKind::TableKeyRemoved => {
            Severity::High
        }
        DiffKind::TableFieldTypeWidened => Severity::Low,
        DiffKind::TableFieldDataClassificationRelaxed
        | DiffKind::TableFieldAdded
        | DiffKind::EnumValueAdded
        | DiffKind::TableKeyAdded => Severity::Info,
        _ => Severity::Medium,
    }
}

pub fn diff_schema(indexes: &DiffIndexes) -> Vec<DiffFinding> {
    let mut out: Vec<DiffFinding> = Vec::new();
    let uncompared = uncompared(indexes);
    // A key of a later `#if` copy ends in `/alt<n>` on the table.
    let compared = |id: &str| !uncompared.contains(id.split("/alt").next().unwrap_or(id));

    for (stable_id, old_facts) in &indexes.old_schema_by_subject {
        let Some(old_fact) = old_facts.first().filter(|_| compared(stable_id)) else {
            continue;
        };
        let new_fact = indexes
            .new_schema_by_subject
            .get(stable_id)
            .and_then(|v| v.first());

        let old_kind = get_str(old_fact, "kind").unwrap_or("");

        let Some(new_fact) = new_fact else {
            // Removal.
            if old_kind == "field" {
                let kind = DiffKind::TableFieldRemoved;
                out.push(make_finding(
                    DiffCategory::Schema,
                    kind,
                    schema_severity(kind),
                    stable_id,
                    None,
                    vec![stable_id.clone()],
                    details_kind(kind),
                    indexes,
                ));
            } else if old_kind == "enum-value" || old_kind == "key" {
                let kind = if old_kind == "key" {
                    DiffKind::TableKeyRemoved
                } else {
                    DiffKind::EnumValueRemoved
                };
                out.push(make_finding(
                    DiffCategory::Schema,
                    kind,
                    schema_severity(kind),
                    stable_id,
                    None,
                    vec![stable_id.clone()],
                    details_kind(kind),
                    indexes,
                ));
            }
            continue;
        };

        let old_fp = get_str(old_fact, "shapeFingerprint").unwrap_or("");
        let new_fp = get_str(new_fact, "shapeFingerprint").unwrap_or("");

        if old_kind == "field" {
            if old_fp != new_fp {
                let kind = DiffKind::TableFieldTypeNarrowed;
                out.push(make_finding(
                    DiffCategory::Schema,
                    kind,
                    schema_severity(kind),
                    stable_id,
                    None,
                    vec![stable_id.clone()],
                    vec![
                        ("kind".into(), CborValue::Text(kind.as_str().into())),
                        ("oldShapeFingerprint".into(), CborValue::Text(old_fp.into())),
                        ("newShapeFingerprint".into(), CborValue::Text(new_fp.into())),
                    ],
                    indexes,
                ));
            }

            let old_dc = get_str(old_fact, "dataClassification");
            let new_dc = get_str(new_fact, "dataClassification");
            if let (Some(o), Some(n)) = (old_dc, new_dc)
                && o != n
            {
                let or = data_class_rank(o);
                let nr = data_class_rank(n);
                if nr > or {
                    let kind = DiffKind::TableFieldDataClassificationTightened;
                    out.push(make_finding(
                        DiffCategory::Schema,
                        kind,
                        schema_severity(kind),
                        stable_id,
                        None,
                        vec![stable_id.clone()],
                        data_class_details(kind, o, n),
                        indexes,
                    ));
                } else if nr < or {
                    let kind = DiffKind::TableFieldDataClassificationRelaxed;
                    out.push(make_finding(
                        DiffCategory::Schema,
                        kind,
                        schema_severity(kind),
                        stable_id,
                        None,
                        vec![stable_id.clone()],
                        data_class_details(kind, o, n),
                        indexes,
                    ));
                }
            }
        } else if (old_kind == "enum-value" || old_kind == "key")
            && old_fp != new_fp
            && !hides_key(
                old_facts,
                (indexes.new_schema_by_subject.get(stable_id)).map_or(&[], Vec::as_slice),
            )
        {
            // A key's shape is its field set (`derive_schema`).
            let kind = if old_kind == "key" {
                DiffKind::TableKeyFieldsChanged
            } else {
                DiffKind::EnumValueRenumbered
            };
            out.push(make_finding(
                DiffCategory::Schema,
                kind,
                schema_severity(kind),
                stable_id,
                None,
                vec![stable_id.clone()],
                vec![
                    ("kind".into(), CborValue::Text(kind.as_str().into())),
                    ("oldShapeFingerprint".into(), CborValue::Text(old_fp.into())),
                    ("newShapeFingerprint".into(), CborValue::Text(new_fp.into())),
                ],
                indexes,
            ));
        }
    }

    // Additions.
    for (stable_id, new_facts) in &indexes.new_schema_by_subject {
        if indexes.old_schema_by_subject.contains_key(stable_id) {
            continue;
        }
        let Some(new_fact) = new_facts.first().filter(|_| compared(stable_id)) else {
            continue;
        };
        let new_kind = get_str(new_fact, "kind").unwrap_or("");
        if new_kind == "field" {
            let kind = DiffKind::TableFieldAdded;
            out.push(make_finding(
                DiffCategory::Schema,
                kind,
                schema_severity(kind),
                stable_id,
                None,
                vec![stable_id.clone()],
                details_kind(kind),
                indexes,
            ));
        } else if new_kind == "enum-value" || new_kind == "key" {
            let kind = if new_kind == "key" {
                DiffKind::TableKeyAdded
            } else {
                DiffKind::EnumValueAdded
            };
            out.push(make_finding(
                DiffCategory::Schema,
                kind,
                schema_severity(kind),
                stable_id,
                None,
                vec![stable_id.clone()],
                details_kind(kind),
                indexes,
            ));
        }
    }

    sort_by_id(&mut out);
    out
}

fn data_class_details(kind: DiffKind, old_dc: &str, new_dc: &str) -> Vec<(String, CborValue)> {
    vec![
        ("kind".into(), CborValue::Text(kind.as_str().into())),
        (
            "oldDataClassification".into(),
            CborValue::Text(old_dc.into()),
        ),
        (
            "newDataClassification".into(),
            CborValue::Text(new_dc.into()),
        ),
    ]
}

// ===========================================================================
// Events (diff-events.ts)
// ===========================================================================

/// The two publisher-signature kinds are not here: their severity is decided
/// once per publisher by `publisher_signature_severity` (#236).
fn event_severity(kind: DiffKind) -> Severity {
    match kind {
        DiffKind::EventPublisherRemoved | DiffKind::EventSubscriberInducedCapabilityGained => {
            Severity::Medium
        }
        DiffKind::EventPublisherAdded => Severity::Info,
        DiffKind::EventSubscriberInducedCapabilityLost => Severity::Low,
        _ => Severity::Medium,
    }
}

/// #236: the severity of a kept publisher's signature finding, or `None` when
/// its signature did not change. The contract facts are looked up by the NEW
/// decl's `routine` (both maps are keyed by it once #156 paired the change); no
/// pair means `signature_change` cannot read them, and a changed `eventId` alone
/// stays Critical.
fn publisher_signature_severity(
    indexes: &DiffIndexes,
    old_decl: &CborValue,
    new_decl: &CborValue,
) -> Option<(Severity, Details)> {
    let routine = get_str(new_decl, "routine").unwrap_or("");
    let (change, extra) = match (
        indexes.old_contracts_by_subject.get(routine),
        indexes.new_contracts_by_subject.get(routine),
    ) {
        (Some(old), Some(new)) => (
            contract_signature_change(old, new),
            parameter_details(old.fact, new.fact),
        ),
        _ => (SignatureChange::Unchanged, Vec::new()),
    };
    let severity = match change {
        SignatureChange::NonBreakingAppend => Severity::Low,
        SignatureChange::Breaking => Severity::Critical,
        SignatureChange::Unchanged
            if get_str(old_decl, "eventId") != get_str(new_decl, "eventId") =>
        {
            Severity::Critical
        }
        SignatureChange::Unchanged => return None,
    };
    Some((severity, extra))
}

/// A finding's `details` entries.
type Details = Vec<(String, CborValue)>;

/// #236 G4: `oldParameters` / `newParameters` details when both facts carry
/// the list. A pure rename or reorder has equal hashes and event ids, so these
/// are what shows the change. Details are not hashed into finding ids.
fn parameter_details(old: &CborValue, new: &CborValue) -> Details {
    match (get_array(old, "parameters"), get_array(new, "parameters")) {
        (Some(o), Some(n)) => vec![
            ("oldParameters".into(), CborValue::Array(o.to_vec())),
            ("newParameters".into(), CborValue::Array(n.to_vec())),
        ],
        _ => Vec::new(),
    }
}

struct EventIdentity {
    publisher_object: String,
    event_name: String,
}

fn parse_event_identity(event_id: &str) -> EventIdentity {
    let parts: Vec<&str> = event_id.split("::").collect();
    if parts.len() < 3 {
        return EventIdentity {
            publisher_object: parts.first().copied().unwrap_or("").to_string(),
            event_name: parts.get(1).copied().unwrap_or("").to_string(),
        };
    }
    let event_name = parts[parts.len() - 2].to_string();
    let publisher_object = parts[..parts.len() - 2].join("::");
    EventIdentity {
        publisher_object,
        event_name,
    }
}

fn publisher_identity_key(decl: &CborValue) -> String {
    let id = get_str(decl, "eventId").unwrap_or("");
    let p = parse_event_identity(id);
    format!("{}::{}", p.publisher_object, p.event_name)
}

#[allow(clippy::too_many_arguments)]
fn event_finding(
    kind: DiffKind,
    severity: Severity,
    subject_id: &str,
    secondary_key: &str,
    details: Vec<(String, CborValue)>,
    indexes: &DiffIndexes,
) -> DiffFinding {
    make_finding(
        DiffCategory::Events,
        kind,
        severity,
        subject_id,
        Some(secondary_key),
        vec![subject_id.to_string()],
        details,
        indexes,
    )
}

fn event_details(
    kind: DiffKind,
    publisher_object: &str,
    event_name: &str,
    old_event_id: Option<&str>,
    new_event_id: Option<&str>,
) -> Vec<(String, CborValue)> {
    let mut d = vec![
        ("kind".into(), CborValue::Text(kind.as_str().into())),
        (
            "publisherObject".into(),
            CborValue::Text(publisher_object.into()),
        ),
        ("eventName".into(), CborValue::Text(event_name.into())),
    ];
    if let Some(o) = old_event_id {
        d.push(("oldEventId".into(), CborValue::Text(o.into())));
    }
    if let Some(n) = new_event_id {
        d.push(("newEventId".into(), CborValue::Text(n.into())));
    }
    d
}

pub fn diff_events(indexes: &DiffIndexes) -> Vec<DiffFinding> {
    let mut out: Vec<DiffFinding> = Vec::new();

    // publisher maps keyed by identity (object::name), last-wins (Map.set semantics).
    let mut old_publishers: IndexMap<String, &CborValue> = IndexMap::new();
    let mut new_publishers: IndexMap<String, &CborValue> = IndexMap::new();
    for decls in indexes.old_events_by_subject.values() {
        for decl in decls {
            if get_str(decl, "kind") != Some("publisher") {
                continue;
            }
            old_publishers.insert(publisher_identity_key(decl), decl);
        }
    }
    for decls in indexes.new_events_by_subject.values() {
        for decl in decls {
            if get_str(decl, "kind") != Some("publisher") {
                continue;
            }
            new_publishers.insert(publisher_identity_key(decl), decl);
        }
    }

    // #236: one severity (and the G4 parameter details) per kept publisher whose
    // signature changed, read by the generic and the contract finding alike.
    let changed: IndexMap<&String, (Severity, Details)> = old_publishers
        .iter()
        .filter_map(|(key, old_decl)| {
            let new_decl = new_publishers.get(key)?;
            publisher_signature_severity(indexes, old_decl, new_decl).map(|s| (key, s))
        })
        .collect();

    for (key, old_decl) in &old_publishers {
        let new_decl = new_publishers.get(key);
        let old_id = get_str(old_decl, "eventId").unwrap_or("");
        let parsed = parse_event_identity(old_id);
        match new_decl {
            None => {
                let routine = indexes.normalize_old(get_str(old_decl, "routine").unwrap_or(""));
                out.push(event_finding(
                    DiffKind::EventPublisherRemoved,
                    event_severity(DiffKind::EventPublisherRemoved),
                    &routine,
                    &parsed.event_name,
                    event_details(
                        DiffKind::EventPublisherRemoved,
                        &parsed.publisher_object,
                        &parsed.event_name,
                        Some(old_id),
                        None,
                    ),
                    indexes,
                ));
            }
            Some(new_decl) => {
                let new_id = get_str(new_decl, "eventId").unwrap_or("");
                if let Some((severity, extra)) = changed.get(key) {
                    let routine = get_str(new_decl, "routine").unwrap_or("");
                    let mut details = event_details(
                        DiffKind::EventPublisherSignatureChanged,
                        &parsed.publisher_object,
                        &parsed.event_name,
                        Some(old_id),
                        Some(new_id),
                    );
                    details.extend(extra.iter().cloned());
                    out.push(event_finding(
                        DiffKind::EventPublisherSignatureChanged,
                        *severity,
                        routine,
                        &parsed.event_name,
                        details,
                        indexes,
                    ));
                }
            }
        }
    }

    for (key, new_decl) in &new_publishers {
        if old_publishers.contains_key(key) {
            continue;
        }
        let new_id = get_str(new_decl, "eventId").unwrap_or("");
        let parsed = parse_event_identity(new_id);
        let routine = get_str(new_decl, "routine").unwrap_or("");
        out.push(event_finding(
            DiffKind::EventPublisherAdded,
            event_severity(DiffKind::EventPublisherAdded),
            routine,
            &parsed.event_name,
            event_details(
                DiffKind::EventPublisherAdded,
                &parsed.publisher_object,
                &parsed.event_name,
                None,
                Some(new_id),
            ),
            indexes,
        ));
    }

    // Phase 3: subscribers-by-event.
    let mut old_subs_by_event: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    let mut new_subs_by_event: IndexMap<String, Vec<&CborValue>> = IndexMap::new();
    for decls in indexes.old_events_by_subject.values() {
        for d in decls {
            if get_str(d, "kind") != Some("subscriber") {
                continue;
            }
            let p = parse_event_identity(get_str(d, "eventId").unwrap_or(""));
            let k = format!("{}::{}", p.publisher_object, p.event_name);
            old_subs_by_event.entry(k).or_default().push(d);
        }
    }
    for decls in indexes.new_events_by_subject.values() {
        for d in decls {
            if get_str(d, "kind") != Some("subscriber") {
                continue;
            }
            let p = parse_event_identity(get_str(d, "eventId").unwrap_or(""));
            let k = format!("{}::{}", p.publisher_object, p.event_name);
            new_subs_by_event.entry(k).or_default().push(d);
        }
    }

    // Specialization: signature-change WITH subscribers → ContractChanged…, suppress
    // the generic signature-changed for that event key.
    let mut suppress_keys: IndexSet<String> = IndexSet::new();
    let mut contract_findings: Vec<DiffFinding> = Vec::new();
    for (key, old_decl) in &old_publishers {
        let Some(new_decl) = new_publishers.get(key) else {
            continue;
        };
        let old_id = get_str(old_decl, "eventId").unwrap_or("");
        let new_id = get_str(new_decl, "eventId").unwrap_or("");
        let Some((severity, extra)) = changed.get(key) else {
            continue;
        };
        let has_subs = old_subs_by_event.get(key).map(|v| v.len()).unwrap_or(0)
            + new_subs_by_event.get(key).map(|v| v.len()).unwrap_or(0)
            > 0;
        if !has_subs {
            continue;
        }
        suppress_keys.insert(key.clone());
        let parsed = parse_event_identity(new_id);
        let routine = get_str(new_decl, "routine").unwrap_or("");
        let mut details = event_details(
            DiffKind::EventContractChangedWithAffectedSubscribers,
            &parsed.publisher_object,
            &parsed.event_name,
            Some(old_id),
            Some(new_id),
        );
        details.extend(extra.iter().cloned());
        contract_findings.push(event_finding(
            DiffKind::EventContractChangedWithAffectedSubscribers,
            *severity,
            routine,
            &parsed.event_name,
            details,
            indexes,
        ));
    }

    // Filter out suppressed signature findings, then append contract findings.
    let filtered: Vec<DiffFinding> = out
        .into_iter()
        .filter(|f| {
            if f.kind != DiffKind::EventPublisherSignatureChanged {
                return true;
            }
            let po = detail_str(&f.details, "publisherObject");
            let en = detail_str(&f.details, "eventName");
            let k = format!("{po}::{en}");
            !suppress_keys.contains(&k)
        })
        .collect();
    out = filtered;
    out.extend(contract_findings);

    // Subscriber-induced capability delta.
    let matched_event_keys: IndexSet<String> = old_subs_by_event
        .keys()
        .chain(new_subs_by_event.keys())
        .cloned()
        .collect();

    for key in &matched_event_keys {
        let old_writes = writes_of(
            old_subs_by_event.get(key),
            &indexes.old_capability_facts_by_subject,
            |r| indexes.normalize_old(r),
            indexes,
        );
        let new_writes = writes_of(
            new_subs_by_event.get(key),
            &indexes.new_capability_facts_by_subject,
            str::to_string,
            indexes,
        );
        let mut split = key.splitn(2, "::");
        let publisher_object = split.next().unwrap_or("");
        let event_name = split.next().unwrap_or("");
        let subject = match (new_publishers.get(key), old_publishers.get(key)) {
            (Some(d), _) => get_str(d, "routine").map(str::to_string),
            (None, Some(d)) => get_str(d, "routine").map(|r| indexes.normalize_old(r)),
            (None, None) => None,
        };
        let Some(subject) = subject else {
            continue;
        };
        let subject = subject.as_str();
        let induced = |kind: DiffKind, arm: bool| {
            let mut d = vec![
                ("kind".into(), CborValue::Text(kind.as_str().into())),
                (
                    "publisherObject".into(),
                    CborValue::Text(publisher_object.into()),
                ),
                ("eventName".into(), CborValue::Text(event_name.into())),
            ];
            push_condition(&mut d, arm);
            d
        };

        // ENG-1243: `side`, when a subscriber of it may do the write in some build.
        let lacking = |side: Side, table: &str, op: &str| {
            let (subs, facts) = match side {
                Side::Old => (&old_subs_by_event, &indexes.old_capability_facts_by_subject),
                Side::New => (&new_subs_by_event, &indexes.new_capability_facts_by_subject),
            };
            let is = |f: &CborValue| {
                get_str(f, "resourceKind") == Some("table")
                    && get_str(f, "resourceId") == Some(table)
                    && get_str(f, "op") == Some(op)
            };
            let may = |sub: &&CborValue| {
                let routine = get_str(sub, "routine").unwrap_or("");
                let routine = match side {
                    Side::Old => indexes.normalize_old(routine),
                    Side::New => routine.to_string(),
                };
                indexes.some_build_has(side, &routine, facts, is)
            };
            (subs.get(key).into_iter().flatten().any(may)).then_some(side)
        };

        // gained: new not in old.
        for (table, ops) in &new_writes {
            let old_ops = old_writes.get(table);
            for (op, &arm) in ops {
                if old_ops.is_some_and(|s| s.contains_key(op)) {
                    continue;
                }
                let kind = DiffKind::EventSubscriberInducedCapabilityGained;
                let sk = format!("{event_name}|{table}|{op}");
                let mut finding = event_finding(
                    kind,
                    event_severity(kind),
                    subject,
                    &sk,
                    induced(kind, arm),
                    indexes,
                );
                finding.lacking = lacking(Side::Old, table, op);
                out.push(finding);
            }
        }
        // lost: old not in new.
        for (table, ops) in &old_writes {
            let new_ops = new_writes.get(table);
            for (op, &arm) in ops {
                if new_ops.is_some_and(|s| s.contains_key(op)) {
                    continue;
                }
                let kind = DiffKind::EventSubscriberInducedCapabilityLost;
                let sk = format!("{event_name}|{table}|{op}");
                let mut finding = event_finding(
                    kind,
                    event_severity(kind),
                    subject,
                    &sk,
                    induced(kind, arm),
                    indexes,
                );
                finding.lacking = lacking(Side::New, table, op);
                out.push(finding);
            }
        }
    }

    sort_by_id(&mut out);
    out
}

/// tableId → ordered write ops over a subscriber set's capability facts, each with whether
/// only a configured dispatch reaches it (ENG-762).
/// `key_of` maps a declaration's `routine` to the key `cap_map` uses.
fn writes_of(
    subs: Option<&Vec<&CborValue>>,
    cap_map: &IndexMap<String, Vec<&CborValue>>,
    key_of: impl Fn(&str) -> String,
    indexes: &DiffIndexes,
) -> IndexMap<String, BTreeMap<String, bool>> {
    let mut m: IndexMap<String, BTreeMap<String, bool>> = IndexMap::new();
    let Some(subs) = subs else {
        return m;
    };
    for s in subs {
        let routine = key_of(get_str(s, "routine").unwrap_or(""));
        let Some(facts) = cap_map.get(&routine) else {
            continue;
        };
        for f in facts {
            if get_str(f, "resourceKind") != Some("table") {
                continue;
            }
            let op = get_str(f, "op").unwrap_or("");
            if write_op_bit(op).is_none() {
                continue;
            }
            let Some(rid) = get_str(f, "resourceId") else {
                continue;
            };
            *m.entry(rid.to_string())
                .or_default()
                .entry(op.to_string())
                .or_insert(true) &= indexes.only_configured(f);
        }
    }
    m
}

fn detail_str(details: &[(String, CborValue)], key: &str) -> String {
    for (k, v) in details {
        if k == key
            && let CborValue::Text(s) = v
        {
            return s.clone();
        }
    }
    String::new()
}

// ===========================================================================
// Capabilities (diff-capabilities.ts)
// ===========================================================================

fn capability_severity(kind: DiffKind) -> Severity {
    match kind {
        DiffKind::CapabilityGainedCommit | DiffKind::CapabilityGainedDynamicDispatch => {
            Severity::High
        }
        DiffKind::CapabilityGainedWrite
        | DiffKind::CapabilityGainedRead
        | DiffKind::CapabilityGainedHttp
        | DiffKind::CapabilityGainedTelemetry
        | DiffKind::CapabilityGainedIsolatedStorage
        | DiffKind::CapabilityGainedFile
        | DiffKind::CapabilityGainedEventPublish
        | DiffKind::CapabilityLost => Severity::Medium,
        DiffKind::CapabilityLostUnderCoverage
        | DiffKind::CapabilityMovedToConfiguredDispatch
        | DiffKind::CapabilityMovedToCode => Severity::Low,
        _ => Severity::Medium,
    }
}

/// ENG-762: the details entry of an effect or a permission that is there only through a
/// configured dispatch, last (`format::configured_note` words it).
fn push_condition(details: &mut Vec<(String, CborValue)>, only_configured: bool) {
    if only_configured {
        details.push(("condition".into(), CborValue::Text(CONDITION.into())));
    }
}

/// One side's facts of a subject by [`cap_fact_key`]: the last fact of each key, and whether
/// every fact of the key is there only through a configured dispatch.
fn caps_by_key<'a>(
    facts: Option<&Vec<&'a CborValue>>,
    indexes: &DiffIndexes,
) -> IndexMap<String, (&'a CborValue, bool)> {
    let mut by_key: IndexMap<String, (&'a CborValue, bool)> = IndexMap::new();
    for &f in facts.into_iter().flatten() {
        let arm = indexes.only_configured(f);
        by_key
            .entry(cap_fact_key(f))
            .and_modify(|(last, all)| {
                *last = f;
                *all &= arm;
            })
            .or_insert((f, arm));
    }
    by_key
}

/// The "gained" kind for a new capability fact, or None when it's not a tracked
/// gain. Mirrors `gainedKindFor`.
fn gained_kind_for(fact: &CborValue) -> Option<DiffKind> {
    let kind = get_str(fact, "resourceKind").unwrap_or("");
    let op = get_str(fact, "op").unwrap_or("");
    if kind == "table" {
        if op == "read" {
            return Some(DiffKind::CapabilityGainedRead);
        }
        if write_op_bit(op).is_some() {
            return Some(DiffKind::CapabilityGainedWrite);
        }
    }
    if kind == "transaction" && op == "commit" {
        return Some(DiffKind::CapabilityGainedCommit);
    }
    if kind == "http" {
        return Some(DiffKind::CapabilityGainedHttp);
    }
    if kind == "telemetry" {
        return Some(DiffKind::CapabilityGainedTelemetry);
    }
    if kind == "isolated-storage" {
        return Some(DiffKind::CapabilityGainedIsolatedStorage);
    }
    if kind == "file" {
        return Some(DiffKind::CapabilityGainedFile);
    }
    if kind == "event" && op == "publish" {
        return Some(DiffKind::CapabilityGainedEventPublish);
    }
    if matches!(kind, "codeunit" | "page" | "report") && op == "execute" {
        // extra.kind == "dispatch" && resourceId === undefined.
        let resource_id_absent = get_str(fact, "resourceId").is_none();
        let extra_kind = match fact {
            CborValue::Map(m) => match m.get("extra") {
                Some(extra) => get_str(extra, "kind"),
                None => None,
            },
            _ => None,
        };
        if extra_kind == Some("dispatch") && resource_id_absent {
            return Some(DiffKind::CapabilityGainedDynamicDispatch);
        }
    }
    None
}

/// factKey = `op|resourceKind|resourceId` (resourceId stringified, empty when absent).
fn cap_fact_key(fact: &CborValue) -> String {
    let op = get_str(fact, "op").unwrap_or("");
    let rk = get_str(fact, "resourceKind").unwrap_or("");
    let rid = get_str(fact, "resourceId").unwrap_or("");
    format!("{op}|{rk}|{rid}")
}

fn cap_details(fact: &CborValue) -> Vec<(String, CborValue)> {
    let mut d = vec![("kind".into(), CborValue::Null)]; // kind filled by caller
    let rk = get_str(fact, "resourceKind").unwrap_or("");
    d.push(("resourceKind".into(), CborValue::Text(rk.into())));
    if let Some(rid) = get_str(fact, "resourceId") {
        d.push(("resourceId".into(), CborValue::Text(rid.into())));
    }
    let op = get_str(fact, "op").unwrap_or("");
    d.push(("op".into(), CborValue::Text(op.into())));
    d
}

pub fn diff_capabilities(indexes: &DiffIndexes) -> Vec<DiffFinding> {
    let mut out: Vec<DiffFinding> = Vec::new();

    // allSubjects = union of old+new keys (Set insertion order: old keys, then new
    // keys not already present).
    let mut all_subjects: IndexSet<String> = IndexSet::new();
    for s in indexes.old_capability_facts_by_subject.keys() {
        all_subjects.insert(s.clone());
    }
    for s in indexes.new_capability_facts_by_subject.keys() {
        all_subjects.insert(s.clone());
    }

    for subject in &all_subjects {
        let old_by_key = caps_by_key(
            indexes.old_capability_facts_by_subject.get(subject),
            indexes,
        );
        let new_by_key = caps_by_key(
            indexes.new_capability_facts_by_subject.get(subject),
            indexes,
        );

        // Gains, and the effects both sides have that changed side (ENG-762).
        for (key, &(fact, arm)) in &new_by_key {
            let kind = match old_by_key.get(key) {
                Some(&(_, old_arm)) if old_arm == arm => continue,
                Some(_) if arm => DiffKind::CapabilityMovedToConfiguredDispatch,
                Some(_) => DiffKind::CapabilityMovedToCode,
                None => match gained_kind_for(fact) {
                    Some(gain) => gain,
                    None => continue,
                },
            };
            let mut details = cap_details(fact);
            details[0] = ("kind".into(), CborValue::Text(kind.as_str().into()));
            push_condition(&mut details, arm && !old_by_key.contains_key(key));
            out.push(make_finding(
                DiffCategory::Capabilities,
                kind,
                capability_severity(kind),
                subject,
                Some(key),
                vec![subject.clone()],
                details,
                indexes,
            ));
        }

        // Losses → provisional CapabilityLost.
        for (key, &(fact, arm)) in &old_by_key {
            if new_by_key.contains_key(key) {
                continue;
            }
            let kind = DiffKind::CapabilityLost;
            let mut details = cap_details(fact);
            details[0] = ("kind".into(), CborValue::Text(kind.as_str().into()));
            push_condition(&mut details, arm);
            out.push(make_finding(
                DiffCategory::Capabilities,
                kind,
                capability_severity(kind),
                subject,
                Some(key),
                vec![subject.clone()],
                details,
                indexes,
            ));
        }
    }

    sort_by_id(&mut out);
    out
}

// ===========================================================================
// Permissions (diff-permissions.ts) — RequiredPermissionFact only.
// ===========================================================================

fn permission_severity(kind: DiffKind) -> Severity {
    match kind {
        DiffKind::PermissionRightsExpanded | DiffKind::PermissionTargetAdded => Severity::High,
        DiffKind::PermissionRightsContracted | DiffKind::PermissionTargetRemoved => Severity::Low,
        _ => Severity::Medium,
    }
}

fn rights_of(fact: &CborValue) -> Vec<String> {
    get_array(fact, "rights")
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    CborValue::Text(s) => Some(s.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The rights one side needs on a target (a snapshot has one row per right), each with whether
/// only a configured dispatch needs it (ENG-762).
type Rights = BTreeMap<String, bool>;

/// The rights of `to` that `from` does not have are there, and only a configured dispatch needs
/// each of them.
fn only_by_arm(to: &Rights, from: Option<&Rights>) -> bool {
    let mut changed = to
        .iter()
        .filter(|(r, _)| from.is_none_or(|f| !f.contains_key(*r)))
        .map(|(_, arm)| *arm)
        .peekable();
    changed.peek().is_some() && changed.all(|arm| arm)
}

fn perm_details(
    kind: DiffKind,
    target_kind: &str,
    target_id: &str,
    old_rights: Option<&Rights>,
    new_rights: Option<&Rights>,
    only_configured: bool,
) -> Vec<(String, CborValue)> {
    let mut d = vec![
        ("kind".into(), CborValue::Text(kind.as_str().into())),
        ("targetKind".into(), CborValue::Text(target_kind.into())),
        ("targetId".into(), CborValue::Text(target_id.into())),
    ];
    for (key, rights) in [("oldRights", old_rights), ("newRights", new_rights)] {
        if let Some(r) = rights {
            d.push((
                key.into(),
                CborValue::Array(r.keys().map(|s| CborValue::Text(s.clone())).collect()),
            ));
        }
    }
    push_condition(&mut d, only_configured);
    d
}

/// One side's required rows of a subject, joined by `targetKind|target`.
fn perms_by_target(
    facts: Option<&Vec<&CborValue>>,
    indexes: &DiffIndexes,
) -> IndexMap<String, Rights> {
    let mut by_target: IndexMap<String, Rights> = IndexMap::new();
    for &f in facts.into_iter().flatten() {
        if get_str(f, "kind") != Some("required") {
            continue;
        }
        let tk = get_str(f, "targetKind").unwrap_or("");
        let tid = get_str(f, "target").unwrap_or("");
        let arm = indexes.only_configured(f);
        let joined = by_target.entry(format!("{tk}|{tid}")).or_default();
        for right in rights_of(f) {
            *joined.entry(right).or_insert(true) &= arm;
        }
    }
    by_target
}

pub fn diff_permissions(indexes: &DiffIndexes) -> Vec<DiffFinding> {
    let mut out: Vec<DiffFinding> = Vec::new();

    let mut all_subjects: IndexSet<String> = IndexSet::new();
    for s in indexes.old_permissions_by_subject.keys() {
        all_subjects.insert(s.clone());
    }
    for s in indexes.new_permissions_by_subject.keys() {
        all_subjects.insert(s.clone());
    }

    for subject in &all_subjects {
        let old_by_target =
            perms_by_target(indexes.old_permissions_by_subject.get(subject), indexes);
        let new_by_target =
            perms_by_target(indexes.new_permissions_by_subject.get(subject), indexes);
        // ENG-1243: `side`, when it may need in some build a right of `has` that it doesn't state.
        let lacking = |side: Side, key: &str, has: &Rights, states: Option<&Rights>| {
            let facts = match side {
                Side::Old => &indexes.old_permissions_by_subject,
                Side::New => &indexes.new_permissions_by_subject,
            };
            let is = |f: &CborValue| {
                let word = |name| get_str(f, name).unwrap_or("");
                word("kind") == "required"
                    && key == format!("{}|{}", word("targetKind"), word("target"))
                    && (rights_of(f).iter())
                        .any(|r| has.contains_key(r) && states.is_none_or(|s| !s.contains_key(r)))
            };
            (indexes.some_build_has(side, subject, facts, is)).then_some(side)
        };

        // Old targets — removals + rights changes.
        for (key, old_rights) in &old_by_target {
            let sep = key.find('|').unwrap_or(0);
            let tk = &key[..sep];
            let tid = &key[sep + 1..];
            let Some(new_rights) = new_by_target.get(key) else {
                let mut finding = make_finding(
                    DiffCategory::Permissions,
                    DiffKind::PermissionTargetRemoved,
                    permission_severity(DiffKind::PermissionTargetRemoved),
                    subject,
                    Some(key),
                    vec![subject.clone()],
                    perm_details(
                        DiffKind::PermissionTargetRemoved,
                        tk,
                        tid,
                        Some(old_rights),
                        None,
                        only_by_arm(old_rights, None),
                    ),
                    indexes,
                );
                finding.lacking = lacking(Side::New, key, old_rights, None);
                out.push(finding);
                continue;
            };

            // identical sets → skip.
            if old_rights.keys().eq(new_rights.keys()) {
                continue;
            }

            // Any right gained is an expansion, also beside a lost one.
            let gained = new_rights.keys().any(|r| !old_rights.contains_key(r));
            let (kind, only_configured, side) = if gained {
                (
                    DiffKind::PermissionRightsExpanded,
                    only_by_arm(new_rights, Some(old_rights)),
                    lacking(Side::Old, key, new_rights, Some(old_rights)),
                )
            } else {
                (
                    DiffKind::PermissionRightsContracted,
                    only_by_arm(old_rights, Some(new_rights)),
                    lacking(Side::New, key, old_rights, Some(new_rights)),
                )
            };
            let mut finding = make_finding(
                DiffCategory::Permissions,
                kind,
                permission_severity(kind),
                subject,
                Some(key),
                vec![subject.clone()],
                perm_details(
                    kind,
                    tk,
                    tid,
                    Some(old_rights),
                    Some(new_rights),
                    only_configured,
                ),
                indexes,
            );
            finding.lacking = side;
            out.push(finding);
        }

        // New targets — additions.
        for (key, new_rights) in &new_by_target {
            if old_by_target.contains_key(key) {
                continue;
            }
            let sep = key.find('|').unwrap_or(0);
            let tk = &key[..sep];
            let tid = &key[sep + 1..];
            let mut finding = make_finding(
                DiffCategory::Permissions,
                DiffKind::PermissionTargetAdded,
                permission_severity(DiffKind::PermissionTargetAdded),
                subject,
                Some(key),
                vec![subject.clone()],
                perm_details(
                    DiffKind::PermissionTargetAdded,
                    tk,
                    tid,
                    None,
                    Some(new_rights),
                    only_by_arm(new_rights, None),
                ),
                indexes,
            );
            finding.lacking = lacking(Side::Old, key, new_rights, None);
            out.push(finding);
        }
    }

    sort_by_id(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ids::{ParamSpec, canonical_param_spec};

    /// One `parameters` entry, rendered by the same formatter `derive_contracts` uses.
    fn param(name: &str, type_text: &str, is_var: bool) -> CborValue {
        let spec = ParamSpec {
            type_text: type_text.into(),
            is_var,
        };
        CborValue::Text(canonical_param_spec(&spec, Some(name)))
    }

    /// A routine contract fact; `attr` empty means no attribute at all.
    fn fact(vis: &str, attr: &str, params: Option<Vec<CborValue>>) -> CborValue {
        fact_args(vis, attr, "h", params)
    }

    /// `fact` with the attribute's `argsHash` stated (e.g. an `IncludeSender` flip).
    fn fact_args(vis: &str, attr: &str, args: &str, params: Option<Vec<CborValue>>) -> CborValue {
        let mut m: IndexMap<String, CborValue> = IndexMap::new();
        m.insert("kind".into(), CborValue::Text("routine".into()));
        m.insert("visibility".into(), CborValue::Text(vis.into()));
        m.insert("signatureFingerprint".into(), CborValue::Text("fp".into()));
        let attrs = if attr.is_empty() {
            vec![]
        } else {
            let mut a: IndexMap<String, CborValue> = IndexMap::new();
            a.insert("name".into(), CborValue::Text(attr.into()));
            a.insert("argsHash".into(), CborValue::Text(args.into()));
            vec![CborValue::Map(a)]
        };
        m.insert("attributes".into(), CborValue::Array(attrs));
        if let Some(p) = params {
            m.insert("parameters".into(), CborValue::Array(p));
        }
        CborValue::Map(m)
    }

    /// #236 test 1: which publisher signature changes are a non-breaking append.
    /// The rename, retype and `var`-flip rows also append, so only the
    /// per-parameter compare can reject them.
    #[test]
    fn non_breaking_event_append_matrix() {
        let a = || param("Handled", "Boolean", true);
        let b = || param("Qty", "Decimal", false);
        let c = || param("Code", "Code[20]", false);
        let check = |vis: &str, attr: &str, old: Vec<CborValue>, new: Vec<CborValue>| {
            is_non_breaking_event_append(&fact(vis, attr, Some(old)), &fact(vis, attr, Some(new)))
        };
        for vis in ["local", "internal"] {
            for attr in ["IntegrationEvent", "BusinessEvent", "integrationevent"] {
                assert!(
                    check(vis, attr, vec![a()], vec![a(), b()]),
                    "{vis} [{attr}]"
                );
            }
        }
        for (vis, attr, why) in [
            ("public", "IntegrationEvent", "public"),
            ("protected", "IntegrationEvent", "protected"),
            ("local", "ExternalBusinessEvent", "ExternalBusinessEvent"),
            ("local", "", "plain local routine"),
        ] {
            assert!(!check(vis, attr, vec![a()], vec![a(), b()]), "{why}");
        }
        let local = |old, new| check("local", "IntegrationEvent", old, new);
        assert!(!local(vec![a()], vec![a()]), "unchanged");
        assert!(!local(vec![a(), b()], vec![a()]), "removed");
        assert!(!local(vec![a(), b()], vec![a(), c(), b()]), "inserted");
        assert!(
            !local(vec![a(), b()], vec![b(), a(), c()]),
            "reordered+append"
        );
        let renamed = param("IsHandled", "Boolean", true);
        assert!(!local(vec![a()], vec![renamed, b()]), "rename+append");
        let retyped = param("Handled", "Integer", true);
        assert!(!local(vec![a()], vec![retyped, b()]), "retype+append");
        let unvar = param("Handled", "Boolean", false);
        assert!(!local(vec![a()], vec![unvar, b()]), "var+append");
        let i = "IntegrationEvent";
        assert!(
            !is_non_breaking_event_append(
                &fact("local", i, None),
                &fact("local", i, Some(vec![a()]))
            ),
            "old without parameters"
        );
        assert!(
            !is_non_breaking_event_append(&fact("local", i, Some(vec![])), &fact("local", i, None)),
            "new without parameters"
        );
        // F3: each side must be eligible on its own.
        for (old_vis, new_vis) in [("local", "public"), ("public", "local")] {
            assert!(
                !is_non_breaking_event_append(
                    &fact(old_vis, i, Some(vec![a()])),
                    &fact(new_vis, i, Some(vec![a(), b()]))
                ),
                "{old_vis} -> {new_vis}"
            );
        }
        // CR1: an `IncludeSender` / `GlobalVarAccess` flip with the append breaks
        // subscribers that take `sender` or read globals.
        assert!(
            !is_non_breaking_event_append(
                &fact_args("local", i, "h", Some(vec![a()])),
                &fact_args("local", i, "h2", Some(vec![a(), b()]))
            ),
            "attribute args changed + append"
        );
        // F5: attribute names keep their source case; the compare ignores it.
        assert!(
            is_non_breaking_event_append(
                &fact("local", "IntegrationEvent", Some(vec![a()])),
                &fact("local", "integrationevent", Some(vec![a(), b()]))
            ),
            "attribute name case changed + append"
        );
    }

    /// #236 F1: names are not in the fingerprint, so a pure rename or a
    /// same-type reorder shows only in `parameters`; both break subscribers
    /// (AS0025). The facts here share one fingerprint.
    #[test]
    fn signature_change_reads_the_parameter_list() {
        let x = || param("X", "Integer", false);
        let y = || param("Y", "Integer", false);
        let change = |old: Option<Vec<CborValue>>, new: Option<Vec<CborValue>>| {
            signature_change(
                &fact("local", "IntegrationEvent", old),
                &fact("local", "IntegrationEvent", new),
            )
        };
        use SignatureChange::*;
        assert_eq!(
            change(Some(vec![x(), y()]), Some(vec![x(), y()])),
            Unchanged
        );
        assert_eq!(change(None, None), Unchanged, "no lists, same fingerprint");
        assert_eq!(
            change(Some(vec![x(), y()]), Some(vec![y(), x()])),
            Breaking,
            "reordered"
        );
        let renamed = param("Z", "Integer", false);
        assert_eq!(
            change(Some(vec![x()]), Some(vec![renamed])),
            Breaking,
            "renamed"
        );
        assert_eq!(
            change(Some(vec![x()]), Some(vec![x(), y()])),
            NonBreakingAppend,
            "appended"
        );
    }
}
