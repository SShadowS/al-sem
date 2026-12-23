//! Baseline file load / apply / update — first a port of al-sem `src/cli/baseline.ts`;
//! since TLS-106 a file that an update merges into instead of replacing.
//!
//! Schema 3 (ENG-154; `--update-baseline` writes it):
//! `{ schemaVersion: "3", fingerprintScheme: "al-sem/v2", generatedAt, universe,
//! primaryApp, bodiedApps: string[], loadedApps: string[], fingerprints: string[],
//! entries: [{ fingerprint, detector, scope, severity?, operations? }] }`, every field but
//! the last two required.
//!   - `fingerprintScheme` names the scheme of every fingerprint in the file
//!     ([`FINGERPRINT_SCHEME`](crate::engine::l5::fingerprint::FINGERPRINT_SCHEME)); a
//!     file of another scheme is refused, never silently matched.
//!   - `fingerprints` is what suppression reads ([`load_baseline`]). Every fingerprint
//!     has at least one entry and every entry's fingerprint is listed; a file that
//!     breaks either is refused as inconsistent.
//!   - `entries` says which detector produced each fingerprint and whether it was in
//!     the primary scope or a dependency's, so an update can tell "fixed" from "not
//!     looked at" ([`update_baseline`], the rule of TLS-106 §3). Two optional fields say
//!     what was accepted (ENG-1024, ENG-963): `severity`, the detector's own, before
//!     `cap_severity`, so a detector that leaves the cap brings nothing back; and
//!     `operations`, for a d1 finding, `{ fingerprint: severity }` of each operation its loop
//!     reaches. A known finding with more than that is shown again ([`Accepted::check`]). An entry
//!     without a field is not compared by it.
//!   - `universe` (`cross-app` / `single-app`) and `primaryApp` bind the file to the
//!     runs that may update it; an empty `primaryApp` is not stamped yet.
//!   - `bodiedApps` lists the dependency apps (lowercase guids) the file's runs had
//!     WITH source. A run that lacks the body of one of them (now symbol-only, or not
//!     found) may have lost findings through it: it prunes nothing (its inputs are
//!     not whole). A dependency that is new, or was never bodied, is accepted. The
//!     list only grows (the union of the file's and the run's), so a lost body keeps
//!     blocking until it returns or the file is rebuilt.
//!   - `loadedApps` lists the dependency apps the file's runs found in any form
//!     (with source or symbol-only). A run that cannot find one of them at all lost
//!     what its symbols gave (a version, an obsolete tag): it prunes nothing either.
//!     It grows and reads like `bodiedApps`. A new symbol-only dependency is
//!     accepted.
//!
//! Versions: only schema 3 of this scheme is read. Schema 1 (`"1"`, the number `1` or a
//! missing `schemaVersion`) and schema 2 (`"2"`, TLS-106) hold fingerprints of the scheme
//! before `al-sem/v2`: refused, by a plain read AND an update, with the exact steps to
//! re-mint the file. Any other value is a schema this alsem does not know, refused too
//! (fail closed: a later schema may give `fingerprints` another meaning; an alsem from
//! before ENG-154 refuses schema 3 the same way).
//!
//! Plain reads ([`load_baseline`]) validate exactly as an update does, before the
//! analysis ([`check_read_file`]): a missing file is an empty set; anything an update
//! refuses is an error (exit 2).
//!
//! Byte-stability: `generatedAt` is pinned to the Unix epoch, lists are sorted
//! (byte order) and deduped, and the text mirrors `JSON.stringify(file, null, 2) +
//! "\n"`: 2-space indent, `": "` after keys, a trailing newline.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::engine::gate::filter::sev_rank;
use crate::program::inputs::FileInput;

/// The pinned `generatedAt` value — `new Date(0).toISOString()`.
pub const EPOCH_GENERATED_AT: &str = "1970-01-01T00:00:00.000Z";

/// Load a baseline file into a set of fingerprints.
///
/// - **Missing file** (`io::ErrorKind::NotFound`): returns `Ok(empty set)` — mirrors
///   al-sem's `if (!existsSync(path)) return new Set()` (no error, graceful empty).
/// - **Malformed JSON** or **non-array `fingerprints` field**: returns `Err(message)` —
///   mirrors al-sem's bare `JSON.parse(readFileSync(...))` + `new Set(parsed.fingerprints)`
///   which throw a `SyntaxError` / `TypeError` propagated to the CLI catch block as
///   `EXIT.ANALYSIS_FAILURE` (exit 2) with `al-sem: analysis failure — <message>` to stderr.
///   The Rust caller must map `Err` to the same exit-2 path and emit NO report.
/// - **Other I/O errors** (unreadable / permission denied): also returns `Err(message)`.
pub fn load_baseline(path: &Path) -> Result<BTreeSet<String>, String> {
    let accepted = load_baseline_bytes(&FileInput {
        path: path.to_path_buf(),
        bytes: std::fs::read(path),
    })?;
    Ok(accepted.findings.into_keys().collect())
}

/// [`load_baseline`] over a file already read (the command's `RequestInputs`, #160).
/// ENG-154: the same validation as an update ([`read_old`]), so a plain read refuses
/// exactly the files an update refuses: a missing file is an empty set; an unreadable,
/// non-JSON, malformed or inconsistent file, or one of another schema or fingerprint
/// scheme, is an error (exit 2). [`check_read_file`] runs it before the analysis.
pub fn load_baseline_bytes(file: &FileInput) -> Result<Accepted, String> {
    match read_old(file, false) {
        Ok(old) => Ok(Accepted::of(old.entries)),
        Err(Refusal::Malformed(m) | Refusal::OtherRun(m)) => Err(m),
    }
}

/// Check the file a plain `--baseline` read will use, before any analysis (ENG-154,
/// as [`check_update_file`] for an update): a refusal costs the user no analysis.
pub fn check_read_file(file: &FileInput) -> Result<(), String> {
    load_baseline_bytes(file).map(|_| ())
}

/// The schema a file's `schemaVersion` names: 1 for `"1"`, the number `1` or a
/// missing field; 2 for `"2"`; 3 for `"3"`; `Err(the value as JSON)` for anything else.
fn schema_of(v: &serde_json::Value) -> Result<u8, String> {
    match v.get("schemaVersion") {
        None => Ok(1),
        Some(x) if x.as_str() == Some("1") || x.as_u64() == Some(1) => Ok(1),
        Some(x) if x.as_str() == Some("2") => Ok(2),
        Some(x) if x.as_str() == Some("3") => Ok(3),
        Some(x) => Err(x.to_string()),
    }
}

/// ENG-154: why a file's fingerprints cannot be matched by this alsem, or `None` when
/// they can (schema 3 naming exactly [`FINGERPRINT_SCHEME`]). Checked before any other
/// field, so an old file always gets the re-mint steps, never a shape complaint.
///
/// [`FINGERPRINT_SCHEME`]: crate::engine::l5::fingerprint::FINGERPRINT_SCHEME
fn scheme_refusal(v: &serde_json::Value, path: &str) -> Option<String> {
    use crate::engine::l5::fingerprint::FINGERPRINT_SCHEME;
    match schema_of(v) {
        Err(other) => Some(format!(
            "schemaVersion {other} is not one this alsem knows (3)"
        )),
        Ok(3) => match v.get("fingerprintScheme").and_then(|s| s.as_str()) {
            Some(s) if s == FINGERPRINT_SCHEME => None,
            Some(s) => Some(format!(
                "it holds fingerprints of scheme '{s}'; this alsem mints '{FINGERPRINT_SCHEME}' \
                 and cannot match them"
            )),
            None => Some(format!(
                "'fingerprintScheme' is missing or not a string; this alsem mints \
                 '{FINGERPRINT_SCHEME}'"
            )),
        },
        // A JSON file with neither a version nor a `fingerprints` array (`[]`, `{}`, some
        // other file) is not a baseline at all: no re-mint steps (they would move it aside).
        Ok(1)
            if v.get("schemaVersion").is_none()
                && !v.get("fingerprints").is_some_and(|f| f.is_array()) =>
        {
            Some(
                "it is not a baseline file (no 'schemaVersion' and no 'fingerprints' array)"
                    .to_string(),
            )
        }
        Ok(_) => Some(old_scheme_steps(v, path)),
    }
}

