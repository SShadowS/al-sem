//! `toConfidence` — port of al-sem `src/detectors/confidence.ts`.
//!
//! Maps a list of uncertainties to a [`FindingConfidence`]. Any uncertainty caps
//! `level` at `possible`. Uncertainty kinds that are valid `cappedBy` values
//! (directly or via the alias map) are listed in `cappedBy`; the others still cap
//! the level but appear only in `evidence`. `base_level` is never raised.
//!
//! For the R4-A wave (d4) the only call is `to_confidence(&[], "likely")` →
//! `{ level: "likely", evidence: [] }`. The full uncertainty-mapping path is
//! ported for fidelity even though no ported detector exercises it yet.

use std::sync::Arc;

use crate::engine::l4::summary::{Uncertainty, uncertainty_at};
use crate::engine::l5::finding::{ConfidenceEvidence, FindingConfidence};

/// ENG-287: a finding's confidence input, from the coverage record of each
/// root's cone (ENG-283's one hole rule, inherited through every callee, the
/// ones off the reported path included), one lite per reason, noted at the
/// root. A partial cone with no reason caps as `coverage-partial`, a routine
/// with no record as `coverage-unknown`: both cap with no label, as any kind
/// [`to_capped_by_kind`] does not know. Deduped by note, in root order.
///
/// d2, d3, d35, d46 and d48 read it, and d1 through [`loop_coverage_lites`]'s fallback (ENG-842:
/// d1 otherwise reads only the gaps inside its loop). Until ENG-287 they read only the
/// solver's uncertainty set along the walked path, which by design never lifts
/// a callee's call-site-local kinds to its callers. The walkers (d1, d2, d35,
/// d46, d48) still read that set too, through [`with_walked`]: the walker
/// follows edges the coverage cone does not carry (a `Maybe` method edge into a
/// table procedure that shadows a platform method,
/// [`crate::engine::l4::combined_graph::typed_cone_carries`]), and the solver
/// gives an interface edge `opaque-callee` even when the dispatch is closed. So
/// a finding never reads a higher level or fewer labels than the walk alone
/// gave (sol r1). The detector must declare `substrate::SUMMARIES` (an
/// undeclared one caps every finding as `coverage-unknown`; the
/// full-vs-minimal substrate parity test catches it) and `CORE_SUMMARIES`,
/// for the solver's `fixpoint-capped`, which is unioned in per root (d1's walk
/// starts below its loop routine, so the walk's set misses the root's own).
pub(crate) fn coverage_lites<'r>(
    ctx: &crate::engine::l5::detector_context::DetectorContext,
    roots: impl IntoIterator<Item = &'r str>,
) -> Vec<UncertaintyLite> {
    let mut out: Vec<UncertaintyLite> = Vec::new();
    for root in roots {
        let mut kinds: Vec<&str> = match ctx.summaries.get(root).and_then(|s| s.coverage.as_ref()) {
            None => vec!["coverage-unknown"],
            Some(c) if c.inherited_status.as_str() == "complete" => Vec::new(),
            Some(c) if c.reasons.is_empty() => vec!["coverage-partial"],
            Some(c) => c.reasons.iter().map(|r| r.as_str()).collect(),
        };
        // The solver's roles-fixpoint cap is no coverage reason but still a
        // limit of the analysis: keep it (the detector needs CORE_SUMMARIES).
        if ctx
            .uncertainty_view()
            .values_of(root)
            .any(|u| u.kind == "fixpoint-capped")
        {
            kinds.push("fixpoint-capped");
        }
        for k in kinds {
            let lite = UncertaintyLite::new(k, root);
            if !out.contains(&lite) {
                out.push(lite);
            }
        }
    }
    out
}

