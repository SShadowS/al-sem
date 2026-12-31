//! `fingerprintOf` — port of al-sem `src/projection/finding-fingerprint.ts`.
//!
//! A stable edit-survival key. CRITICAL: it hashes the INTERNAL `rootCauseKey` +
//! INTERNAL `affectedTables` — the finding BEFORE the stable projection. So the
//! detector computes it over internal ids, and the projection copies it verbatim.
//!
//!   sha256( detector | objectType/objectKey | routineName |
//!           affectedTables.join(",") | rootCauseKey )  → first 16 hex chars
//!
//! `objectType/objectKey` (the key is the number, or `@name` for a numberless
//! object) is the OWNING object of the finding's
//! `primaryLocation.enclosingRoutineId` (empty when unresolved); `routineName` is
//! that routine's name (empty when unresolved). Uses plain UTF-8 sha256 (Node's
//! `createHash("sha256").update(str)`), NOT the UTF-16 length-prefixed framing.
//!
//! ## Routine-id stabilization (edit-stable fingerprint)
//!
//! The `rootCauseKey` embeds INTERNAL routine ids — directly, or as the PREFIX of
//! operation/callsite/loop ids (`${routineId}/suffix`). That internal id is
//! `{appScope}/{keyHash}` (`ids::encode_routine_id`; until the routine-id
//! migration its prefix was the workspace `modelInstanceId`, which shifted when any
//! `.al` file was added, removed or renamed). It is an engine-internal handle:
//! hashing it verbatim would tie the fingerprint to the id encoding, so a change
//! of encoding would move every fingerprint for an identical logical finding.
//!
//! To match al-sem's NEW stabilized fingerprint (`src/projection/finding-fingerprint.ts`),
//! we build a map from EVERY routine's internal id → its `StableRoutineId`
//! (`${appGuid}:${objectType}:${objectKey}#${64 lowercase hex}` — the hex is the
//! `normalizedSignatureHash` for a member-less routine and its enclosing-member fold
//! for a member trigger, see `ids::to_stable_routine_id_from_parts`) — for ALL
//! routines, SOURCE and DEPENDENCY alike — and substitute every internal routine-id
//! occurrence in the `rootCauseKey` before hashing. Because operation/callsite/loop
//! ids carry the routine id as a prefix, replacing the routine-id substring preserves
//! the `/suffix`. The result is independent of the internal id's prefix
//! (edit-stable); `tests/cli/ids_parent_baseline.rs` pins that across the
//! migration.
//!
//! Routines whose `normalized_signature_hash` is empty are skipped (no stable form to
//! swap to — `to_stable_routine_id_from_parts` would emit a degenerate trailing `#`).
//!
//! ⟨task 4⟩ **This is where the member discriminator on the STABLE id pays off.**
//! Task 3 gave two sibling `trigger OnAction()` bodies distinct INTERNAL ids, but
//! both still substituted to one stable id here, so their findings hashed to one
//! fingerprint and a single baseline entry suppressed both. Folding the enclosing
//! member into the stable id closes that (measured on DO: duplicate-fingerprint
//! excess x0.43, the residual being `d55`'s then loop-only `rootCauseKey`, not
//! an id collision; ENG-101 put the published event and its repeat number in that
//! key, so no two d55 findings share a fingerprint).
//! Internal ids are `{appScope}/{64 hex}`, one scope per app
//! (`ids::encode_routine_id`), so a cross-app model carries several prefixes;
//! the substitution maps every app's routines to the SAME kind of
//! `StableRoutineId`. This unifies the prior dep-only special case into one
//! all-routines map.

use crate::engine::ids::{is_lower_hex, sha256_hex};
use crate::engine::l5::finding::Finding;
use crate::program::model::workspace::{ModelObject, ModelRoutine};
use std::collections::HashMap;

/// Per-model id indexes for the fingerprint (routine-by-internal-id +
/// object-by-internal-id + all-routines stabilization map). Built once per run.
pub struct FingerprintIndex<'a> {
    routines_by_id: HashMap<&'a str, &'a ModelRoutine>,
    objects_by_id: HashMap<&'a str, &'a ModelObject>,
    /// EVERY routine's internal id → stable routine id (source AND dep). Used to
    /// substitute internal routine-id occurrences in the `rootCauseKey` before
    /// hashing, making the fingerprint edit-/cache-independent. EMPTY only for an
    /// empty model → `fingerprint_of` is then a no-op. Borrows the model's strings.
    stable_by_id: HashMap<&'a str, &'a str>,
    /// The distinct `"{appScope}/"` prefixes present in `stable_by_id`'s keys
    /// (each key up to and including its first `/`), longest-first: one per app
    /// in the model. Internal RoutineIds have the fixed shape
    /// `"{appScope}/{64 lowercase hex}"` (`ids::encode_routine_id`), so `substitute_stable_ids` finds candidate id
    /// occurrences by scanning for these prefixes instead of trying every id at
    /// every byte — turning the per-finding O(F·(R log R + L·R)) scan into O(L).
    routine_id_prefixes: Vec<String>,
    /// ENG-28: every model row of each routine id (`#if` arms, split declarations), for the stable site keys.
    rows_by_id: HashMap<&'a str, Vec<&'a ModelRoutine>>,
    /// ENG-28: the stable site keys of each routine id, built on demand (detectors fingerprint under `par_iter`).
    /// Keyed by an owned id: a `&'a str` inside the `Mutex` would make the index invariant in `'a`.
    site_keys:
        std::sync::Mutex<HashMap<String, std::sync::Arc<crate::engine::l5::stable_site::SiteKeys>>>,
    /// ENG-28: the site ids this index hashed as written, by cause (reported per run, never a panic).
    unmapped: crate::engine::l5::stable_site::UnmappedCounts,
}

impl FingerprintIndex<'_> {
    /// The retained census's shallow walk (#160 §4.1.5).
    pub(crate) fn census_tally(&self) -> crate::engine::census::Tally {
        let mut t = crate::engine::census::Tally::default();
        t.buf::<(&str, &ModelRoutine)>(self.routines_by_id.len())
            .buf::<(&str, &ModelObject)>(self.objects_by_id.len())
            .buf::<(&str, &str)>(self.stable_by_id.len())
            .buf::<String>(self.routine_id_prefixes.len())
            .strs(&self.routine_id_prefixes)
            // ENG-28: the rows per id (one `Vec` per routine id) and the site-key memo's slots (its keys are only
            // the routine ids a finding's key named; their contents are not walked).
            .buf::<(&str, Vec<&ModelRoutine>)>(self.rows_by_id.len())
            .buf::<&ModelRoutine>(self.rows_by_id.values().map(Vec::len).sum())
            .buf::<(
                String,
                std::sync::Arc<crate::engine::l5::stable_site::SiteKeys>,
            )>(self.site_keys.lock().map_or(0, |m| m.len()));
        t
    }
}

impl<'a> FingerprintIndex<'a> {
    /// Build the fingerprint index. Maps EVERY routine's internal id to its stable
    /// id (source AND dependency) so that all internal routine-id occurrences in a
    /// `rootCauseKey` are stabilized before hashing. Routines whose
    /// `normalized_signature_hash` is empty are skipped (no stable form). This is
    /// the single, unified path — there is no longer a dep-only variant.
    pub fn build(routines: &'a [ModelRoutine], objects: &'a [ModelObject]) -> Self {
        let routines_by_id: HashMap<&str, &ModelRoutine> =
            routines.iter().map(|r| (r.id.as_str(), r)).collect();
        let objects_by_id: HashMap<&str, &ModelObject> =
            objects.iter().map(|o| (o.id.as_str(), o)).collect();

        // Map every routine's INTERNAL id → its modelInstanceId-/cache-independent
        // StableRoutineId. Skip routines with an empty normalized_signature_hash
        // (mirrors al-sem skipping `normalizedSignatureHash === ""`).
        // ⟨final-branch-review-l3.md M-7⟩ The "degenerate trailing `#`" rationale
        // is only half-true: it holds for a MEMBER-LESS routine (empty hash → an
        // empty six-part join, a real degenerate id with nothing to swap to), but
        // NOT for a member-trigger routine — `sha256_of_strings(["", member])`
        // still folds to 64 real hex, so there is nothing degenerate to avoid
        // there. Unreachable either way in production (assembly always computes a
        // non-empty `normalized_signature_hash`), so this skip is conservative
        // rather than wrong, and the comment above states only the case where the
        // rationale actually applies.
        let stable_by_id: HashMap<&str, &str> = routines
            .iter()
            .filter(|r| !r.normalized_signature_hash.is_empty())
            .map(|r| (r.id.as_str(), r.stable_routine_id.as_str()))
            .collect();

        // Distinct `"{appScope}/"` prefixes (key up to and including its first
        // `/`). Deduplicated via BTreeSet, then sorted longest-first so a longer
        // prefix shadows a shorter one that is its own prefix (mirrors the old
        // scan's longest-key-first shadowing). One per app in the model; every
        // scope is 16 hex, so they never shadow each other.
        let routine_id_prefixes: Vec<String> = {
            let mut v: Vec<String> = stable_by_id
                .keys()
                .filter_map(|k| k.find('/').map(|i| k[..=i].to_string()))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            v.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
            v
        };

        let mut rows_by_id: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
        for r in routines {
            rows_by_id.entry(r.id.as_str()).or_default().push(r);
        }

        FingerprintIndex {
            routines_by_id,
            objects_by_id,
            stable_by_id,
            routine_id_prefixes,
            rows_by_id,
            site_keys: std::sync::Mutex::new(HashMap::new()),
            unmapped: crate::engine::l5::stable_site::UnmappedCounts::default(),
        }
    }

