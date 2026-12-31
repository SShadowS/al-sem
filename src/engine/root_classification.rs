//! Root-classification substrate — originally a Rust port of al-sem's §4.3 root-classifier.
//!
//! Ports (originally byte-parity-ported against al-sem's TS source, which lived at
//! `U:\Git\al-sem`; that oracle is now retired and the port is Rust-owned):
//!   - `src/model/root-classification.ts` — [`RootKind`], [`ROOT_KIND_VALUES`],
//!     [`is_externally_reachable_kind`], [`RootClassification`].
//!   - `src/engine/root-classifier.ts` — [`classify_roots`] (AST-only pass).
//!   - `src/config/roots-config.ts` — `roots_config_from_bytes` (file bytes → validated config).
//!   - `src/engine/root-classifier-overlay.ts` — [`overlay_config_roots`] (config merge).
//!
//! Determinism (R4-F spec Rev 2):
//!   - `kinds` are ordered by ROOT_KIND declaration order, NOT alphabetical —
//!     reproduced via `ROOT_KIND_VALUES.iter().filter(...)`.
//!   - No HashMap/HashSet iteration leaks into output: an accumulator
//!     [`std::collections::BTreeMap`] keyed by internal RoutineId backs the
//!     overlay; the AST pass sorts its `Vec` by RoutineId (ASCII ordinal).
//!   - The internal `RoutineId` is ASCII slash-form, so `<` ordering on the
//!     `String` matches al-sem's `a < b` on its `RoutineId` string.

use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::program::impact_graph::reverse;
use crate::program::model::declaring::DeclaringObjects;
use crate::program::model::workspace::{ModelEntities, ModelObject, ModelRoutine};

// ---------------------------------------------------------------------------
// RootKind — the 16-value union, declaration order is ROOT_KIND_VALUES.
// ---------------------------------------------------------------------------

/// The kinds that live in data (published web services, job queue entries), so that only
/// `roots.config.json` can give them (`vocab::is_config_only`). The source settles every other kind.
const DATA_KINDS: [&str; 2] = ["web-service-exposed", "job-queue-entrypoint"];

/// Canonical RootKind values in declaration order (al-sem `ROOT_KIND_VALUES`).
/// The single source of truth for valid kinds + the canonical sort order.
///
/// FOURTEEN of the sixteen are DERIVED by the AST pass ([`kinds_for`]). The remaining
/// two — `web-service-exposed` and `job-queue-entrypoint` — are currently
/// supplied only by the config overlay. Source may indicate capability; the
/// overlay supplies user-asserted publication or scheduling information (a
/// config-only root carries `confidence: "user-asserted"`, see
/// [`overlay_config_roots`]).
///
/// Half of that split is asserted executably, and the honest half is worth
/// naming: `ast_pass_emits_exactly_the_derivable_kinds` proves the fourteen ARE
/// emitted, over one hand-built witness set, and
/// `declared_kinds_minus_the_derivable_ones_are_exactly_the_overlay_only_two`
/// bounds the complement over the CONSTANTS.
///
/// Neither proves the other direction -- that the remaining two are NEVER
/// emitted. An insertion added in a branch no witness exercises would leave
/// both tests green. Saying "asserted executably" flat would be the over-claim
/// CLAUDE.md legislates against.
///
/// A mask of kinds is a `u16`: these sixteen fill it.
pub const ROOT_KIND_VALUES: [&str; 16] = [
    "trigger-table",
    "trigger-page",
    // Derived: a Page / PageExtension trigger whose enclosing member is an action
    // wrapper — see [`is_page_action_wrapper`] for which wrappers qualify.
    "page-action",
    "report-trigger",
    "event-subscriber",
    "install-codeunit",
    "upgrade-codeunit",
    "api-page",
    // Overlay-only (see the note above): source may indicate the capability, the
    // overlay supplies the user-asserted publication information.
    "web-service-exposed",
    // Overlay-only (see the note above): source may indicate the capability, the
    // overlay supplies the user-asserted scheduling information.
    "job-queue-entrypoint",
    "public-procedure",
    "test-procedure",
    // Appended (never inserted): `canonical_kinds` filters this array in
    // declaration order, so appending leaves every existing kind's relative
    // order — and therefore every existing golden — unchanged.
    "onrun-codeunit",
    // ENG-348. A `QueryType = API` query's trigger has both query kinds, as an
    // API page's trigger has both page kinds.
    "api-query",
    "query-trigger",
    "xmlport-trigger",
];

/// The triggers the platform runs in a `Subtype = Install` codeunit (folded).
/// Only these carry `install-codeunit`.
const INSTALL_TRIGGERS: &[&str] = &["oninstallapppercompany", "oninstallappperdatabase"];

/// The triggers the platform runs in a `Subtype = Upgrade` codeunit (folded).
/// Only these carry `upgrade-codeunit`.
const UPGRADE_TRIGGERS: &[&str] = &[
    "oncheckpreconditionspercompany",
    "oncheckpreconditionsperdatabase",
    "onupgradepercompany",
    "onupgradeperdatabase",
    "onvalidateupgradepercompany",
    "onvalidateupgradeperdatabase",
];

/// All current kinds are externally reachable (al-sem `isExternallyReachableKind`).
fn is_externally_reachable_kind(kind: &str) -> bool {
    ROOT_KIND_VALUES.contains(&kind)
}

/// Canonicalize a kind set to the documented invariant: deduped + sorted in
/// ROOT_KIND declaration order. Mirrors `ROOT_KIND_ORDER.filter(k => set.has(k))`.
fn canonical_kinds(set: &BTreeSet<String>) -> Vec<String> {
    ROOT_KIND_VALUES
        .iter()
        .filter(|k| set.contains(**k))
        .map(|k| k.to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// RootClassification — the per-routine output entry.
// ---------------------------------------------------------------------------

/// Per-routine classification with full provenance (al-sem `RootClassification`).
/// `sourceAnchor` is intentionally NOT carried here — the R4-F stable projection
/// omits it, and no Rust consumer (d50/d51 lookup by routine id) needs it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RootClassification {
    /// Internal RoutineId (`{appScope}/{hash}`, `ids::encode_routine_id`).
    pub routine_id: String,
    pub kinds: Vec<String>,
    pub externally_reachable: bool,
    /// "ast" | "config" | "ast+config".
    pub source: String,
    /// "static" | "user-asserted".
    pub confidence: String,
    pub config_entry_id: Option<String>,
    /// "resolved" | "ambiguous" | "unresolved".
    pub resolution_status: Option<String>,
}

// ---------------------------------------------------------------------------
// AST classifier — classify_roots (root-classifier.ts).
// ---------------------------------------------------------------------------

/// True when a member-trigger's enclosing wrapper is an action DECLARATION — the
/// discriminator behind the derived `page-action` root kind.
///
/// Four grammar rules qualify, and the evidence behind each differs. It is
/// recorded per wrapper so that "matched" is never read as "covered":
///
/// - `action_declaration` — real, and exercised end to end by the corpus
///   (`tests/r0-corpus/ws-sibling-member-triggers`).
/// - `systemaction_declaration` — real: Microsoft's PromptDialog page type
///   documents an `OnAction()` trigger under `systemaction(Generate)`.
/// - `fileuploadaction_declaration` — real: a documented trigger
///   `OnAction(Files: List of [FileUpload])` (note the non-empty signature).
/// - `customaction_declaration` — matched DEFENSIVELY, with **no coverage
///   claimed**. It is not verified as trigger-bearing: Microsoft documents
///   customaction as a client-invoked Power Automate flow (`CustomActionType =
///   Flow`, `FlowId`), a shape with no AL routine to classify. It is matched
///   because a false NEGATIVE on a real form costs more than dead code.
///
/// Two neighbouring rules share the same optional `declaration_body` and are
/// deliberately EXCLUDED:
///
/// - `separator_action` — a visual separator is not invokable. It IS reachable as
///   an enclosing member when written `separator(Name)` (its `name` field is
///   optional), so this exclusion is a live path, not a hypothetical one.
/// - `actionref_declaration` — promotes an action declared elsewhere, and that
///   action's own trigger is already the root. It is additionally UNREACHABLE as
///   an enclosing member: it carries `promoted_name` / `action_name` and no
///   `name` field, so the lowerer's name gate never captures it. Its test pins
///   intent, not a reachable path.
///
/// COVERED, and worth saying so because the gap below invites the opposite
/// assumption: a `PageExtension`'s `addlast(area) { action(X) { trigger
/// OnAction() } }` DOES get `page-action`. `addlast_action_modification`
/// carries `target` and no `name` so it is not captured itself, but its body is
/// `action_body`, which ends in `_body` and therefore INHERITS, so the walk
/// descends to the real inner `action_declaration` and captures that
/// (`grammar.js:2458-2466,2315-2320`). The same holds for the other `add*`
/// forms. The difference from the gap below is structural, not incidental:
/// `add*` introduces a new action node, `modify` alters an existing one, so
/// there is no `action_declaration` to find.
///
/// NOT A GAP either, but easily mistaken for one: a REPORT request-page action.
/// `requestpage { actions { area(x) { action(Y) { trigger OnAction() } } } }`
/// parses all the way down (`lower/mod.rs:619-628` keeps walking through
/// `RequestpageSection`), so this predicate WOULD accept the anchor -- but it is
/// never asked: [`kinds_for`] branches on the OBJECT type first, and a `Report`
/// takes the `report-trigger` arm and never reaches the Page arm. Such a trigger
/// classifies as `report-trigger`. The two untrusted-root consumers are
/// unaffected (`report-trigger` is in both lists exactly as `trigger-page` is),
/// but "no consumer is worse off" would be too strong: EVERY `page-action`-based
/// selection misses these triggers, which includes `alsem fingerprint --roots
/// page-action` AND policy rules scoped by `root.kinds: [page-action]` -- both
/// applicability, which would skip the routine, and an `except:` clause, which
/// would fail to suppress.
///
/// The same holds for an XmlPort's request page: such a trigger is an
/// `xmlport-trigger` (ENG-348).
///
/// CLOSED (#41), and it used to be the known gap here: an action MODIFICATION
/// (`actions { modify(SomeAction) { trigger OnAfterAction() … } }`) now gains
/// `page-action`. `modify_action_modification` carries `target` and no `name`,
/// so the lowerer needed a wrapper arm plus a target-name fallback before this
/// string could match anything (`crates/al-syntax/src/lower/mod.rs`); with
/// those in place the fifth string below is all this predicate needs.
///
/// The RESIDUAL, and it is the intended answer rather than a leftover: a
/// trigger declared DIRECTLY in an `add*` body — `addlast(Processing) { trigger
/// OnDirect() … }`, a shape the grammar admits — has no declaring member, so it
/// gets no enclosing-member anchor and no `page-action`. Real AL puts such a
/// trigger inside an `action(X)` the `add*` body declares, which IS captured
/// (see the COVERED note above).
fn is_page_action_wrapper(syntax_kind: &str) -> bool {
    matches!(
        syntax_kind,
        "action_declaration"
            | "systemaction_declaration"
            | "fileuploadaction_declaration"
            | "customaction_declaration"
            | "modify_action_modification"
    )
}

/// What the AST classifier reads of a routine and its declaring object: the
/// one input shape of [`root_kind_mask`], built from a model row
/// ([`kinds_for`]) and from the owned IR (the sited graph's entry kinds,
/// `program::impact_graph::facts`), so the two classify alike.
pub(crate) struct RootShape<'a> {
    /// `ir_walk::ir_routine_kind`: `trigger`, `event-subscriber`,
    /// `event-publisher` or `procedure`.
    pub routine_kind: &'a str,
    pub routine_name: &'a str,
    /// `ir_walk::ir_object_type` (`Table`, `PageExtension`, …).
    pub object_type: &'a str,
    /// The enclosing member wrapper's raw grammar kind, for a member trigger.
    pub member_wrapper: Option<&'a str>,
    /// The object's `Subtype` property text (codeunits).
    pub object_subtype: Option<&'a str>,
    /// The object's `PageType` property text (pages and page extensions), or
    /// `QueryType` (queries).
    pub page_type: Option<&'a str>,
    /// The routine carries `[Test]`.
    pub test_attribute: bool,
    /// The routine has no access modifier (default access).
    pub default_access: bool,
}