/// The refusal of a schema-1 or schema-2 file: its fingerprints are of the scheme before
/// `al-sem/v2`, and the exact steps to re-mint it. The steps check out the commit the
/// baseline was valid for: a re-mint on today's code would accept every finding added
/// since (no rebuild mode, ENG-154 design).
fn old_scheme_steps(v: &serde_json::Value, path: &str) -> String {
    use crate::engine::l5::fingerprint::FINGERPRINT_SCHEME;
    let entries: Vec<&serde_json::Value> = v
        .get("entries")
        .and_then(|e| e.as_array())
        .into_iter()
        .flatten()
        .collect();
    // The flags the old file's own records give; schema 1 records none.
    // An update adds only the findings the run shows: dependency entries need a run
    // that shows dependency findings, or they come back as new.
    let dependency = entries
        .iter()
        .any(|e| e.get("scope").and_then(|s| s.as_str()) == Some("dependency"));
    let mut flags = String::new();
    match v.get("universe").and_then(|u| u.as_str()) {
        Some("single-app") => flags.push_str(" --single-app"),
        Some(_) => {}
        None if dependency => flags.push_str(" [--single-app] (as the runs that wrote it)"),
        None => flags.push_str(" [--single-app] [--scope all] (as the runs that wrote it)"),
    }
    if dependency {
        flags.push_str(" --scope all");
    }
    let detectors: BTreeSet<&str> = entries
        .iter()
        .filter_map(|e| e.get("detector").and_then(|d| d.as_str()))
        .collect();
    let detectors = if detectors.is_empty() {
        String::new()
    } else {
        format!(
            "\n  (its entries name the detectors {}: if the runs that wrote it chose them, \
             add --detector {} or their --preset)",
            detectors.iter().copied().collect::<Vec<_>>().join(", "),
            detectors.into_iter().collect::<Vec<_>>().join(",")
        )
    };
    format!(
        "it holds fingerprints of an older scheme (before {FINGERPRINT_SCHEME}) that this alsem \
         cannot match. Re-mint it with this alsem on the commit the baseline was valid for:\n  \
         git checkout <the commit the baseline was valid for>\n  \
         mv '{path}' '{path}.v1'\n  \
         alsem analyze <workspace> --baseline '{path}' --update-baseline{flags}{detectors}"
    )
}

/// What a finding was when it was accepted. `None`: the entry does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extent {
    /// The detector's own, before `cap_severity`.
    pub severity: Option<String>,
    /// The operations a d1 finding stands for.
    pub operations: Option<Operations>,
}

/// Operations by fingerprint, each with its severity before `cap_severity`.
pub type Operations = BTreeMap<String, String>;

/// `list` by fingerprint, the higher severity of two with one.
pub fn operations_of(list: Vec<(String, String)>) -> Operations {
    let mut out = Operations::new();
    add_operations(&mut out, list);
    out
}

/// Adds `more`; an operation in both keeps the higher severity.
fn add_operations(to: &mut Operations, more: impl IntoIterator<Item = (String, String)>) {
    for (o, severity) in more {
        let known = to.entry(o).or_default();
        if sev_rank(&severity) > sev_rank(known) {
            *known = severity;
        }
    }
}

impl Extent {
    /// Of two findings with one fingerprint: the higher severity and both lists. What one of them does
    /// not say, the other does.
    fn join(self, other: Extent) -> Extent {
        let higher = |a: String, b: String| {
            if sev_rank(&b) > sev_rank(&a) { b } else { a }
        };
        Extent {
            severity: match (self.severity, other.severity) {
                (Some(a), Some(b)) => Some(higher(a, b)),
                (a, b) => a.or(b),
            },
            operations: match (self.operations, other.operations) {
                (Some(mut a), Some(b)) => {
                    add_operations(&mut a, b);
                    Some(a)
                }
                (a, b) => a.or(b),
            },
        }
    }
}

/// How a finding of the baseline differs from what was accepted. Operations by index in the finding's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SinceAccepted {
    /// Those no accepted finding has.
    pub new_operations: Vec<usize>,
    /// The new ones may be old ones with another key: at least as many of this finding's accepted
    /// operations are nowhere in the run.
    pub maybe_renamed: bool,
    /// Those that rank higher than they did.
    pub worse_operations: Vec<usize>,
    /// How many it did not have, and another accepted finding has, no less severe.
    pub moved_here: usize,
    pub ranks_higher: bool,
}

impl SinceAccepted {
    /// Nothing that nobody accepted.
    pub fn is_accepted(&self) -> bool {
        self.new_operations.is_empty() && self.worse_operations.is_empty() && !self.ranks_higher
    }
}

/// A baseline, as a run reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Accepted {
    /// By fingerprint.
    pub findings: BTreeMap<String, Extent>,
    /// The operations of all of them.
    operations: Operations,
    /// It has d1 entries and none lists operations: each is one operation's, from before ENG-1024, and
    /// no d1 finding of today can match it.
    pub d1_per_operation: bool,
}

impl Accepted {
    fn of(entries: Vec<Entry>) -> Self {
        let mut d1 = entries
            .iter()
            .filter(|e| e.detector == "d1-db-op-in-loop")
            .peekable();
        let mut out = Accepted {
            d1_per_operation: d1.peek().is_some() && d1.all(|e| e.extent.operations.is_none()),
            ..Default::default()
        };
        for e in entries {
            let operations = e.extent.operations.clone();
            add_operations(&mut out.operations, operations.unwrap_or_default());
            let known = match out.findings.remove(&e.fingerprint) {
                Some(other) => other.join(e.extent),
                None => e.extent,
            };
            out.findings.insert(e.fingerprint, known);
        }
        out
    }

    /// Whether an accepted finding has the operation, no less severe.
    pub fn has_operation(&self, fingerprint: &str, severity: &str) -> bool {
        let then = self.operations.get(fingerprint);
        then.is_some_and(|then| sev_rank(then) >= sev_rank(severity))
    }

    /// `None`: not in the baseline. `operations`: each one's fingerprint and severity. `present`: whether
    /// an operation is anywhere in the run. An accepted operation without a severity al-sem knows
    /// counts as not accepted.
    pub fn check(
        &self,
        fingerprint: &str,
        severity: &str,
        operations: &[(String, String)],
        present: impl Fn(&str) -> bool,
    ) -> Option<SinceAccepted> {
        let then = self.findings.get(fingerprint)?;
        let mut since = SinceAccepted {
            ranks_higher: then
                .severity
                .as_ref()
                .is_some_and(|s| sev_rank(severity) > sev_rank(s)),
            ..Default::default()
        };
        if let Some(own) = &then.operations {
            for (i, (o, severity)) in operations.iter().enumerate() {
                let here = own.get(o);
                let then = here.or_else(|| self.operations.get(o));
                let then = then.map_or(0, |s| sev_rank(s));
                if then == 0 {
                    since.new_operations.push(i);
                } else if sev_rank(severity) > then {
                    since.worse_operations.push(i);
                } else if here.is_none() {
                    since.moved_here += 1;
                }
            }
            let new = since.new_operations.len();
            since.maybe_renamed = new > 0 && own.keys().filter(|o| !present(o)).count() >= new;
        }
        Some(since)
    }
}

/// A finding's scope: in the primary app's scope, or a dependency's (by the
/// registry's own predicate, `RunOutput::finding_is_primary`). Ordered as the
/// words sort, so entries sort by their text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryScope {
    Dependency,
    Primary,
}

impl EntryScope {
    pub fn of(primary: bool) -> Self {
        if primary {
            EntryScope::Primary
        } else {
            EntryScope::Dependency
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            EntryScope::Dependency => "dependency",
            EntryScope::Primary => "primary",
        }
    }
}

/// One baseline entry (schema 3). A file has one per (fingerprint, detector, scope), sorted so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub fingerprint: String,
    pub detector: String,
    pub scope: EntryScope,
    pub extent: Extent,
}

/// `entries` in the file's order, those with one key joined.
fn one_per_key(entries: impl IntoIterator<Item = Entry>) -> BTreeMap<EntryKey, Extent> {
    let mut out: BTreeMap<EntryKey, Extent> = BTreeMap::new();
    for e in entries {
        let key = (e.fingerprint, e.detector, e.scope);
        let extent = match out.remove(&key) {
            Some(other) => other.join(e.extent),
            None => e.extent,
        };
        out.insert(key, extent);
    }
    out
}

/// (fingerprint, detector, scope).
type EntryKey = (String, String, EntryScope);

fn entries_of(rows: BTreeMap<EntryKey, Extent>) -> Vec<Entry> {
    rows.into_iter()
        .map(|((fingerprint, detector, scope), extent)| Entry {
            fingerprint,
            detector,
            scope,
            extent,
        })
        .collect()
}

/// Why an update kept an entry it could not check (TLS-106 §3). Every kept
/// entry is counted under one reason: the first that applies, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum KeptUnchecked {
    /// Its detector is no longer registered (removed or renamed).
    DetectorNotRegistered,
    /// Its detector was not selected (`--detector`, `--preset`, opt-in).
    DetectorNotRun,
    /// Its detector errored or reported an incomplete result.
    DetectorIncomplete,
    /// A dependency entry, and the run did not look at dependency findings.
    OutOfScope,
    /// The run's inputs were not whole (`preflight::inputs_whole`).
    InputsNotWhole,
}