/// ENG-842: [`coverage_lites`] of a loop's routine, built only from the gaps that may run INSIDE
/// the loop (its body and what runs on each pass, [`sites_in_loop`](crate::engine::l5::site_order::sites_in_loop)),
/// or at a site the tree does not hold. A d1 finding claims that a database operation runs per
/// iteration; code after the loop cannot change that, nor can code before it (a record's
/// temporariness comes from its declaration or its callers, a RecordRef's table only when
/// nothing may rebind it; d1 claims nothing of row counts or filters). Review r1 (Opus).
///
/// Every source of the coverage fold (`capability_cone::coverage_cone_for_scc`) is attributed
/// by structure: the routine's own gaps (its uncertainty edges, live sites only), each
/// `object-run-unresolved` typed edge at its site, and the cone of each callee it calls (its
/// typed edges, `cone_by_from`; a callee with no record caps as `coverage-unknown`, a partial
/// cone with no reason as `coverage-partial`: safe over-caps the fold itself does not add). An
/// in-loop call into the routine's own recursion caps with that callee's whole cone, which holds
/// the routine's: also a safe over-cap, kept on purpose. Today's read ([`coverage_lites`]) whenever that
/// cannot hold: no coverage reasons to attribute, a body hole of its own
/// (`direct_coverage_gap`: no body, an unfinished parse), two or more rows under its id, no
/// tree or no single loop node at `loop_range`, a gap or a typed edge with no site, or a reason
/// of the routine's record that no site gave (a cross-check).
pub(crate) fn loop_coverage_lites(
    ctx: &crate::engine::l5::detector_context::DetectorContext,
    routine: &crate::program::model::workspace::ModelRoutine,
    loop_range: (u32, u32, u32, u32),
    cone_by_from: &std::collections::HashMap<
        &str,
        Vec<&crate::engine::l4::combined_graph::TypedEdge>,
    >,
) -> Vec<UncertaintyLite> {
    use crate::engine::l4::capability_cone::site_of;
    use std::collections::BTreeSet;
    let rid = routine.id.as_str();
    let whole = coverage_lites(ctx, [rid]);
    let Some(cov) = ctx.summaries.get(rid).and_then(|s| s.coverage.as_ref()) else {
        return whole;
    };
    if whole.is_empty()
        || cov.reasons.is_empty()
        || crate::engine::l4::capability_cone::direct_coverage_gap(routine).is_some()
        || ctx.arm_rows.rows_or(rid, routine).len() > 1
    {
        return whole;
    }
    let Some((inside, in_tree)) = routine
        .statement_tree
        .as_deref()
        .and_then(|t| crate::engine::l5::site_order::sites_in_loop(t, loop_range))
    else {
        return whole;
    };
    // The coverage fold's dead-site rule (`DeadSites`) on this one row: a call site counts
    // under its own id and its operation id.
    let cs_of_op: std::collections::HashMap<&str, &str> = routine
        .call_sites
        .iter()
        .map(|c| (c.operation_id.as_str(), c.id.as_str()))
        .collect();
    // The fold's own dead-site rule, on this one row (a collided id fell back above).
    let dead = crate::engine::l4::capability_cone::DeadSites::of(std::slice::from_ref(routine));
    let mut all: BTreeSet<String> = BTreeSet::new();
    let mut kept: BTreeSet<String> = BTreeSet::new();
    let mut add = |site: &str, kinds: &mut dyn Iterator<Item = &str>| {
        // A call's own gap (a dynamic dispatch) is keyed by its operation id; the tree's call
        // node holds the call-site id.
        let site = match cs_of_op.get(site) {
            Some(cs) if !in_tree.contains(site) => cs,
            _ => site,
        };
        let caps = inside.contains(site) || !in_tree.contains(site);
        for k in kinds {
            all.insert(k.to_string());
            if caps {
                kept.insert(k.to_string());
            }
        }
    };
    for u in ctx.own_uncertainty_edges(rid) {
        let Some(site) = site_of(&u.callsite_id, &u.operation_id) else {
            return whole;
        };
        if !dead.contains(rid, Some(site)) {
            add(site, &mut std::iter::once(u.kind.as_str()));
        }
    }
    for e in cone_by_from.get(rid).map_or(&[][..], Vec::as_slice) {
        let Some(site) = site_of(&e.callsite_id, &e.operation_id) else {
            return whole;
        };
        if dead.contains(rid, Some(site)) {
            continue;
        }
        if e.kind == "object-run-unresolved" {
            add(site, &mut std::iter::once("object-run-unresolved"));
            continue;
        }
        // The fold skips a typed edge with no target too.
        let Some(to) = &e.to else {
            continue;
        };
        match ctx
            .summaries
            .get(to.as_str())
            .and_then(|s| s.coverage.as_ref())
        {
            None => add(site, &mut std::iter::once("coverage-unknown")),
            Some(c) if c.inherited_status.as_str() == "complete" => {}
            Some(c) if c.reasons.is_empty() => add(site, &mut std::iter::once("coverage-partial")),
            Some(c) => add(site, &mut c.reasons.iter().map(|r| r.as_str())),
        }
    }
    if !cov.reasons.iter().all(|r| all.contains(r.as_str())) {
        return whole;
    }
    let mut out: Vec<UncertaintyLite> = kept
        .into_iter()
        .map(|k| UncertaintyLite::new(&k, rid))
        .collect();
    out.extend(whole.into_iter().filter(|l| l.kind() == "fixpoint-capped"));
    out
}

/// ENG-287 sol r1: a walker's confidence input: the walk's own solver lites
/// first (the read before ENG-287, in its order), then each coverage lite not
/// among them. Never fewer caps than either part.
pub(crate) fn with_walked(
    mut walked: Vec<UncertaintyLite>,
    coverage: &[UncertaintyLite],
) -> Vec<UncertaintyLite> {
    for l in coverage {
        if !walked.contains(l) {
            walked.push(l.clone());
        }
    }
    walked
}

/// The `Uncertainty` kinds that are also valid `cappedBy` values
/// (`VALID_CAPPED_BY` in confidence.ts).
const VALID_CAPPED_BY: &[&str] = &[
    "unresolved-call",
    "opaque-callee",
    "dynamic-dispatch",
    "parse-incomplete",
    "version-mismatch",
];

/// A minimal Uncertainty for the confidence mapper. al-sem's `Uncertainty` is a
/// discriminated union carrying a `kind` plus one id field (callsiteId /
/// operationId / routineId). The mapper only reads `kind` (for cappedBy) and the
/// id (for the evidence note) — this carries exactly that subset.
///
/// **Both fields are `Arc<str>`, and the note is materialised HERE rather than
/// in the mapper.** `d1`'s cohort path turns ~3.1k distinct uncertainties into
/// 7.4M evidence records on Base App 8020; interning the note at the *value*
/// means [`crate::engine::l5::detector_context::UncertaintyIndex`] can hold one
/// `UncertaintyLite` per distinct uncertainty and hand out clones, so a record
/// costs two refcount bumps and no allocation. The four low-volume producers
/// (d2/d3/d46/d48) call [`Self::new`] per record, which is one allocation
/// *fewer* than the `{kind: String, at: String}` pair it replaces.
///
/// **Both fields are PRIVATE, and that is load-bearing rather than tidiness.**
/// Before the note existed as a field, [`to_confidence`] derived it with a
/// single `format!`, so no caller could produce a note that did not have the
/// `"<kind> at <id>"` shape — the invariant was structural. Moving the `format!`
/// up to [`Self::new`] kept the single production site but would, with a `pub`
/// field, let any caller write `UncertaintyLite { note: <anything> }` and have
/// that text flow unmodified into `ConfidenceEvidence.note` → `StableEvidence`
/// → every golden. Keeping the fields private restores the guarantee: the two
/// constructors below are the only way to obtain one, so the format is again
/// enforced by the type rather than by a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncertaintyLite {
    kind: Arc<str>,
    /// The evidence note text, `"<kind> at <id>"` — the exact `String` that
    /// reaches `StableEvidence.note`, built once per distinct uncertainty and
    /// shared by every [`ConfidenceEvidence`] this uncertainty produces.
    note: Arc<str>,
}