    /// ENG-28: the site ids this index could not key, by cause (a run reports them through
    /// [`UnmappedCounts::diagnostic`](crate::engine::l5::stable_site::UnmappedCounts::diagnostic)).
    #[must_use]
    pub fn unmapped(&self) -> &crate::engine::l5::stable_site::UnmappedCounts {
        &self.unmapped
    }

    /// ENG-28: the stable site keys of routine id `id` (memoized; `None` for an id the model does not hold).
    fn site_keys_of(
        &self,
        id: &str,
    ) -> Option<std::sync::Arc<crate::engine::l5::stable_site::SiteKeys>> {
        let (key, rows) = self.rows_by_id.get_key_value(id)?;
        if let Some(k) = self.site_keys.lock().expect("site-key memo").get(*key) {
            return Some(k.clone());
        }
        // Built outside the lock (detectors fingerprint in parallel); a race builds twice, keeps the first.
        let built = std::sync::Arc::new(crate::engine::l5::stable_site::site_keys(key, rows));
        let mut memo = self.site_keys.lock().expect("site-key memo");
        Some(memo.entry((*key).to_string()).or_insert(built).clone())
    }

    /// ENG-1024: d1's key, and its loose form, of the loop `loop_id` of routine id `routine_id`
    /// ([`loop_keys_by_record`](crate::engine::l5::stable_site::loop_keys_by_record)); `None` for a loop
    /// the model does not hold.
    pub(crate) fn loop_key(&self, routine_id: &str, loop_id: &str) -> Option<(String, String)> {
        let rows = self.rows_by_id.get(routine_id)?;
        let suffix = loop_id.strip_prefix(routine_id)?.strip_prefix('/')?;
        crate::engine::l5::stable_site::loop_keys_by_record(routine_id, rows).remove(suffix)
    }

    /// The model routine with internal id `id`.
    pub fn routine(&self, id: &str) -> Option<&'a ModelRoutine> {
        self.routines_by_id.get(id).copied()
    }

    /// The LAST model object row with internal id `id`. An `#if`-split id has
    /// one row per arm, so the row is the right one only for a read every arm
    /// agrees on: an object-scoped read (an object-anchored finding, an
    /// object's role), or the object type and key (the id holds both), as the
    /// fingerprint's own `anchor_of` / `object_part` read for a routine. Any
    /// other property of a routine's object comes from `DeclaringObjects::of`
    /// (#279).
    pub fn object_row_by_id(&self, id: &str) -> Option<&'a ModelObject> {
        self.objects_by_id.get(id).copied()
    }

    /// Compute the finding's fingerprint. Internal routine ids in `rootCauseKey`
    /// (directly, or as the prefix of operation/callsite/loop ids) are replaced with
    /// their stable ids before hashing (mirrors al-sem's stabilizing substitution —
    /// see module docs). Returns the first 16 hex chars of `sha256(parts.join("|"))`.
    pub fn fingerprint_of(&self, finding: &Finding) -> String {
        let (routine, obj_part) = self.anchor_of(finding);
        let routine_name = routine.map(|r| r.name.clone()).unwrap_or_default();
        let key = self.stabilize(&finding.root_cause_key);
        hash_strict(finding, &obj_part, &routine_name, &key)
    }

    /// #247: the routine-independent key. The fingerprint's parts with `routineName`
    /// blanked and, when the anchor is a routine, every occurrence of the anchor's
    /// internal or stable id in `rootCauseKey` (with the one `/op3`-style site-id
    /// segment minted on it) replaced by `~`. So the same problem moved to another routine of the
    /// same object keeps this key. Not unique: several findings can share one. On the
    /// `None` path, when the anchor is not a routine (d64's object id, an unresolved
    /// id), it IS `fingerprint_of` (returned as is).
    ///
    /// #252: when the detector states a [`LooseSubject`](crate::engine::l5::finding::LooseSubject),
    /// its key replaces the stripped `rootCauseKey` and is hashed as given (after
    /// `stabilize`, never stripped: it holds only what the detector chose, so an id
    /// in it is meant to be there), and its `object_id`, when set, replaces the
    /// anchor's object part. `None` is the #247 path above, unchanged.
    pub fn loose_fingerprint_of(&self, finding: &Finding) -> String {
        let (routine, anchor_obj) = self.anchor_of(finding);
        let (obj_part, key) = match (&finding.loose_subject, routine) {
            (Some(s), _) => {
                let obj_part = s
                    .object_id
                    .as_deref()
                    .map_or(anchor_obj, |id| self.object_part(id));
                // ENG-154: the tables only when they are the subject's own (`own_table`'s doc).
                return hash_loose(finding, &obj_part, &self.stabilize(&s.key), s.own_table);
            }
            (None, Some(r)) => (
                anchor_obj,
                strip_anchor(
                    &finding.root_cause_key,
                    &[r.id.as_str(), r.stable_routine_id.as_str()],
                ),
            ),
            // No routine to strip (d64's object anchor, an unresolved id): the loose key
            // is the fingerprint itself (#247 acceptance 5), whose input since ENG-154 holds
            // no tables, so the two stay equal by construction.
            (None, None) => return self.fingerprint_of(finding),
        };
        // The #247 fallback: with the routine and its site stripped, the table of the
        // finding's own operation is what keeps two findings of one object apart.
        hash_loose(finding, &obj_part, &self.stabilize(&key), true)
    }

    /// The `objectType/objectKey` part of the object with internal id `id`, or `id`
    /// itself when the index does not hold it (internal object ids are
    /// `{appGuid}/{type}/{key}`, so still stable). The last-wins row is safe
    /// here (#279): only type and key are read, and every row of the id has
    /// them, because the id contains them.
    fn object_part(&self, id: &str) -> String {
        self.objects_by_id
            .get(id)
            .map_or_else(|| id.to_string(), |o| object_type_key(o))
    }

    /// The anchor routine (`primaryLocation.enclosingRoutineId`, when it is one) and
    /// the `objectType/objectKey` part of its owning object (empty when unresolved).
    fn anchor_of(&self, finding: &Finding) -> (Option<&'a ModelRoutine>, String) {
        let enclosing = finding.primary_location.enclosing_routine_id.as_str();
        let routine = self.routines_by_id.get(enclosing).copied();
        // Object-level finding convention (d64 — the first detector to anchor a
        // finding directly on an object rather than a routine, e.g. a
        // declarative page with no routines at all): `enclosing_routine_id` IS
        // the object's own internal id when there is no routine to anchor on.
        // Fall back to a direct object lookup so `obj_part` still resolves;
        // `routine_name` correctly stays empty below (there is no routine).
        // Behavior-preserving for every routine-anchored finding: the `or_else`
        // only runs when the routine branch already missed.
        // A routine's object through the last-wins id map (#279): safe because
        // only `object_type_key` (type and key, both in the id) is read from it,
        // so every `#if` arm's row gives the same part.
        let obj = routine
            .and_then(|r| self.objects_by_id.get(r.object_id.as_str()))
            .or_else(|| self.objects_by_id.get(enclosing));

        let obj_part = obj.map_or_else(String::new, |o| object_type_key(o));
        (routine, obj_part)
    }

    /// Stabilize every internal routine id embedded in a rootCauseKey (mirrors
    /// al-sem's stabilizing reduce). For an empty model stable_by_id is empty, so
    /// the key is used verbatim.
    fn stabilize(&self, key: &str) -> String {
        if self.stable_by_id.is_empty() {
            key.to_string()
        } else {
            // ENG-28: a site id `{routine}/{tag}{n}` (and a row minted on a call site) becomes
            // `{stable routine}/{stable site key}`.
            use crate::engine::l5::stable_site::Unmapped;
            let site = |rid: &str, rest: &str| -> Option<(usize, String)> {
                let Some(len) = site_id_len(rest) else {
                    // An ordinal that no key format reads: hashed as written, so counted.
                    if let Some(why) = unkeyed_ordinal(rest) {
                        self.unmapped.note(why, &format!("{rid}{rest}"));
                    }
                    return None;
                };
                let suffix = &rest[1..len];
                let keys = self.site_keys_of(rid)?;
                match keys.get(suffix) {
                    Some(k) => Some((len, format!("/{k}"))),
                    None => {
                        self.unmapped
                            .note(Unmapped::NoSuchSite, &format!("{rid}/{suffix}"));
                        None
                    }
                }
            };
            substitute_ids_and_sites(
                key,
                &self.stable_by_id,
                &self.routine_id_prefixes,
                &site,
                Some(&self.unmapped),
            )
        }
    }
}