/// The bit of `kind` in a [`root_kind_mask`]: its index in
/// [`ROOT_KIND_VALUES`].
#[must_use]
pub fn root_kind_bit(kind: &str) -> Option<u16> {
    ROOT_KIND_VALUES
        .iter()
        .position(|k| *k == kind)
        .map(|i| 1u16 << i)
}

/// The kinds of a mask, in [`ROOT_KIND_VALUES`] order.
pub fn root_kinds_of_mask(mask: u16) -> impl Iterator<Item = &'static str> {
    ROOT_KIND_VALUES
        .iter()
        .enumerate()
        .filter(move |(i, _)| mask & (1 << i) != 0)
        .map(|(_, k)| *k)
}

/// The RootKinds a routine of `shape` qualifies for, as a mask over
/// [`ROOT_KIND_VALUES`]. Mirrors `kindsFor`.
pub(crate) fn root_kind_mask(shape: &RootShape<'_>) -> u16 {
    let bit = |k: &str| root_kind_bit(k).expect("a ROOT_KIND_VALUES kind");
    let mut set = 0u16;
    let api = shape.page_type.is_some_and(|t| t.eq_fold_identifier("api"));

    // Trigger kinds — gated on routine.kind === "trigger".
    if shape.routine_kind == "trigger" {
        match shape.object_type {
            "Table" | "TableExtension" => set |= bit("trigger-table"),
            "Page" | "PageExtension" => {
                set |= bit("trigger-page");
                // ADDITIVE: an action's trigger keeps `trigger-page` AND gains
                // `page-action`. The enclosing member wrapper's raw grammar kind
                // reaches here verbatim (`anchor_from_origin` → `PAnchor::syntax_kind`).
                if shape.member_wrapper.is_some_and(is_page_action_wrapper) {
                    set |= bit("page-action");
                }
            }
            "Report" | "ReportExtension" => set |= bit("report-trigger"),
            "Query" => {
                set |= bit("query-trigger");
                if api {
                    set |= bit("api-query");
                }
            }
            "XMLport" => set |= bit("xmlport-trigger"),
            _ => {}
        }
    }

    // Codeunit OnRun — the entry point `Codeunit.Run(id)` and the job-queue
    // runner reach. Keyed on routine.kind == "trigger" (NOT the name alone), so a
    // plain procedure that happens to be called OnRun is not a root.
    if shape.routine_kind == "trigger"
        && shape.object_type == "Codeunit"
        && shape.routine_name.eq_fold_identifier("OnRun")
    {
        set |= bit("onrun-codeunit");
    }

    // Event-subscriber — direct from routine.kind.
    if shape.routine_kind == "event-subscriber" {
        set |= bit("event-subscriber");
    }

    // Codeunit Subtype-based kinds (case-insensitive): only the triggers the
    // platform runs when the app is installed or upgraded. A helper procedure
    // of such a codeunit is not an entry; it runs when a trigger calls it.
    if shape.object_type == "Codeunit" && shape.routine_kind == "trigger" {
        let subtype = shape.object_subtype.map(str::to_lowercase);
        let name = shape.routine_name.fold_identifier();
        if subtype.as_deref() == Some("install") && INSTALL_TRIGGERS.contains(&name.as_str()) {
            set |= bit("install-codeunit");
        }
        if subtype.as_deref() == Some("upgrade") && UPGRADE_TRIGGERS.contains(&name.as_str()) {
            set |= bit("upgrade-codeunit");
        }
    }

    // Page with PageType=API (case-insensitive) — every routine is HTTP-exposed.
    if (shape.object_type == "Page" || shape.object_type == "PageExtension") && api {
        set |= bit("api-page");
    }

    // Test procedures — via [Test] attribute on the routine itself.
    if shape.test_attribute {
        set |= bit("test-procedure");
    }

    // Public procedures — non-trigger, non-event-subscriber procedures with
    // default access (None accessModifier). Catch-all: only when nothing more
    // specific applied (al-sem checks `kinds.length === 0` BEFORE this push).
    if shape.routine_kind == "procedure" && shape.default_access && set == 0 {
        set |= bit("public-procedure");
    }
    set
}

/// Whether `routine` of `object` is a trigger the platform runs when the app is installed or upgraded.
pub(crate) fn is_setup_trigger(routine: &ModelRoutine, object: &ModelObject) -> bool {
    let setup = |k: &String| k == "install-codeunit" || k == "upgrade-codeunit";
    kinds_for(routine, object).iter().any(setup)
}

/// Compute the set of RootKinds a routine qualifies for, purely from its
/// structural shape + the host object's declared metadata. Mirrors `kindsFor`.
fn kinds_for(routine: &ModelRoutine, object: &ModelObject) -> Vec<String> {
    let mask = root_kind_mask(&RootShape {
        routine_kind: &routine.kind,
        routine_name: &routine.name,
        object_type: &object.object_type,
        member_wrapper: routine
            .enclosing_member_range
            .as_ref()
            .map(|a| a.syntax_kind.as_str()),
        object_subtype: object.object_subtype.as_deref(),
        page_type: object.page_type.as_deref(),
        test_attribute: routine
            .attributes_parsed
            .iter()
            .any(|a| a.name.fold_identifier() == "test"),
        default_access: routine.widest_access().is_none(),
    });
    root_kinds_of_mask(mask).map(str::to_string).collect()
}

/// AST-only root classifier (al-sem `classifyRoots`). Produces a
/// `RootClassification` for every routine that qualifies as >=1 RootKind, sorted
/// by internal RoutineId ascending. Routines whose object is missing are skipped.
/// Each routine classifies against its DECLARING row in `declaring` (built over
/// `workspace.objects`, #279): an `#if`-split object has one row per arm, with
/// its own subtype.
pub fn classify_roots(
    workspace: &ModelEntities,
    declaring: &DeclaringObjects,
) -> Vec<RootClassification> {
    let mut result: Vec<RootClassification> = workspace
        .routines
        .iter()
        .filter_map(|routine| ast_classification(routine, declaring.of(routine)?))
        .collect();

    // Canonical sort for determinism — RoutineId is an ASCII slash-form string.
    // The rows of one id keep one copy of each distinct classification (class
    // K, #160 step 11b §4.6): the full value breaks a tie, equal copies collapse.
    result.sort_by(|a, b| a.routine_id.cmp(&b.routine_id).then_with(|| a.cmp(b)));
    result.dedup();
    result
}

/// One row's AST classification against its declaring `object` (`None` = not
/// a root).
fn ast_classification(routine: &ModelRoutine, object: &ModelObject) -> Option<RootClassification> {
    let kinds = kinds_for(routine, object);
    if kinds.is_empty() {
        return None;
    }
    let externally_reachable = kinds.iter().any(|k| is_externally_reachable_kind(k));
    Some(RootClassification {
        routine_id: routine.id.clone(),
        kinds,
        externally_reachable,
        source: "ast".to_string(),
        confidence: "static".to_string(),
        config_entry_id: None,
        resolution_status: None,
    })
}

/// The classification lookups read ONE classification per routine id (d50/d51,
/// policy `routine.rootKinds`, the config overlay's AST baseline): class P,
/// #160 step 11b §4.6. An id with one entry in `roots` gets it. A collided id
/// whose rows keep several distinct AST copies (class K, [`classify_roots`])
/// gets the copy of its LAST row that has one (the last owning row), never the
/// greatest by value. Each row reads its own declaring row in `declaring`.
#[must_use]
pub fn classification_per_id<'a>(
    roots: &'a [RootClassification],
    routines: &[ModelRoutine],
    declaring: &DeclaringObjects,
) -> HashMap<&'a str, &'a RootClassification> {
    per_id(roots, routines, || declaring)
}

/// [`classification_per_id`] for a caller with no index at hand: the index
/// over `objects` is built only when some id has several copies.
#[must_use]
pub fn classification_per_id_over<'a>(
    roots: &'a [RootClassification],
    routines: &[ModelRoutine],
    objects: &[ModelObject],
) -> HashMap<&'a str, &'a RootClassification> {
    per_id(roots, routines, || DeclaringObjects::new(objects))
}