impl UncertaintyLite {
    /// ⟨census⟩ Heap bytes of this lite's two shared strings. Diagnostic only —
    /// charged once per DISTINCT uncertainty, which is the point of interning it.
    pub(crate) fn census_heap_bytes(&self) -> u64 {
        self.kind.len() as u64 + self.note.len() as u64 + 32
    }

    /// Build from a `kind` and the descriptive id it is reported *at*
    /// (callsiteId | operationId | routineId).
    ///
    /// The `format!` is the ONE place the evidence note text is produced; it was
    /// previously inlined in [`to_confidence`] and run once per evidence record
    /// instead of once per distinct uncertainty. Same format string, same
    /// arguments, same bytes.
    pub fn new(kind: &str, at: &str) -> Self {
        Self {
            kind: Arc::from(kind),
            note: Arc::from(format!("{kind} at {at}")),
        }
    }

    /// Build from a full [`Uncertainty`], taking the id under
    /// [`uncertainty_at`]'s `callsiteId → operationId → routineId` precedence —
    /// the same precedence
    /// [`crate::engine::l4::summary::uncertainty_key`] de-dups by.
    pub fn of(u: &Uncertainty) -> Self {
        Self::new(&u.kind, uncertainty_at(u))
    }

    /// The uncertainty's `kind` — read by [`to_confidence`] for the `cappedBy`
    /// mapping. An accessor rather than a `pub` field so the note-format
    /// invariant above stays structural.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The materialised evidence note. Read by [`to_confidence`] only, which
    /// clones the handle into every record it emits.
    pub fn note(&self) -> &Arc<str> {
        &self.note
    }
}

/// Map an uncertainty kind or a coverage reason onto existing `cappedBy` values
/// (`UNCERTAINTY_TO_CAPPED_BY` alias map in confidence.ts, plus ENG-287's
/// coverage reasons).
///
/// ENG-287: `interface-open-world` carries `opaque-callee` too. Before, the
/// solver set gave an interface call with an implementer both labels: the
/// open-world edge's, and an `opaque-callee` for the `interface` edge. The
/// coverage record keeps only the reason. A to-less dynamic run
/// (`dynamic-dispatch`, `object-run-unresolved`) had no edge, so it keeps one
/// label. `opaque-dependency` is the coverage record's name for a routine with
/// no body (the solver's `opaque-body`, and its `opaque-callee` for a call to
/// one).
fn alias_capped_by(kind: &str) -> &'static [&'static str] {
    match kind {
        "ambiguous-overload" | "member-not-found" => &["unresolved-call"],
        // ENG-679: a method call that may bind a table procedure the cone does not follow.
        crate::engine::l4::combined_graph::METHOD_MAYBE_NOT_FOLLOWED => &["unresolved-call"],
        // ENG-1026: a call that holds an `#if`: another build may call something else.
        crate::engine::l4::combined_graph::CALL_VARIES_BY_BUILD => &["unresolved-call"],
        // ENG-78: a statement with an `#if` inside: another build may run something else.
        crate::engine::l4::combined_graph::STATEMENT_VARIES_BY_BUILD => &["unresolved-call"],
        // ENG-1186: a routine whose names mean something else in another build.
        k if crate::program::model::workspace::NamesVary::of_reason(k).is_some() => {
            &["unresolved-call"]
        }
        // ENG-266: a platform call the resolver could not bind.
        "binding-undecided" => &["unresolved-call"],
        "external-target" | "missing-dep-package" => &["opaque-callee"],
        // #22: a symbol-only routine's own body is unseen, like an opaque callee's.
        "opaque-body" | "opaque-dependency" => &["opaque-callee"],
        "interface-open-world" => &["dynamic-dispatch", "opaque-callee"],
        "dynamic-dispatch" | "object-run-unresolved" => &["dynamic-dispatch"],
        "unreadable-event-subscriber" => &["dynamic-dispatch"],
        // ENG-06: a record op on a table not known may run any table's triggers.
        "record-table-unresolved" => &["dynamic-dispatch"],
        // ENG-1126: a page's save that may run its triggers or nothing.
        crate::engine::l4::combined_graph::PAGE_SAVE_UNDECIDED => &["dynamic-dispatch"],
        // ENG-593: code the parser lost may run here.
        "source-lost" => &["parse-incomplete"],
        // ENG-312 4b: an object run whose expressions the engine does not follow.
        "expression-not-followed" => &["opaque-callee"],
        _ => &[],
    }
}

/// `toCappedByKind` — alias mapping first, then identity against
/// `VALID_CAPPED_BY`.
///
/// Returns `&'static str`s *from* those tables rather than fresh `String`s:
/// the answer is from a five-value closed set either way, and a finding with
/// hundreds of uncertainties (max measured: 893) would otherwise allocate one
/// `String` per uncertainty only for the `BTreeSet` to drop all but the distinct
/// few. Byte-identical — the identity arm returns the table entry that compared
/// equal to `kind`.
fn to_capped_by_kind(kind: &str) -> impl Iterator<Item = &'static str> {
    let alias = alias_capped_by(kind);
    let identity = alias
        .is_empty()
        .then(|| VALID_CAPPED_BY.iter().copied().find(|&v| v == kind))
        .flatten();
    alias.iter().copied().chain(identity)
}