impl KeptUnchecked {
    /// The `keptUnchecked` key in `payload.summary.baselineUpdate`.
    pub fn key(self) -> &'static str {
        match self {
            KeptUnchecked::DetectorNotRegistered => "detectorNotRegistered",
            KeptUnchecked::DetectorNotRun => "detectorNotRun",
            KeptUnchecked::DetectorIncomplete => "detectorIncomplete",
            KeptUnchecked::OutOfScope => "outOfScope",
            KeptUnchecked::InputsNotWhole => "inputsNotWhole",
        }
    }

    /// The words on stderr.
    pub fn words(self) -> &'static str {
        match self {
            KeptUnchecked::DetectorNotRegistered => "detector no longer registered",
            KeptUnchecked::DetectorNotRun => "detector not run",
            KeptUnchecked::DetectorIncomplete => "detector incomplete",
            KeptUnchecked::OutOfScope => "out of scope",
            KeptUnchecked::InputsNotWhole => "inputs not whole",
        }
    }
}

/// What an update knows about its run. Hand-statable, so the rule is tested on
/// stated inputs.
pub struct UpdateRun {
    /// `cross-app` or `single-app`.
    pub universe: &'static str,
    /// The primary app's id (empty: none known).
    pub primary_app: String,
    /// The run saw dependency findings: a cross-app `--scope all` run.
    pub prunes_dependency: bool,
    /// `preflight::inputs_whole`.
    pub inputs_whole: bool,
    /// The run's declared dependency apps (lowercase guids) by what it found
    /// of them (`preflight::dependency_bodies`).
    pub dependencies: crate::engine::gate::preflight::DependencyBodies,
    /// Every finding the detectors emitted: before the registry's scope tail
    /// (`RunOutput::scoped_out` included) and before the gate's
    /// `--min-severity`, detector allow-list, scope filter and `--limit`.
    pub before_filters: Vec<Entry>,
    /// The findings the run shows (after its filters): what an update adds.
    pub shown: Vec<Entry>,
    /// The detectors this run selected.
    pub selected: BTreeSet<String>,
    /// The selected detectors that ran completely (`RunOutput::ran_completely`).
    pub complete: BTreeSet<String>,
    /// Every registered detector.
    pub registered: BTreeSet<String>,
}

/// Why an update refused, writing nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Unreadable, not JSON, an unknown `schemaVersion`, a wrong shape, or an
    /// entry whose fingerprint is not listed (exit 2).
    Malformed(String),
    /// The file binds another universe or primary app (exit 3).
    OtherRun(String),
}

/// The result of an update: the bytes to write and the counts it reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineUpdate {
    pub bytes: Vec<u8>,
    /// Fingerprints in the written file.
    pub written: usize,
    /// Old fingerprints the file no longer lists.
    pub dropped: usize,
    /// Fingerprints the file did not list before.
    pub added: usize,
    /// Old entries kept unchecked, by reason.
    pub kept_unchecked: BTreeMap<KeptUnchecked, usize>,
}

impl BaselineUpdate {
    /// `al-sem: baseline: kept N entries unchecked: <n> <reason>, ...`, or `None`
    /// when every old entry was checked.
    pub fn stderr_line(&self) -> Option<String> {
        let total: usize = self.kept_unchecked.values().sum();
        if total == 0 {
            return None;
        }
        let parts: Vec<String> = self
            .kept_unchecked
            .iter()
            .map(|(r, n)| format!("{n} {}", r.words()))
            .collect();
        Some(format!(
            "al-sem: baseline: kept {total} entries unchecked: {}",
            parts.join(", ")
        ))
    }

    /// `payload.summary.baselineUpdate`.
    pub fn to_json(&self) -> serde_json::Value {
        let kept: serde_json::Map<String, serde_json::Value> = self
            .kept_unchecked
            .iter()
            .map(|(r, n)| (r.key().to_string(), (*n).into()))
            .collect();
        serde_json::json!({
            "written": self.written,
            "dropped": self.dropped,
            "added": self.added,
            "keptUnchecked": kept,
        })
    }
}

/// What a schema-3 file binds.
struct Stamp {
    universe: String,
    /// Empty: not stamped yet.
    primary_app: String,
    bodied_apps: BTreeSet<String>,
    loaded_apps: BTreeSet<String>,
}

/// The old file, as an update (or a plain read) reads it.
struct OldFile {
    /// `None` for no file.
    stamp: Option<Stamp>,
    fingerprints: BTreeSet<String>,
    /// Sorted and deduped; every fingerprint has at least one.
    entries: Vec<Entry>,
}

/// Check the file an update will merge into, before any analysis (TLS-106):
/// `Err` (exit 2, nothing written) when it is unreadable, not JSON, of another
/// schema or fingerprint scheme, malformed or inconsistent. A missing file passes.
pub fn check_update_file(file: &FileInput) -> Result<(), String> {
    match read_old(file, true) {
        Ok(_) => Ok(()),
        Err(Refusal::Malformed(m) | Refusal::OtherRun(m)) => Err(m),
    }
}

/// Read and validate a baseline file. `update`: the refusal says "nothing written".
fn read_old(file: &FileInput, update: bool) -> Result<OldFile, Refusal> {
    let path = file.path.display().to_string();
    let tail = if update { "; nothing written" } else { "" };
    // A multi-line reason ends with commands to run (the re-mint steps): "nothing written"
    // goes after the path then, never onto a printed command line.
    let bad = |why: String| {
        Refusal::Malformed(if why.contains('\n') && update {
            format!("baseline '{path}' (nothing written): {why}")
        } else {
            format!("baseline '{path}': {why}{tail}")
        })
    };
    let text = match file.text() {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(OldFile {
                stamp: None,
                fingerprints: BTreeSet::new(),
                entries: Vec::new(),
            });
        }
        Err(e) => return Err(bad(format!("cannot read it: {e}"))),
    };
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| bad(format!("not valid JSON: {e}")))?;
    // ENG-154: the schema and the fingerprint scheme first, before any other field.
    if let Some(why) = scheme_refusal(&v, &path) {
        return Err(bad(why));
    }
    let text_field = |o: &serde_json::Value, key: &str| -> Result<String, Refusal> {
        o.get(key)
            .and_then(|x| x.as_str())
            .map(str::to_string)
            .ok_or_else(|| bad(format!("'{key}' is missing or not a string")))
    };
    let strings = |key: &str| -> Result<BTreeSet<String>, Refusal> {
        v.get(key)
            .and_then(|a| a.as_array())
            .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_string)).collect())
            .ok_or_else(|| bad(format!("'{key}' is missing or not an array of strings")))
    };
    // Schema 3 (`scheme_refusal` passed): the schema-2 shape, every field required.
    let fingerprints = strings("fingerprints")?;
    let universe = text_field(&v, "universe")?;
    if universe != "cross-app" && universe != "single-app" {
        return Err(bad(format!("unknown universe '{universe}'")));
    }
    let primary_app = text_field(&v, "primaryApp")?;
    let bodied_apps = strings("bodiedApps")?;
    let loaded_apps = strings("loadedApps")?;
    let rows = v
        .get("entries")
        .and_then(|e| e.as_array())
        .ok_or_else(|| bad("'entries' is missing or not an array".to_string()))?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let fingerprint = text_field(row, "fingerprint")?;
        let scope = match text_field(row, "scope")?.as_str() {
            "primary" => EntryScope::Primary,
            "dependency" => EntryScope::Dependency,
            other => return Err(bad(format!("unknown entry scope '{other}'"))),
        };
        if !fingerprints.contains(&fingerprint) {
            return Err(bad(format!(
                "inconsistent: the entry for {fingerprint} is not in 'fingerprints'"
            )));
        }
        let severity = match row.get("severity") {
            None => None,
            Some(s) => match s.as_str().filter(|s| sev_rank(s) > 0) {
                Some(s) => Some(s.to_string()),
                None => return Err(bad(format!("unknown entry severity {s}"))),
            },
        };
        let operations = match row.get("operations") {
            None => None,
            Some(list) => Some(
                list.as_object()
                    .ok_or_else(|| bad("an entry's 'operations' is not an object".into()))?
                    .iter()
                    .map(|(o, s)| (o.clone(), s.as_str().unwrap_or_default().to_string()))
                    .collect(),
            ),
        };
        entries.push(Entry {
            fingerprint,
            detector: text_field(row, "detector")?,
            scope,
            extent: Extent {
                severity,
                operations,
            },
        });
    }
    let entries = entries_of(one_per_key(entries));
    // ENG-154: the reverse check. An update writes an entry for every fingerprint, so one
    // with none is a hand edit; refused rather than kept with no detector known.
    let with_entry: BTreeSet<&str> = entries.iter().map(|e| e.fingerprint.as_str()).collect();
    if let Some(fp) = fingerprints
        .iter()
        .find(|fp| !with_entry.contains(fp.as_str()))
    {
        return Err(bad(format!("inconsistent: fingerprint {fp} has no entry")));
    }
    Ok(OldFile {
        stamp: Some(Stamp {
            universe,
            primary_app,
            bodied_apps,
            loaded_apps,
        }),
        fingerprints,
        entries,
    })
}