/// The per-id pick; `declaring` runs only for a collided id.
fn per_id<'a, 'o, D: std::borrow::Borrow<DeclaringObjects<'o>>>(
    roots: &'a [RootClassification],
    routines: &[ModelRoutine],
    declaring: impl FnOnce() -> D,
) -> HashMap<&'a str, &'a RootClassification> {
    let mut out: HashMap<&'a str, &'a RootClassification> = HashMap::new();
    let mut several: HashSet<&'a str> = HashSet::new();
    for rc in roots {
        if out.insert(rc.routine_id.as_str(), rc).is_some() {
            several.insert(rc.routine_id.as_str());
        }
    }
    if several.is_empty() {
        return out;
    }
    let declaring = declaring();
    let declaring = declaring.borrow();
    for r in routines.iter().filter(|r| several.contains(r.id.as_str())) {
        if let Some(own) = declaring.of(r).and_then(|o| ast_classification(r, o))
            && let Some(rc) = roots.iter().find(|rc| **rc == own)
        {
            out.insert(rc.routine_id.as_str(), rc);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// roots.config.json loader — roots_config_from_bytes (roots-config.ts).
// ---------------------------------------------------------------------------

/// A validated roots.config target (al-sem `RootsConfigTarget`).
#[derive(Debug, Clone)]
enum RootsConfigTarget {
    RoutineId(String),
    ObjectRoutine {
        object_id: String,
        routine_name: String,
    },
}

/// A validated roots.config entry (al-sem `RootsConfigEntry`) — only the fields
/// the overlay reads. Diagnostics are NOT part of the projection.
#[derive(Debug, Clone)]
struct RootsConfigEntry {
    id: String,
    target: RootsConfigTarget,
    /// Canonicalized (deduped + ROOT_KIND-ordered) kind list.
    kinds: Vec<String>,
    externally_reachable: Option<bool>,
}

/// A loaded + validated roots.config (al-sem `RootsConfig`).
#[derive(Debug, Clone, Default)]
struct RootsConfig {
    roots: Vec<RootsConfigEntry>,
    /// What the validation left out, one line each (ENG-1107).
    dropped: Vec<RootsConfigGap>,
}

/// Parse a target object into one of two accepted shapes. `routineId` takes
/// precedence over `objectId + routineName`. Mirrors `parseTarget`.
fn parse_target(t: &serde_json::Value) -> Option<RootsConfigTarget> {
    let obj = t.as_object()?;
    if let Some(rid) = obj.get("routineId").and_then(|v| v.as_str()) {
        return Some(RootsConfigTarget::RoutineId(rid.to_string()));
    }
    let object_id = obj.get("objectId").and_then(|v| v.as_str());
    let routine_name = obj.get("routineName").and_then(|v| v.as_str());
    if let (Some(o), Some(n)) = (object_id, routine_name) {
        return Some(RootsConfigTarget::ObjectRoutine {
            object_id: o.to_string(),
            routine_name: n.to_string(),
        });
    }
    None
}

/// Validate a parsed JSON value into a `RootsConfig`. Faithfully ports the
/// ACCEPTANCE logic of `validateRootsConfig` (which entries survive + their
/// canonicalized kinds). What it leaves out is in `dropped`; `Err`: nothing can be used, and why.
fn validate_roots_config(parsed: &serde_json::Value) -> Result<RootsConfig, String> {
    let obj = parsed.as_object().ok_or("not a JSON object")?;
    // version === 1. al-sem gates on JS `obj.version !== 1` (numeric), which accepts
    // `1`, `1.0`, and `1e0` alike — so compare numerically via `as_f64`, not `as_i64`
    // (the latter would reject the float spelling `1.0` and discard the whole config).
    if obj.get("version").and_then(|v| v.as_f64()) != Some(1.0) {
        return Err("\"version\" is not 1".to_string());
    }
    let roots = obj
        .get("roots")
        .and_then(|v| v.as_array())
        .ok_or("no \"roots\" list")?;

    let valid_kinds: BTreeSet<&str> = ROOT_KIND_VALUES.iter().copied().collect();
    let mut entries: Vec<RootsConfigEntry> = Vec::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();
    let mut dropped: Vec<RootsConfigGap> = Vec::new();
    let wrong = |text: String| RootsConfigGap::new(text, true);

    for (at, entry_v) in roots.iter().enumerate() {
        let Some(entry) = entry_v.as_object() else {
            dropped.push(wrong(format!("entry {}: not a JSON object", at + 1)));
            continue;
        };
        let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
            dropped.push(wrong(format!("entry {}: no \"id\"", at + 1)));
            continue;
        };
        if seen_ids.contains(id) {
            dropped.push(wrong(format!(
                "entry {}: the id \"{id}\" is used twice",
                at + 1
            )));
            continue;
        }
        let Some(target) = entry.get("target").and_then(parse_target) else {
            dropped.push(wrong(format!(
                "entry \"{id}\": \"target\" needs a \"routineId\", or an \"objectId\" and a \"routineName\""
            )));
            continue;
        };
        let Some(kinds_arr) = entry.get("kinds").and_then(|v| v.as_array()) else {
            dropped.push(wrong(format!("entry \"{id}\": no \"kinds\" list")));
            continue;
        };
        // Canonicalize: dedup (silent) + sort in ROOT_KIND_VALUES order.
        let mut kind_set: BTreeSet<String> = BTreeSet::new();
        for k in kinds_arr {
            if let Some(ks) = k.as_str()
                && valid_kinds.contains(ks)
            {
                kind_set.insert(ks.to_string());
            } else {
                dropped.push(wrong(format!("entry \"{id}\": unknown kind {k}")));
            }
        }
        let kinds = canonical_kinds(&kind_set);
        if kinds.is_empty() {
            if kinds_arr.is_empty() {
                dropped.push(wrong(format!("entry \"{id}\": \"kinds\" is empty")));
            }
            continue;
        }

        // Optional externallyReachable: present-and-boolean → carry; else omit.
        let externally_reachable = match entry.get("externallyReachable") {
            Some(v) => v.as_bool(), // wrong-typed → None (dropped), matching al-sem.
            None => None,
        };
        // Parts of an entry that counts, so no reason to stop `policy check`.
        let ignored = |text: String| RootsConfigGap::new(text, false);
        if externally_reachable.is_none() && entry.contains_key("externallyReachable") {
            dropped.push(ignored(format!(
                "entry \"{id}\": \"externallyReachable\" is neither true nor false, so it is ignored"
            )));
        }
        let given = |key: &str| entry["target"].get(key).is_some();
        if given("routineId") && (given("objectId") || given("routineName")) {
            dropped.push(ignored(format!(
                "entry \"{id}\": of its \"target\" only the \"routineId\" counts"
            )));
        }

        entries.push(RootsConfigEntry {
            id: id.to_string(),
            target,
            kinds,
            externally_reachable,
        });
        seen_ids.insert(id.to_string());
    }

    Ok(RootsConfig {
        roots: entries,
        dropped,
    })
}

/// True when the `roots.config.json` bytes (as the command's `WorkspaceInputs` read
/// them, #160) load+validate — i.e. al-sem's `model.identity.rootsConfig !==
/// undefined`. The cli-b snapshot `deriveInputs` includes a `roots-config`
/// input iff this holds (`WorkspaceInputs::roots_config_loaded`).
pub(crate) fn roots_config_bytes_load(bytes: &[u8]) -> bool {
    roots_config_from_bytes(bytes).is_ok()
}

/// One thing a `roots.config.json` says that this analysis does not use (ENG-1107, ENG-1108).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootsConfigGap {
    /// The entry (none when the whole file is unusable) and the reason.
    pub text: String,
    /// The file is wrong: `policy check` stops (kraken, q-20261225T003308-cf57a1c4).
    pub wrong: bool,
    /// `warning`, or `info` for a correct entry that only has no effect here.
    pub severity: &'static str,
    /// ENG-1116: the entry fits several triggers of one report or xmlport. `prove`, `explain` and
    /// `impact` count them all, so for these nothing is left out.
    pub whole_object: bool,
}

impl RootsConfigGap {
    fn new(text: String, wrong: bool) -> Self {
        RootsConfigGap {
            text,
            wrong,
            severity: "warning",
            whole_object: false,
        }
    }

    /// The message every command shows that shows the analyzer's diagnostics.
    #[must_use]
    pub fn diagnostic(&self) -> InfraDiagnostic {
        InfraDiagnostic {
            severity: self.severity.to_string(),
            stage: "discover".to_string(),
            message: format!("[roots-config/not-used] roots.config.json: {}", self.text),
        }
    }
}

/// What a `roots.config.json` says that the overlay leaves out: the whole file, an invalid entry or
/// kind, a target that is no routine of `workspace`, or the overloads beside the one
/// [`overlay_config_roots`] picks. Empty: every root the file names counts.
pub(crate) fn roots_config_gaps(
    file: &Result<Vec<u8>, String>,
    workspace: &ModelEntities,
    program: &crate::program::resolve::full::ProgramContext,
) -> Vec<RootsConfigGap> {
    let config = match file.as_ref().map(|b| roots_config_from_bytes(b)) {
        Ok(Ok(config)) => config,
        Ok(Err(why)) => return vec![RootsConfigGap::new(why, true)],
        Err(e) => return vec![RootsConfigGap::new(format!("can't be read: {e}"), true)],
    };
    let mut gaps = config.dropped;
    for entry in &config.roots {
        // As the overlay picks: the rows of one id are one routine, the lowest id counts.
        let rows: BTreeMap<&str, &ModelRoutine> = resolve_target(&entry.target, workspace)
            .into_iter()
            .map(|r| (r.id.as_str(), r))
            .collect();
        // `reverse::runs_with` finds the others.
        let published =
            |k: &String| root_kind_bit(k).is_some_and(|b| b & reverse::published_kinds() != 0);
        let whole_object = entry.kinds.iter().any(published)
            && rows.values().all(|r| {
                r.kind == "trigger"
                    && matches!(
                        r.object_type.as_str(),
                        "Report" | "ReportExtension" | "XMLport"
                    )
                    // Runs or not: `runs_with` says the same whichever of them was meant.
                    && !reverse::only_a_user(&r.name.fold_identifier())
            });
        let mut rows = rows.into_iter();
        let Some((_, first)) = rows.next() else {
            let mut gap = missing_target(&entry.target, program);
            gap.text = format!("entry \"{}\": {}", entry.id, gap.text);
            gaps.push(gap);
            continue;
        };
        let others: Vec<String> = rows
            .map(|(id, r)| format!("{} is \"{id}\"", signature(r)))
            .collect();
        // The model holds only the overloads of a dependency that our code reaches.
        let unreached = if first.app_guid == program.snapshot().workspace_app.guid {
            0
        } else {
            program_routines(&entry.target, program).saturating_sub(others.len() + 1)
        };
        if others.is_empty() && unreached == 0 {
            continue;
        }
        let mut text = format!(
            "entry \"{}\": {} routines are {}, and ",
            entry.id,
            others.len() + 1 + unreached,
            target_text(&entry.target),
        );
        let first = signature(first);
        text += &if whole_object {
            format!(
                "`prove`, `explain` and `impact` read it as a run of the whole object, whichever was \
                 meant; every other command, `policy check` and `fingerprint` included, counts only \
                 {first}"
            )
        } else {
            format!(
                "only {first} counts; no command, `policy check` included, takes the others for \
                 entry points"
            )
        };
        if !others.is_empty() {
            text += &format!(". Name another by its \"routineId\": {}", others.join(", "));
        }
        if unreached > 0 {
            text += &format!(". The code analysed here never reaches {unreached} of them");
        }
        gaps.push(RootsConfigGap {
            whole_object,
            ..RootsConfigGap::new(text, false)
        });
    }
    gaps
}

fn target_text(target: &RootsConfigTarget) -> String {
    match target {
        RootsConfigTarget::RoutineId(id) => id.clone(),
        RootsConfigTarget::ObjectRoutine {
            object_id,
            routine_name,
        } => format!("{routine_name} of {object_id}"),
    }
}

/// `Name(type; type)`, to tell overloads apart.
fn signature(r: &ModelRoutine) -> String {
    let types: Vec<&str> = r.parameters.iter().map(|p| p.type_text.as_str()).collect();
    let member = r.enclosing_member.as_ref();
    let member = member.map_or_else(String::new, |m| format!("{m} - "));
    format!("{member}{}({})", r.name, types.join("; "))
}

/// Why `target` is no routine of the model, which holds only the dependency routines our code
/// reaches: the whole program says whether the routine exists at all.
fn missing_target(
    target: &RootsConfigTarget,
    program: &crate::program::resolve::full::ProgramContext,
) -> RootsConfigGap {
    use crate::engine::ids;
    let what = target_text(target);
    let units = &program.snapshot().apps;
    let absent = |unit: &crate::snapshot::AppUnit| {
        // A file that did not parse may have held it.
        let file = format!("{}::", unit.id.name);
        let lost = program.lost_files();
        let mut lost = lost.iter().filter_map(|f| f.path.strip_prefix(&file));
        if let Some(first) = lost.next() {
            let more = match lost.count() {
                0 => String::new(),
                1 => " (and 1 more file)".to_string(),
                n => format!(" (and {n} more files)"),
            };
            let text = format!(
                "no routine {what} was found, but it may be in a file with a syntax error: {first}{more}"
            );
            return RootsConfigGap::new(text, false);
        }
        RootsConfigGap::new(format!("there is no routine {what}"), true)
    };
    let not_loaded = || {
        let text = format!("the app of {what} is not loaded, so the entry has no effect here");
        RootsConfigGap::new(text, false)
    };
    let object_id = match target {
        RootsConfigTarget::RoutineId(id) => {
            let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(ids::is_lower_hex);
            let Some((scope, _)) = id
                .split_once('/')
                .filter(|(scope, hash)| hex(scope, 16) && hex(hash, 64))
            else {
                return RootsConfigGap::new(format!("\"{id}\" is no routine id"), true);
            };
            return match units
                .iter()
                .position(|u| ids::routine_app_scope(&u.id.guid) == scope)
            {
                None => not_loaded(),
                Some(0) => absent(&units[0]),
                // The hash can't be looked up without the routine's row.
                Some(_) => RootsConfigGap::new(
                    format!(
                        "{what} is not in the code analysed here; name it by \"objectId\" and \
                         \"routineName\" to learn whether it exists"
                    ),
                    false,
                ),
            };
        }
        RootsConfigTarget::ObjectRoutine { object_id, .. } => object_id,
    };
    let parts: Vec<&str> = object_id.split('/').collect();
    let [guid, object_type, _] = parts[..] else {
        return RootsConfigGap::new(
            format!(
                "\"{object_id}\" is no object id (app id/object type/object number, or @name without a number)"
            ),
            true,
        );
    };
    let Some(unit_ix) = units
        .iter()
        .position(|u| u.id.guid.eq_ignore_ascii_case(guid))
    else {
        return not_loaded();
    };
    let unit = &units[unit_ix];
    if program_routines(target, program) > 0 {
        if unit_ix == 0 {
            // An interface's or a control add-in's: the model has no row for it.
            return RootsConfigGap::new(
                format!("{what} is only declared there and has no code, so it is no entry point"),
                false,
            );
        }
        return RootsConfigGap {
            text: format!("{what} is not in the code analysed here, so the entry has no effect"),
            severity: "info",
            ..RootsConfigGap::new(String::new(), false)
        };
    }
    let objects = &program.graph().objects;
    if object_type.eq_fold_identifier("ControlAddIn")
        && objects.iter().any(|o| names_object(target, &o.id, program))
    {
        return RootsConfigGap::new(
            format!(
                "al-sem does not read the events of a control add-in, so it can't check the name of {what}"
            ),
            false,
        );
    }
    // Symbols list no triggers and no local procedures, and neither does source made from them.
    let whole = unit.source.as_ref().is_some_and(|s| {
        !s.files.is_empty()
            && !s
                .files
                .iter()
                .any(|f| f.virtual_path.starts_with("transpiled/"))
    });
    if !whole {
        return RootsConfigGap::new(
            format!("{what} is not in the symbols of its app, which has no source here"),
            false,
        );
    }
    absent(unit)
}

/// How many routines of the whole program an `objectId` and `routineName` name.
fn program_routines(
    target: &RootsConfigTarget,
    program: &crate::program::resolve::full::ProgramContext,
) -> usize {
    let RootsConfigTarget::ObjectRoutine { routine_name, .. } = target else {
        return 0;
    };
    let name_lc = routine_name.fold_identifier();
    let routines = program.graph().routines.iter();
    routines
        .filter(|r| *r.id.name_lc == *name_lc && names_object(target, &r.id.object, program))
        .count()
}

/// Whether `target`'s object id is `object`'s.
fn names_object(
    target: &RootsConfigTarget,
    object: &crate::program::node::ObjectNodeId,
    program: &crate::program::resolve::full::ProgramContext,
) -> bool {
    use crate::engine::ids;
    use crate::program::node::ObjKey;
    let RootsConfigTarget::ObjectRoutine { object_id, .. } = target else {
        return false;
    };
    let parts: Vec<&str> = object_id.split('/').collect();
    let [guid, object_type, object_key] = parts[..] else {
        return false;
    };
    let key = || match &object.key {
        ObjKey::Id(n) => ids::object_key(Some(*n), ""),
        ObjKey::Name(name) => ids::object_key(None, name),
    };
    let units = &program.snapshot().apps;
    let unit = || units.iter().find(|u| u.id.guid.eq_ignore_ascii_case(guid));
    crate::program::body::ir_walk::ir_object_type(&object.kind)
        .is_some_and(|t| t.eq_fold_identifier(object_type))
        && key().eq_fold_identifier(object_key)
        && unit().and_then(|u| program.graph().apps.find(&u.id)) == Some(object.app)
}

/// Load + validate the `roots.config.json` bytes (al-sem `loadRootsConfig`).
/// Parse / validation failure ⇒ `Err` with the reason. Never throws / panics.
fn roots_config_from_bytes(bytes: &[u8]) -> Result<RootsConfig, String> {
    // Strip a leading UTF-8 BOM (EF BB BF) before JSON parse — mirrors the
    // `charCodeAt(0) === 0xFEFF` slice in al-sem (here on the byte form).
    let slice: &[u8] = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };
    let parsed: serde_json::Value =
        serde_json::from_slice(slice).map_err(|e| format!("not valid JSON: {e}"))?;
    validate_roots_config(&parsed)
}