/// Port of `toConfidence`. Empty `uncertainties` ⇒ `{ level: base_level,
/// evidence: [] }`. Otherwise level is capped at `possible`, `cappedBy` carries
/// the sorted valid-mapped kinds (absent when none mapped), and `evidence`
/// carries `"<kind> at <id>"` notes in input order.
pub fn to_confidence(uncertainties: &[UncertaintyLite], base_level: &str) -> FindingConfidence {
    if uncertainties.is_empty() {
        return FindingConfidence {
            level: base_level.to_string(),
            capped_by: None,
            evidence: Vec::new(),
        };
    }

    // Sorted, de-duped capped-by set (al-sem `new Set(...).sort()`). `&str`'s
    // `Ord` is byte order, exactly as `String`'s is, so the emitted order is
    // unchanged by holding borrows here.
    let mut capped_by_set: std::collections::BTreeSet<&'static str> =
        std::collections::BTreeSet::new();
    for u in uncertainties {
        capped_by_set.extend(to_capped_by_kind(u.kind()));
    }
    let capped_by = if capped_by_set.is_empty() {
        None
    } else {
        Some(capped_by_set.into_iter().map(str::to_string).collect())
    };

    // Each record shares the uncertainty's already-materialised note: one
    // refcount bump, no allocation, and no stored `source` (there is one source
    // value in the engine and the projection re-materialises it). See
    // [`ConfidenceEvidence`]'s doc for why both matter at 7.4M records.
    let evidence = uncertainties
        .iter()
        .map(|u| ConfidenceEvidence {
            note: Some(Arc::clone(u.note())),
        })
        .collect();

    FindingConfidence {
        level: "possible".to_string(),
        capped_by,
        evidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_uncertainties_keeps_base_level_and_empty_evidence() {
        let c = to_confidence(&[], "likely");
        assert_eq!(c.level, "likely");
        assert!(c.capped_by.is_none());
        assert!(c.evidence.is_empty());
    }

    #[test]
    fn any_uncertainty_caps_to_possible() {
        let c = to_confidence(
            &[UncertaintyLite::new("interface-dispatch", "r/cs0")],
            "likely",
        );
        assert_eq!(c.level, "possible");
        // interface-dispatch is NOT a valid cappedBy → only evidence.
        assert!(c.capped_by.is_none());
        assert_eq!(c.evidence.len(), 1);
        assert_eq!(
            c.evidence[0].note.as_deref(),
            Some("interface-dispatch at r/cs0")
        );
    }

    #[test]
    fn alias_and_identity_capped_by_sorted_unique() {
        let c = to_confidence(
            &[
                UncertaintyLite::new("external-target", "r/cs1"),
                UncertaintyLite::new("parse-incomplete", "r"),
                UncertaintyLite::new("external-target", "r/cs2"),
            ],
            "confirmed",
        );
        assert_eq!(c.level, "possible");
        assert_eq!(
            c.capped_by,
            Some(vec![
                "opaque-callee".to_string(),
                "parse-incomplete".to_string()
            ])
        );
        assert_eq!(c.evidence.len(), 3);
    }

    /// #22: a symbol-only routine's `opaque-body` caps like an opaque callee,
    /// rather than reaching a finding only as uncapped evidence.
    #[test]
    fn opaque_body_caps_as_opaque_callee() {
        let c = to_confidence(&[UncertaintyLite::new("opaque-body", "r")], "likely");
        assert_eq!(c.level, "possible");
        assert_eq!(c.capped_by, Some(vec!["opaque-callee".to_string()]));
    }

    /// ENG-1186: what depends on the build may call something al-sem did not follow.
    #[test]
    fn names_that_vary_by_build_cap_as_an_unresolved_call() {
        for why in crate::program::model::workspace::NamesVary::ALL {
            let c = to_confidence(&[UncertaintyLite::new(why.kind(), "r")], "likely");
            assert_eq!(c.level, "possible");
            assert_eq!(c.capped_by, Some(vec!["unresolved-call".to_string()]));
        }
    }

    /// `UncertaintyLite::of` must take the id under the SAME
    /// `callsiteId → operationId → routineId` precedence
    /// `uncertainty_key` de-dups by, including the `""` fallback when all three
    /// are absent — that identity is what licenses `d1` carrying its cohort
    /// unions as ids into a table keyed by `uncertainty_key`.
    #[test]
    fn lite_of_uncertainty_matches_the_uncertainty_key_precedence() {
        use crate::engine::l4::summary::{Uncertainty, uncertainty_key};
        let mk = |cs: Option<&str>, op: Option<&str>, rt: Option<&str>| Uncertainty {
            kind: "opaque-callee".to_string(),
            callsite_id: cs.map(str::to_string),
            operation_id: op.map(str::to_string),
            routine_id: rt.map(str::to_string),
            interface_name: None,
        };
        for u in [
            mk(Some("r/cs0"), Some("r/op0"), Some("r")), // callsite wins
            mk(None, Some("r/op0"), Some("r")),          // then operation
            mk(None, None, Some("r")),                   // then routine
            mk(None, None, None),                        // then ""
        ] {
            let lite = UncertaintyLite::of(&u);
            let (k, at) = uncertainty_key(&u)
                .split_once('|')
                .map(|(k, at)| (k.to_string(), at.to_string()))
                .expect("uncertainty_key is kind|at");
            assert_eq!(lite.kind(), k);
            assert_eq!(&**lite.note(), format!("{k} at {at}"));
        }
    }

    /// `ConfidenceEvidence` is the 7.4M-record type; every word of it is 56.6 MiB
    /// of live heap on Base App 8020. This pins the representation the saving
    /// rests on — two words, i.e. an `Option<Arc<str>>` and NOTHING else. A
    /// future edit that puts a `source` (or any other field) back fails here
    /// rather than silently costing 113 MiB.
    #[test]
    fn confidence_evidence_stays_two_words_wide() {
        assert_eq!(
            std::mem::size_of::<ConfidenceEvidence>(),
            2 * std::mem::size_of::<usize>(),
            "ConfidenceEvidence must stay just an Option<Arc<str>> — see its doc"
        );
    }

    /// ENG-287: the coverage record's reasons carry the labels the solver set
    /// gave the same holes: an interface call both of its labels, a to-less
    /// dynamic run one, a routine with no body `opaque-callee`; a partial cone
    /// with no reason caps with no label, as any kind the map does not know.
    #[test]
    fn eng287_coverage_reasons_keep_todays_labels() {
        for (reason, want) in [
            (
                "interface-open-world",
                vec!["dynamic-dispatch", "opaque-callee"],
            ),
            ("dynamic-dispatch", vec!["dynamic-dispatch"]),
            ("object-run-unresolved", vec!["dynamic-dispatch"]),
            ("opaque-dependency", vec!["opaque-callee"]),
            ("missing-dep-package", vec!["opaque-callee"]),
            ("external-target", vec!["opaque-callee"]),
            ("binding-undecided", vec!["unresolved-call"]),
            ("ambiguous-overload", vec!["unresolved-call"]),
            ("member-not-found", vec!["unresolved-call"]),
            ("unresolved-call", vec!["unresolved-call"]),
            ("record-table-unresolved", vec!["dynamic-dispatch"]),
            ("page-save-undecided", vec!["dynamic-dispatch"]),
            ("unreadable-event-subscriber", vec!["dynamic-dispatch"]),
            ("parse-incomplete", vec!["parse-incomplete"]),
            ("source-lost", vec!["parse-incomplete"]),
            ("coverage-partial", vec![]),
            ("coverage-unknown", vec![]),
            ("fixpoint-capped", vec![]),
        ] {
            let c = to_confidence(&[UncertaintyLite::new(reason, "r")], "likely");
            assert_eq!(c.level, "possible", "{reason}");
            let got: Vec<String> = c.capped_by.unwrap_or_default();
            assert_eq!(got, want, "{reason}");
        }
    }

    const ENG287_TABLE: &str = r#"
table 50287 "E287 Cust"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Name; Text[100]) { }
        field(3; Address; Text[100]) { }
    }
    keys { key(PK; "No.") { } }
}