/// ENG-28: why a leading `/{letters}{digits}` after a routine id that [`site_id_len`] does not read is still an
/// ordinal hashed as written: a site tag followed by a character no key format puts there (`op3#x`, `cs1,cs2`), or a
/// routine-minted ordinal no site key covers (`rule{n}`). `None` for anything else (a name, `p{n}`, a hex id).
fn unkeyed_ordinal(rest: &str) -> Option<crate::engine::l5::stable_site::Unmapped> {
    use crate::engine::l5::stable_site::Unmapped;
    let seg = rest.strip_prefix('/')?;
    let letters = seg.bytes().take_while(u8::is_ascii_lowercase).count();
    let digits = seg[letters..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    if letters == 0 || digits == 0 {
        return None;
    }
    let tag = &seg[..letters];
    if tag == "rule" {
        return Some(Unmapped::UnkeyedOrdinal);
    }
    (ROUTINE_SITE_TAGS.contains(&tag)).then_some(Unmapped::UnknownBoundary)
}

/// ENG-28: the byte length of a leading site id after a routine id: `/{tag}<digits>` (a [`ROUTINE_SITE_TAGS`] tag),
/// and after a `cs` segment a row minted on the call site (`/dataset<digits>`, `/callresult`, `/fieldref`, `/media`, `/pagesave`). The
/// segment must end the key or be followed by `/` or `|` (as [`site_segment_len`]).
fn site_id_len(rest: &str) -> Option<usize> {
    let base = site_segment_len(rest)?;
    if !rest[1..].starts_with("cs") {
        return Some(base);
    }
    let after = &rest[base..];
    let ends = |n: usize| matches!(after.as_bytes().get(n), None | Some(b'/' | b'|'));
    for tail in [
        crate::program::model::workspace::CALL_RESULT_OP_SUFFIX,
        crate::program::model::workspace::FIELD_REF_OP_SUFFIX,
        crate::program::model::workspace::MEDIA_IMPORT_OP_SUFFIX,
        crate::program::model::workspace::PAGE_SAVE_OP_SUFFIX,
    ] {
        if after.starts_with(tail) && ends(tail.len()) {
            return Some(base + tail.len());
        }
    }
    if let Some(d) = after.strip_prefix("/dataset") {
        let digits = d.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && ends("/dataset".len() + digits) {
            return Some(base + "/dataset".len() + digits);
        }
    }
    Some(base)
}

/// The object KEY part: the number for a numbered object (the same bytes as before
/// #83), `@name` for one without, so two numberless objects of one kind no longer
/// share an object part.
fn object_type_key(o: &ModelObject) -> String {
    format!("{}/{}", o.object_type, o.object_key)
}

/// The fingerprint scheme this build mints (ENG-28's site keys + ENG-154's table rule). Every
/// place a user keeps a fingerprint carries it: the baseline file's
/// `fingerprintScheme`, the analyze and policy JSON envelopes, and the SARIF `fingerprints` key.
/// A reader refuses fingerprints of another scheme instead of silently matching nothing.
pub const FINGERPRINT_SCHEME: &str = "al-sem/v2";

/// `sha256(parts.join("|"))[..16]`.
fn hash_joined(parts: &[&str]) -> String {
    sha256_hex(&parts.join("|"))[..16].to_string()
}

/// The strict fingerprint: `detector | obj_part | routine_name | key`. ENG-154: no
/// `affectedTables`. The key's site fixes the table of the finding's own operation, and a
/// derived set (d9's span tables) moved the fingerprint with every precision change.
fn hash_strict(finding: &Finding, obj_part: &str, routine_name: &str, key: &str) -> String {
    hash_joined(&[&finding.detector, obj_part, routine_name, key])
}

/// The loose fingerprint: `detector | obj_part | "" | tables | key`, the pre-ENG-154 input
/// (the empty part is the blanked routine name), so a key whose tables are its own does not
/// move. ENG-154: `tables` is `affectedTables` only when `with_tables` (the #247 fallback,
/// and a subject that states `own_table`); otherwise empty, so a derived table set (d9's
/// span) never moves the key.
fn hash_loose(finding: &Finding, obj_part: &str, key: &str, with_tables: bool) -> String {
    let tables = if with_tables {
        finding.affected_tables.join(",")
    } else {
        String::new()
    };
    hash_joined(&[&finding.detector, obj_part, "", &tables, key])
}

/// The site-id tags minted on a routine id as `{routineId}/{tag}{n}`, ONE segment
/// deep: `op`/`cs`/`loop`/`u` in `program/body/ir_walk.rs` (each minting site points
/// back here). A detector's own `/p{N}` (d19, d32: a parameter index) is not one of
/// them: a parameter belongs to its routine, so it stays in the loose key.
const ROUTINE_SITE_TAGS: [&str; 4] = ["op", "cs", "loop", "u"];

/// Replace every occurrence of any of `ids` in `key`, plus the ONE site-id segment
/// minted on it (`/op3`, `/cs1`, `/loop0`, `/u2`) when present, with `~`.
fn strip_anchor(key: &str, ids: &[&str]) -> String {
    let mut out = String::with_capacity(key.len());
    let mut pos = 0usize;
    'outer: while pos < key.len() {
        for id in ids.iter().filter(|id| !id.is_empty()) {
            if key[pos..].starts_with(id) {
                out.push('~');
                pos += id.len();
                pos += site_segment_len(&key[pos..]).unwrap_or(0);
                continue 'outer;
            }
        }
        let ch = key[pos..].chars().next().expect("non-empty slice");
        out.push(ch);
        pos += ch.len_utf8();
    }
    out
}

/// The byte length of a leading `/{tag}<digits>` site-id segment of `rest`. The
/// digits must end the key or be followed by a key separator (`/`, or `|` as in
/// d43's `{caller}/cs1|…`), so a variable named `p1_old` or `op2x` is not one.
fn site_segment_len(rest: &str) -> Option<usize> {
    let after_slash = rest.strip_prefix('/')?;
    ROUTINE_SITE_TAGS.iter().find_map(|tag| {
        let after = after_slash.strip_prefix(tag)?;
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let ends = matches!(after.as_bytes().get(digits), None | Some(b'/' | b'|'));
        (digits > 0 && ends).then_some(1 + tag.len() + digits)
    })
}

/// Replace every stable_by_id KEY occurring in `key` with its value, scanning
/// structurally instead of trying every id at every byte. Ids have the fixed
/// shape "{appScope}/{64 lowercase hex}" (`ids::encode_routine_id`), so we find
/// candidate occurrences by scanning for each known "{mid}/" prefix and
/// checking the following 64 bytes for lowercase-hex; the candidate substring
/// is then a single HashMap probe. A candidate that misses the map is copied
/// verbatim (identical to the old scan's behavior for empty-hash routines).
///
/// This is byte-for-byte equivalent to the original try-every-id scan for every
/// id the engine emits (every prefix is a 16-hex app scope, so all keys have the
/// same length and at most one can match at any position, however many apps the
/// model holds) — pinned by the `structural_substitution_matches_scan_oracle`
/// equivalence test, whose second map carries two app scopes.
#[cfg(test)]
fn substitute_stable_ids(
    key: &str,
    stable_by_id: &HashMap<&str, &str>,
    prefixes: &[String],
) -> String {
    substitute_ids_and_sites(key, stable_by_id, prefixes, &|_, _| None, None)
}

/// [`substitute_stable_ids`] plus ENG-28's site ids: after a routine-id hit, `site(id, rest)` may consume a site
/// segment of `rest` and give its replacement text (`/{stable site key}`); `None` leaves the segment as written. A
/// site segment after an id-shaped candidate the map does not hold is counted
/// ([`stable_site::Unmapped::UnknownRoutine`](crate::engine::l5::stable_site::Unmapped)).
/// ENG-28: given a routine id and the key after it, the bytes of a site segment consumed and its replacement text.
type SiteHook<'a> = dyn Fn(&str, &str) -> Option<(usize, String)> + 'a;

fn substitute_ids_and_sites(
    key: &str,
    stable_by_id: &HashMap<&str, &str>,
    prefixes: &[String],
    site: &SiteHook<'_>,
    unmapped: Option<&crate::engine::l5::stable_site::UnmappedCounts>,
) -> String {
    let bytes = key.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut pos = 0usize;
    'outer: while pos < len {
        for p in prefixes {
            let plen = p.len();
            // Bounds check (`pos + plen + 64 <= len`) short-circuits BEFORE the hex
            // slice, so the slice below never panics. Only lowercase a-f is hex here
            // (real ids are lowercase — `is_ascii_hexdigit` would wrongly accept A-F).
            if key[pos..].starts_with(p.as_str())
                && pos + plen + 64 <= len
                && bytes[pos + plen..pos + plen + 64]
                    .iter()
                    .all(|b| is_lower_hex(*b))
            {
                let candidate = &key[pos..pos + plen + 64];
                if let Some(stable) = stable_by_id.get(candidate) {
                    out.push_str(stable);
                    pos += plen + 64;
                    if let Some((used, text)) = site(candidate, &key[pos..]) {
                        out.push_str(&text);
                        pos += used;
                    }
                    continue 'outer;
                }
                if let Some(u) = unmapped
                    && site_segment_len(&key[pos + plen + 64..]).is_some()
                {
                    u.note(
                        crate::engine::l5::stable_site::Unmapped::UnknownRoutine,
                        candidate,
                    );
                }
            }
        }
        // No id starts here — copy one Unicode scalar value (char-boundary-safe;
        // ids are ASCII, so this is 1 byte in practice, but rootCauseKeys may
        // carry non-ASCII object names).
        let ch = key[pos..]
            .chars()
            .next()
            .expect("valid UTF-8 non-empty slice");
        out.push(ch);
        pos += ch.len_utf8();
    }
    out
}