/// Why `entry`, which this run did not report, must be kept unchecked, or
/// `None` when the run proves it gone. `inputs_whole` is the run's, also
/// false when the run lacks the body of an app the file knew with source.
fn unchecked_reason(entry: &Entry, run: &UpdateRun, inputs_whole: bool) -> Option<KeptUnchecked> {
    if !run.registered.contains(&entry.detector) {
        Some(KeptUnchecked::DetectorNotRegistered)
    } else if !run.selected.contains(&entry.detector) {
        Some(KeptUnchecked::DetectorNotRun)
    } else if !run.complete.contains(&entry.detector) {
        Some(KeptUnchecked::DetectorIncomplete)
    } else if entry.scope == EntryScope::Dependency && !run.prunes_dependency {
        Some(KeptUnchecked::OutOfScope)
    } else if !inputs_whole {
        Some(KeptUnchecked::InputsNotWhole)
    } else {
        None
    }
}

/// `--update-baseline` (TLS-106 §3): merge this run into the old file.
///
/// - **Drop** an old entry only when its fingerprint is absent from the run's
///   findings before every filter, its detector ran completely, the entry is in
///   the run's scope and the run's inputs were whole.
/// - **Keep** every other old entry as it was; a fingerprint the run saw takes
///   the entries of the findings that carry it.
/// - **Add** the findings the run shows.
///
/// Refuses (writing nothing) a malformed or inconsistent file, another schema or
/// fingerprint scheme (ENG-154: with the re-mint steps), and a file bound to
/// another universe or primary app. A missing file is a new one.
pub fn update_baseline(old: &FileInput, run: &UpdateRun) -> Result<BaselineUpdate, Refusal> {
    let old = read_old(old, true)?;
    // An empty primary app on either side is "not stamped": never a refusal.
    if let Some(s) = &old.stamp
        && (s.universe != run.universe
            || (!s.primary_app.is_empty()
                && !run.primary_app.is_empty()
                && s.primary_app != run.primary_app))
    {
        return Err(Refusal::OtherRun(format!(
            "baseline was written by a {} run of app {}; this is a {} run of app {}; \
             nothing written",
            s.universe, s.primary_app, run.universe, run.primary_app
        )));
    }
    let primary_app = match &old.stamp {
        Some(s) if run.primary_app.is_empty() => s.primary_app.clone(),
        _ => run.primary_app.clone(),
    };
    // A dependency the file's runs had with source and this run lacks the body
    // of (symbol-only now, or not found), or one they found in any form and
    // this run cannot find, may have hidden a recorded finding: nothing absent
    // is proved gone. A new dependency, symbol-only or not, is accepted. The
    // file keeps every body and every app it ever had, so a loss keeps blocking.
    let empty = BTreeSet::new();
    let (file_bodied, file_loaded) = old
        .stamp
        .as_ref()
        .map_or((&empty, &empty), |s| (&s.bodied_apps, &s.loaded_apps));
    let deps = &run.dependencies;
    let lost_body = file_bodied
        .iter()
        .any(|g| deps.symbol_only.contains(g) || deps.missing.contains(g));
    let lost_app = file_loaded.iter().any(|g| deps.missing.contains(g));
    let inputs_whole = run.inputs_whole && !lost_body && !lost_app;
    let bodied_apps: BTreeSet<String> = file_bodied.union(&deps.bodied).cloned().collect();
    let loaded_apps: BTreeSet<String> = file_loaded
        .iter()
        .chain(&deps.bodied)
        .chain(&deps.symbol_only)
        .cloned()
        .collect();
    let mut seen: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for e in &run.before_filters {
        seen.entry(e.fingerprint.as_str()).or_default().push(e);
    }
    let mut old_by_fp: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for e in &old.entries {
        old_by_fp.entry(e.fingerprint.as_str()).or_default().push(e);
    }
    let mut kept_unchecked: BTreeMap<KeptUnchecked, usize> = BTreeMap::new();
    let mut fingerprints: BTreeSet<String> = BTreeSet::new();
    let mut entries: Vec<Entry> = Vec::new();
    // Every old fingerprint has its entries (`read_old` refuses one without).
    for (fp, rows) in &old_by_fp {
        match seen.get(fp) {
            // Seen: the run's own entries (detector and scope) replace the old. What was
            // accepted stays until the run shows the finding (below).
            Some(found) => entries.extend(found.iter().map(|e| {
                let then = rows.iter().map(|r| r.extent.clone());
                Entry {
                    extent: then.reduce(Extent::join).unwrap_or_default(),
                    ..(*e).clone()
                }
            })),
            None => {
                for e in rows {
                    if let Some(reason) = unchecked_reason(e, run, inputs_whole) {
                        *kept_unchecked.entry(reason).or_default() += 1;
                        entries.push((*e).clone());
                    }
                }
            }
        }
    }
    let mut rows = one_per_key(entries);
    rows.extend(one_per_key(run.shown.iter().cloned()));
    let entries = entries_of(rows);
    fingerprints.extend(entries.iter().map(|e| e.fingerprint.clone()));
    let written = fingerprints.len();
    let dropped = old.fingerprints.difference(&fingerprints).count();
    let added = fingerprints.difference(&old.fingerprints).count();
    let header = Header {
        universe: run.universe,
        primary_app: &primary_app,
        bodied_apps: &bodied_apps,
        loaded_apps: &loaded_apps,
    };
    Ok(BaselineUpdate {
        bytes: serialize_v3(&header, &fingerprints, &entries).into_bytes(),
        written,
        dropped,
        added,
        kept_unchecked,
    })
}

/// The header an update writes (schema 3).
struct Header<'a> {
    universe: &'a str,
    primary_app: &'a str,
    bodied_apps: &'a BTreeSet<String>,
    loaded_apps: &'a BTreeSet<String>,
}

/// `  "<key>": [ ... ],` (2-space JSON), a sorted list of strings.
fn push_string_list<'a>(out: &mut String, key: &str, items: impl Iterator<Item = &'a String>) {
    let rows: Vec<String> = items.map(|s| format!("    {}", json_str(s))).collect();
    if rows.is_empty() {
        out.push_str(&format!("  \"{key}\": [],\n"));
    } else {
        out.push_str(&format!("  \"{key}\": [\n{}\n  ],\n", rows.join(",\n")));
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).expect("string encodes")
}