interface "E287 IOpen"
{
    procedure Ping();
}
"#;

    /// The inline app: the shared table and interface, plus `src`.
    fn eng287_model(src: &str) -> crate::program::model::workspace::Model {
        crate::engine::l5::test_support::inline_model(&[
            ("src/Tab.al", ENG287_TABLE),
            ("src/Code.al", src),
        ])
    }

    /// One detector's findings over an inline app.
    fn eng287_findings(src: &str, detector: &str) -> Vec<crate::engine::l5::finding::Finding> {
        eng287_findings_of(&eng287_model(src), detector)
    }

    /// One detector's findings over `model`.
    fn eng287_findings_of(
        model: &crate::program::model::workspace::Model,
        detector: &str,
    ) -> Vec<crate::engine::l5::finding::Finding> {
        let selected: Vec<_> = crate::engine::l5::detectors::registered_detectors()
            .into_iter()
            .filter(|d| d.name == detector)
            .collect();
        assert_eq!(selected.len(), 1, "{detector} is registered");
        crate::engine::l5::registry::run_detectors(model, &selected)
            .findings
            .into_iter()
            .filter(|f| f.detector == detector)
            .collect()
    }

    /// `Side` calls an interface with no implementer: an `interface-open-world`
    /// hole, a call-site-local kind the solver never lifts to `Side`'s callers.
    const ENG287_SIDE: &str = r#"
    procedure Side()
    var
        Open: Interface "E287 IOpen";
    begin
        Open.Ping();
    end;