// ---------------------------------------------------------------------------
// Native oracles — #[cfg(test)]
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ids::sha256_hex;
    use crate::engine::l5::finding::{Evidence, FindingConfidence, LooseSubject, SourceAnchor};
    use crate::program::model::workspace::{ModelRoutine, RoutineVariables};
    use std::collections::{BTreeMap, BTreeSet};

    fn dummy_anchor(enclosing: &str) -> SourceAnchor {
        SourceAnchor {
            source_unit_id: "ws:test.al".to_string(),
            start_line: 1,
            start_column: 0,
            end_line: 1,
            end_column: 10,
            enclosing_routine_id: enclosing.to_string(),
            syntax_kind: "procedure".to_string(),
            normalized_text_hash: None,
            leading_context_hash: None,
            trailing_context_hash: None,
        }
    }

    fn dummy_finding(detector: &str, root_cause_key: &str, enclosing: &str) -> Finding {
        Finding {
            id: root_cause_key.to_string(),
            root_cause_key: root_cause_key.to_string(),
            detector: detector.to_string(),
            title: "Test finding".into(),
            root_cause: "root cause".to_string(),
            severity: "info".to_string(),
            confidence: FindingConfidence {
                level: "possible".to_string(),
                capped_by: None,
                evidence: Vec::new(),
            },
            primary_location: dummy_anchor(enclosing),
            evidence_path: Vec::new(),
            additional_paths: None,
            affected_objects: Vec::new(),
            affected_tables: Vec::new(),
            fix_options: Vec::new(),
            provenance: vec![Evidence {
                source: "tree-sitter",
                note: None,
            }],
            actionable_anchor: None,
            fingerprint: None,
            event_kind: None,
            cross_extension_subscribers: None,
            cohort_contexts: None,
            loose_subject: None,
        }
    }

    fn minimal_routine(id: &str, object_id: &str, name: &str) -> ModelRoutine {
        ModelRoutine {
            id: id.to_string(),
            stable_routine_id: format!("stable::{id}"),
            object_id: object_id.to_string(),
            object_type: "Codeunit".to_string(),
            name: name.to_string(),
            kind: "procedure".to_string(),
            attributes_parsed: Vec::new(),
            app_guid: "app".to_string(),
            object_number: 1,
            // Non-empty so the routine is included in the all-routines stable map
            // (routines with an empty hash are skipped — no stable form).
            normalized_signature_hash: "sig".to_string(),
            body_available: true,
            parse_incomplete: false,
            record_variables: Vec::new(),
            record_operations: Vec::new(),
            field_accesses: Vec::new(),
            implicit_field_accesses: Vec::new(),
            variables: RoutineVariables::default(),
            parameters: Vec::new(),
            access: Default::default(),
            return_type: None,
            call_sites: Vec::new(),
            operation_sites: Vec::new(),
            statement_tree: None,
            loops: Vec::new(),
            file: None,
            site_exprs: Default::default(),
            source_anchor: crate::program::body::features::PAnchor {
                source_unit_id: "ws:test.al".into(),
                start_line: 0,
                start_column: 0,
                end_line: 0,
                end_column: 0,
                syntax_kind: "procedure".into(),
            },
            declaration_start_line: 0,
            identifier_references: Vec::new(),
            unreachable_statements: Vec::new(),
            has_branching: false,
            var_assignments: Vec::new(),
            condition_references: Vec::new(),
            enclosing_member: None,
            member_detail: None,
            originating_object: None,
            enclosing_member_range: None,
            entry_temp_guard_receiver: None,
            table_event_exits: Default::default(),
            varying_line: None,
            declarations_vary: false,
            object_copy: 0,
            names_vary: None,
            recordref_bindings: Vec::new(),
            field_ref_operations: Vec::new(),
            rules: None,
            rule_drafts: None,
            card_text: None,
            site_guards: None,
            loop_row_work: Box::default(),
            names_opaque: false,
        }
    }

    fn minimal_object(id: &str, object_type: &str, object_number: i64) -> ModelObject {
        ModelObject {
            id: id.to_string(),
            app_guid: "app".to_string(),
            object_type: object_type.to_string(),
            object_number,
            object_key: object_number.to_string(),
            name: format!("Obj{object_number}"),
            source_table_name: None,
            extends_target_name: None,
            namespace: Default::default(),
            implements_interfaces: Some(Vec::new()),
            interface_bases: Vec::new(),
            interface_members: Vec::new(),
            object_subtype: None,
            page_type: None,
            inherent_commit_behavior: None,
            inherent_commit_behavior_conditional: false,
            source_table_temporary: None,
            real_record_tables: Vec::new(),
            page_controls: Vec::new(),
            single_instance: None,
            editable: None,
            insert_allowed: None,
            modify_allowed: None,
            delete_allowed: None,
            source_anchor: None,
            declaration_only_routines: Vec::new(),
            run_actions: None,
            enum_impls: None,
            enum_values: Vec::new(),
            declared_refs: None,
        }
    }

    // -----------------------------------------------------------------------
    // Oracle 1 — a rootCauseKey that embeds NO routine id is hashed verbatim
    // (the only routine's id is not a substring of the key → no substitution).
    // -----------------------------------------------------------------------
    #[test]
    fn fingerprint_with_no_embedded_routine_id_is_sha256_of_parts() {
        let r = minimal_routine("r1", "obj/Codeunit/50100", "MyProc");
        let o = minimal_object("obj/Codeunit/50100", "Codeunit", 50100);
        let routines = vec![r];
        let objects = vec![o];
        let idx = FingerprintIndex::build(&routines, &objects);

        let finding = dummy_finding("d17-min-version-drift", "d17/some-guid", "r1");
        let fp = idx.fingerprint_of(&finding);

        // Verify it is 16 hex chars.
        assert_eq!(fp.len(), 16, "fingerprint must be 16 hex chars: {fp}");
        assert!(
            fp.chars().all(|c| c.is_ascii_hexdigit()),
            "must be hex: {fp}"
        );

        // Reproducibility: calling again yields the same value.
        let fp2 = idx.fingerprint_of(&finding);
        assert_eq!(fp, fp2, "fingerprint must be deterministic");

        // "r1" is not a substring of "d17/some-guid", so the key is verbatim:
        // sha256("d17-min-version-drift|Codeunit/50100|MyProc|d17/some-guid") (ENG-154: no tables part)
        let expected_parts = "d17-min-version-drift|Codeunit/50100|MyProc|d17/some-guid";
        let expected = &sha256_hex(expected_parts)[..16];
        assert_eq!(
            fp, expected,
            "fingerprint must match manual sha256 of parts"
        );
    }

    // #83: two numberless objects of one kind (object_number 0) must not share a
    // fingerprint object part. The precondition is hand-stated: same kind, same
    // number, different object_key.
    #[test]
    fn numberless_objects_of_one_kind_fingerprint_differently() {
        let fp_of = |key: &str| {
            let obj_id = format!("app/Interface/{key}");
            let r = minimal_routine("r1", &obj_id, "Proc");
            let mut o = minimal_object(&obj_id, "Interface", 0);
            o.object_key = key.to_string();
            let (routines, objects) = (vec![r], vec![o]);
            let idx = FingerprintIndex::build(&routines, &objects);
            idx.fingerprint_of(&dummy_finding("d17-x", "d17/key", "r1"))
        };
        assert_ne!(fp_of("@ifoo"), fp_of("@ibar"));
    }

    // -----------------------------------------------------------------------
    // Oracle 2 — a DEP routine id embedded in rootCauseKey is replaced with its
    // stable id before hashing (the cross-app case, now via the unified build).
    // -----------------------------------------------------------------------
    #[test]
    fn dep_id_in_root_cause_key_is_substituted_with_stable_id() {
        // Internal RoutineIds have the fixed shape "{modelInstanceId}/{64 hex}"
        // (engine/ids.rs:192) — the structural substitution keys on exactly that
        // shape, so the fixture id must be real-shaped (a bare "r0/dep:..." would
        // never be a real key and so would never be substituted, old scan or new).
        let internal_dep_id = format!("r0/{}", "0123456789abcdef".repeat(4));
        let stable_dep_id =
            "app:Codeunit:99#aabbccdd0011223344556677889900aabbccdd0011223344556677889900aabb";

        let mut r_dep = minimal_routine(&internal_dep_id, "dep/Codeunit/99", "DepProc");
        r_dep.stable_routine_id = stable_dep_id.to_string();
        let o = minimal_object("dep/Codeunit/99", "Codeunit", 99);

        let mut r_ws = minimal_routine("ws_routine", "ws/Codeunit/50100", "WSProc");
        r_ws.stable_routine_id = "ws_stable".to_string();
        let o_ws = minimal_object("ws/Codeunit/50100", "Codeunit", 50100);

        let routines2 = vec![r_dep.clone(), r_ws.clone()];
        let objects2 = vec![o.clone(), o_ws.clone()];
        let idx = FingerprintIndex::build(&routines2, &objects2);

        // rootCauseKey embeds the internal dep id (as d16 does)
        let root_cause_key = format!("d16/{internal_dep_id}");
        let finding = dummy_finding("d16-obsolete-routine-call", &root_cause_key, "ws_routine");
        let fp = idx.fingerprint_of(&finding);

        // Build the expected fingerprint with the dep id substituted.
        let stable_key = format!("d16/{stable_dep_id}");
        let expected_parts =
            format!("d16-obsolete-routine-call|Codeunit/50100|WSProc|{stable_key}");
        let expected = &sha256_hex(&expected_parts)[..16];
        assert_eq!(
            fp, expected,
            "dep id must be substituted with stable id in fingerprint"
        );
    }

    // -----------------------------------------------------------------------
    // Oracle 3 — a SOURCE routine id embedded in rootCauseKey is ALSO replaced
    // with its stable id (the edit-stable fix: ALL routine ids stabilize).
    // -----------------------------------------------------------------------
    #[test]
    fn source_id_in_root_cause_key_is_substituted_with_stable_id() {
        // Real-shaped ids ("{modelInstanceId}/{64 hex}", engine/ids.rs:192) — the
        // structural substitution keys on that shape (see oracle 2's note).
        let source_id = format!("r0/{}", "fedcba9876543210".repeat(4));
        let source_stable = "app:Codeunit:1#ws_stable_hash";
        let dep_id = format!("r0/{}", "0011223344556677".repeat(4));

        let mut r_dep = minimal_routine(&dep_id, "dep/Codeunit/99", "DepProc");
        r_dep.stable_routine_id = "dep_stable_id".to_string();

        let mut r_ws = minimal_routine(&source_id, "ws/Codeunit/1", "WsProc");
        r_ws.stable_routine_id = source_stable.to_string();
        let o_ws = minimal_object("ws/Codeunit/1", "Codeunit", 1);
        let o_dep = minimal_object("dep/Codeunit/99", "Codeunit", 99);

        let routines3 = vec![r_dep.clone(), r_ws.clone()];
        let objects3 = vec![o_dep.clone(), o_ws.clone()];
        let idx = FingerprintIndex::build(&routines3, &objects3);

        // rootCauseKey embeds a SOURCE id → now stabilized (edit-survival fix).
        let root_cause_key = format!("d16/{source_id}");
        let finding = dummy_finding("d16-obsolete-routine-call", &root_cause_key, &source_id);
        let fp = idx.fingerprint_of(&finding);

        // The source id is replaced with its stable form before hashing.
        let stable_key = format!("d16/{source_stable}");
        let expected_parts = format!("d16-obsolete-routine-call|Codeunit/1|WsProc|{stable_key}");
        let expected = &sha256_hex(&expected_parts)[..16];
        assert_eq!(
            fp, expected,
            "source id must be substituted with stable id (edit-stable fix)"
        );
    }

    // -----------------------------------------------------------------------
    // Oracle 4 — routines with an empty normalized_signature_hash are skipped
    // (no stable form): their internal id stays verbatim in the rootCauseKey.
    // -----------------------------------------------------------------------
    #[test]
    fn routine_with_empty_sig_hash_is_not_substituted() {
        let id = "r0/ws:src/x.al/h";
        let mut r = minimal_routine(id, "ws/Codeunit/1", "WsProc");
        r.normalized_signature_hash = String::new(); // skipped
        r.stable_routine_id = "app:Codeunit:1#".to_string();
        let o = minimal_object("ws/Codeunit/1", "Codeunit", 1);

        let routines = vec![r];
        let objects = vec![o];
        let idx = FingerprintIndex::build(&routines, &objects);

        let root_cause_key = format!("d16/{id}");
        let finding = dummy_finding("d16-obsolete-routine-call", &root_cause_key, id);
        let fp = idx.fingerprint_of(&finding);

        // No stable form → key used verbatim.
        let expected_parts = format!("d16-obsolete-routine-call|Codeunit/1|WsProc|d16/{id}");
        let expected = &sha256_hex(&expected_parts)[..16];
        assert_eq!(
            fp, expected,
            "routine with empty sig hash must not be substituted"
        );
    }

    // -----------------------------------------------------------------------
    // Equivalence oracle — the structural `substitute_stable_ids` must produce
    // byte-identical output to the ORIGINAL try-every-id-at-every-byte scan for
    // every id shape the real engine emits. `oracle_substitute` is a verbatim
    // copy of the pre-change scan (fingerprint.rs :118-152, the old `else`
    // branch body) so this test pins the new fast path to the old slow one.
    // -----------------------------------------------------------------------

    /// The ORIGINAL substitution scan (pre-change), extracted verbatim as a
    /// free oracle: sort ids longest-first, then at each byte try every id via
    /// `starts_with`. Kept ONLY as the equivalence reference for the test below.
    fn oracle_substitute(key: &str, stable_by_id: &HashMap<String, String>) -> String {
        let mut sorted_entries: Vec<(&String, &String)> = stable_by_id.iter().collect();
        sorted_entries.sort_by(|a, b| {
            b.0.len()
                .cmp(&a.0.len())
                .then_with(|| a.0.as_str().cmp(b.0.as_str()))
        });

        let len = key.len(); // byte length
        let mut out = String::with_capacity(len);
        let mut pos = 0usize;
        'outer: while pos < len {
            for (k, v) in &sorted_entries {
                if key[pos..].starts_with(k.as_str()) {
                    out.push_str(v.as_str());
                    pos += k.len();
                    continue 'outer;
                }
            }
            let ch = key[pos..]
                .chars()
                .next()
                .expect("valid UTF-8 non-empty slice");
            out.push(ch);
            pos += ch.len_utf8();
        }
        out
    }

    #[test]
    fn structural_substitution_matches_scan_oracle() {
        // Build a stable_by_id with ids of the REAL shape: "{mid}/{64-hex}".
        let mid = "r0"; // also test a 16-char mid in a second map
        let mk = |h: &str| format!("{mid}/{}", h.repeat(64)); // "{mid}/{64 hex}"
        let id_a = mk("a");
        let id_b = mk("b");
        let id_absent = mk("c"); // id-shaped but NOT in the map (empty-hash routine)
        let mut map: HashMap<String, String> = HashMap::new();
        map.insert(id_a.clone(), "STABLE_A".to_string());
        map.insert(id_b.clone(), "STABLE_B".to_string());

        let keys = [
            format!("op/{id_a}/cs1"),                // embedded with suffix
            format!("{id_a}|{id_b}"),                // two ids
            format!("{id_absent}/op3"),              // id-shaped, absent -> verbatim
            format!("prefix {id_a}{id_b} adjacent"), // adjacent ids
            "no ids at all".to_string(),
            format!("{mid}/short-not-hex"), // prefix but not 64-hex
            id_a.clone(),                   // exact
        ];
        let bmap: HashMap<&str, &str> = map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for k in &keys {
            assert_eq!(
                substitute_stable_ids(k, &bmap, &["r0/".to_string()]),
                oracle_substitute(k, &map),
                "divergence on key: {k}"
            );
        }

        // Second map with a REAL 16-hex modelInstanceId (production shape) to
        // exercise a longer prefix than "r0/".
        let mid16 = "a764b56fa105f014";
        let mk16 = |h: &str| format!("{mid16}/{}", h.repeat(64));
        let id_p = mk16("d");
        let id_q = mk16("e");
        let mut map16: HashMap<String, String> = HashMap::new();
        map16.insert(id_p.clone(), "STABLE_P".to_string());
        map16.insert(id_q.clone(), "STABLE_Q".to_string());
        let prefixes16 = [format!("{mid16}/")];
        let keys16 = [
            format!("d19/{id_p}/loop2"),
            format!("{id_p}{id_q}"),
            format!("{mid16}/short"),
            "plain".to_string(),
        ];
        let bmap16: HashMap<&str, &str> = map16
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        for k in &keys16 {
            assert_eq!(
                substitute_stable_ids(k, &bmap16, &prefixes16),
                oracle_substitute(k, &map16),
                "divergence (16-hex mid) on key: {k}"
            );
        }

        // Third map: a cross-app model since the routine-id migration holds one
        // 16-hex app scope PER APP, so one key can carry ids under two prefixes.
        let (s1, s2) = ("9af645a8fef33e6d", "d6f39ce9665a51a0");
        let id_x = format!("{s1}/{}", "1".repeat(64));
        let id_y = format!("{s2}/{}", "2".repeat(64));
        let id_y_absent = format!("{s2}/{}", "3".repeat(64));
        let mut map2: HashMap<String, String> = HashMap::new();
        map2.insert(id_x.clone(), "STABLE_X".to_string());
        map2.insert(id_y.clone(), "STABLE_Y".to_string());
        let prefixes2 = [format!("{s1}/"), format!("{s2}/")];
        let keys2 = [
            format!("d16/{id_x}/cs0|{id_y}/op2"), // one id per app, with suffixes
            format!("{id_y}{id_x}"),              // adjacent, second app first
            format!("{id_x}/{id_y_absent}"),      // the second is absent -> verbatim
            format!("{s1}/{s2}/short"),           // two prefixes, no 64-hex
        ];
        let bmap2: HashMap<&str, &str> =
            map2.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for k in &keys2 {
            assert_eq!(
                substitute_stable_ids(k, &bmap2, &prefixes2),
                oracle_substitute(k, &map2),
                "divergence (two app scopes) on key: {k}"
            );
        }
    }

    /// `FingerprintIndex::build` collects one prefix per app scope and substitutes
    /// the ids of both apps in one `rootCauseKey` (the production path, not the
    /// scanner alone).
    #[test]
    fn fingerprint_index_substitutes_ids_of_two_app_scopes() {
        let ws_id = format!("9af645a8fef33e6d/{}", "a1".repeat(32));
        let dep_id = format!("d6f39ce9665a51a0/{}", "b2".repeat(32));
        let mut r_ws = minimal_routine(&ws_id, "ws/Codeunit/1", "WsProc");
        r_ws.stable_routine_id = "ws:Codeunit:1#WS".to_string();
        // ENG-28: the key's `/cs0` is a call of `Foo` in WsProc.
        r_ws.call_sites
            .push(crate::engine::l5::test_support::call_site(
                &format!("{ws_id}/cs0"),
                "Foo",
                Vec::new(),
            ));
        let mut r_dep = minimal_routine(&dep_id, "dep/Codeunit/2", "DepProc");
        r_dep.stable_routine_id = "dep:Codeunit:2#DEP".to_string();
        let routines = vec![r_ws, r_dep];
        let objects = vec![
            minimal_object("ws/Codeunit/1", "Codeunit", 1),
            minimal_object("dep/Codeunit/2", "Codeunit", 2),
        ];
        let idx = FingerprintIndex::build(&routines, &objects);
        assert_eq!(idx.routine_id_prefixes.len(), 2, "one prefix per app scope");
        let key = format!("d16/{ws_id}/cs0|{dep_id}");
        let fp = idx.fingerprint_of(&dummy_finding("d16-x", &key, &ws_id));
        // ENG-154: no tables part in the strict input.
        let expected =
            &sha256_hex("d16-x|Codeunit/1|WsProc|d16/ws:Codeunit:1#WS/cs:foo#0|dep:Codeunit:2#DEP")
                [..16];
        assert_eq!(fp, expected, "both apps' ids must be stabilized");
    }

    // -----------------------------------------------------------------------
    // #247 looseFingerprint
    // -----------------------------------------------------------------------

    /// Two routines `rA`/`rB` of one codeunit, with stable ids `S#A`/`S#B` that do
    /// NOT contain the internal ids (else stripping the internal id alone would also
    /// erase the stable form and hide a missing stable-id strip).
    fn two_routine_model() -> (Vec<ModelRoutine>, Vec<ModelObject>) {
        let obj = "obj/Codeunit/50100";
        let mut a = minimal_routine("rA", obj, "First");
        let mut b = minimal_routine("rB", obj, "Second");
        a.stable_routine_id = "S#A".to_string();
        b.stable_routine_id = "S#B".to_string();
        (vec![a, b], vec![minimal_object(obj, "Codeunit", 50100)])
    }

    /// T3: the detector part. Equal key, tables and anchor; only the detector
    /// differs. On the production path the key's `dNN/` prefix already differs, so
    /// only a hand-made pair can show the part is hashed. Break: drop `detector`
    /// from the loose parts.
    #[test]
    fn loose_fingerprint_hashes_the_detector() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let a = dummy_finding("d11-modify-without-get", "x/rA/op0", "rA");
        let b = dummy_finding("d21-other", "x/rA/op0", "rA");
        assert_ne!(idx.loose_fingerprint_of(&a), idx.loose_fingerprint_of(&b));
    }

    /// The anchor id and the ONE site-id segment minted on it go; the rest of the
    /// key stays. Keys are the detector `rootCauseKey` layouts (`rA` = the anchor's
    /// internal id, `S#A` its stable id). Since #252 this is only the fallback path
    /// (`loose_subject: None`); a detector that states a subject no longer reaches it.
    #[test]
    fn strip_anchor_shapes() {
        let ids = ["rA", "S#A"];
        // d1/d10/d11: `{rid}/{opId}`.
        assert_eq!(strip_anchor("d11/rA/rA/op12", &ids), "d11/~/~");
        // d18: `{rid}/{loopId}/{recVar}/{field}`.
        assert_eq!(
            strip_anchor("d18/rA/rA/loop0/rec/field", &ids),
            "d18/~/~/rec/field"
        );
        // d60's key layout `{rid}/{loopId}/{var}` — a variable named like a site id
        // after the loop segment stays (#247 CR1).
        assert_eq!(strip_anchor("d60/rA/rA/loop0/p1", &ids), "d60/~/~/p1");
        assert_eq!(strip_anchor("d60/rA/rA/loop0/op2", &ids), "d60/~/~/op2");
        // A segment must end at `/`, `|` or the key's end.
        assert_eq!(strip_anchor("d57/rA/p1_old", &ids), "d57/~/p1_old");
        assert_eq!(strip_anchor("d57/rA/op1_old", &ids), "d57/~/op1_old");
        assert_eq!(strip_anchor("d57/rA/op2x", &ids), "d57/~/op2x");
        // d19: the parameter position `/p{N}` is kept (#247 CR2).
        assert_eq!(strip_anchor("d19/rA/p2", &ids), "d19/~/p2");
        // d43: `|`-separated, the anchor's call site ends at `|`.
        assert_eq!(strip_anchor("d43/ev|rA/cs1|rB|t", &ids), "d43/ev|~|rB|t");
        // d16: the callee id is the subject and stays.
        assert_eq!(strip_anchor("d16/rA/rA/cs1/rB", &ids), "d16/~/~/rB");
        // d47: the anchor's stable id.
        assert_eq!(strip_anchor("d47/S#A", &ids), "d47/~");
        // No anchor in the key: unchanged.
        assert_eq!(strip_anchor("d2/event", &ids), "d2/event");
    }

    /// #247 CR1/CR8: on the fallback path (`loose_subject: None`), two findings with
    /// d60's key layout on variables `p1` and `p2` keep different loose keys. Since
    /// #252 d60 states its own subject; this pins the strip, not d60.
    #[test]
    fn loose_fingerprint_keeps_the_variable_after_the_site_id() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let a = dummy_finding("d60", "d60/rA/rA/loop0/p1", "rA");
        let b = dummy_finding("d60", "d60/rA/rA/loop0/p2", "rA");
        assert_ne!(idx.loose_fingerprint_of(&a), idx.loose_fingerprint_of(&b));
    }

    /// On the fallback path (`loose_subject: None`): moving a finding between routines
    /// of one object keeps the loose key (internal and stable id forms) and changes
    /// the fingerprint; a callee id is kept.
    #[test]
    fn loose_fingerprint_ignores_the_anchor_routine() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let pairs = [
            ("d1/rA/rA/op3", "rA", "d1/rB/rB/op7", "rB"),
            ("d18/rA/rA/loop0/r/f", "rA", "d18/rB/rB/loop2/r/f", "rB"),
            ("d47/S#A", "rA", "d47/S#B", "rB"),
        ];
        for (ka, aa, kb, ab) in pairs {
            let a = dummy_finding("dX", ka, aa);
            let b = dummy_finding("dX", kb, ab);
            assert_ne!(idx.fingerprint_of(&a), idx.fingerprint_of(&b), "{ka}");
            assert_eq!(
                idx.loose_fingerprint_of(&a),
                idx.loose_fingerprint_of(&b),
                "{ka}"
            );
        }
        // d16: the same caller anchor, different callees → different loose keys.
        let a = dummy_finding("d16", "d16/rA/rA/cs1/rB", "rA");
        let b = dummy_finding("d16", "d16/rA/rA/cs1/rA", "rA");
        assert_ne!(idx.loose_fingerprint_of(&a), idx.loose_fingerprint_of(&b));
    }

    // -----------------------------------------------------------------------
    // #252 typed loose subjects
    // -----------------------------------------------------------------------

    fn with_subject(mut f: Finding, object_id: Option<&str>, key: &str) -> Finding {
        f.loose_subject = Some(LooseSubject {
            object_id: object_id.map(str::to_string),
            key: key.to_string(),
            own_table: false,
        });
        f
    }

    /// U1: a subject key is hashed verbatim, never stripped. A key holding the
    /// anchor's own id (the d16 self-call shape) keeps it, so it differs from the
    /// key the strip would have made of it. Break: strip the subject key.
    #[test]
    fn loose_subject_key_is_not_stripped() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let own = with_subject(dummy_finding("d16", "k", "rA"), None, "d16/rA");
        let tilde = with_subject(dummy_finding("d16", "k", "rA"), None, "d16/~");
        assert_ne!(
            idx.loose_fingerprint_of(&own),
            idx.loose_fingerprint_of(&tilde)
        );
    }

    /// U4: a subject `object_id` the index does not hold is hashed verbatim, not
    /// dropped, so two unknown objects keep different loose keys. Break: map an
    /// unknown id to `""`.
    #[test]
    fn loose_subject_unknown_object_is_hashed_verbatim() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let a = with_subject(dummy_finding("d7", "k", "rA"), Some("x/A"), "d7/e");
        let b = with_subject(dummy_finding("d7", "k", "rA"), Some("x/B"), "d7/e");
        assert_ne!(idx.loose_fingerprint_of(&a), idx.loose_fingerprint_of(&b));
        // The ordinary fingerprint never reads the subject.
        assert_eq!(idx.fingerprint_of(&a), idx.fingerprint_of(&b));
    }

    // -----------------------------------------------------------------------
    // ENG-154: the tables in the hashes
    // -----------------------------------------------------------------------

    /// Two findings equal in everything but `affected_tables` (stated by hand: d9's span
    /// finding before and after a precision change found one more written table).
    fn with_tables(mut f: Finding, tables: &[&str]) -> Finding {
        f.affected_tables = tables.iter().map(|t| (*t).into()).collect();
        f
    }

    /// The strict fingerprint never hashes the tables: one more table in a derived set
    /// (the ENG-30 d9 churn) keeps it. Red proof: `finding.affected_tables` back in
    /// `hash_strict`'s parts.
    #[test]
    fn eng154_the_strict_fingerprint_ignores_the_tables() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let base = dummy_finding("d9-transaction-span-summary", "d9/rA/op3", "rA");
        let before = with_tables(base.clone(), &["t/18", "t/36"]);
        let after = with_tables(base, &["t/18", "t/36", "t/37"]);
        assert_eq!(idx.fingerprint_of(&before), idx.fingerprint_of(&after));
    }

    /// The loose fingerprint, by the finding's subject (design r3):
    /// - the #247 fallback (no subject) keeps hashing the tables: with the routine and its
    ///   site stripped, the operation's own table keeps two findings of one object apart
    ///   (`cli_loose_fingerprint` T2);
    /// - a subject with `own_table` hashes its one table (d4, d18, d22, d45, d60);
    /// - a subject without it (d9's constant, a derived set) never does.
    ///
    /// Red proofs: `hash_loose`'s `with_tables` ignored (always empty) -> the fallback and
    /// the `own_table` pairs are equal (red); always the tables -> the d9 pair differs (red).
    #[test]
    fn eng154_the_loose_fingerprint_hashes_the_tables_by_subject() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let loose = |f: &Finding| idx.loose_fingerprint_of(f);
        // Fallback: d3's one operation table.
        let d3 = dummy_finding("d3-missing-setloadfields", "d3/rA/rA/op0", "rA");
        assert_ne!(
            loose(&with_tables(d3.clone(), &["t/18"])),
            loose(&with_tables(d3, &["t/36"])),
            "fallback: the operation's table keeps two findings apart"
        );
        // own_table: d45's one exposed table.
        let mut d45 = dummy_finding("d45-event-transitive-table-exposure", "d45/k", "rA");
        d45.loose_subject = Some(LooseSubject {
            object_id: None,
            key: "d45/e".to_string(),
            own_table: true,
        });
        assert_ne!(
            loose(&with_tables(d45.clone(), &["t/18"])),
            loose(&with_tables(d45, &["t/36"])),
            "own_table: the table is the subject's"
        );
        // A derived set: d9's constant subject.
        let mut d9 = dummy_finding("d9-transaction-span-summary", "d9/rA/op3", "rA");
        d9.loose_subject = Some(LooseSubject {
            object_id: None,
            key: "d9".to_string(),
            own_table: false,
        });
        assert_eq!(
            loose(&with_tables(d9.clone(), &["t/18", "t/36"])),
            loose(&with_tables(d9, &["t/18", "t/36", "t/37"])),
            "a derived set never moves the loose key"
        );
    }

    /// A loose key whose tables are its own keeps its pre-ENG-154 value: the hash input is
    /// `detector | object | "" | tables | key`, as before, so no stored loose fingerprint
    /// of the fallback or an `own_table` subject moves. Pinned on the literal input.
    #[test]
    fn eng154_own_table_loose_keys_keep_their_value() {
        let (routines, objects) = two_routine_model();
        let idx = FingerprintIndex::build(&routines, &objects);
        let f = with_tables(
            dummy_finding("d3-missing-setloadfields", "d3/rA/rA/op0", "rA"),
            &["t/18"],
        );
        assert_eq!(
            idx.loose_fingerprint_of(&f),
            sha256_hex("d3-missing-setloadfields|Codeunit/50100||t/18|d3/~/~")[..16]
        );
    }

    // -----------------------------------------------------------------------
    // ENG-28: site ids through the index (Fable code review r1, P2-2 to P2-4)
    // -----------------------------------------------------------------------

    use crate::engine::l5::stable_site::Unmapped;
    use crate::engine::l5::test_support::{call_site, loop_def, record_op};

    fn rid(seed: &str) -> String {
        format!("9af645a8fef33e6d/{}", seed.repeat(32))
    }

    fn index_of(rows: &[ModelRoutine]) -> (Vec<ModelObject>, &[ModelRoutine]) {
        (vec![minimal_object("ws/Codeunit/1", "Codeunit", 1)], rows)
    }

    /// Every kind of site id is read through `stabilize`: a call site's tails (`/dataset{n}` keyed by its row,
    /// `/callresult`), an operation site that is not a record op (`op:{kind}`), a call's operation id (`cso:`), and
    /// a loop. A tail hashed raw (the `/dataset` branch of `site_id_len` deleted) fails here.
    #[test]
    fn eng28_every_site_shape_is_keyed_through_the_index() {
        let id = rid("a1");
        let mut r = minimal_routine(&id, "ws/Codeunit/1", "P");
        r.call_sites = vec![{
            let mut c = call_site(&format!("{id}/cs0"), "Foo", Vec::new());
            c.operation_id = format!("{id}/op1");
            c
        }];
        let item = "Xmlport \"X\".Item";
        r.record_operations = vec![
            record_op(
                &format!("{id}/cs0/dataset1"),
                "Insert",
                item,
                None,
                Vec::new(),
                false,
            ),
            record_op(
                &format!("{id}/cs0/callresult"),
                "Get",
                "x",
                None,
                Vec::new(),
                false,
            ),
            record_op(
                &format!("{id}/cs0/pagesave"),
                "Modify",
                "Rec",
                None,
                Vec::new(),
                false,
            ),
        ];
        let mut commit = crate::engine::l5::test_support::op_commit_routine(
            &id,
            "procedure",
            &[&format!("{id}/op0")],
        );
        r.operation_sites = std::mem::take(&mut commit.operation_sites);
        r.loops = vec![loop_def(&format!("{id}/loop0"))];
        let rows = vec![r];
        let (objects, routines) = index_of(&rows);
        let idx = FingerprintIndex::build(routines, &objects);
        let s = |suffix: &str| idx.stabilize(&format!("dX/{id}/{suffix}"));
        let base = format!("dX/stable::{id}");
        assert_eq!(s("cs0"), format!("{base}/cs:foo#0"));
        assert_eq!(s("op1"), format!("{base}/cso:foo#0"));
        assert_eq!(s("op0"), format!("{base}/op:commit#0"));
        assert_eq!(s("loop0"), format!("{base}/loop:for#0"));
        assert_eq!(
            s("cs0/dataset1"),
            format!("{base}/cs:foo#0/ds:insert:xmlport \"x\".item#0")
        );
        assert_eq!(s("cs0/callresult"), format!("{base}/cs:foo#0/callresult"));
        assert_eq!(s("cs0/pagesave"), format!("{base}/cs:foo#0/pagesave"));
        assert_eq!(idx.unmapped().total(), 0);
    }

    /// The sites of every model row of one routine id (`#if` arms) are keyed: a site in an earlier row is not
    /// unmapped (a last-wins index fails here), and the rows count together.
    #[test]
    fn eng28_every_row_of_a_routine_id_is_keyed() {
        let id = rid("b2");
        let mut arm1 = minimal_routine(&id, "ws/Codeunit/1", "P");
        arm1.record_operations = vec![record_op(
            &format!("{id}/op0"),
            "Modify",
            "Cust",
            None,
            Vec::new(),
            false,
        )];
        let mut arm2 = minimal_routine(&id, "ws/Codeunit/1", "P");
        arm2.record_operations = vec![record_op(
            &format!("{id}/op1"),
            "Modify",
            "Cust",
            None,
            Vec::new(),
            false,
        )];
        let rows = vec![arm1, arm2];
        let (objects, routines) = index_of(&rows);
        let idx = FingerprintIndex::build(routines, &objects);
        assert_eq!(
            idx.stabilize(&format!("d1/{id}/op0")),
            format!("d1/stable::{id}/op:modify:cust#0")
        );
        assert_eq!(
            idx.stabilize(&format!("d1/{id}/op1")),
            format!("d1/stable::{id}/op:modify:cust#1")
        );
    }

    /// d43's key names a call site of ANOTHER routine (the publisher's): it is keyed by that routine's sites.
    #[test]
    fn eng28_a_foreign_routines_site_is_keyed() {
        let (anchor, publisher) = (rid("c3"), rid("d4"));
        let a = minimal_routine(&anchor, "ws/Codeunit/1", "Sub");
        let mut p = minimal_routine(&publisher, "ws/Codeunit/1", "Pub");
        p.call_sites = vec![call_site(&format!("{publisher}/cs3"), "OnX", Vec::new())];
        let rows = vec![a, p];
        let (objects, routines) = index_of(&rows);
        let idx = FingerprintIndex::build(routines, &objects);
        let key = format!("d43/ev|{publisher}|{publisher}/cs3|{anchor}");
        assert_eq!(
            idx.stabilize(&key),
            format!("d43/ev|stable::{publisher}|stable::{publisher}/cs:onx#0|stable::{anchor}")
        );
    }

    /// Renumbering invariance: the same sites under other ordinals (every number shifted, as one record op added
    /// earlier in the walk shifts them) give the same fingerprint.
    #[test]
    fn eng28_shifting_every_site_number_keeps_the_fingerprint() {
        let id = rid("e5");
        let routine = |shift: u32| {
            let mut r = minimal_routine(&id, "ws/Codeunit/1", "P");
            r.record_operations = vec![
                record_op(
                    &format!("{id}/op{}", shift),
                    "Get",
                    "T",
                    None,
                    Vec::new(),
                    false,
                ),
                record_op(
                    &format!("{id}/op{}", shift + 1),
                    "Modify",
                    "T",
                    None,
                    Vec::new(),
                    false,
                ),
            ];
            r.call_sites = vec![{
                let mut c = call_site(&format!("{id}/cs{}", shift), "Foo", Vec::new());
                c.operation_id = format!("{id}/op{}", shift + 2);
                c
            }];
            r.loops = vec![loop_def(&format!("{id}/loop{shift}"))];
            r
        };
        let fp = |shift: u32| {
            let rows = vec![routine(shift)];
            let (objects, routines) = index_of(&rows);
            let idx = FingerprintIndex::build(routines, &objects);
            let key = format!(
                "d1/{id}/op{}|{id}/op{}|{id}/cs{}|{id}/loop{shift}",
                shift + 1,
                shift + 2,
                shift
            );
            idx.fingerprint_of(&dummy_finding("d1-x", &key, &id))
        };
        assert_eq!(fp(0), fp(5));
    }

    /// The counted fallback (P2-4): a site id with no such site, one at an unknown boundary, and an unkeyed ordinal
    /// are hashed as written and counted by cause on THIS index, which reports them as one warning diagnostic.
    #[test]
    fn eng28_unmapped_site_ids_are_counted_per_index_and_reported() {
        let id = rid("f6");
        let mut r = minimal_routine(&id, "ws/Codeunit/1", "P");
        r.record_operations = vec![record_op(
            &format!("{id}/op0"),
            "Get",
            "T",
            None,
            Vec::new(),
            false,
        )];
        let rows = vec![r];
        let (objects, routines) = index_of(&rows);
        let idx = FingerprintIndex::build(routines, &objects);
        idx.unmapped().allow_in_test();
        assert!(idx.unmapped().diagnostic().is_none(), "nothing counted yet");
        assert_eq!(
            idx.stabilize(&format!("d1/{id}/op9")),
            format!("d1/stable::{id}/op9"),
            "hashed as written"
        );
        assert_eq!(
            idx.stabilize(&format!("d1/{id}/op0#x")),
            format!("d1/stable::{id}/op0#x")
        );
        assert_eq!(
            idx.stabilize(&format!("d1/{id}/rule2")),
            format!("d1/stable::{id}/rule2")
        );
        let u = idx.unmapped();
        assert_eq!(
            (
                u.get(Unmapped::NoSuchSite),
                u.get(Unmapped::UnknownBoundary),
                u.get(Unmapped::UnkeyedOrdinal)
            ),
            (1, 1, 1)
        );
        let d = u.diagnostic().expect("a warning");
        assert_eq!(
            (d.severity.as_str(), d.stage.as_str()),
            ("warning", "fingerprint")
        );
        assert!(
            d.message.starts_with("3 site id occurrence(s)"),
            "{}",
            d.message
        );
        // A second index (another run of the same process) starts at zero.
        let again = FingerprintIndex::build(routines, &objects);
        assert_eq!(again.unmapped().total(), 0);
    }

    // -----------------------------------------------------------------------
    // ENG-154: the table rules over every fixture (design r3 tests 2a, 2b)
    // -----------------------------------------------------------------------

    /// The derived-set detectors: their tables are a span's or a cone's, so their loose key
    /// is a stated subject without tables (design r3; d43 since ENG-746: the near tables a
    /// subscriber skips; d44 since ENG-757: all the tables an event's subscribers share; d1 since
    /// ENG-1024: all the tables a loop reaches).
    const DERIVED_SET: [&str; 7] = [
        "d1-db-op-in-loop",
        "d2-event-fanout-in-loop",
        "d8-commit-in-transaction",
        "d9-transaction-span-summary",
        "d43-event-ishandled-skip",
        "d44-event-multi-subscriber-overlap",
        "d50-checked-run-implicit-commit",
    ];

    /// Every `tests/r0-corpus/` app, every registered detector (the opt-in ones too), the
    /// findings as the registry returns them (`loose_subject` included):
    /// - 2a: no two findings of one detector share a `fingerprint` with different tables
    ///   (the fingerprint no longer hashes them);
    /// - `own_table`: a subject that hashes its finding's tables lists at most one;
    /// - 2b: a derived-set detector states a subject without tables, and a stated subject
    ///   that leaves out a finding's tables belongs to a derived-set detector. So a flag
    ///   flipped on d4/d18/d22/d45/d60 (their single table no longer hashed) fails.
    ///
    /// Preconditions (so the rules are not met vacuously): own-table findings of d18, d22
    /// and d45 with a table, and derived-set findings, were seen.
    ///
    /// Red proofs (ENG-154 notes, Fable code r1 P2-3/P2-4): d45's `own_table` made false
    /// -> "a stated subject leaves out its tables" (red); d9's subject made `None` ->
    /// "a derived-set detector without a stated subject" (red). ENG-746: d43's `own_table` made
    /// true -> "own_table with 1 tables (derived: true)" (red).
    #[test]
    fn eng154_every_fixture_keeps_the_table_rules() {
        use rayon::prelude::*;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
        let mut dirs: Vec<std::path::PathBuf> = walkdir::WalkDir::new(&root)
            .into_iter()
            .map(|e| e.unwrap().into_path())
            .filter(|p| p.join("app.json").is_file())
            .collect();
        dirs.sort();
        assert!(
            dirs.len() > 150,
            "precondition: the corpus ({})",
            dirs.len()
        );
        let detectors = crate::engine::l5::detectors::registered_detectors();
        let needs = crate::engine::l5::registry::assembly_needs(&detectors);
        let per_fixture: Vec<(Vec<String>, Vec<String>)> = crate::big_stack::big_stack_pool()
            .install(|| {
                dirs.par_iter()
                    .map(|dir| {
                        let name = dir.strip_prefix(&root).unwrap().display().to_string();
                        let inputs = crate::program::inputs::WorkspaceInputs::read(
                            dir,
                            &Default::default(),
                        );
                        let Some(model) =
                            crate::program::model::program_calls::assemble_and_resolve_workspace_program(
                                &inputs, false, needs,
                            )
                        else {
                            return (Vec::new(), Vec::new());
                        };
                        let out = crate::engine::l5::registry::run_detectors(&model, &detectors);
                        let mut bad = Vec::new();
                        let mut seen = Vec::new();
                        let mut tables_of: BTreeMap<(&str, &str), BTreeSet<Vec<String>>> =
                            BTreeMap::new();
                        for f in &out.findings {
                            let tables: Vec<String> =
                                f.affected_tables.iter().map(|t| t.to_string()).collect();
                            tables_of
                                .entry((&f.detector, f.fingerprint.as_deref().unwrap_or("")))
                                .or_default()
                                .insert(tables.clone());
                            let derived = DERIVED_SET.contains(&f.detector.as_str());
                            // Whatever its flag says: a flipped flag must meet the rules
                            // below, not escape them through the precondition.
                            if tables.len() == 1 && f.loose_subject.is_some() {
                                seen.push(format!("one:{}", f.detector));
                            }
                            match &f.loose_subject {
                                Some(s) if s.own_table => {
                                    if derived || tables.len() > 1 {
                                        bad.push(format!(
                                            "{name}: {} own_table with {} tables (derived: {derived})",
                                            f.id,
                                            tables.len()
                                        ));
                                    }
                                }
                                Some(_) if !tables.is_empty() && !derived => bad.push(format!(
                                    "{name}: {} a stated subject leaves out its tables",
                                    f.id
                                )),
                                None if derived => bad.push(format!(
                                    "{name}: {} a derived-set detector without a stated subject",
                                    f.id
                                )),
                                // Fable code r2 P3-2: structural, so `DERIVED_SET` cannot be
                                // dodged: several tables are a derived set, and the fallback
                                // would hash it.
                                None if tables.len() > 1 => bad.push(format!(
                                    "{name}: {} {} tables and no stated subject",
                                    f.id,
                                    tables.len()
                                )),
                                _ => {}
                            }
                            if derived {
                                seen.push("derived".to_string());
                            }
                        }
                        for ((det, fp), sets) in &tables_of {
                            if sets.len() > 1 {
                                bad.push(format!(
                                    "{name}: {det} fingerprint {fp} shared by {} table sets",
                                    sets.len()
                                ));
                            }
                        }
                        (bad, seen)
                    })
                    .collect()
            });
        let bad: Vec<&String> = per_fixture.iter().flat_map(|(b, _)| b).collect();
        let seen: BTreeSet<&String> = per_fixture.iter().flat_map(|(_, s)| s).collect();
        assert!(
            bad.is_empty(),
            "{} broken table rule(s):\n{}",
            bad.len(),
            bad.iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
        for want in [
            "one:d4-repeated-lookup-in-loop",
            "one:d18-constant-filter-in-loop",
            "one:d22-flowfield-without-calcfields",
            "one:d60-upgrade-loop-should-be-datatransfer",
            "one:d45-event-transitive-table-exposure",
            "derived",
        ] {
            assert!(
                seen.iter().any(|s| s.as_str() == want),
                "precondition: {want} seen in the corpus (seen: {seen:?})"
            );
        }
    }
}