// ---------------------------------------------------------------------------
// Overlay — overlay_config_roots (root-classifier-overlay.ts).
// ---------------------------------------------------------------------------

/// Resolve a config target to the matching routines (al-sem `resolveTarget`).
/// `routineId` → exact id match (0 or 1). `objectId + routineName` →
/// case-insensitive name match within the object (may be multiple).
fn resolve_target<'a>(
    target: &RootsConfigTarget,
    workspace: &'a ModelEntities,
) -> Vec<&'a ModelRoutine> {
    match target {
        RootsConfigTarget::RoutineId(rid) => workspace
            .routines
            .iter()
            .find(|r| &r.id == rid)
            .into_iter()
            .collect(),
        RootsConfigTarget::ObjectRoutine {
            object_id,
            routine_name,
        } => {
            let lc = routine_name.fold_identifier();
            workspace
                .routines
                .iter()
                .filter(|r| {
                    r.object_id.eq_fold_identifier(object_id) && r.name.fold_identifier() == lc
                })
                .collect()
        }
    }
}

/// Merge a `RootsConfig` overlay on top of the AST classification result
/// (al-sem `overlayConfigRoots`). `config` None ⇒ AST roots pass through.
///
/// Precedence discipline mirrors al-sem exactly: `ast_by_routine` is a FROZEN
/// snapshot of the AST baseline; `by_routine` is the accumulator (a `BTreeMap`
/// here for deterministic, hash-free iteration). Entries for one routine
/// add up ([`add_config_root`]); al-sem kept only the last one's kinds (ENG-1094).
/// A single infrastructure diagnostic emitted during root-classification overlay.
/// Mirrors the `Diagnostic` shape from `src/model/finding.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfraDiagnostic {
    pub severity: String,
    pub stage: String,
    pub message: String,
}

/// Add one entry's `root` to what earlier entries said of the same routine: the kinds add up, one
/// reachable or ambiguous entry is enough, and the last entry's id is kept.
fn add_config_root(
    by_routine: &mut BTreeMap<String, RootClassification>,
    root: RootClassification,
) {
    use std::collections::btree_map::Entry;
    match by_routine.entry(root.routine_id.clone()) {
        Entry::Vacant(e) => {
            e.insert(root);
        }
        Entry::Occupied(mut e) => {
            let sum = e.get_mut();
            sum.kinds = canonical_kinds(&sum.kinds.drain(..).chain(root.kinds).collect());
            sum.externally_reachable |= root.externally_reachable;
            if sum.resolution_status.as_deref() != Some("ambiguous") {
                sum.resolution_status = root.resolution_status;
            }
            sum.config_entry_id = root.config_entry_id;
        }
    }
}