"#;

    /// ENG-287 through d1: `Run`'s loop reaches `Touch`'s `FindFirst`; the loop
    /// also calls `Side` (ENG-842: inside it, where a gap still caps), which is
    /// NOT on the reported path and holds an
    /// open-world call. The finding reads `possible`, capped by the dispatch
    /// labels, from `Run`'s cone. Precondition: the path does not visit `Side`,
    /// and with no `Side()` call the same finding reads `likely` (the solver
    /// set's answer either way). Break: d1 reads the terminal routine's cone
    /// instead of the loop routine's -> `likely`.
    #[test]
    fn eng287_d1_caps_from_a_hole_off_the_reported_path() {
        let src = |call_side: &str| {
            format!(
                r#"codeunit 50288 "E287 D1"
{{
    procedure Run()
    var
        i: Integer;
    begin
        for i := 1 to 5 do begin
            Touch();
            {call_side}
        end;
    end;

    procedure Touch()
    var
        C: Record "E287 Cust";
    begin
        C.FindFirst();
    end;
{ENG287_SIDE}}}
"#
            )
        };
        let control = eng287_findings(&src(""), "d1-db-op-in-loop");
        assert_eq!(control.len(), 1, "precondition: one d1 finding");
        assert_eq!(
            control[0].confidence.level, "likely",
            "precondition: no hole, likely"
        );
        let found = eng287_findings(&src("Side();"), "d1-db-op-in-loop");
        assert_eq!(found.len(), 1, "one d1 finding");
        let f = &found[0];
        assert_eq!(f.id, control[0].id, "precondition: the same finding");
        // d1 stores no `evidence_path`; its path is the winner cohort's witness
        // (sol r1 P3: reading the stored field passed vacuously).
        let path = crate::engine::l5::finding::evidence_path_of(f);
        assert!(
            path.iter().any(|s| s.note.contains("Touch")),
            "precondition: the witness is read and reaches Touch: {path:#?}"
        );
        assert!(
            path.iter()
                .all(|s| !s.routine_id.contains("Side") && !s.note.contains("Side")),
            "precondition: the reported path does not visit Side: {path:#?}"
        );
        assert_eq!(f.confidence.level, "possible");
        assert_eq!(
            f.confidence.capped_by,
            Some(vec![
                "dynamic-dispatch".to_string(),
                "opaque-callee".to_string()
            ])
        );
    }

    /// ENG-287: d1 builds each loop routine's lites once and shares them. Two
    /// findings from two loop routines must keep their own: `RunA`'s loop calls
    /// `Side` (a hole), `RunB` does not. Break: share one loop's lites across
    /// findings (a wrong cache key) -> both read the same level.
    #[test]
    fn eng287_d1_each_loop_routine_keeps_its_own_confidence() {
        let src = format!(
            r#"codeunit 50290 "E287 D1 Two"
{{
    procedure RunA()
    var
        i: Integer;
    begin
        for i := 1 to 5 do begin
            TouchA();
            Side();
        end;
    end;

    procedure RunB()
    var
        i: Integer;
    begin
        for i := 1 to 5 do
            TouchB();
    end;

    procedure TouchA()
    var
        C: Record "E287 Cust";
    begin
        C.FindFirst();
    end;

    procedure TouchB()
    var
        C: Record "E287 Cust";
    begin
        C.FindFirst();
    end;
{ENG287_SIDE}}}
"#
        );
        let found = eng287_findings(&src, "d1-db-op-in-loop");
        assert_eq!(found.len(), 2, "precondition: one finding per terminal");
        let level_in = |touch: &str| {
            found
                .iter()
                .find(|f| f.root_cause.contains(&format!("in {touch},")))
                .unwrap_or_else(|| panic!("a finding in {touch}: {found:#?}"))
                .confidence
                .level
                .clone()
        };
        assert_eq!(level_in("TouchA"), "possible", "RunA's cone holds Side");
        assert_eq!(level_in("TouchB"), "likely", "RunB's cone is complete");
    }

    /// ENG-287 through d3: the routine retrieving `C` without `SetLoadFields`
    /// also calls `Side` (an open-world hole), so its advice reads `possible`
    /// with the dispatch labels; without the call, `likely` (d3 read no
    /// uncertainty before). Break: drop d3's coverage read -> `likely`.
    #[test]
    fn eng287_d3_caps_from_a_hole_in_its_routines_cone() {
        let src = |call_side: &str| {
            format!(
                r#"codeunit 50289 "E287 D3"
{{
    procedure MissingLoad()
    var
        C: Record "E287 Cust";
    begin
        {call_side}
        C.FindSet();
        if C.Name <> '' then
            C.Name := C.Name;
    end;
{ENG287_SIDE}}}
"#
            )
        };
        let control = eng287_findings(&src(""), "d3-missing-setloadfields");
        assert_eq!(control.len(), 1, "precondition: one d3 finding");
        assert_eq!(
            control[0].confidence.level, "likely",
            "precondition: likely"
        );
        let found = eng287_findings(&src("Side();"), "d3-missing-setloadfields");
        assert_eq!(found.len(), 1, "one d3 finding");
        assert_eq!(found[0].id, control[0].id, "precondition: the same finding");
        assert_eq!(found[0].confidence.level, "possible");
        assert_eq!(
            found[0].confidence.capped_by,
            Some(vec![
                "dynamic-dispatch".to_string(),
                "opaque-callee".to_string()
            ])
        );
    }

    /// The one routine of `model` named `name`.
    fn eng287_routine<'m>(
        model: &'m crate::program::model::workspace::Model,
        name: &str,
    ) -> &'m crate::program::model::workspace::ModelRoutine {
        let hits: Vec<_> = model
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == name)
            .collect();
        assert_eq!(hits.len(), 1, "one routine named {name}");
        hits[0]
    }

    /// sol r1 finding 1, its input: the table's own `Find` shadows the
    /// platform method, so `R.Find('-')` is a `Maybe` method edge.
    const ENG287_SHADOW: &str = r#"
table 50291 "E287 Target"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; "Target ID"; Integer) { }
    }
    keys { key(PK; "No.") { } }

    procedure Find(Which: Text): Boolean
    begin
        Codeunit.Run(Rec."Target ID");
        Commit();
        exit(false);
    end;
}