/// The schema-3 text: `JSON.stringify(file, null, 2) + "\n"`.
fn serialize_v3(header: &Header, fingerprints: &BTreeSet<String>, entries: &[Entry]) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str("  \"schemaVersion\": \"3\",\n");
    out.push_str(&format!(
        "  \"fingerprintScheme\": {},\n",
        json_str(crate::engine::l5::fingerprint::FINGERPRINT_SCHEME)
    ));
    out.push_str(&format!("  \"generatedAt\": \"{EPOCH_GENERATED_AT}\",\n"));
    out.push_str(&format!("  \"universe\": {},\n", json_str(header.universe)));
    out.push_str(&format!(
        "  \"primaryApp\": {},\n",
        json_str(header.primary_app)
    ));
    push_string_list(&mut out, "bodiedApps", header.bodied_apps.iter());
    push_string_list(&mut out, "loadedApps", header.loaded_apps.iter());
    push_string_list(&mut out, "fingerprints", fingerprints.iter());
    if entries.is_empty() {
        out.push_str("  \"entries\": []\n");
    } else {
        let rows: Vec<String> = entries
            .iter()
            .map(|e| {
                let mut row = format!(
                    "    {{\n      \"fingerprint\": {},\n      \"detector\": {},\n      \
                     \"scope\": \"{}\"",
                    json_str(&e.fingerprint),
                    json_str(&e.detector),
                    e.scope.as_str()
                );
                if let Some(s) = &e.extent.severity {
                    row.push_str(&format!(",\n      \"severity\": {}", json_str(s)));
                }
                // Never empty: a loop's finding has an operation.
                if let Some(list) = e.extent.operations.as_ref().filter(|l| !l.is_empty()) {
                    let list: Vec<String> = list
                        .iter()
                        .map(|(o, s)| format!("        {}: {}", json_str(o), json_str(s)))
                        .collect();
                    row.push_str(&format!(
                        ",\n      \"operations\": {{\n{}\n      }}",
                        list.join(",\n")
                    ));
                }
                row + "\n    }"
            })
            .collect();
        out.push_str(&format!("  \"entries\": [\n{}\n  ]\n", rows.join(",\n")));
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ENG-1024, ENG-963: a known finding is compared with what was accepted, through the file.
    #[test]
    fn a_known_finding_is_compared_with_what_was_accepted() {
        let old = v3(&[
            x("aa", D1, "medium", &["o1", "o2"]),
            x("bb", D1, "low", &["o3"]),
            x("cc", D3, "high", &[]),
            p("dd", D1),
        ]);
        let accepted = load_baseline_bytes(&file(Some(&old))).unwrap();
        let since = |fp: &str, severity: &str, operations: &[&str]| {
            let operations: Vec<_> = operation_set(severity, operations).into_iter().collect();
            let present = |o: &str| operations.iter().any(|(k, _)| k == o);
            accepted.check(fp, severity, &operations, present)
        };
        let check = |fp: &str, severity: &str, operations: &[&str]| {
            let since = since(fp, severity, operations)?;
            assert_eq!(since.worse_operations, Vec::<usize>::new());
            Some((since.new_operations, since.moved_here, since.ranks_higher))
        };
        assert_eq!(check("zz", "info", &[]), None, "not in the baseline");
        // As accepted, or less.
        assert_eq!(
            check("aa", "medium", &["o1", "o2"]),
            Some((vec![], 0, false))
        );
        assert_eq!(check("aa", "low", &["o2"]), Some((vec![], 0, false)));
        assert_eq!(check("cc", "high", &[]), Some((vec![], 0, false)));
        // An operation nothing had; one that another finding had is only counted.
        assert_eq!(
            check("aa", "medium", &["o1", "o3=low", "o9"]),
            Some((vec![2], 1, false))
        );
        assert_eq!(check("aa", "high", &["o1=medium"]), Some((vec![], 0, true)));
        assert_eq!(check("cc", "critical", &[]), Some((vec![], 0, true)));
        // An entry from before says neither.
        assert_eq!(check("dd", "critical", &["o9"]), Some((vec![], 0, false)));
        // One operation worse, one better, one as it was; and one that is worse at another finding.
        let old = v3(&[
            x("aa", D1, "high", &["o1=low", "o2", "o4=info"]),
            x("bb", D1, "low", &["o3"]),
        ]);
        let accepted = load_baseline_bytes(&file(Some(&old))).unwrap();
        let now = ["o1=medium", "o2=low", "o3=medium", "o4=info"];
        let now: Vec<_> = operation_set("high", &now).into_iter().collect();
        let since = accepted.check("aa", "high", &now, |_| true).unwrap();
        assert_eq!(since.worse_operations, [0, 2]);
        assert!(since.new_operations.is_empty() && since.moved_here == 0 && !since.ranks_higher);
        assert!(!since.is_accepted());
    }

    /// New operations are perhaps renamed ones only when as many of the finding's are gone from the run.
    #[test]
    fn as_many_operations_must_go_as_come_for_a_rename() {
        let old = v3(&[x("aa", D1, "low", &["o1", "o2"])]);
        let accepted = load_baseline_bytes(&file(Some(&old))).unwrap();
        let renamed = |now: &[&str], elsewhere: &str| {
            let now: Vec<_> = operation_set("low", now).into_iter().collect();
            let present = |o: &str| o == elsewhere || now.iter().any(|(k, _)| k == o);
            let since = accepted.check("aa", "low", &now, present).unwrap();
            (since.new_operations.len(), since.maybe_renamed)
        };
        assert_eq!(renamed(&["o1", "o9"], ""), (1, true));
        assert_eq!(renamed(&["o1", "o8", "o9"], ""), (2, false));
        assert_eq!(renamed(&["o1", "o2", "o9"], ""), (1, false));
        assert_eq!(
            renamed(&["o1", "o9"], "o2"),
            (1, false),
            "o2 moved to another loop"
        );
    }

    /// What the loop's own entry says of an operation counts before another entry's.
    #[test]
    fn the_own_entry_answers_first() {
        let old = v3(&[
            x("aa", D1, "low", &["o1=huge"]),
            x("bb", D1, "low", &["o1", "o2"]),
        ]);
        let accepted = load_baseline_bytes(&file(Some(&old))).unwrap();
        let of = |o: &str| {
            let now: Vec<_> = operation_set("low", &[o]).into_iter().collect();
            let since = accepted.check("aa", "low", &now, |_| true).unwrap();
            (since.new_operations.len(), since.moved_here)
        };
        assert_eq!((of("o1"), of("o2")), ((1, 0), (0, 1)));
    }

    /// Of two entries with one fingerprint, the one that says what was accepted counts.
    #[test]
    fn an_entry_that_says_nothing_does_not_switch_off_its_twin() {
        let said = x("aa", D1, "low", &["o1"]).extent;
        assert_eq!(Extent::default().join(said.clone()), said);
        assert_eq!(said.clone().join(Extent::default()), said);
    }

    /// Two findings with one fingerprint are one entry, with the worst of both.
    #[test]
    fn findings_of_one_fingerprint_are_accepted_together() {
        let mut r = run();
        r.shown = vec![x("aa", D1, "low", &["o2"]), x("aa", D1, "medium", &["o1"])];
        r.before_filters = r.shown.clone();
        let u = update(&v3(&[]), &r);
        assert_eq!(text(&u), v3(&[x("aa", D1, "medium", &["o1", "o2=low"])]));
    }

    /// An update accepts what the run shows. A finding it saw and does not show (`--min-severity`)
    /// keeps what was accepted.
    #[test]
    fn an_update_accepts_only_what_it_shows() {
        let old = v3(&[x("aa", D1, "low", &["o1"]), p("bb", D1)]);
        let mut r = run();
        r.before_filters = vec![p("aa", D1), p("bb", D1)];
        assert_eq!(text(&update(&old, &r)), old);
        r.shown = vec![x("aa", D1, "high", &["o2"]), x("bb", D1, "low", &["o3"])];
        assert_eq!(text(&update(&old, &r)), v3(&r.shown));
    }

    /// The two fields are optional, and refused when they say nothing readable. An operation whose
    /// severity is not readable is not accepted.
    #[test]
    fn a_broken_severity_or_operation_list_is_refused() {
        let good = v3(&[x("aa", D1, "low", &["o1"])]);
        let with = |from: &str, to: &str| {
            assert_eq!(good.matches(from).count(), 1, "precondition: {from}");
            load_baseline_bytes(&file(Some(&good.replace(from, to))))
        };
        for (from, to) in [
            ("\"severity\": \"low\"", "\"severity\": \"huge\""),
            ("\"severity\": \"low\"", "\"severity\": 3"),
            ("{\n        \"o1\": \"low\"\n      }", "[\"o1\"]"),
        ] {
            assert!(with(from, to).is_err(), "{to}");
        }
        for (severity, new) in [("\"low\"", 0), ("\"huge\"", 1), ("3", 1)] {
            let accepted = with("\"o1\": \"low\"", &format!("\"o1\": {severity}")).unwrap();
            let now = [("o1".to_string(), "low".to_string())];
            let since = accepted.check("aa", "low", &now, |_| true).unwrap();
            assert_eq!(since.new_operations.len(), new, "{severity}");
        }
    }

    // -------------------------------------------------------------------------
    // Fix #3 oracles — load_baseline error semantics
    // -------------------------------------------------------------------------

    /// Missing baseline file → `Ok(empty set)` — mirrors al-sem `existsSync` guard.
    /// al-sem: `if (!existsSync(path)) return new Set()` — no throw, no error.
    #[test]
    fn fix3_missing_file_is_ok_empty() {
        let tmp = std::env::temp_dir().join(format!(
            "alsem-baseline-missing-{}-{}.json",
            std::process::id(),
            "fix3a"
        ));
        // Ensure it does NOT exist.
        let _ = std::fs::remove_file(&tmp);
        let result = load_baseline(&tmp);
        assert!(
            result.is_ok(),
            "missing baseline file must be Ok(empty), got Err: {:?}",
            result.err()
        );
        assert!(
            result.unwrap().is_empty(),
            "missing baseline file must yield empty set"
        );
    }

    /// Malformed JSON → `Err(...)` — mirrors al-sem's bare `JSON.parse` throwing a
    /// `SyntaxError`, caught by the CLI analyze-action catch → EXIT.ANALYSIS_FAILURE (2).
    #[test]
    fn fix3_malformed_json_is_err() {
        let tmp = std::env::temp_dir().join(format!(
            "alsem-baseline-malformed-{}-{}.json",
            std::process::id(),
            "fix3b"
        ));
        std::fs::write(&tmp, b"this is not json {{{").unwrap();
        let result = load_baseline(&tmp);
        let _ = std::fs::remove_file(&tmp);
        assert!(
            result.is_err(),
            "malformed JSON baseline must return Err, got Ok"
        );
        let msg = result.unwrap_err();
        assert!(
            msg.contains("not valid JSON"),
            "error message should mention 'not valid JSON', got: {msg}"
        );
    }

    /// `fingerprints` field missing → `Err(...)` — mirrors al-sem's `new Set(undefined)`
    /// which succeeds (empty set), but a completely absent field OR non-array type is an
    /// integrity error.  al-sem would silently succeed for undefined→empty-Set; however
    /// a non-array value (e.g. a number) makes `new Set(123)` throw TypeError.
    /// We test with a number value (non-array) → must be `Err`.
    #[test]
    fn fix3_non_array_fingerprints_is_err() {
        let tmp = std::env::temp_dir().join(format!(
            "alsem-baseline-nonarray-{}-{}.json",
            std::process::id(),
            "fix3c"
        ));
        // ENG-154: a schema-3 file (an older one is refused for its scheme first).
        let good = v3(&[]);
        let bad = good.replace("\"fingerprints\": []", "\"fingerprints\": 42");
        assert_ne!(bad, good, "the break applied");
        std::fs::write(&tmp, bad).unwrap();
        let result = load_baseline(&tmp);
        let _ = std::fs::remove_file(&tmp);
        assert!(
            result.is_err(),
            "non-array fingerprints must return Err, got Ok"
        );
        let msg = result.unwrap_err();
        assert!(
            msg.contains("not an array"),
            "error message should mention 'not an array', got: {msg}"
        );
    }

    // -------------------------------------------------------------------------
    // TLS-106 — the update rule, on hand-stated runs and files
    // -------------------------------------------------------------------------

    const D1: &str = "d1-db-op-in-loop";
    const D3: &str = "d3-missing-setloadfields";
    const APP: &str = "11111111-1111-1111-1111-111111111111";
    const BODIED: &str = "bodied-dep";
    const OPAQUE: &str = "opaque-dep";

    fn e(fp: &str, detector: &str, scope: EntryScope) -> Entry {
        Entry {
            fingerprint: fp.to_string(),
            detector: detector.to_string(),
            scope,
            extent: Extent::default(),
        }
    }

    /// [`p`] with what was accepted.
    fn x(fp: &str, detector: &str, severity: &str, operations: &[&str]) -> Entry {
        Entry {
            extent: Extent {
                severity: Some(severity.to_string()),
                operations: (detector == D1).then(|| operation_set(severity, operations)),
            },
            ..p(fp, detector)
        }
    }

    /// `o1=low`, or `o1` for one of `severity`.
    fn operation_set(severity: &str, operations: &[&str]) -> Operations {
        let of = |o: &&str| {
            let (o, s) = o.split_once('=').unwrap_or((o, severity));
            (o.to_string(), s.to_string())
        };
        operations.iter().map(of).collect()
    }

    fn p(fp: &str, detector: &str) -> Entry {
        e(fp, detector, EntryScope::Primary)
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// A clean, complete, primary-scope cross-app run of D1 and D3 that found nothing.
    fn run() -> UpdateRun {
        UpdateRun {
            universe: "cross-app",
            primary_app: APP.to_string(),
            prunes_dependency: false,
            inputs_whole: true,
            dependencies: crate::engine::gate::preflight::DependencyBodies {
                bodied: set(&[BODIED]),
                symbol_only: set(&[OPAQUE]),
                missing: set(&[]),
            },
            before_filters: vec![],
            shown: vec![],
            selected: set(&[D1, D3]),
            complete: set(&[D1, D3]),
            registered: set(&[D1, D3]),
        }
    }

    fn file(text: Option<&str>) -> FileInput {
        FileInput {
            path: "b.json".into(),
            bytes: match text {
                Some(t) => Ok(t.as_bytes().to_vec()),
                None => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
            },
        }
    }

    /// The schema-3 bytes of `entries` (every fingerprint with its entries).
    fn v3(entries: &[Entry]) -> String {
        let fps: BTreeSet<String> = entries.iter().map(|e| e.fingerprint.clone()).collect();
        let entries = entries_of(one_per_key(entries.to_vec()));
        let bodied = set(&[BODIED]);
        let loaded = set(&[BODIED, OPAQUE]);
        let header = Header {
            universe: "cross-app",
            primary_app: APP,
            bodied_apps: &bodied,
            loaded_apps: &loaded,
        };
        serialize_v3(&header, &fps, &entries)
    }

    /// The schema-2 bytes of `entries` (TLS-106's format, before ENG-154): `v3` with the
    /// version "2" and no `fingerprintScheme`.
    fn v2(entries: &[Entry]) -> String {
        let s = v3(entries);
        let line = format!(
            "  \"fingerprintScheme\": \"{}\",\n",
            crate::engine::l5::fingerprint::FINGERPRINT_SCHEME
        );
        assert_eq!(s.matches(&line).count(), 1, "the scheme line");
        assert_eq!(
            s.matches("\"schemaVersion\": \"3\"").count(),
            1,
            "the version"
        );
        s.replace(&line, "")
            .replace("\"schemaVersion\": \"3\"", "\"schemaVersion\": \"2\"")
    }

    fn update(old: &str, run: &UpdateRun) -> BaselineUpdate {
        update_baseline(&file(Some(old)), run).expect("update")
    }

    fn text(u: &BaselineUpdate) -> String {
        String::from_utf8(u.bytes.clone()).unwrap()
    }

    fn reasons(u: &BaselineUpdate) -> Vec<(&'static str, usize)> {
        u.kept_unchecked
            .iter()
            .map(|(r, n)| (r.key(), *n))
            .collect()
    }

    /// A fixed finding (its fingerprint gone, its detector ran completely,
    /// same universe, whole inputs, primary entry, primary run) is dropped.
    ///
    /// Mutation (2026-11-20): `unchecked_reason`'s final `None` made
    /// `Some(KeptUnchecked::InputsNotWhole)` -> the fixed entry is kept (red);
    /// restored, green.
    #[test]
    fn a_fixed_finding_is_dropped() {
        let old = v3(&[p("aa", D1), p("bb", D1)]);
        let mut r = run();
        r.before_filters = vec![p("bb", D1)];
        r.shown = vec![p("bb", D1)];
        let u = update(&old, &r);
        assert_eq!(text(&u), v3(&[p("bb", D1)]));
        assert_eq!((u.written, u.dropped, u.added), (1, 1, 0));
        assert!(u.kept_unchecked.is_empty() && u.stderr_line().is_none());
    }

    /// Every cause that keeps an unseen entry, one entry each, byte for byte,
    /// with its count. Each cause is stated on its own run.
    ///
    /// Mutation (2026-11-20): the `DetectorNotRun` branch deleted -> the
    /// `--detector`/`--preset` case drops its entry (red); restored, green.
    /// Mutation (2026-11-20): the `DetectorIncomplete` branch deleted -> the
    /// errored case drops (red); restored, green.
    /// Mutation (2026-11-20): the `OutOfScope` branch deleted -> the primary
    /// run drops the dependency entry (red); restored, green.
    /// Mutation (2026-11-20): the `InputsNotWhole` branch deleted -> the
    /// degraded run drops (red); restored, green.
    /// Mutation (2026-11-20): the `DetectorNotRegistered` branch deleted -> the
    /// renamed detector's entry reads `detectorNotRun` (red); restored, green.
    #[test]
    fn each_cause_keeps_its_unseen_entries_byte_for_byte() {
        type Case = (&'static str, Entry, fn(&mut UpdateRun), &'static str);
        let cases: [Case; 5] = [
            (
                "--detector / --preset: D3 not selected",
                p("aa", D3),
                |r| r.selected = set(&[D1]),
                "detectorNotRun",
            ),
            (
                "D1 errored or incomplete: not complete",
                p("aa", D1),
                |r| r.complete = set(&[D3]),
                "detectorIncomplete",
            ),
            (
                "primary-scope (or single-app) run, dependency entry",
                e("aa", D1, EntryScope::Dependency),
                |_| {},
                "outOfScope",
            ),
            (
                "degraded: a recovered file",
                p("aa", D1),
                |r| r.inputs_whole = false,
                "inputsNotWhole",
            ),
            (
                "the detector was renamed",
                p("aa", "d99-gone"),
                |_| {},
                "detectorNotRegistered",
            ),
        ];
        for (case, entry, tweak, reason) in cases {
            let old = v3(std::slice::from_ref(&entry));
            let mut r = run();
            tweak(&mut r);
            let u = update(&old, &r);
            assert_eq!(text(&u), old, "{case}");
            assert_eq!(reasons(&u), vec![(reason, 1)], "{case}");
            assert_eq!((u.written, u.dropped, u.added), (1, 0, 0), "{case}");
        }
    }

    /// `--scope all` (cross-app) is the one run that prunes a dependency entry.
    #[test]
    fn a_scope_all_run_prunes_a_gone_dependency_entry() {
        let old = v3(&[e("aa", D1, EntryScope::Dependency)]);
        let mut r = run();
        r.prunes_dependency = true;
        let u = update(&old, &r);
        assert_eq!(text(&u), v3(&[]));
        assert_eq!(u.dropped, 1);
    }

    /// Severity drift and `--limit`: a finding the run made but does not show
    /// (below `--min-severity`, past `--limit`) is present before the filters,
    /// so its entry stays; only what is shown is added.
    ///
    /// Mutation (2026-11-20): `seen` built from `run.shown` instead of
    /// `run.before_filters` -> "aa" is dropped (red); restored, green.
    #[test]
    fn a_finding_present_before_the_filters_keeps_its_entry() {
        let old = v3(&[p("aa", D1)]);
        let mut r = run();
        r.before_filters = vec![p("aa", D1), p("bb", D1), p("cc", D3)];
        r.shown = vec![p("bb", D1)];
        let u = update(&old, &r);
        assert_eq!(text(&u), v3(&[p("aa", D1), p("bb", D1)]));
        assert_eq!((u.written, u.dropped, u.added), (2, 0, 1));
        assert!(u.kept_unchecked.is_empty());
    }

    /// Several findings with one fingerprint (one detector, one scope) write
    /// one entry.
    ///
    /// Mutation (2026-11-20): `entries.dedup()` removed -> the entry is
    /// written twice (red); restored, green.
    #[test]
    fn one_entry_per_fingerprint_and_detector() {
        let mut r = run();
        r.before_filters = vec![p("aa", D1), p("aa", D1)];
        r.shown = r.before_filters.clone();
        let u = update_baseline(&file(None), &r).expect("update");
        assert_eq!(text(&u), v3(&[p("aa", D1)]));
    }

    /// ENG-154: a file of the scheme before `al-sem/v2` (schema 1 in every spelling,
    /// schema 2) is refused by a plain read AND an update, before any other field, with
    /// the exact re-mint steps: its path, the checkout, the move aside, the command, and
    /// the flags its own records give (`--single-app`, the detectors its entries name).
    /// A refused update returns no bytes, so the file is left as it was.
    ///
    /// Red proof: see `old_scheme_red_proof` in the ENG-154 notes (the `Ok(_)` arm of
    /// `scheme_refusal` made `None`: every case reads its fingerprints, red).
    #[test]
    fn old_scheme_files_are_refused_with_the_re_mint_steps() {
        let v2_cross = v2(&[p("aa", D1), p("bb", D3)]);
        let v2_single = v2_cross.replace("\"cross-app\"", "\"single-app\"");
        assert_ne!(v2_single, v2_cross, "the break applied");
        // Fable code r1 P2-5: dependency entries need a run that shows them.
        let v2_dep = v2(&[p("aa", D1), e("cc", D1, EntryScope::Dependency)]);
        let schema_1 = "{\n  \"schemaVersion\": \"1\",\n  \"fingerprints\": [\"aa\"]\n}\n";
        let unknown_flags = "[--single-app] [--scope all] (as the runs that wrote it)";
        for (case, old, flag, detectors) in [
            ("schema 1", schema_1, unknown_flags, false),
            (
                "schema 1, numeric",
                "{\"schemaVersion\": 1, \"fingerprints\": [\"aa\"]}",
                unknown_flags,
                false,
            ),
            (
                "schema 1, no version",
                "{\"fingerprints\": [\"aa\"]}",
                unknown_flags,
                false,
            ),
            (
                "schema 2, a dependency entry",
                v2_dep.as_str(),
                "--update-baseline --scope all",
                false,
            ),
            (
                "schema 2, cross-app",
                v2_cross.as_str(),
                "--update-baseline\n",
                true,
            ),
            (
                "schema 2, single-app",
                v2_single.as_str(),
                "--update-baseline --single-app",
                true,
            ),
            // A broken old file still gets the steps, not a shape complaint.
            (
                "schema 2, broken",
                "{\"schemaVersion\": \"2\", \"fingerprints\": 7}",
                unknown_flags,
                false,
            ),
        ] {
            for (mode, refusal) in [
                ("read", load_baseline_bytes(&file(Some(old))).map(|_| ())),
                ("update check", check_update_file(&file(Some(old)))),
                (
                    "update",
                    match update_baseline(&file(Some(old)), &run()) {
                        Ok(_) => Ok(()),
                        Err(Refusal::Malformed(m) | Refusal::OtherRun(m)) => Err(m),
                    },
                ),
            ] {
                let m = refusal.expect_err(&format!("{case}, {mode}: refused"));
                let head = if mode == "read" {
                    "baseline 'b.json': it holds fingerprints of an older scheme (before al-sem/v2)"
                } else {
                    "baseline 'b.json' (nothing written): it holds fingerprints of an older \
                     scheme (before al-sem/v2)"
                };
                for want in [
                    head,
                    "git checkout <the commit the baseline was valid for>",
                    "mv 'b.json' 'b.json.v1'",
                    "alsem analyze <workspace> --baseline 'b.json' --update-baseline",
                    flag,
                ] {
                    assert!(m.contains(want), "{case}, {mode}: {want:?} in {m}");
                }
                assert_eq!(
                    m.contains(&format!("the detectors {D1}, {D3}")),
                    detectors,
                    "{case}, {mode}: {m}"
                );
                // Never on the end of a printed command line (Fable code r1 P3).
                assert!(!m.ends_with("nothing written"), "{case}, {mode}: {m}");
            }
        }
        // Not a baseline at all (no version, no `fingerprints` array): no re-mint steps,
        // which would tell the user to move the file aside.
        for not_one in ["[]", "{}", "{\"name\": \"x\"}"] {
            let m = load_baseline_bytes(&file(Some(not_one))).expect_err(not_one);
            assert!(
                m.contains("is not a baseline file") && !m.contains("mv '"),
                "{not_one}: {m}"
            );
        }
    }

    /// ENG-154: a schema-3 file is read only when its `fingerprintScheme` is exactly this
    /// build's; missing, another value or not a string is refused (read and update).
    ///
    /// Red proof (the second guard, ENG-154 notes): `scheme_refusal`'s `Some(s)` arm made
    /// `None` for any string -> the `al-sem/v1` case is read (red).
    #[test]
    fn a_schema_3_file_of_another_scheme_is_refused() {
        let good = v3(&[p("aa", D1)]);
        assert_eq!(
            load_baseline_bytes(&file(Some(&good))).unwrap(),
            Accepted::of(vec![p("aa", D1)])
        );
        let scheme = format!(
            "\"fingerprintScheme\": \"{}\"",
            crate::engine::l5::fingerprint::FINGERPRINT_SCHEME
        );
        assert_eq!(good.matches(&scheme).count(), 1, "precondition");
        for (case, bad) in [
            (
                "al-sem/v1",
                good.replace(&scheme, "\"fingerprintScheme\": \"al-sem/v1\""),
            ),
            ("missing", good.replace(&format!("  {scheme},\n"), "")),
            (
                "not a string",
                good.replace(&scheme, "\"fingerprintScheme\": 2"),
            ),
        ] {
            assert_ne!(bad, good, "{case}: the break applied");
            assert!(
                load_baseline_bytes(&file(Some(&bad))).is_err(),
                "{case}: read"
            );
            assert!(
                matches!(
                    update_baseline(&file(Some(&bad)), &run()),
                    Err(Refusal::Malformed(_))
                ),
                "{case}: update"
            );
        }
    }

    /// Malformed, inconsistent and unknown-version files are refused (exit 2);
    /// another universe or primary app is refused (exit 3); a missing file is
    /// written. A refusal returns no bytes, so nothing is written.
    ///
    /// Mutation (2026-11-20): the "not in 'fingerprints'" check deleted -> the
    /// inconsistent file is accepted (red); restored, green.
    /// Mutation (2026-11-20): the stamp comparison deleted -> the single-app
    /// update of a cross-app file is accepted (red); restored, green.
    /// Red proof (ENG-154 notes): the reverse check in `read_old` deleted -> "a
    /// fingerprint with no entry" is accepted (red).
    #[test]
    fn bad_and_foreign_files_are_refused() {
        let good = v3(&[p("aa", D1)]);
        let malformed = [
            ("not json", "nope".to_string()),
            (
                "unknown version",
                good.replace("\"schemaVersion\": \"3\"", "\"schemaVersion\": \"4\""),
            ),
            (
                "boolean version",
                good.replace("\"schemaVersion\": \"3\"", "\"schemaVersion\": true"),
            ),
            (
                "numeric version 3",
                good.replace("\"schemaVersion\": \"3\"", "\"schemaVersion\": 3"),
            ),
            (
                "bodiedApps not strings",
                good.replace(&format!("    \"{BODIED}\""), "    7"),
            ),
            (
                "fingerprint not a string",
                good.replace(
                    "\"fingerprints\": [\n    \"aa\"",
                    "\"fingerprints\": [\n    7",
                ),
            ),
            (
                "bad scope",
                good.replace("\"primary\"\n", "\"elsewhere\"\n"),
            ),
            (
                "inconsistent",
                good.replace(
                    "\"fingerprints\": [\n    \"aa\"\n  ]",
                    "\"fingerprints\": []",
                ),
            ),
            // ENG-154: the reverse check (a hand edit; an update always writes the entry).
            (
                "a fingerprint with no entry",
                good.replace(
                    "\"fingerprints\": [\n    \"aa\"\n  ]",
                    "\"fingerprints\": [\n    \"aa\",\n    \"zz\"\n  ]",
                ),
            ),
            // ENG-154: every schema-3 field is required (the schema-2 era's optional
            // `bodiedApps`/`loadedApps` were written by every schema-3 writer).
            (
                "bodiedApps missing",
                good.replace(
                    &format!("  \"bodiedApps\": [\n    \"{BODIED}\"\n  ],\n"),
                    "",
                ),
            ),
        ];
        for (case, bad) in malformed {
            assert_ne!(bad, good, "{case}: the break applied");
            assert!(
                matches!(
                    update_baseline(&file(Some(&bad)), &run()),
                    Err(Refusal::Malformed(_))
                ),
                "{case}"
            );
        }
        let mut single = run();
        single.universe = "single-app";
        let mut other_app = run();
        other_app.primary_app = "22222222-2222-2222-2222-222222222222".to_string();
        for (case, r) in [("--single-app", single), ("other app", other_app)] {
            assert!(
                matches!(
                    update_baseline(&file(Some(&good)), &r),
                    Err(Refusal::OtherRun(_))
                ),
                "{case}"
            );
        }
        let u = update_baseline(&file(None), &run()).expect("a missing file is new");
        assert_eq!(text(&u), v3(&[]));
    }

    /// The counts on stderr and in `payload.summary.baselineUpdate`, by reason.
    #[test]
    fn kept_unchecked_counts_by_reason() {
        let old = v3(&[
            p("aa", D3),
            p("bb", D3),
            e("cc", D1, EntryScope::Dependency),
            p("dd", D1),
        ]);
        let mut r = run();
        r.selected = set(&[D1]);
        r.complete = set(&[D1]);
        r.shown = vec![p("ff", D1)];
        r.before_filters = r.shown.clone();
        let u = update(&old, &r);
        assert_eq!(
            u.stderr_line().as_deref(),
            Some("al-sem: baseline: kept 3 entries unchecked: 2 detector not run, 1 out of scope")
        );
        assert_eq!(
            u.to_json(),
            serde_json::json!({
                "written": 4, "dropped": 1, "added": 1,
                "keptUnchecked": {"detectorNotRun": 2, "outOfScope": 1}
            })
        );
    }

    /// A seen fingerprint's entries are replaced by the run's own: an old
    /// `dependency` row whose finding is now primary is written `primary`
    /// (review, Fable 4), so a later primary run can prune it.
    ///
    /// Mutation (2026-11-20): the seen arm pushes the old rows instead of
    /// `found` -> the `dependency` row is kept (red); restored, green.
    #[test]
    fn a_seen_fingerprint_takes_the_runs_entries() {
        let old = v3(&[e("aa", D1, EntryScope::Dependency)]);
        let mut r = run();
        r.before_filters = vec![p("aa", D1)];
        let u = update(&old, &r);
        assert_eq!(text(&u), v3(&[p("aa", D1)]));
    }

    /// A dependency the file knew with source and the run lacks the body of
    /// (symbol-only now, or not found) stops pruning, and the file keeps it in
    /// `bodiedApps`. A dependency without a body that the file never knew with
    /// one is accepted: `a_fixed_finding_is_dropped` prunes beside the
    /// symbol-only "opaque-dep". (Since ENG-154 every schema-3 file has the key;
    /// one without it is refused: `bad_and_foreign_files_are_refused`.)
    ///
    /// Mutation (2026-11-20): the intersection test removed from
    /// `update_baseline` -> the stale entry is dropped (red); restored, green.
    /// Mutation (2026-11-20): the written list made the run's bodied apps only
    /// (no union) -> the lost body is dropped from the header (red); restored,
    /// green.
    #[test]
    fn a_lost_body_stops_pruning_a_new_unbodied_app_does_not() {
        let old = v3(&[p("aa", D1)]);
        let mut r = run();
        r.dependencies.bodied = set(&[]);
        r.dependencies.symbol_only = set(&[OPAQUE, BODIED]);
        let u = update(&old, &r);
        assert_eq!(text(&u), old, "kept, the lost body still listed");
        assert_eq!(reasons(&u), vec![("inputsNotWhole", 1)]);
    }

    /// TLS-106 (review r3, sol): a dependency the file's runs found only
    /// symbol-only, and this run cannot find at all, lost what its symbols gave
    /// (d17's version drift): it stops pruning, and the file keeps it in
    /// `loadedApps`. A dependency the file never found, missing now, is
    /// accepted; so is a new symbol-only one.
    ///
    /// Mutation (2026-11-20): the `lost_app` test removed from
    /// `update_baseline` -> the stale entry is dropped (red); restored, green.
    /// Mutation (2026-11-20): the written `loadedApps` made the run's found
    /// apps only (no file's list) -> the missing app leaves the header (red);
    /// restored, green.
    #[test]
    fn a_lost_symbol_only_app_stops_pruning_a_never_found_one_does_not() {
        let old = v3(&[p("aa", D1)]);
        let mut r = run();
        r.dependencies.symbol_only = set(&[]);
        r.dependencies.missing = set(&[OPAQUE]);
        let u = update(&old, &r);
        assert_eq!(text(&u), old, "kept, the lost app still listed");
        assert_eq!(reasons(&u), vec![("inputsNotWhole", 1)]);
        // Never found by the file's runs: missing now is accepted.
        let mut r = run();
        r.dependencies.missing = set(&["never-found"]);
        let u = update(&old, &r);
        assert_eq!(text(&u), v3(&[]), "pruned");
    }

    /// Duplicate rows in the old file count once and are written once
    /// (review, sol P2: the count must equal the entries kept).
    ///
    /// Mutation (2026-11-20): `entries.dedup()` in `read_old` removed -> the
    /// count reads 2 (red); restored, green.
    #[test]
    fn duplicate_rows_count_once() {
        let old = v3(&[p("aa", D3)]);
        let row = "    {\n      \"fingerprint\": \"aa\",\n      \"detector\": \
                   \"d3-missing-setloadfields\",\n      \"scope\": \"primary\"\n    }";
        assert_eq!(old.matches(row).count(), 1, "precondition: the row");
        let doubled = old.replace(row, &format!("{row},\n{row}"));
        let mut r = run();
        r.selected = set(&[D1]);
        let u = update(&doubled, &r);
        assert_eq!(text(&u), old);
        assert_eq!(reasons(&u), vec![("detectorNotRun", 1)]);
    }

    /// Versions (review, Fable 3, round 2; ENG-154): a version this alsem does not know
    /// (the string "4", the number 3, a boolean) is refused by a plain read and an
    /// update alike (schema 1 and 2: `old_scheme_files_are_refused_with_the_re_mint_steps`).
    ///
    /// Mutation (2026-11-20, round 2): `schema_of` accepting any number as
    /// schema 1 -> the number 3 is read (red); restored, green.
    #[test]
    fn unknown_versions_are_refused_by_a_read_and_an_update() {
        for unknown in [
            "{\"schemaVersion\": \"4\", \"fingerprints\": [\"aa\"]}",
            "{\"schemaVersion\": 3, \"fingerprints\": [\"aa\"]}",
            "{\"schemaVersion\": true, \"fingerprints\": [\"aa\"]}",
        ] {
            assert!(
                load_baseline_bytes(&file(Some(unknown))).is_err(),
                "{unknown}"
            );
            assert!(
                check_update_file(&file(Some(unknown))).is_err(),
                "{unknown}"
            );
        }
        assert!(check_update_file(&file(Some("nope"))).is_err());
        assert!(check_update_file(&file(None)).is_ok());
    }

    /// An empty `primaryApp` is not stamped: the first update with an id
    /// stamps it, never a refusal (review, Fable 5).
    ///
    /// Mutation (2026-11-20): the two `is_empty()` tests dropped from the
    /// stamp comparison -> the update is refused (red); restored, green.
    #[test]
    fn an_empty_primary_app_is_stamped_by_the_first_update_with_an_id() {
        let unstamped = v3(&[p("aa", D1)]).replace(APP, "");
        assert!(unstamped.contains("\"primaryApp\": \"\""), "precondition");
        let mut r = run();
        r.before_filters = vec![p("aa", D1)];
        let u = update(&unstamped, &r);
        assert_eq!(text(&u), v3(&[p("aa", D1)]));
    }
}