fn overlay_config_roots(
    ast_roots: Vec<RootClassification>,
    config: Option<&RootsConfig>,
    workspace: &ModelEntities,
    declaring: &DeclaringObjects,
) -> (Vec<RootClassification>, Vec<InfraDiagnostic>) {
    let Some(config) = config else {
        return (ast_roots, vec![]);
    };

    let mut diagnostics: Vec<InfraDiagnostic> = Vec::new();

    // The AST baseline per id (class P: a collided id's LAST owning row's copy,
    // #160 step 11b §4.6). `by_routine` holds only the ids a config entry
    // decides; every other AST entry passes through as `classify_roots` made
    // it, so a config never changes the entries of an id it does not name.
    let ast_by_routine = classification_per_id(&ast_roots, &workspace.routines, declaring);
    let mut by_routine: BTreeMap<String, RootClassification> = BTreeMap::new();

    for entry in &config.roots {
        let mut matches = resolve_target(&entry.target, workspace);
        // Sort matches by internal id (ASCII ordinal), first wins. The rows of
        // one id are one match (#160 step 11b §4.6), never "ambiguous".
        matches.sort_by(|a, b| a.id.cmp(&b.id));
        matches.dedup_by(|a, b| a.id == b.id);

        if matches.is_empty() {
            continue;
        }
        let ambiguous = matches.len() > 1;
        let winner = matches[0];
        let existing_ast = ast_by_routine.get(winner.id.as_str()).copied();
        let cfg_kind_set: BTreeSet<String> = entry.kinds.iter().cloned().collect();
        // ENG-1109: any row of the routine may show a claimed kind (an object split by `#if` has one per arm).
        let rows = ast_roots.iter().filter(|r| r.routine_id == winner.id);
        let seen = canonical_kinds(&rows.flat_map(|r| r.kinds.iter().cloned()).collect());
        let shown = |kind: &str| {
            seen.iter().any(|k| k == kind)
                || kind == "public-procedure"
                    && winner.kind != "trigger"
                    && winner.widest_access().is_none()
        };
        let not_shown: Vec<String> = canonical_kinds(&cfg_kind_set)
            .into_iter()
            .filter(|k| !DATA_KINDS.contains(&k.as_str()) && !shown(k))
            .collect();
        if !not_shown.is_empty() {
            let seen_as = match seen.is_empty() {
                true => String::new(),
                false => format!("; al-sem sees it as {}", seen.join(", ")),
            };
            diagnostics.push(InfraDiagnostic {
                severity: "warning".to_string(),
                stage: "discover".to_string(),
                message: format!(
                    "[roots-config/kinds-mismatch] roots.config.json: entry \"{}\": the source of {}, {}, does not show {}{seen_as}",
                    entry.id,
                    target_text(&entry.target),
                    signature(winner),
                    not_shown.join(", ")
                ),
            });
        }

        let resolution_status = if ambiguous {
            "ambiguous".to_string()
        } else {
            "resolved".to_string()
        };

        match existing_ast {
            None => {
                // Config-only root: no AST signal, "user-asserted" confidence.
                let kinds = canonical_kinds(&cfg_kind_set);
                if kinds.is_empty() {
                    continue;
                }
                let externally_reachable = entry
                    .externally_reachable
                    .unwrap_or_else(|| kinds.iter().any(|k| is_externally_reachable_kind(k)));
                add_config_root(
                    &mut by_routine,
                    RootClassification {
                        routine_id: winner.id.clone(),
                        kinds,
                        externally_reachable,
                        source: "config".to_string(),
                        confidence: "user-asserted".to_string(),
                        config_entry_id: Some(entry.id.clone()),
                        resolution_status: Some(resolution_status),
                    },
                );
            }
            Some(existing) => {
                // AST + config corroboration: union kinds, upgrade to "static".
                // Union against the ORIGINAL (frozen) AST kind set.
                let ast_kind_set: BTreeSet<String> = existing.kinds.iter().cloned().collect();
                let mut unioned: BTreeSet<String> = ast_kind_set;
                unioned.extend(entry.kinds.iter().cloned());
                let kinds = canonical_kinds(&unioned);
                let externally_reachable = entry
                    .externally_reachable
                    .unwrap_or_else(|| kinds.iter().any(|k| is_externally_reachable_kind(k)));
                add_config_root(
                    &mut by_routine,
                    RootClassification {
                        routine_id: winner.id.clone(),
                        kinds,
                        externally_reachable,
                        source: "ast+config".to_string(),
                        confidence: "static".to_string(),
                        config_entry_id: Some(entry.id.clone()),
                        resolution_status: Some(resolution_status),
                    },
                );
            }
        }
    }

    let mut roots: Vec<RootClassification> = ast_roots
        .into_iter()
        .filter(|r| !by_routine.contains_key(&r.routine_id))
        .collect();
    roots.extend(by_routine.into_values());
    roots.sort_by(|a, b| a.routine_id.cmp(&b.routine_id).then_with(|| a.cmp(b)));
    (roots, diagnostics)
}

// ---------------------------------------------------------------------------
// Top-level entry — mirror src/index.ts ~lines 255-271.
// ---------------------------------------------------------------------------

/// Compute `model.rootClassifications`: classify the AST roots, validate the
/// `<workspace>/roots.config.json` bytes, then overlay the config on the AST
/// roots. `roots_config` is `None` when the config is skipped or absent
/// (⇒ AST-only). Mirrors al-sem's index.ts wiring.
///
/// Returns `(classifications, infra_diagnostics)`. Infrastructure diagnostics
/// (e.g. `kinds-mismatch` warnings) are threaded up to the caller for inclusion
/// in the JSON envelope.
pub fn compute_root_classifications(
    workspace: &ModelEntities,
    roots_config: Option<&Result<Vec<u8>, String>>,
) -> (Vec<RootClassification>, Vec<InfraDiagnostic>) {
    // One declaring-row index for the AST pass and the overlay's per-id pick.
    let declaring = DeclaringObjects::new(&workspace.objects);
    let ast_roots = classify_roots(workspace, &declaring);
    // `roots_config` is the file's bytes as `WorkspaceInputs::read` read them (#160):
    // `None` = no file (or skipped), `Some(Err)` = unreadable, which loads no
    // config, as a failed disk read did.
    let config = roots_config
        .and_then(|r| r.as_ref().ok())
        .and_then(|b| roots_config_from_bytes(b).ok());
    overlay_config_roots(ast_roots, config.as_ref(), workspace, &declaring)
}

// ---------------------------------------------------------------------------
// R4-F stable projection — the differential surface (mirrors
// scripts/r4f-root-classification-projection.ts).
//
// Field order is LOAD-BEARING (must byte-match the al-sem golden's serde order):
//   - outer: fixtureName, classificationCount, classifications
//   - inner: routineId, kinds, externallyReachable, source, confidence,
//            [configEntryId], [resolutionStatus]
// `sourceAnchor` is OMITTED. Optionals use `skip_serializing_if`. Internal
// RoutineId is projected to StableRoutineId; entries with no stable mapping are
// skipped (mirrors the projection's empty-id exclusion). Sorted by stable
// routineId ascending.
// ---------------------------------------------------------------------------

/// One stable RootClassification — all ids in stable form.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StableRootClassification {
    #[serde(rename = "routineId")]
    pub routine_id: String,
    pub kinds: Vec<String>,
    #[serde(rename = "externallyReachable")]
    pub externally_reachable: bool,
    pub source: String,
    pub confidence: String,
    #[serde(rename = "configEntryId", skip_serializing_if = "Option::is_none")]
    pub config_entry_id: Option<String>,
    #[serde(rename = "resolutionStatus", skip_serializing_if = "Option::is_none")]
    pub resolution_status: Option<String>,
}

/// The full R4-F root-classification projection for one fixture run.
#[derive(Debug, Clone, serde::Serialize)]
pub struct R4FRootClassProjection {
    #[serde(rename = "fixtureName")]
    pub fixture_name: String,
    #[serde(rename = "classificationCount")]
    pub classification_count: usize,
    pub classifications: Vec<StableRootClassification>,
}

/// Project a resolved workspace's `root_classifications` to the stable R4-F form.
/// Mirrors `projectRootClassifications`: map each internal RoutineId to its
/// StableRoutineId via the routine stable-map; drop entries with no stable id;
/// sort by stable routineId ascending.
pub fn project_r4f_root_classifications(
    resolved: &crate::program::model::workspace::Model,
    fixture_name: &str,
) -> R4FRootClassProjection {
    let map = crate::engine::l4::summary::build_routine_stable_map(&resolved.workspace.routines);

    let mut stable: Vec<StableRootClassification> = Vec::new();
    for rc in &resolved.root_classifications {
        let Some(stable_id) = map.get(&rc.routine_id) else {
            continue;
        };
        if stable_id.is_empty() {
            continue;
        }
        stable.push(StableRootClassification {
            routine_id: stable_id.clone(),
            kinds: rc.kinds.clone(),
            externally_reachable: rc.externally_reachable,
            source: rc.source.clone(),
            confidence: rc.confidence.clone(),
            config_entry_id: rc.config_entry_id.clone(),
            resolution_status: rc.resolution_status.clone(),
        });
    }

    stable.sort_by(|a, b| a.routine_id.cmp(&b.routine_id));

    R4FRootClassProjection {
        fixture_name: fixture_name.to_string(),
        classification_count: stable.len(),
        classifications: stable,
    }
}