codeunit 50292 "E287 Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        R: Record "E287 Target";
    begin
        R.Find('-');
    end;
}
"#;

    /// sol r1 finding 1: d46's walk follows the `Maybe` method edge to the
    /// table's `Find`, which runs a codeunit by a runtime id and commits. The
    /// typed cone does not carry that edge. Since ENG-679 that dropped edge is a
    /// coverage hole (`method-maybe-not-followed`), so the trigger's coverage
    /// record reads partial (both hand-checked below); before, it read complete.
    /// The finding must keep the walk's `dynamic-dispatch` cap, as on master.
    /// Break: d46 reads the coverage record alone -> no `dynamic-dispatch` label.
    #[test]
    fn eng287_d46_keeps_the_walks_cap_behind_an_edge_the_cone_drops() {
        let model = eng287_model(ENG287_SHADOW);
        let trigger = eng287_routine(&model, "OnInstallAppPerCompany");
        let find = eng287_routine(&model, "Find");
        let edges: Vec<_> = model
            .calls
            .kept_edges()
            .iter()
            .filter(|e| e.from == trigger.id && e.to.as_deref() == Some(find.id.as_str()))
            .collect();
        assert_eq!(edges.len(), 1, "precondition: one edge to Find: {edges:#?}");
        assert!(
            !crate::engine::l4::combined_graph::typed_cone_carries(edges[0]),
            "precondition: the typed cone does not carry the edge: {:#?}",
            edges[0]
        );
        {
            let owned = crate::engine::l5::detector_context::build_detector_context(
                &model,
                crate::engine::l5::registry::substrate::ALL,
            );
            let ctx = owned.ctx();
            let cov = ctx
                .summaries
                .get(&trigger.id)
                .and_then(|s| s.coverage.as_ref())
                .expect("precondition: the trigger has a coverage record");
            // ENG-679: the edge the cone drops is a hole of its own.
            let reasons: Vec<&str> = cov.reasons.iter().map(AsRef::as_ref).collect();
            assert_eq!(
                (cov.inherited_status.as_str(), reasons.as_slice()),
                (
                    "partial",
                    &[crate::engine::l4::combined_graph::METHOD_MAYBE_NOT_FOLLOWED][..]
                ),
                "precondition: the trigger's cone marks the dropped edge: {cov:#?}"
            );
        }
        let found = eng287_findings_of(&model, "d46-commit-in-lifecycle");
        assert_eq!(found.len(), 1, "one d46 finding: {found:#?}");
        let f = &found[0];
        assert!(
            f.evidence_path.iter().any(|s| s.routine_id == find.id),
            "precondition: the walk passes Find: {:#?}",
            f.evidence_path
        );
        assert_eq!(f.confidence.level, "possible");
        assert!(
            f.confidence
                .capped_by
                .as_ref()
                .is_some_and(|c| c.iter().any(|l| l == "dynamic-dispatch")),
            "the walk's dynamic-dispatch stays: {:#?}",
            f.confidence
        );
    }

    /// A closed dispatch: the enum has one value and `Extensible = false`, and
    /// `Holder.Kind` binds an interface variable to it.
    const ENG287_CLOSED_DECLS: &str = r#"
interface "E287 IStrategy"
{
    procedure Ping();
}

codeunit 50294 "E287 Basic" implements "E287 IStrategy"
{
    procedure Ping()
    begin
    end;
}

enum 50293 "E287 Strategy" implements "E287 IStrategy"
{
    Extensible = false;

    value(0; Basic)
    {
        Implementation = "E287 IStrategy" = "E287 Basic";
    }
}

table 50296 "E287 Holder"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Kind; Enum "E287 Strategy") { }
    }
    keys { key(PK; "No.") { } }
}
"#;

    /// sol r1 finding 2, its input: `Strategy` dispatches through the closed
    /// enum, `Id` is a runtime integer.
    const ENG287_CLOSED_INSTALL: &str = r#"
codeunit 50295 "E287 Install Two"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        Holder: Record "E287 Holder";
        Strategy: Interface "E287 IStrategy";
        Id: Integer;
    begin
        Strategy := Holder.Kind;
        Strategy.Ping();
        Codeunit.Run(Id);
        Commit();
    end;
}
"#;

    /// sol r1 finding 2: the closed interface call is no coverage reason, so
    /// the trigger's record names only the dynamic run (hand-checked below).
    /// The finding must keep both of master's labels: `opaque-callee` (the
    /// solver's, for the interface edge) and `dynamic-dispatch`. Break: d46
    /// reads the coverage record alone -> `["dynamic-dispatch"]`.
    #[test]
    fn eng287_d46_keeps_the_closed_interface_label_beside_another_cap() {
        let model = eng287_model(&format!("{ENG287_CLOSED_DECLS}{ENG287_CLOSED_INSTALL}"));
        let trigger = eng287_routine(&model, "OnInstallAppPerCompany");
        let ping = eng287_routine(&model, "Ping");
        assert!(
            model.calls.kept_edges().iter().any(|e| e.from == trigger.id
                && e.dispatch_kind == crate::program::model::taxonomy::DispatchKind::Interface
                && e.to.as_deref() == Some(ping.id.as_str())),
            "precondition: the interface call resolves to Ping"
        );
        {
            let owned = crate::engine::l5::detector_context::build_detector_context(
                &model,
                crate::engine::l5::registry::substrate::ALL,
            );
            let ctx = owned.ctx();
            let cov = ctx
                .summaries
                .get(&trigger.id)
                .and_then(|s| s.coverage.as_ref())
                .expect("precondition: the trigger has a coverage record");
            let reasons: Vec<&str> = cov.reasons.iter().map(|r| r.as_str()).collect();
            assert!(
                reasons
                    .iter()
                    .all(|r| to_capped_by_kind(r).all(|l| l != "opaque-callee")),
                "precondition: no coverage reason labels opaque-callee: {reasons:?}"
            );
        }
        let found = eng287_findings_of(&model, "d46-commit-in-lifecycle");
        assert_eq!(found.len(), 1, "one d46 finding: {found:#?}");
        let c = &found[0].confidence;
        assert_eq!(c.level, "possible");
        assert_eq!(
            c.capped_by,
            Some(vec![
                "dynamic-dispatch".to_string(),
                "opaque-callee".to_string()
            ])
        );
    }

    /// The same class through d48: the loop's callee `Mid` makes a closed
    /// interface call and the HTTP call. `Mid`'s record is complete
    /// (hand-checked below), so the record alone would raise the finding to
    /// `likely`; the walk's `opaque-callee` keeps master's `possible`. Break:
    /// d48 reads the coverage record alone -> `likely`, no label.
    #[test]
    fn eng287_d48_keeps_the_walks_closed_interface_cap() {
        let src = format!(
            r#"{ENG287_CLOSED_DECLS}
codeunit 50297 "E287 Io Loop"
{{
    local procedure Mid()
    var
        Holder: Record "E287 Holder";
        Strategy: Interface "E287 IStrategy";
        Client: HttpClient;
        Req: HttpRequestMessage;
        Resp: HttpResponseMessage;
    begin
        Strategy := Holder.Kind;
        Strategy.Ping();
        Client.Send(Req, Resp);
    end;

    procedure Loop()
    var
        I: Integer;
    begin
        for I := 1 to 3 do
            Mid();
    end;
}}
"#
        );
        let model = eng287_model(&src);
        let mid = eng287_routine(&model, "Mid");
        {
            let owned = crate::engine::l5::detector_context::build_detector_context(
                &model,
                crate::engine::l5::registry::substrate::ALL,
            );
            let ctx = owned.ctx();
            let cov = ctx
                .summaries
                .get(&mid.id)
                .and_then(|s| s.coverage.as_ref())
                .expect("precondition: Mid has a coverage record");
            assert_eq!(
                cov.inherited_status.as_str(),
                "complete",
                "precondition: a closed dispatch is no coverage hole: {cov:#?}"
            );
        }
        let found = eng287_findings_of(&model, "d48-io-in-loop");
        assert_eq!(found.len(), 1, "one d48 finding: {found:#?}");
        let c = &found[0].confidence;
        assert_eq!(c.level, "possible");
        assert_eq!(c.capped_by, Some(vec!["opaque-callee".to_string()]));
    }

    /// ENG-570: `src("")` gives one `detector` finding, `likely`; `src("Side();")`
    /// gives the same one, `possible`, though its evidence does not visit
    /// `Side`: only the coverage record knows the hole.
    fn eng570_capped_by_a_hole_off_the_witness(detector: &str, src: impl Fn(&str) -> String) {
        let control = eng287_findings(&src(""), detector);
        assert_eq!(control.len(), 1, "precondition: one {detector} finding");
        assert_eq!(control[0].confidence.level, "likely", "precondition");
        let found = eng287_findings(&src("Side();"), detector);
        assert_eq!(found.len(), 1, "one {detector} finding");
        assert_eq!(found[0].id, control[0].id, "precondition: the same finding");
        let path = crate::engine::l5::finding::evidence_path_of(&found[0]);
        assert!(!path.is_empty(), "precondition: evidence");
        assert!(
            path.iter()
                .all(|s| !s.routine_id.contains("Side") && !s.note.contains("Side")),
            "precondition: the evidence does not visit Side: {path:#?}"
        );
        assert_eq!(found[0].confidence.level, "possible", "{detector}");
    }

    /// ENG-570, d46. Break: d46 drops `coverage_lites` -> `likely`.
    #[test]
    fn eng570_d46_reads_the_triggers_coverage() {
        eng570_capped_by_a_hole_off_the_witness("d46-commit-in-lifecycle", |side| {
            format!(
                r#"codeunit 50300 "E570 Install"
{{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    begin
        {side}
        Commit();
    end;
{ENG287_SIDE}}}
"#
            )
        });
    }

    /// ENG-570, d48. Break: d48 drops `coverage_lites` -> `likely`.
    #[test]
    fn eng570_d48_reads_the_callees_coverage() {
        eng570_capped_by_a_hole_off_the_witness("d48-io-in-loop", |side| {
            format!(
                r#"codeunit 50301 "E570 Io Loop"
{{
    procedure Loop()
    var
        I: Integer;
    begin
        for I := 1 to 3 do
            Mid();
    end;

    local procedure Mid()
    var
        Client: HttpClient;
        Req: HttpRequestMessage;
        Resp: HttpResponseMessage;
    begin
        Client.Send(Req, Resp);
        {side}
    end;
{ENG287_SIDE}}}
"#
            )
        });
    }

    /// ENG-570, d2: two subscribers touch the database, and only one holds the
    /// hole; both orders, so whichever is counted second is covered. Breaks: d2
    /// drops `coverage_lites`, or reads only the first of `counted` -> `likely`.
    #[test]
    fn eng570_d2_reads_every_counted_subscribers_coverage() {
        for hole_in_first in [true, false] {
            eng570_capped_by_a_hole_off_the_witness("d2-event-fanout-in-loop", |side| {
                let (one, two) = if hole_in_first {
                    (side, "")
                } else {
                    ("", side)
                };
                format!(
                    r#"codeunit 50302 "E570 Pub"
{{
    procedure RaiseInLoop()
    var
        I: Integer;
    begin
        for I := 1 to 3 do
            OnLine();
    end;

    [IntegrationEvent(false, false)]
    procedure OnLine()
    begin
    end;
}}
codeunit 50303 "E570 One"
{{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E570 Pub", 'OnLine', '', true, true)]
    local procedure HandleOne()
    var
        C: Record "E287 Cust";
    begin
        C.FindFirst();
        {one}
    end;
{ENG287_SIDE}}}
codeunit 50304 "E570 Two"
{{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E570 Pub", 'OnLine', '', true, true)]
    local procedure HandleTwo()
    var
        C: Record "E287 Cust";
    begin
        C.FindFirst();
        {two}
    end;
{ENG287_SIDE}}}
"#
                )
            });
        }
    }
}