// ---------------------------------------------------------------------------
// Tests — the acceptance matrix for the derived `page-action` root kind.
//
// Every case that exercises CLASSIFICATION runs through `classify_roots` (or
// `compute_root_classifications` for the overlay rows), NEVER through
// `is_page_action_wrapper` or `kinds_for` alone: a helper-only test leaves the
// production call site deletable while the whole suite stays green, which is
// the exact failure CLAUDE.md records five instances of.
//
// The one deliberate exception is
// `declared_kinds_minus_the_derivable_ones_are_exactly_the_overlay_only_two`,
// which runs through NEITHER -- it is a pure assertion over two constants, and
// so it also passes under the discrimination break. That is correct for what it
// guards (a newly declared kind nobody emits) and is why
// `ast_pass_emits_exactly_the_derivable_kinds` exists to cover the other
// direction. The two are complementary; neither alone covers both. Every precondition is hand-stated by ASSIGNMENT — no production
// code is asked to produce a shape for the test.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::attributes::AttributeInfo;
    use crate::program::body::features::PAnchor;
    use crate::program::model::workspace::{RoutineAccess, RoutineVariables};

    /// The kinds the AST pass derives. A8 asserts the union of `classify_roots`
    /// over the witness workspace EQUALS this; A9 asserts `ROOT_KIND_VALUES` minus
    /// this is exactly the two overlay-only kinds.
    const DERIVABLE_KINDS: [&str; 14] = [
        "trigger-table",
        "trigger-page",
        "page-action",
        "report-trigger",
        "event-subscriber",
        "install-codeunit",
        "upgrade-codeunit",
        "api-page",
        "public-procedure",
        "test-procedure",
        "onrun-codeunit",
        "api-query",
        "query-trigger",
        "xmlport-trigger",
    ];

    // -- hand-state constructors -------------------------------------------
    //
    // Every field these default is one the test does NOT depend on. Each test
    // below states its OWN discriminating field explicitly at the call site.

    fn object(id: &str, object_type: &str) -> ModelObject {
        ModelObject {
            id: id.to_string(),
            app_guid: "app".to_string(),
            object_type: object_type.to_string(),
            object_number: 50100,
            object_key: "50100".to_string(),
            name: "Obj".to_string(),
            source_table_name: None,
            extends_target_name: None,
            namespace: Default::default(),
            implements_interfaces: None,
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

    fn anchor(syntax_kind: &str) -> PAnchor {
        PAnchor {
            source_unit_id: "ws:test.al".into(),
            start_line: 0,
            start_column: 0,
            end_line: 0,
            end_column: 0,
            syntax_kind: syntax_kind.into(),
        }
    }

    fn routine(id: &str, object_id: &str, kind: &str) -> ModelRoutine {
        ModelRoutine {
            id: id.to_string(),
            stable_routine_id: format!("stable::{id}"),
            object_id: object_id.to_string(),
            // NOTE: `ModelRoutine` carries its own `object_type`, which `kinds_for`
            // does NOT read — it branches on the OWNING `ModelObject`'s field. See
            // `page_extension_action_trigger_is_page_action` (A3).
            object_type: "Page".to_string(),
            name: "R".to_string(),
            kind: kind.to_string(),
            attributes_parsed: Vec::new(),
            app_guid: "app".to_string(),
            object_number: 50100,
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
            source_anchor: anchor("trigger_declaration"),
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

    fn workspace(objects: Vec<ModelObject>, routines: Vec<ModelRoutine>) -> ModelEntities {
        ModelEntities {
            objects,
            tables: Vec::new(),
            routines,
        }
    }

    /// One `Page`-owned trigger whose enclosing member wrapper kind is stated
    /// literally, run through `classify_roots`. Returns its `kinds`.
    fn page_trigger_kinds(wrapper: Option<&str>) -> Vec<String> {
        let obj = object("app/Page/50100", "Page");
        let mut r = routine("r1", "app/Page/50100", "trigger");
        r.enclosing_member_range = wrapper.map(anchor);
        let ws = workspace(vec![obj], vec![r]);

        let roots = classify_roots(&ws, &DeclaringObjects::new(&ws.objects));
        assert_eq!(roots.len(), 1, "the witness routine must be classified");
        roots[0].kinds.clone()
    }

    // -- A1 -----------------------------------------------------------------

    #[test]
    fn action_trigger_is_page_action() {
        assert_eq!(
            page_trigger_kinds(Some("action_declaration")),
            vec!["trigger-page".to_string(), "page-action".to_string()],
            "an action's trigger keeps trigger-page AND gains page-action, in \
             ROOT_KIND_VALUES declaration order"
        );
    }

    // -- A2 -----------------------------------------------------------------

    #[test]
    fn systemaction_trigger_is_page_action() {
        // Real AL: Microsoft's PromptDialog page documents `OnAction()` under
        // `systemaction(Generate)`.
        assert_eq!(
            page_trigger_kinds(Some("systemaction_declaration")),
            vec!["trigger-page".to_string(), "page-action".to_string()]
        );
    }

    #[test]
    fn fileuploadaction_trigger_is_page_action() {
        // Real AL: documented trigger `OnAction(Files: List of [FileUpload])`.
        assert_eq!(
            page_trigger_kinds(Some("fileuploadaction_declaration")),
            vec!["trigger-page".to_string(), "page-action".to_string()]
        );
    }

    #[test]
    fn customaction_wrapper_is_matched_parser_shape_contract_only() {
        // DEFENSIVE match, and this test is a PARSER-SHAPE CONTRACT — it is NOT a
        // real-AL witness and claims NO coverage. Microsoft documents customaction
        // as a client-invoked Power Automate flow (`CustomActionType = Flow`,
        // `FlowId`), a shape with no AL routine to classify. It is matched only
        // because a false negative on a real form would cost more than dead code.
        assert_eq!(
            page_trigger_kinds(Some("customaction_declaration")),
            vec!["trigger-page".to_string(), "page-action".to_string()]
        );
    }

    #[test]
    fn action_modification_trigger_is_page_action() {
        // Issue #41: a pageextension's `actions { modify(X) { trigger
        // OnAfterAction() } }`. The wrapper is `modify_action_modification`,
        // which carries `target` and no `name`; the lowerer captures it as an
        // enclosing member (see `lower/mod.rs`'s
        // `modify_action_modification_target_becomes_enclosing_member`, whose
        // `origin.kind_text()` assert is the executable join to this literal).
        assert_eq!(
            page_trigger_kinds(Some("modify_action_modification")),
            vec!["trigger-page".to_string(), "page-action".to_string()]
        );
    }

    // -- A3 -----------------------------------------------------------------

    #[test]
    fn page_extension_action_trigger_is_page_action() {
        // The discriminating field is the OWNING OBJECT's `object_type`:
        // `classify_roots` looks the object up and `kinds_for` branches on the
        // OBJECT's type. The routine's own similarly-named `object_type` is set
        // to "Report" ON PURPOSE, and the choice is load-bearing: `"Page" |
        // "PageExtension"` is ONE match arm, so a routine field of "Page" would
        // take the SAME branch and the test would pass whichever field were read.
        // "Report" takes a DIFFERENT arm, so a `kinds_for` that read
        // `routine.object_type` would yield `["report-trigger"]` and fail here.
        //
        // An earlier revision used "Page" and asserted it had stayed "Page",
        // which proved nothing at all (astra, final panel, finding 5).
        let mut obj = object("app/PageExtension/50101", "Page");
        obj.object_type = "PageExtension".to_string();

        let mut r = routine("r1", "app/PageExtension/50101", "trigger");
        r.object_type = "Report".to_string();
        r.enclosing_member_range = Some(anchor("action_declaration"));

        let ws = workspace(vec![obj], vec![r]);
        let roots = classify_roots(&ws, &DeclaringObjects::new(&ws.objects));
        assert_eq!(roots.len(), 1);
        assert_eq!(
            roots[0].kinds,
            vec!["trigger-page".to_string(), "page-action".to_string()]
        );
    }

    // -- A4 -----------------------------------------------------------------

    #[test]
    fn object_level_page_trigger_is_not_page_action() {
        // An object-level trigger (e.g. `OnOpenPage`) has no enclosing member.
        assert_eq!(page_trigger_kinds(None), vec!["trigger-page".to_string()]);
    }

    #[test]
    fn page_field_trigger_is_not_page_action() {
        assert_eq!(
            page_trigger_kinds(Some("page_field")),
            vec!["trigger-page".to_string()]
        );
    }

    #[test]
    fn separator_action_trigger_is_not_page_action() {
        // A REACHABLE exclusion: a visual separator is not invokable, and
        // `separator(Name)` does produce this enclosing-member anchor (the
        // grammar's `name` field on `separator_action` is optional, not absent).
        assert_eq!(
            page_trigger_kinds(Some("separator_action")),
            vec!["trigger-page".to_string()]
        );
    }

    // -- A5 -----------------------------------------------------------------

    #[test]
    fn non_trigger_routine_with_action_anchor_is_not_page_action() {
        // The `routine.kind == "trigger"` gate still holds: a procedure that
        // happens to carry an action-shaped anchor gets neither trigger-page nor
        // page-action. Its access is left public so it IS still
        // classified (as public-procedure) — otherwise the absence assertion
        // below would be vacuous.
        let obj = object("app/Page/50100", "Page");
        let mut r = routine("r1", "app/Page/50100", "procedure");
        r.enclosing_member_range = Some(anchor("action_declaration"));
        let ws = workspace(vec![obj], vec![r]);

        let roots = classify_roots(&ws, &DeclaringObjects::new(&ws.objects));
        assert_eq!(roots.len(), 1, "the procedure must still be classified");
        assert_eq!(roots[0].kinds, vec!["public-procedure".to_string()]);
        assert!(
            !roots[0].kinds.iter().any(|k| k == "page-action"),
            "a non-trigger routine must never gain page-action"
        );
    }

    // -- A6 -----------------------------------------------------------------

    #[test]
    fn actionref_trigger_is_not_page_action() {
        // This pins INTENT, not a reachable path. `actionref_declaration` carries
        // `promoted_name` / `action_name` and no `name` field, so the lowerer's
        // name gate never captures it as an enclosing member — the anchor below
        // cannot actually arise from real source. Read it as a contract on the
        // exclusion list, never as end-to-end coverage.
        assert_eq!(
            page_trigger_kinds(Some("actionref_declaration")),
            vec!["trigger-page".to_string()]
        );
    }

    // -- A8 -----------------------------------------------------------------

    /// Witnesses covering all derivable kinds, INCLUDING a real action
    /// trigger. Note what that witness does and does not buy, since an earlier
    /// version of this comment overstated it: because `DERIVABLE_KINDS` now
    /// LISTS `page-action`, omitting the action witness makes A8 fail
    /// immediately, not silently pass after a deletion. The witness is required
    /// for A8 to pass at all; it is not what makes the deletion detectable.
    fn derivable_kind_witness_workspace() -> ModelEntities {
        let mut objects = Vec::new();
        let mut routines = Vec::new();

        // trigger-table
        objects.push(object("app/Table/1", "Table"));
        routines.push(routine("r01", "app/Table/1", "trigger"));

        // trigger-page (object-level) and page-action (action member trigger)
        objects.push(object("app/Page/2", "Page"));
        routines.push(routine("r02", "app/Page/2", "trigger"));
        let mut action_trigger = routine("r03", "app/Page/2", "trigger");
        action_trigger.enclosing_member_range = Some(anchor("action_declaration"));
        routines.push(action_trigger);

        // report-trigger
        objects.push(object("app/Report/3", "Report"));
        routines.push(routine("r04", "app/Report/3", "trigger"));

        // event-subscriber
        objects.push(object("app/Codeunit/4", "Codeunit"));
        routines.push(routine("r05", "app/Codeunit/4", "event-subscriber"));

        // install-codeunit
        let mut install = object("app/Codeunit/5", "Codeunit");
        install.object_subtype = Some("Install".to_string());
        objects.push(install);
        let mut install_trigger = routine("r06", "app/Codeunit/5", "trigger");
        install_trigger.name = "OnInstallAppPerCompany".to_string();
        routines.push(install_trigger);

        // upgrade-codeunit
        let mut upgrade = object("app/Codeunit/6", "Codeunit");
        upgrade.object_subtype = Some("Upgrade".to_string());
        objects.push(upgrade);
        let mut upgrade_trigger = routine("r07", "app/Codeunit/6", "trigger");
        upgrade_trigger.name = "OnUpgradePerDatabase".to_string();
        routines.push(upgrade_trigger);

        // api-page
        let mut api = object("app/Page/7", "Page");
        api.page_type = Some("API".to_string());
        objects.push(api);
        routines.push(routine("r08", "app/Page/7", "procedure"));

        // public-procedure
        objects.push(object("app/Codeunit/8", "Codeunit"));
        routines.push(routine("r09", "app/Codeunit/8", "procedure"));

        // test-procedure
        let mut test_proc = routine("r10", "app/Codeunit/8", "procedure");
        test_proc.attributes_parsed = vec![AttributeInfo {
            name: "Test".to_string(),
            args: Vec::new(),
            raw: "[Test]".to_string(),
            conditional: false,
            another_declaration_lacks: false,
        }];
        routines.push(test_proc);

        // onrun-codeunit
        objects.push(object("app/Codeunit/9", "Codeunit"));
        let mut onrun = routine("r11", "app/Codeunit/9", "trigger");
        onrun.name = "OnRun".to_string();
        routines.push(onrun);

        // api-query and query-trigger; xmlport-trigger
        let mut api_query = object("app/Query/10", "Query");
        api_query.page_type = Some("API".to_string());
        objects.push(api_query);
        routines.push(routine("r12", "app/Query/10", "trigger"));
        objects.push(object("app/XMLport/11", "XMLport"));
        routines.push(routine("r13", "app/XMLport/11", "trigger"));

        workspace(objects, routines)
    }

    /// ENG-348: only an API query is an `api-query`; a report extension's trigger is a report's.
    #[test]
    fn query_xmlport_and_report_extension_triggers_have_a_kind() {
        let kinds = |object_type, query_type| {
            root_kinds_of_mask(root_kind_mask(&RootShape {
                routine_kind: "trigger",
                routine_name: "OnBeforeOpen",
                object_type,
                member_wrapper: None,
                object_subtype: None,
                page_type: query_type,
                test_attribute: false,
                default_access: true,
            }))
            .collect::<Vec<_>>()
        };
        assert_eq!(kinds("Query", Some("api")), ["api-query", "query-trigger"]);
        assert_eq!(kinds("Query", Some("Normal")), ["query-trigger"]);
        assert_eq!(kinds("Query", None), ["query-trigger"]);
        assert_eq!(kinds("XMLport", None), ["xmlport-trigger"]);
        assert_eq!(kinds("ReportExtension", None), ["report-trigger"]);
    }

    #[test]
    fn ast_pass_emits_exactly_the_derivable_kinds() {
        let ws = derivable_kind_witness_workspace();
        // UNFILTERED union — every kind any witness produces, nothing dropped.
        let emitted: BTreeSet<String> = classify_roots(&ws, &DeclaringObjects::new(&ws.objects))
            .iter()
            .flat_map(|rc| rc.kinds.iter().cloned())
            .collect();
        let expected: BTreeSet<String> = DERIVABLE_KINDS.iter().map(|k| (*k).to_string()).collect();
        assert_eq!(
            emitted, expected,
            "the AST pass must emit exactly the derivable kinds"
        );
    }

    // -- A9 -----------------------------------------------------------------

    #[test]
    fn declared_kinds_minus_the_derivable_ones_are_exactly_the_overlay_only_two() {
        // Asserted, not merely documented: without this one more declared-but-
        // unemitted kind would leave A8 green.
        let unemitted: Vec<&str> = ROOT_KIND_VALUES
            .iter()
            .copied()
            .filter(|k| !DERIVABLE_KINDS.contains(k))
            .collect();
        assert_eq!(
            unemitted,
            vec!["web-service-exposed", "job-queue-entrypoint"]
        );
    }

    // -- A10: the onrun-codeunit predicate, one row per conjunct ------------
    //
    // A8's witness union proves the kind IS emitted, but it cannot pin WHICH of
    // the three conjuncts earns it: in that workspace `r11` is the only
    // Codeunit-owned trigger AND the only routine named OnRun, so deleting any
    // single conjunct still leaves exactly `r11` qualifying and A8 green. These
    // rows state each precondition literally by ASSIGNMENT and run through
    // `classify_roots`, so each conjunct has its own failing witness. The
    // CHANGELOG and the predicate's own comment ADVERTISE the second row's
    // guard; before A10 it was asserted nowhere.

    /// One object of `object_type`, one routine of `kind` named `name`, run
    /// through `classify_roots`. Returns its `kinds` (empty when unclassified).
    fn codeunit_row(object_type: &str, kind: &str, name: &str) -> Vec<String> {
        let obj = object("app/Codeunit/50100", object_type);
        let mut r = routine("r1", "app/Codeunit/50100", kind);
        r.name = name.to_string();
        let ws = workspace(vec![obj], vec![r]);
        match classify_roots(&ws, &DeclaringObjects::new(&ws.objects)).first() {
            Some(rc) => rc.kinds.clone(),
            None => Vec::new(),
        }
    }

    #[test]
    fn codeunit_onrun_trigger_is_onrun_codeunit() {
        assert_eq!(
            codeunit_row("Codeunit", "trigger", "OnRun"),
            vec!["onrun-codeunit".to_string()]
        );
        // Case-insensitively, per `eq_ignore_ascii_case`.
        assert_eq!(
            codeunit_row("Codeunit", "trigger", "ONRUN"),
            vec!["onrun-codeunit".to_string()]
        );
    }

    #[test]
    fn codeunit_procedure_named_onrun_is_only_public_procedure() {
        // The guard the CHANGELOG advertises: the predicate keys on
        // `kind == "trigger"`, never the name, so a default-access procedure that
        // happens to be called OnRun must NOT gain the trigger-derived kind.
        assert_eq!(
            codeunit_row("Codeunit", "procedure", "OnRun"),
            vec!["public-procedure".to_string()]
        );
    }

    #[test]
    fn codeunit_trigger_not_named_onrun_is_unclassified() {
        // Pins the name conjunct. A Codeunit has no object-level trigger other
        // than OnRun in real AL, so this is a contract on the predicate, not a
        // reachable shape -- stated literally for exactly that reason.
        assert_eq!(
            codeunit_row("Codeunit", "trigger", "OnSomethingElse"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn non_codeunit_trigger_named_onrun_is_not_onrun_codeunit() {
        // Pins the object_type conjunct. A Table trigger named OnRun keeps its
        // own kind and must not acquire the codeunit one.
        assert_eq!(
            codeunit_row("Table", "trigger", "OnRun"),
            vec!["trigger-table".to_string()]
        );
    }

    #[test]
    fn install_codeunit_onrun_is_only_an_onrun_root() {
        // The subtype rule marks the install triggers only, so an Install
        // codeunit's OnRun is an `onrun-codeunit` root and nothing more.
        let mut obj = object("app/Codeunit/50100", "Codeunit");
        obj.object_subtype = Some("Install".to_string());
        let mut r = routine("r1", "app/Codeunit/50100", "trigger");
        r.name = "OnRun".to_string();
        let ws = workspace(vec![obj], vec![r]);
        let roots = classify_roots(&ws, &DeclaringObjects::new(&ws.objects));
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].kinds, vec!["onrun-codeunit".to_string()]);
    }

    /// The c02 fact-check: every routine of an Upgrade (or Install) codeunit
    /// used to be an entry, so a `local procedure` helper was reported as an
    /// "upgrade-codeunit entry". Only the triggers the platform runs are
    /// (case-insensitive); a helper procedure, local or public, and a trigger
    /// of another name are not install/upgrade entries.
    #[test]
    fn only_platform_install_and_upgrade_triggers_are_entries() {
        let mut up = object("app/Codeunit/1", "Codeunit");
        up.object_subtype = Some("Upgrade".to_string());
        let mut inst = object("app/Codeunit/2", "Codeunit");
        inst.object_subtype = Some("install".to_string());
        let named = |id: &str, obj: &str, kind: &str, name: &str, access: Option<&str>| {
            let mut r = routine(id, obj, kind);
            r.name = name.to_string();
            r.access = RoutineAccess::new(access);
            r
        };
        let ws = workspace(
            vec![up, inst],
            vec![
                named(
                    "u1",
                    "app/Codeunit/1",
                    "trigger",
                    "onupgradepercompany",
                    None,
                ),
                named(
                    "u2",
                    "app/Codeunit/1",
                    "trigger",
                    "OnValidateUpgradePerDatabase",
                    None,
                ),
                named(
                    "u3",
                    "app/Codeunit/1",
                    "procedure",
                    "UpgradeHelper",
                    Some("local"),
                ),
                named("u4", "app/Codeunit/1", "procedure", "PublicHelper", None),
                named(
                    "i1",
                    "app/Codeunit/2",
                    "trigger",
                    "OnInstallAppPerDatabase",
                    None,
                ),
                named(
                    "i2",
                    "app/Codeunit/2",
                    "procedure",
                    "InstallHelper",
                    Some("local"),
                ),
            ],
        );
        let roots = classify_roots(&ws, &DeclaringObjects::new(&ws.objects));
        let by_id: BTreeMap<&str, &[String]> = roots
            .iter()
            .map(|rc| (rc.routine_id.as_str(), rc.kinds.as_slice()))
            .collect();
        assert_eq!(by_id["u1"], ["upgrade-codeunit"]);
        assert_eq!(by_id["u2"], ["upgrade-codeunit"]);
        assert_eq!(by_id["i1"], ["install-codeunit"]);
        assert!(
            !by_id.contains_key("u3"),
            "a local helper is no entry: {by_id:?}"
        );
        assert!(
            !by_id.contains_key("i2"),
            "a local helper is no entry: {by_id:?}"
        );
        assert_eq!(by_id["u4"], ["public-procedure"]);
    }

    // -- A11 ----------------------------------------------------------------

    /// One `Page` with a single action trigger (AST kinds: `["trigger-page",
    /// "page-action"]`), plus a `roots.config.json` on disk asserting `kinds` for
    /// that routine. Runs the REAL production entry point
    /// `compute_root_classifications`, so the config loader and the overlay are
    /// both in the loop, not just the overlay. Returns `(kinds, diagnostics)`.
    fn overlay_row(config_kinds: &str) -> (Vec<String>, Vec<InfraDiagnostic>) {
        let obj = object("app/Page/50100", "Page");
        let mut r = routine("r1", "app/Page/50100", "trigger");
        r.enclosing_member_range = Some(anchor("action_declaration"));
        let ws = workspace(vec![obj], vec![r]);

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("roots.config.json"),
            format!(
                r#"{{"version":1,"roots":[{{"id":"E1","target":{{"routineId":"r1"}},"kinds":{config_kinds}}}]}}"#
            ),
        )
        .expect("write roots.config.json");

        let bytes = std::fs::read(dir.path().join("roots.config.json")).map_err(|e| e.to_string());
        let (roots, diags) = compute_root_classifications(&ws, Some(&bytes));
        assert_eq!(roots.len(), 1, "one routine in, one classification out");
        assert_eq!(
            roots[0].source, "ast+config",
            "the config entry must have matched the AST root"
        );
        (roots[0].kinds.clone(), diags)
    }

    /// ENG-1094: entries for one routine add up, in either order. `r1` has no kind from the source,
    /// `r2` (an action's trigger) has two.
    #[test]
    fn two_config_entries_for_one_routine_add_up() {
        let mut obj = object("app/Page/50100", "Page");
        obj.page_type = Some("Card".to_string());
        let mut plain = routine("r1", "app/Page/50100", "procedure");
        plain.access = RoutineAccess::new(Some("local"));
        let mut action = routine("r2", "app/Page/50100", "trigger");
        action.enclosing_member_range = Some(anchor("action_declaration"));
        let ws = workspace(vec![obj], vec![plain, action]);
        let own = |id: &str| -> Vec<String> {
            let roots = classify_roots(&ws, &DeclaringObjects::new(&ws.objects));
            let of_id = roots.into_iter().find(|r| r.routine_id == id);
            of_id.map(|r| r.kinds).unwrap_or_default()
        };
        assert!(own("r1").is_empty(), "precondition");
        assert!(!own("r2").is_empty(), "precondition");
        for id in ["r1", "r2"] {
            let web = format!(
                r#"{{"id":"web","target":{{"routineId":"{id}"}},"kinds":["web-service-exposed"]}}"#
            );
            // `false` said here must not undo the web service's.
            let job = format!(
                r#"{{"id":"job","target":{{"routineId":"{id}"}},"kinds":["job-queue-entrypoint"],"externallyReachable":false}}"#
            );
            let row = |entries: &str| {
                let config = format!(r#"{{"version":1,"roots":[{entries}]}}"#);
                let (roots, _) = compute_root_classifications(&ws, Some(&Ok(config.into_bytes())));
                roots.into_iter().find(|r| r.routine_id == id).unwrap()
            };
            assert!(
                !row(&job).externally_reachable,
                "{id}: alone, `false` counts"
            );
            let mut want: BTreeSet<String> = own(id).into_iter().collect();
            want.extend(["web-service-exposed", "job-queue-entrypoint"].map(String::from));
            for entries in [format!("{web},{job}"), format!("{job},{web}")] {
                let got = row(&entries);
                assert_eq!(got.kinds, canonical_kinds(&want), "{id}: {entries}");
                assert!(got.externally_reachable, "{id}: {entries}");
            }
        }
    }

    /// ENG-1109: the file is asked only for what the source should show and doesn't. What the source
    /// shows beyond the file is no disagreement, and the kinds add up either way.
    #[test]
    fn only_a_kind_the_source_should_show_warns() {
        let rows = [
            (r#"["page-action"]"#, ""),
            (r#"["trigger-page"]"#, ""),
            (r#"["trigger-page","page-action"]"#, ""),
            (r#"["web-service-exposed","job-queue-entrypoint"]"#, ""),
            (r#"["event-subscriber"]"#, "event-subscriber"),
            (
                r#"["job-queue-entrypoint","test-procedure","public-procedure"]"#,
                "public-procedure, test-procedure",
            ),
        ];
        for (config_kinds, not_shown) in rows {
            let (kinds, diags) = overlay_row(config_kinds);
            assert!(
                kinds.contains(&"trigger-page".to_string()),
                "{config_kinds}"
            );
            assert!(kinds.contains(&"page-action".to_string()), "{config_kinds}");
            let got: Vec<&str> = diags.iter().map(|d| d.message.as_str()).collect();
            let want = format!(
                "[roots-config/kinds-mismatch] roots.config.json: entry \"E1\": the source of r1, R(), does not show {not_shown}; al-sem sees it as trigger-page, page-action"
            );
            let want: Vec<&str> = if not_shown.is_empty() {
                vec![]
            } else {
                vec![&want]
            };
            assert_eq!(got, want, "{config_kinds}");
        }
    }

    /// ENG-1109: also for a routine the source gives no kind; and a `[Test]` procedure is public, though
    /// its only kind is `test-procedure`.
    #[test]
    fn a_kind_is_checked_without_a_kind_from_the_source() {
        let mut local = routine("r1", "app/Codeunit/50100", "procedure");
        local.access = RoutineAccess::new(Some("local"));
        let mut test = routine("r2", "app/Codeunit/50100", "procedure");
        test.attributes_parsed = vec![AttributeInfo {
            name: "Test".to_string(),
            args: Vec::new(),
            raw: "[Test]".to_string(),
            conditional: false,
            another_declaration_lacks: false,
        }];
        let publisher = routine("r3", "app/Codeunit/50100", "event-publisher");
        let ws = workspace(
            vec![object("app/Codeunit/50100", "Codeunit")],
            vec![local, test, publisher],
        );
        let warns = |id: &str, kind: &str| {
            let config = format!(
                r#"{{"version":1,"roots":[{{"id":"E1","target":{{"routineId":"{id}"}},"kinds":["{kind}"]}}]}}"#
            );
            let (_, diags) = compute_root_classifications(&ws, Some(&Ok(config.into_bytes())));
            !diags.is_empty()
        };
        assert!(warns("r1", "event-subscriber"));
        assert!(warns("r1", "public-procedure"));
        assert!(!warns("r1", "job-queue-entrypoint"));
        assert!(!warns("r2", "public-procedure"));
        assert!(!warns("r3", "public-procedure"));
        assert!(!warns("r2", "test-procedure"));
    }

    /// An anchor in `ws:split.al` covering lines `from..=to`.
    fn span(from: u32, to: u32) -> PAnchor {
        PAnchor {
            source_unit_id: "ws:split.al".into(),
            start_line: from,
            start_column: 0,
            end_line: to,
            end_column: 0,
            syntax_kind: "".into(),
        }
    }

    /// `trigger <name>()` with one signature, at lines `from..=from + 2`: an
    /// install or upgrade trigger, the routines a `Subtype` makes a root.
    fn shared_local(id: &str, object_id: &str, from: u32, name: &str) -> ModelRoutine {
        let mut r = routine(id, object_id, "trigger");
        r.name = name.to_string();
        r.source_anchor = span(from, from + 2);
        r
    }

    /// R13a (#279): an `#if`-split codeunit, one arm `Subtype = Install`, the
    /// other normal, each declaring `trigger OnInstallAppPerCompany()` with ONE signature, so
    /// both rows share one routine id BY ASSIGNMENT. Each row classifies against
    /// its own arm: only the Install arm's row is a root. Run in both arm
    /// orders, so the Install row is the LAST row once and a non-root row is
    /// last the other time; `classification_per_id` then gives the last OWNING
    /// row's copy (class P). A last-row lookup fails the Install-first order, a
    /// first-row lookup the Install-second order.
    #[test]
    fn split_arms_classify_against_their_own_row() {
        let id = "app/Codeunit/50100";
        for install_first in [true, false] {
            let mut install = object(id, "Codeunit");
            install.object_subtype = Some("Install".to_string());
            let normal = object(id, "Codeunit");
            let (mut a, mut b) = if install_first {
                (install, normal)
            } else {
                (normal, install)
            };
            a.source_anchor = Some(span(0, 10));
            b.source_anchor = Some(span(11, 20));
            let ws = workspace(
                vec![a, b],
                vec![
                    shared_local("shared", id, 2, "OnInstallAppPerCompany"),
                    shared_local("shared", id, 12, "OnInstallAppPerCompany"),
                ],
            );
            let roots = classify_roots(&ws, &DeclaringObjects::new(&ws.objects));
            let kinds: Vec<&[String]> = roots.iter().map(|rc| rc.kinds.as_slice()).collect();
            assert_eq!(
                kinds,
                [["install-codeunit".to_string()].as_slice()],
                "install_first={install_first}"
            );
            let per_id =
                classification_per_id(&roots, &ws.routines, &DeclaringObjects::new(&ws.objects));
            assert_eq!(per_id["shared"].kinds, ["install-codeunit"]);
        }
    }

    /// R13b (#279): three anchored rows share one routine id, in the order
    /// Upgrade, Install, normal, each declaring a trigger by assignment
    /// (`OnUpgradePerCompany` in the Upgrade arm, `OnInstallAppPerCompany` in
    /// the others).
    /// `classify_roots` keeps two different copies (Upgrade, Install).
    /// `classification_per_id` must return the copy of the LAST classified row,
    /// Install: it walks the rows and each reads its OWN arm.
    ///
    /// Without the per-row walk the id keeps the copy the first loop left,
    /// which is `upgrade-codeunit` (the greater by value); asserted here so the
    /// first break below cannot pass unnoticed if the kind names ever sort the
    /// other way.
    ///
    /// Breaks: (1) the per-id lookup back to the last-object map -> every row
    /// sees the normal row, no copy is re-picked, Upgrade survives; (2) a
    /// first-row pick -> every row sees the Upgrade row, Upgrade wins. Both
    /// fail the last assert.
    #[test]
    fn per_id_classification_is_the_last_classified_rows() {
        let id = "app/Codeunit/50100";
        let mut upgrade = object(id, "Codeunit");
        upgrade.object_subtype = Some("Upgrade".to_string());
        upgrade.source_anchor = Some(span(0, 10));
        let mut install = object(id, "Codeunit");
        install.object_subtype = Some("Install".to_string());
        install.source_anchor = Some(span(11, 20));
        let mut normal = object(id, "Codeunit");
        normal.source_anchor = Some(span(21, 30));
        let ws = workspace(
            vec![upgrade, install, normal],
            vec![
                shared_local("shared", id, 2, "OnUpgradePerCompany"),
                shared_local("shared", id, 12, "OnInstallAppPerCompany"),
                shared_local("shared", id, 22, "OnInstallAppPerCompany"),
            ],
        );
        let declaring = DeclaringObjects::new(&ws.objects);
        let roots = classify_roots(&ws, &declaring);
        let kinds: Vec<&[String]> = roots.iter().map(|rc| rc.kinds.as_slice()).collect();
        assert_eq!(
            kinds,
            [
                ["install-codeunit".to_string()].as_slice(),
                ["upgrade-codeunit".to_string()].as_slice()
            ],
            "precondition: two copies for one id"
        );
        let first_loop = classification_per_id(&roots, &[], &declaring);
        assert_eq!(
            first_loop["shared"].kinds,
            ["upgrade-codeunit"],
            "precondition: the first loop alone keeps Upgrade"
        );
        let per_id = classification_per_id(&roots, &ws.routines, &declaring);
        assert_eq!(per_id["shared"].kinds, ["install-codeunit"]);
        // ENG-1109: a kind either arm shows is no mismatch.
        for (kind, warns) in [
            ("upgrade-codeunit", 0),
            ("install-codeunit", 0),
            ("api-page", 1),
        ] {
            let config = format!(
                r#"{{"version":1,"roots":[{{"id":"E1","target":{{"routineId":"shared"}},"kinds":["{kind}"]}}]}}"#
            );
            let (_, diags) = compute_root_classifications(&ws, Some(&Ok(config.into_bytes())));
            assert_eq!(diags.len(), warns, "{kind}: {diags:?}");
        }
    }
}
