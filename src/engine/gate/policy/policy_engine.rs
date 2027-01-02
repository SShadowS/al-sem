//! Policy engine — port of al-sem `src/policy/policy-engine.ts`.
//!
//! Per rule (sorted by id) × routine (scope-filtered, sorted by id):
//!   1. applicability skip (when→false ⇒ no fact can satisfy ⇒ skip).
//!   2. structural except skip (except→true regardless of facts ⇒ exempt).
//!   3. coverage gate (BEFORE facts).
//!   4. fact loop (per fact: when→true && except not true → matched; when→unknown
//!      → sawUnknown).
//!   5. after: matchedFacts>0 → match finding; else sawUnknown → onUnknown
//!      (fail-closed ⇒ unknown finding; fail-open ⇒ pass).
//!
//! The 3 finding variants reuse the engine's existing `fingerprint_of`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::engine::gate::policy::not_fully_seen::NotFullySeen;
use crate::engine::gate::policy::policy_types::{
    NotJudged, PolicyDoc, Predicate, PredicateValue, Rule, RuleRunSummary,
};
use crate::engine::gate::policy::predicate_evaluator::{
    Tristate, evaluate_applicability, evaluate_result,
};
use crate::engine::gate::policy::predicate_fields::{
    FieldEvalContext, FieldIndexes, RuleFact, VIA_VALUES, WriteFact,
};
use crate::engine::gate::policy::unknown_names::UnknownNames;
use crate::engine::l4::capability_cone::{
    CapabilityExtra, CapabilityFact, ErrorMarker, capability_via_for_edge_kind,
    configured_fact_test, direct_coverage_gap, extra_is_possible,
};
use crate::engine::l4::combined_graph::TypedEdge;
use crate::engine::l4::inherited_facts::{FactRef, InheritedFacts, InheritedSlice};
use crate::engine::l5::cross_rules::UnseenCaller;
use crate::engine::l5::detectors::d65::{
    RuleKey, TableKey, applied, applied_as_written, check_before, checked_by_number, names_field,
    surely_without,
};
use crate::engine::l5::finding::{
    ConfidenceEvidence, Evidence, Finding, FindingConfidence, SourceAnchor,
};
use crate::engine::l5::fingerprint::FingerprintIndex;
use crate::engine::l5::full_summary::FullRoutineSummary;
use crate::engine::l5::rules_index::{FieldWriters, RulesIndex, Writer};
use crate::engine::l5::selector_index::{app_name, signature_text};
use crate::engine::line_base::shown;
use crate::engine::root_classification::{RootClassification, classification_per_id};
use crate::program::body::features::PCallSite;
use crate::program::impact_graph::configured_dispatch::{DISPATCHER, ONLY_CONFIGURED};
use crate::program::model::calls::{ConfiguredSites, PlatformSites, runs_by_build};
use crate::program::model::declaring::DeclaringObjects;
use crate::program::model::events::EventSymbol;
use crate::program::model::role::Role;
use crate::program::model::workspace::{Model, ModelEntities, ModelRoutine, ModelTable};

/// The full policy-run result (sans envelope). al-sem
/// `Omit<PolicyRunResult, "policySource"|"policyVersion">` plus the version/source
/// carried by [`PolicyRunResult`].
pub struct PolicyRunResult {
    pub policy_source: String,
    pub policy_version: i64,
    pub rule_summaries: Vec<RuleRunSummary>,
    pub findings: Vec<Finding>,
    /// ENG-809: per finding (`root_cause_key`) on a rule that asks for the HTTP method, the
    /// matched calls that only a configured workflow reaches; no entry without one.
    pub workflow: BTreeMap<String, WorkflowCalls>,
    /// Policy-stage diagnostics (rule-threw warnings). Always empty for the corpus
    /// (no rule throws under the goldens), but carried for envelope parity.
    pub diagnostics: Vec<PolicyDiagnostic>,
}

/// al-sem `Diagnostic` (the subset the policy engine emits).
pub struct PolicyDiagnostic {
    pub severity: String,
    pub stage: String,
    pub message: String,
}

/// `pickCoverage(rule, doc)`.
fn pick_coverage<'a>(rule: &'a Rule, doc: &'a PolicyDoc) -> &'a str {
    rule.require_coverage
        .as_deref()
        .or_else(|| {
            doc.defaults
                .as_ref()
                .and_then(|d| d.require_coverage.as_deref())
        })
        .unwrap_or("any")
}

/// `pickUnknown(rule, doc)`.
fn pick_unknown<'a>(rule: &'a Rule, doc: &'a PolicyDoc) -> &'a str {
    rule.on_unknown
        .as_deref()
        .or_else(|| doc.defaults.as_ref().and_then(|d| d.on_unknown.as_deref()))
        .unwrap_or("fail-closed")
}

/// `passesCoverageGate(coverageStatus, gate)`. NOTE: `coverage_status` is `None`
/// when there is no summary/coverage record (al-sem `undefined`). For gate=partial,
/// al-sem returns `coverageStatus !== "unknown"` — and `undefined !== "unknown"` is
/// TRUE, so a missing coverage PASSES the partial gate.
fn passes_coverage_gate(coverage_status: Option<&str>, gate: &str) -> bool {
    match gate {
        "any" => true,
        "partial" => coverage_status != Some("unknown"),
        // "complete"
        _ => coverage_status == Some("complete"),
    }
}

/// `factSortKey(f)`'s 8 fields, undefined→"". The key is their `|`-JOINED
/// byte order (`cmp_joined`), never a field-by-field order.
fn fact_sort_fields<'a>(f: &FactRef<'a>) -> [&'a str; 8] {
    [
        f.op(),
        f.resource_kind(),
        f.resource_id().unwrap_or(""),
        f.witness_operation_id().unwrap_or(""),
        f.confidence(),
        f.provenance(),
        f.via(),
        f.witness_callsite_id().unwrap_or(""),
    ]
}

/// Stable sort by `factSortKey`, compared in place (no key String per fact).
fn sort_facts(facts: &mut [FactRef<'_>]) {
    facts.sort_by(|a, b| {
        crate::engine::joined_key::cmp_joined(&fact_sort_fields(a), &fact_sort_fields(b))
    });
}

/// Select facts for a rule's `facts` mode. al-sem `selectFacts`.
///
/// The ONE consumer of RAW inherited facts (it matches their
/// `op`/`resource_kind`/`resource_id`/`confidence`/… fields against the rule
/// predicate). `direct` is the routine's direct facts, `raw` its inherited ones, by code and
/// (ENG-762) through a configured dispatch:
/// the policy view's witness pass (#160 step 6 Task 3, `View::raw`). Both are
/// borrowed: an inherited fact is read through its accessors and never
/// materialized (the loop is rule-outer, so a per-rule materialization would
/// clone every primary routine's inherited facts once per rule).
fn select_facts<'a>(
    rule: &Rule,
    direct: &'a [CapabilityFact],
    raw: impl IntoIterator<Item = InheritedSlice<'a>>,
) -> Vec<FactRef<'a>> {
    let direct = || direct.iter().map(FactRef::Direct);
    let raw = || {
        raw.into_iter()
            .flat_map(|s| s.iter())
            .map(FactRef::Inherited)
    };
    match rule.facts.as_deref().unwrap_or("any") {
        "direct" => direct().collect(),
        "inherited" => raw().collect(),
        // "any"
        _ => direct().chain(raw()).collect(),
    }
}

/// The model-input view the policy engine reads — built once per run from the
/// already-byte-parity model data. Owns the index maps + the per-routine summary
/// lookup + the fingerprint index.
pub struct PolicyModel<'a> {
    pub routines: &'a [ModelRoutine],
    pub field_indexes: FieldIndexes<'a>,
    pub summaries: &'a HashMap<String, FullRoutineSummary>,
    /// The raw inherited facts, by id, of at least the evaluated routines in
    /// `routines_with_facts_read` (the view's `Cell::Raw` under
    /// `WitnessRequest::primary().with_arms()`, narrowed to them).
    pub raw: &'a InheritedFacts,
    /// ENG-762: the program's configured-dispatch sites, which say which of a dispatcher's own
    /// facts sit in an arm.
    configured: Option<&'a ConfiguredSites>,
    pub fingerprint_index: FingerprintIndex<'a>,
    /// The pins' read of the writer index: `Some` only for a policy with a
    /// pin ([`PolicyDoc::has_pins`]), whose view filled `substrate::RULES`.
    pub pins: Option<PinIndex<'a>>,
    /// ENG-1243, ENG-704: a routine -> the overloads it may run, at any depth: the build chooses one, or it
    /// is not decided which one a call runs.
    may_run: HashMap<&'a str, HashSet<&'a str>>,
    /// What such an overload does itself, as its caller has it: inherited.
    done_there: HashMap<&'a str, Vec<CapabilityFact>>,
    /// A routine's steps towards such an overload: where each goes, and its `capability.via`.
    steps_there: HashMap<&'a str, Vec<(&'a str, &'static str)>>,
    /// The calls that run one of them, by caller.
    open_calls: HashMap<&'a str, Vec<OpenCall<'a>>>,
    /// The rows of the overloads.
    overloads: HashMap<&'a str, &'a ModelRoutine>,
    /// The call sites that are not decided, by id.
    open_sites: HashMap<&'a str, &'a PCallSite>,
    /// The loaded apps' rows, which name them.
    apps: &'a [serde_json::Value],
}

/// A call that runs one of several overloads.
struct OpenCall<'a> {
    ids: Vec<&'a str>,
    /// The call site, where it is not decided which one; `None`: the build chooses.
    site: Option<&'a str>,
}

/// One writer of one field, as a pin reads it: the field's names, the
/// writer's writes of it, and the rule keys it applies (d65's `applied`).
pub struct PinFact<'a> {
    pub table_id: &'a str,
    pub table: &'a str,
    pub field: &'a str,
    pub writer: &'a Writer,
    pub keys: Vec<RuleKey>,
    /// Those without the ones that only a link gives ([`applied_as_written`]).
    keys_as_written: Vec<RuleKey>,
    of: &'a FieldWriters,
}

/// The writer index as pins read it (rules-to-policy spec §2.1): per routine
/// (stable id), each field it writes, with the keys it applies there. The
/// keys are d65's, computed by d65's own `applied` over the same index d65
/// reads, so a pin and d65 agree on what a writer applies.
pub struct PinIndex<'a> {
    by_writer: HashMap<&'a str, Vec<PinFact<'a>>>,
    /// The cross-call walk was cut short: a writer with no matching key is
    /// unknown, not a violation.
    pub truncated: bool,
}

impl<'a> PinIndex<'a> {
    #[must_use]
    pub fn new(index: &'a RulesIndex) -> PinIndex<'a> {
        let mut by_writer: HashMap<&'a str, Vec<PinFact<'a>>> = HashMap::new();
        for f in &index.fields {
            let t = TableKey::of(f);
            for w in &f.writers {
                by_writer
                    .entry(w.stable_id.as_str())
                    .or_default()
                    .push(PinFact {
                        table_id: &f.table_id,
                        table: &f.table,
                        field: &f.field,
                        writer: w,
                        keys: applied(w, &t).into_keys().collect(),
                        keys_as_written: applied_as_written(w, &t).into_keys().collect(),
                        of: f,
                    });
            }
        }
        PinIndex {
            by_writer,
            truncated: index.truncated,
        }
    }

    /// The fields `routine` writes, in index order (table id, field).
    fn facts_of(&self, routine: &ModelRoutine) -> &[PinFact<'a>] {
        self.by_writer
            .get(routine.stable_routine_id.as_str())
            .map_or(&[], Vec::as_slice)
    }
}

impl<'a> PolicyModel<'a> {
    /// Build the model-input view. `event_names` is the (id → name) map for the
    /// `capability.resource.event.name` field; callers derive it from the event
    /// graph. `workspace` gives the object and table rows (`routines` is the
    /// evaluated subset); `declaring` is built over `workspace.objects`
    /// (#279: one per policy build).
    pub fn new(
        routines: &'a [ModelRoutine],
        workspace: &'a ModelEntities,
        declaring: DeclaringObjects<'a>,
        events: &'a [EventSymbol],
        root_classifications: &'a [crate::engine::root_classification::RootClassification],
        summaries: &'a HashMap<String, FullRoutineSummary>,
        raw: &'a InheritedFacts,
    ) -> Self {
        let root_kinds_by_routine_id = root_kinds_by_id(root_classifications, routines, &declaring);
        // G-5: REAL table wins an id collision with a tableextension stub.
        let tables_by_id: HashMap<&str, &ModelTable> =
            crate::program::model::workspace::table_by_id_preferring_real(&workspace.tables);
        let events_by_id: HashMap<&str, &str> = events
            .iter()
            .map(|e| (e.id.as_str(), e.event_name.as_str()))
            .collect();
        let field_indexes = FieldIndexes {
            declaring,
            root_kinds_by_routine_id,
            tables_by_id,
            events_by_id,
        };
        let fingerprint_index = FingerprintIndex::build(routines, &workspace.objects);
        PolicyModel {
            routines,
            field_indexes,
            summaries,
            raw,
            configured: None,
            fingerprint_index,
            pins: None,
            may_run: HashMap::new(),
            done_there: HashMap::new(),
            steps_there: HashMap::new(),
            open_calls: HashMap::new(),
            overloads: HashMap::new(),
            open_sites: HashMap::new(),
            apps: &[],
        }
    }

    /// The model with the calls that run one of several overloads: the build chooses it, or it is not
    /// decided which. `raw` must hold the facts of [`possible_overloads`] too. `all` is every routine of the
    /// model, `apps` the loaded apps' rows.
    #[must_use]
    pub fn with_calls(
        self,
        sites: &'a PlatformSites,
        cone: &'a [TypedEdge],
        all: &'a [ModelRoutine],
        apps: &'a [serde_json::Value],
    ) -> Self {
        let mut chosen = sites.chosen();
        let by_build = chosen.len();
        chosen.extend(
            (sites.undecided().iter()).map(|c| (&*c.from, c.ids.iter().map(|id| &**id).collect())),
        );
        if chosen.is_empty() {
            return self;
        }
        let ids: HashSet<&str> = chosen
            .iter()
            .flat_map(|(_, ids)| ids.iter().copied())
            .collect();
        let overloads = (all.iter())
            .filter(|r| ids.contains(r.id.as_str()))
            .map(|r| (r.id.as_str(), r))
            .collect();
        let open: HashSet<&str> = sites.undecided().iter().map(|c| &*c.site).collect();
        let open_from: HashSet<&str> = sites.undecided().iter().map(|c| &*c.from).collect();
        let open_sites = (all.iter())
            .filter(|r| open_from.contains(r.id.as_str()))
            .flat_map(|r| &r.call_sites)
            .filter(|cs| open.contains(cs.id.as_str()))
            .map(|cs| (cs.id.as_str(), cs))
            .collect();
        let mut open_calls: HashMap<&str, Vec<OpenCall>> = HashMap::new();
        let open_of = std::iter::repeat_n(None, by_build)
            .chain(sites.undecided().iter().map(|c| Some(&*c.site)));
        for ((from, ids), site) in chosen.iter().zip(open_of) {
            let ids = ids.clone();
            (open_calls.entry(*from).or_default()).push(OpenCall { ids, site });
        }
        let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
        for e in cone {
            if let Some(to) = e.to.as_deref() {
                callers.entry(to).or_default().push(&e.from);
            }
        }
        let may_run = runs_by_build(&chosen, |id| callers.get(id).cloned().unwrap_or_default());
        let done_there = (chosen.iter().flat_map(|(_, ids)| ids))
            .filter_map(|&id| {
                let facts = self.summaries.get(id)?.capability_facts_direct.iter();
                let inherited = facts.map(|f| CapabilityFact {
                    provenance: "inherited",
                    ..f.clone()
                });
                Some((id, inherited.collect()))
            })
            .collect();
        let mut steps_there: HashMap<&str, Vec<(&str, &'static str)>> = HashMap::new();
        // Only the build's come from an event; what is not decided is always a call.
        let events = (sites.chosen_events().iter().copied()).chain(std::iter::repeat(false));
        for ((from, ids), event) in chosen.iter().zip(events) {
            let via = if event { "event-dispatch" } else { "call" };
            let steps = steps_there.entry(*from).or_default();
            steps.extend(ids.iter().map(|&id| (id, via)));
        }
        for e in cone {
            if let Some(to) = e.to.as_deref().filter(|to| may_run.contains_key(to)) {
                let via = capability_via_for_edge_kind(&e.kind);
                steps_there.entry(&e.from).or_default().push((to, via));
            }
        }
        PolicyModel {
            may_run,
            done_there,
            steps_there,
            open_calls,
            overloads,
            open_sites,
            apps,
            ..self
        }
    }

    /// The raw facts `id` inherits by code; `None` without a summary.
    ///
    /// R6 (fail loud): a routine with a summary is a cone member, and the witness pass gives every
    /// member in scope a raw entry (empty when it inherits nothing). A missing entry is a scope that
    /// missed a routine; reading it as "no inherited facts" would let `facts: inherited|any` pass
    /// unseen.
    fn raw_of(&self, id: &str) -> Option<InheritedSlice<'a>> {
        self.summaries.get(id)?;
        let raw = self.raw.code_only().get(id);
        assert!(
            raw.is_some(),
            "policy: routine {id} has a summary but no raw inherited facts \
             (the view's witness scope missed a routine that is read)"
        );
        raw
    }

    /// ENG-1243, ENG-704: why `routine`, which shows nothing that `rule` forbids, doesn't pass either: an
    /// overload that it may run does it. `None`: none does.
    fn why_open(&self, rule: &Rule, routine: &ModelRoutine) -> Option<String> {
        if rule.facts.as_deref() == Some("direct") {
            return None;
        }
        let may_break = |id: &&str| self.overload_may_break(rule, routine, id);
        let ids = self.may_run.get(routine.id.as_str())?;
        if !ids.iter().any(may_break) {
            return None;
        }
        // The nearest such call, in the order of the calls; in one procedure first one that can be named.
        let mut seen: HashSet<&str> = HashSet::new();
        let mut queue = VecDeque::from([routine.id.as_str()]);
        while let Some(at) = queue.pop_front() {
            if !seen.insert(at) {
                continue;
            }
            let calls = (self.open_calls.get(at).into_iter().flatten())
                .filter(|c| c.ids.iter().any(may_break));
            if let Some(call) = calls.min_by_key(|c| c.site.is_none()) {
                return Some(call.site.map_or_else(
                    || BY_BUILD.to_string(),
                    |site| self.not_decided(routine, site, &call.ids),
                ));
            }
            queue.extend((self.steps_there.get(at).into_iter().flatten()).map(|&(to, _)| to));
        }
        unreachable!("every overload of `may_run` is one of a call that the steps lead to")
    }

    /// Whether the overload `id`, which `routine` may run, may do what `rule` forbids: it does, or alsem
    /// doesn't see all it does. Of what alsem doesn't see it still knows how `routine` gets there, so a rule
    /// that this alone rules out stays shut.
    fn overload_may_break(&self, rule: &Rule, routine: &ModelRoutine, id: &str) -> bool {
        let runs = |r: &str, id: &str| self.may_run.get(r).is_some_and(|ids| ids.contains(id));
        let steps = self.steps_there.get(routine.id.as_str());
        // The overload's own rows say how the overload gets there, not how `routine` does.
        let vias: BTreeSet<&'static str> = (steps.into_iter().flatten())
            .filter(|&&(to, _)| to == id || runs(to, id))
            .map(|&(_, via)| via)
            .collect();
        let done = self.done_there.get(id).into_iter().flatten();
        let raw = self.raw_of(id);
        let arms = raw.and_then(|_| self.raw.code_and_arms().arms.get(id));
        let inherited = raw.into_iter().chain(arms).flat_map(|s| s.iter());
        let seen = (done.map(FactRef::Direct)).chain(inherited.map(FactRef::Inherited));
        (self.unread(id).then_some(None).into_iter())
            .chain(seen.map(Some))
            .flat_map(|fact| vias.iter().map(move |&via| (fact, via)))
            .any(|(fact, via)| {
                let ctx = FieldEvalContext {
                    routine,
                    fact,
                    via: Some(via),
                    write: None,
                    rule: None,
                    indexes: &self.field_indexes,
                };
                evaluate_result(&rule.when, &ctx) != Tristate::False
                    && (rule.except.as_ref())
                        .is_none_or(|e| evaluate_result(e, &ctx) != Tristate::True)
            })
    }

    /// Whether alsem has not read the whole body of the overload `id`.
    fn unread(&self, id: &str) -> bool {
        (self.overloads.get(id)).is_some_and(|r| direct_coverage_gap(r).is_some())
    }

    /// The reason that names the call `site` and its `ids`, with the app of one outside `routine`'s.
    fn not_decided(&self, routine: &ModelRoutine, site: &str, ids: &[&str]) -> String {
        let call = self.open_sites.get(site).map_or_else(String::new, |cs| {
            let at = &cs.source_anchor;
            let unit = at.source_unit_id.to_string();
            // `ws:<path>`, or `dep:<guid>:<path>` for a call in another app.
            let (file, app) = match unit.strip_prefix("dep:").and_then(|u| u.split_once(':')) {
                Some((guid, file)) => (file, format!(" of the app {}", app_name(self.apps, guid))),
                None => (unit.strip_prefix("ws:").unwrap_or(&unit), String::new()),
            };
            format!(
                " {} at {file}:{}{app}",
                cs.callee_text,
                shown(at.start_line)
            )
        });
        let mut names: Vec<String> = (ids.iter().filter_map(|id| self.overloads.get(id)))
            .map(|r| {
                let mut name = format!("{}{}", self.name_of(r), signature_text(&r.parameters));
                if r.app_guid != routine.app_guid {
                    name += &format!(" of the app {}", app_name(self.apps, &r.app_guid));
                }
                if self.unread(&r.id) {
                    name += ", whose code alsem can't read";
                }
                name
            })
            .collect();
        names.sort_unstable();
        if names.len() == 1 {
            // The model has no row for the other one.
            names.push("another one, such as a method of the platform".to_string());
        }
        format!(
            "alsem can't decide which procedure the call{call} runs, and it may break the rule: {}",
            names.join("; or ")
        )
    }

    /// `Codeunit "Name"::Routine`.
    fn name_of(&self, routine: &ModelRoutine) -> String {
        let owner = (self.field_indexes.declaring.of(routine)).map_or_else(String::new, |o| {
            crate::engine::l4::effect_query_cli::object_display(&o.object_type, &o.name)
        });
        crate::engine::l4::effect_query_cli::owner_qualified(&owner, &routine.name)
    }

    /// The model with the program's configured-dispatch sites (`model.calls.configured`).
    #[must_use]
    pub fn with_configured(self, configured: &'a ConfiguredSites) -> Self {
        PolicyModel {
            configured: Some(configured),
            ..self
        }
    }

    /// Whether only a configured dispatch reaches `fact` of routine `id`.
    fn only_configured(&self, id: &str, fact: &FactRef<'_>) -> bool {
        match (fact, self.configured) {
            (FactRef::Direct(f), Some(c)) => configured_fact_test(id, c)(f),
            _ => fact.is_arm(),
        }
    }

    /// The model with the pins' read of `rules` (a policy with a pin; the
    /// view filled `substrate::RULES` for it).
    #[must_use]
    pub fn with_pins(self, rules: &'a RulesIndex) -> Self {
        PolicyModel {
            pins: Some(PinIndex::new(rules)),
            ..self
        }
    }
}

/// One classification per id (class P, #160 step 11b §4.6).
fn root_kinds_by_id<'a>(
    root_classifications: &'a [RootClassification],
    routines: &[ModelRoutine],
    declaring: &DeclaringObjects,
) -> HashMap<&'a str, &'a [String]> {
    classification_per_id(root_classifications, routines, declaring)
        .into_iter()
        .map(|(id, rc)| (id, rc.kinds.as_slice()))
        .collect()
}

/// Whether `rule` (no pin) can apply to `routine` whatever its facts are: its `when` can hold
/// (the applicability skip) and its `except` does not hold for every fact (the structural skip).
fn rule_applies(rule: &Rule, routine: &ModelRoutine, indexes: &FieldIndexes<'_>) -> bool {
    let ctx = FieldEvalContext {
        routine,
        fact: None,
        via: None,
        write: None,
        rule: None,
        indexes,
    };
    evaluate_applicability(&rule.when, &ctx) != Tristate::False
        && rule
            .except
            .as_ref()
            .is_none_or(|e| evaluate_applicability(e, &ctx) != Tristate::True)
}

/// The stable ids of the overloads of which the build chooses one, or a call that is not decided runs one,
/// in any app: their callers' rules read their facts ([`PolicyModel::with_calls`]).
pub(crate) fn possible_overloads(model: &Model) -> BTreeSet<String> {
    let sites = &model.calls.platform_sites;
    let undecided: HashSet<&str> = (sites.undecided().iter())
        .flat_map(|c| c.ids.iter().map(|id| &**id))
        .collect();
    (model.workspace.routines.iter())
        .filter(|r| sites.may_run_by_build(&r.id) || undecided.contains(r.id.as_str()))
        .map(|r| r.stable_routine_id.clone())
        .collect()
}

/// The ids of the primary routines whose inherited facts a rule of `policy` can read, known
/// before any fact is built: the engine skips every other one ([`rule_applies`], the test it
/// makes itself) before it reads them. An id with several rows is in when one of them is.
pub(crate) fn routines_with_facts_read(model: &Model, policy: &PolicyDoc) -> BTreeSet<String> {
    let ws = &model.workspace;
    let declaring = DeclaringObjects::new(&ws.objects);
    let indexes = FieldIndexes {
        root_kinds_by_routine_id: root_kinds_by_id(
            &model.root_classifications,
            &ws.routines,
            &declaring,
        ),
        declaring,
        // Only a fact names a table or an event.
        tables_by_id: HashMap::new(),
        events_by_id: HashMap::new(),
    };
    // What `select_facts` takes inherited facts for; a pin reads no fact.
    let rules: Vec<&Rule> = policy
        .rules
        .iter()
        .filter(|r| r.requires.is_none() && r.facts.as_deref() != Some("direct"))
        .collect();
    ws.routines
        .iter()
        .filter(|r| model.routine_role(r) == Role::Primary)
        .filter(|r| rules.iter().any(|rule| rule_applies(rule, r, &indexes)))
        .map(|r| r.id.clone())
        .collect()
}

/// `runPolicyEngine(model, policy, {scope})`. Scope filtering is applied by the
/// caller-built `routines` list: `run_policy_check` passes the workspace's routines
/// only, so a cross-app model's dependency routines are never evaluated (#70) and
/// every counter counts workspace routines.
pub fn run_policy_engine(model: &PolicyModel, policy: &PolicyDoc) -> RunOutput {
    let mut findings: Vec<Finding> = Vec::new();
    let mut workflow: BTreeMap<String, WorkflowCalls> = BTreeMap::new();
    let mut rule_summaries: Vec<RuleRunSummary> = Vec::new();
    // Always empty: al-sem pushes a `detect`-stage warning when a rule's predicate
    // evaluation THROWS, but Rust predicate evaluation is total (it cannot throw),
    // so this stays empty. Carried for envelope parity (`diagnostics: []`).
    let diagnostics: Vec<PolicyDiagnostic> = Vec::new();

    // Sort rules by id.
    let mut sorted_rules: Vec<&Rule> = policy.rules.iter().collect();
    sorted_rules.sort_by(|a, b| a.id.cmp(&b.id));

    // Sort routines by id.
    let mut sorted_routines: Vec<&ModelRoutine> = model.routines.iter().collect();
    sorted_routines.sort_by(|a, b| a.id.cmp(&b.id));
    // One evaluation per id (#160 step 11b §4.6): the rows of a collided id are
    // one routine, read through its LAST row (the stable sort keeps row order).
    sorted_routines.dedup_by(|later, kept| {
        let same = later.id == kept.id;
        if same {
            *kept = *later;
        }
        same
    });

    for rule in &sorted_rules {
        let mut summary = RuleRunSummary {
            rule_id: rule.id.clone(),
            routines_evaluated: 0,
            routines_matched: 0,
            routines_matched_possible: 0,
            routines_skipped_coverage: 0,
            routines_skipped_unknown: 0,
            routines_passed: 0,
            findings_emitted: 0,
            errors: None,
            not_judged: Vec::new(),
            unknown: UnknownNames::default(),
            passed_not_fully_seen: NotFullySeen::new(rule.requires.is_some()),
        };
        let coverage_gate = pick_coverage(rule, policy);
        let unknown_policy = pick_unknown(rule, policy);
        let mut rule_findings: Vec<Finding> = Vec::new();

        if let Some(requires) = &rule.requires {
            run_pin(
                rule,
                requires,
                unknown_policy,
                &sorted_routines,
                model,
                &mut summary,
                &mut rule_findings,
            );
            summary.findings_emitted = rule_findings.len();
            findings.extend(rule_findings);
            rule_summaries.push(summary);
            continue;
        }

        let by_method = asks_the_method(rule);
        let by_way = rule.asks_the_way();
        for routine in &sorted_routines {
            summary.routines_evaluated += 1;

            let summary_for_routine = model.summaries.get(routine.id.as_str());

            if !rule_applies(rule, routine, &model.field_indexes) {
                continue;
            }

            // Coverage gate (BEFORE facts).
            let coverage_status: Option<&str> = summary_for_routine
                .and_then(|s| s.coverage.as_ref().map(|c| c.inherited_status.as_str()));
            if !passes_coverage_gate(coverage_status, coverage_gate) {
                summary.routines_skipped_coverage += 1;
                let status = coverage_status.unwrap_or("unknown");
                if unknown_policy == "fail-closed" {
                    rule_findings.push(emit_coverage_finding(
                        rule,
                        routine,
                        model,
                        status,
                        coverage_gate,
                    ));
                } else {
                    let reason = format!(
                        "too little of what it calls is known (coverage {status}, the rule asks for {coverage_gate})"
                    );
                    summary.not_judged.push(not_judged(routine, model, reason));
                }
                continue;
            }

            // Sorted facts. al-sem memoizes by (routineId, factsMode); the result is
            // output-identical to recomputing, so we recompute (the corpus is tiny).
            // Decorate-sort-undecorate so each sort key is computed once.
            let direct = summary_for_routine.map_or(&[][..], |s| &s.capability_facts_direct[..]);
            // `direct` never reads what the routine inherits.
            let raw = match rule.facts.as_deref() {
                Some("direct") => None,
                _ => model.raw_of(&routine.id),
            };
            // ENG-762: a rule forbids an effect, so what only a configured dispatch reaches
            // counts too (the plan asked for it: `code_and_arms` panics when it did not).
            // `select_facts` gives a `facts: direct` rule neither of the two.
            let arms = raw.and_then(|_| model.raw.code_and_arms().arms.get(routine.id.as_str()));
            // ENG-1370: such a rule is asked once per first step: `when` holds for at least one of
            // them, `except` only lets a procedure pass where it holds for each.
            let ways = by_way.then(|| model.raw.other_ways(&routine.id));
            let ways = ways.into_iter().flatten();
            let mut facts = select_facts(rule, direct, raw.into_iter().chain(arms).chain(ways));
            sort_facts(&mut facts);

            let mut matched_facts: Vec<FactRef<'_>> = Vec::new();
            let mut saw_unknown = false;

            for &fact in &facts {
                let ctx = FieldEvalContext {
                    routine,
                    fact: Some(fact),
                    via: None,
                    write: None,
                    rule: None,
                    indexes: &model.field_indexes,
                };
                let when_result = evaluate_result(&rule.when, &ctx);
                match when_result {
                    Tristate::False => continue,
                    Tristate::Unknown => {
                        saw_unknown = true;
                        continue;
                    }
                    Tristate::True => {
                        // except per-fact.
                        if let Some(except) = &rule.except
                            && evaluate_result(except, &ctx) == Tristate::True
                        {
                            continue;
                        }
                        matched_facts.push(fact);
                    }
                }
            }

            drop_second_rows(model, &routine.id, by_method, &mut matched_facts);
            if !matched_facts.is_empty() {
                summary.routines_matched += 1;
                let note = match_note(model, &routine.id, by_method, &matched_facts);
                summary.routines_matched_possible +=
                    usize::from(note.as_ref().is_some_and(|n| n.possible));
                let finding = emit_match_finding(rule, routine, model, &matched_facts, note);
                if by_method {
                    let calls = workflow_calls(model, &routine.id, &matched_facts);
                    if !calls.sends.is_empty() || !calls.may_send.is_empty() {
                        workflow.insert(finding.root_cause_key.clone(), calls);
                    }
                }
                rule_findings.push(finding);
            } else if let Some(why) = (saw_unknown.then(|| UNKNOWN_FACT.to_string()))
                .or_else(|| model.why_open(rule, routine))
            {
                summary.routines_skipped_unknown += 1;
                if unknown_policy == "fail-closed" {
                    rule_findings.push(emit_unknown_finding(rule, routine, model, &why));
                } else {
                    summary.not_judged.push(not_judged(routine, model, why));
                }
            } else {
                summary.routines_passed += 1;
                summary.passed_not_fully_seen.passed(
                    routine,
                    summary_for_routine.and_then(|s| s.coverage.as_ref()),
                    rule.facts.as_deref() == Some("direct")
                        || !a_call_may_break(rule, routine, model),
                    || model.name_of(routine),
                );
            }
        }

        summary.findings_emitted = rule_findings.len();
        findings.extend(rule_findings);
        rule_summaries.push(summary);
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    // ENG-266's binding-undecided note is added by the caller (`pipeline.rs`), which holds
    // the model's call edges the note reads (ENG-382).

    RunOutput {
        rule_summaries,
        findings,
        workflow,
        diagnostics,
    }
}

/// `run_policy_engine` output (sans envelope).
pub struct RunOutput {
    pub rule_summaries: Vec<RuleRunSummary>,
    pub findings: Vec<Finding>,
    /// [`PolicyRunResult::workflow`].
    pub workflow: BTreeMap<String, WorkflowCalls>,
    pub diagnostics: Vec<PolicyDiagnostic>,
}

/// The texts that `p` compares `rule.atoms` with.
fn pinned_atoms<'p>(p: &'p Predicate, out: &mut Vec<&'p str>) {
    match p {
        Predicate::Field { field, value, .. } if field == "rule.atoms" => match value {
            PredicateValue::Str(s) => out.push(s),
            PredicateValue::List(l) => out.extend(l.iter().map(String::as_str)),
        },
        Predicate::Field { .. } => {}
        Predicate::All { children } | Predicate::Any { children } => {
            children.iter().for_each(|c| pinned_atoms(c, out));
        }
        Predicate::Not { child } => pinned_atoms(child, out),
    }
}

/// Whether `p` asks for a check that is NOT the one of some `rule.atoms`.
fn turns_atoms(p: &Predicate) -> bool {
    match p {
        Predicate::Field { .. } => false,
        Predicate::All { children } | Predicate::Any { children } => {
            children.iter().any(turns_atoms)
        }
        Predicate::Not { child } => {
            let mut atoms = Vec::new();
            pinned_atoms(child, &mut atoms);
            !atoms.is_empty()
        }
    }
}

/// One pin over the routines (rules-to-policy spec §2.2). Per routine, as a
/// fact rule: the applicability and structural `except` skips on its routine
/// fields; then per write fact (one field it writes), `when` and `except` in
/// full. A selected write is satisfied when some key the writer applies makes
/// `requires` true; a routine with an unsatisfied write violates the pin. No
/// coverage gate (the loader refuses `requireCoverage` on a pin: it is about
/// capability facts). When the writer index was cut short, or (ENG-1243) an
/// undecided call may apply the rule, or (ENG-1259) every known caller applies it
/// and one that is not seen may not, a write with no matching key is unknown, and
/// `onUnknown` decides.
fn run_pin(
    rule: &Rule,
    requires: &Predicate,
    unknown_policy: &str,
    routines: &[&ModelRoutine],
    model: &PolicyModel,
    summary: &mut RuleRunSummary,
    out: &mut Vec<Finding>,
) {
    let pins = model.pins.as_ref().expect(
        "policy: a pin needs the writer index (declare substrate::RULES in the policy plan)",
    );
    let mut atoms = Vec::new();
    pinned_atoms(requires, &mut atoms);
    let names = |field: &str| atoms.iter().any(|a| names_field(a, field));
    let turned = turns_atoms(requires);
    for routine in routines {
        summary.routines_evaluated += 1;
        let base = FieldEvalContext {
            routine,
            fact: None,
            via: None,
            write: None,
            rule: None,
            indexes: &model.field_indexes,
        };
        if evaluate_applicability(&rule.when, &base) == Tristate::False {
            continue;
        }
        if let Some(except) = &rule.except
            && evaluate_applicability(except, &base) == Tristate::True
        {
            continue;
        }
        let mut violated: Vec<&PinFact> = Vec::new();
        // The first reason why it is not known.
        let mut unknown: Option<&'static str> = None;
        // The reason of each write that is not judged.
        let mut open: Vec<&'static str> = Vec::new();
        for fact in pins.facts_of(routine) {
            let write = Some(WriteFact {
                table: fact.table,
                field: fact.field,
            });
            let wctx = FieldEvalContext { write, ..base };
            match evaluate_result(&rule.when, &wctx) {
                Tristate::False => continue,
                Tristate::Unknown => {
                    unknown.get_or_insert(UNKNOWN_FACT);
                    continue;
                }
                Tristate::True => {}
            }
            if let Some(except) = &rule.except
                && evaluate_result(except, &wctx) == Tristate::True
            {
                continue;
            }
            let required = |k: &RuleKey| {
                let rule = Some(RuleFact {
                    kind: k.kind,
                    atoms: &k.atoms,
                });
                evaluate_result(requires, &FieldEvalContext { rule, ..wctx })
            };
            // A linked check has two texts (ENG-1296): "not `c.seal is empty`" must not take the other one.
            let keys = if turned {
                &fact.keys_as_written
            } else {
                &fact.keys
            };
            let mut satisfied = false;
            for k in keys {
                match required(k) {
                    Tristate::True => {
                        satisfied = true;
                        break;
                    }
                    Tristate::Unknown => {
                        unknown.get_or_insert(UNKNOWN_FACT);
                    }
                    Tristate::False => {}
                }
            }
            if satisfied {
                continue;
            }
            let it = |k: &RuleKey| required(k) == Tristate::True;
            let why = if pins.truncated {
                "alsem stopped before it had followed every check"
            } else if surely_without(fact.writer, fact.of, it, &names) {
                violated.push(fact);
                continue;
            } else if checked_by_number(fact.writer, fact.of, it) {
                "a check is on a record that is declared by a table's number, and alsem doesn't show that it \
                 is a stored record of this table"
            } else {
                let doubt = fact.writer.doubt.as_ref();
                (doubt.and_then(|d| d.shown.as_ref()))
                    .and_then(|s| check_before(s, fact.of, it, &names))
                    .unwrap_or_else(|| {
                        let called = doubt.and_then(|d| d.called);
                        why_not_sure(called, fact.writer.callers.is_empty())
                    })
            };
            unknown.get_or_insert(why);
            open.push(why);
        }
        if !violated.is_empty() {
            summary.routines_matched += 1;
            out.push(emit_pin_finding(rule, routine, model, &violated));
            // The finding lists only the writes that break the rule: the others are said here, for any
            // `onUnknown`.
            if let Some(why) = open.first() {
                let reason = format!(
                    "for {} of its writes (another one breaks the rule): {why}",
                    open.len()
                );
                summary.not_judged.push(NotJudged {
                    also_violated: true,
                    ..not_judged(routine, model, reason)
                });
            }
        } else if let Some(why) = unknown {
            summary.routines_skipped_unknown += 1;
            if unknown_policy == "fail-closed" {
                out.push(emit_unknown_finding(rule, routine, model, why));
            } else {
                summary
                    .not_judged
                    .push(not_judged(routine, model, why.into()));
            }
        } else {
            summary.routines_passed += 1;
            // A pin reads the writes of the procedure itself.
            let name = || model.name_of(routine);
            (summary.passed_not_fully_seen).passed(routine, None, true, name);
        }
    }
}

/// Whether something that `routine` runs, and not only its own body, may break `rule`. `capability.via` or
/// `capability.origin` can rule that out.
fn a_call_may_break(rule: &Rule, routine: &ModelRoutine, model: &PolicyModel) -> bool {
    let steps = VIA_VALUES.iter().filter(|&&via| via != "self");
    steps.into_iter().any(|via| {
        let ctx = FieldEvalContext {
            routine,
            fact: None,
            via: Some(via),
            write: None,
            rule: None,
            indexes: &model.field_indexes,
        };
        evaluate_result(&rule.when, &ctx) != Tristate::False
    })
}

const UNKNOWN_FACT: &str =
    "alsem doesn't know something the rule asks about, such as which table is used";
const BY_BUILD: &str = "in some builds other code runs here, which may break the rule";

/// Why a writer that shows no matching rule may have one, or a caller without one (ENG-1259).
/// `alone`: it has no known caller.
fn why_not_sure(called: Option<UnseenCaller>, alone: bool) -> &'static str {
    match called {
        Some(UnseenCaller::Unread) if alone => {
            "alsem follows no call to it, and code that it can't follow may make the check"
        }
        Some(UnseenCaller::Dependency) => {
            "alsem can't show that a user, or code in a dependency, gets here without the check"
        }
        Some(UnseenCaller::Unread) => {
            "alsem can't show that a user, or code that it can't follow, gets here without the check"
        }
        Some(UnseenCaller::Undecided) => {
            "a call that alsem can't decide may run it without the check"
        }
        None => "a call that alsem can't decide may make the check",
    }
}

fn not_judged(routine: &ModelRoutine, model: &PolicyModel, reason: String) -> NotJudged {
    NotJudged {
        at: Some((model.name_of(routine), build_primary_location(routine))),
        reason,
        also_violated: false,
    }
}

/// A pin's finding: at the writer's first violating write (where d65
/// anchors), one evidence step per violating field.
fn emit_pin_finding(
    rule: &Rule,
    routine: &ModelRoutine,
    model: &PolicyModel,
    violated: &[&PinFact],
) -> Finding {
    // ENG-154: the kind is in the key (`pin`, `match`, `coverage`, `unknown`): the four
    // kinds of one rule and routine shared a fingerprint once the tables left it.
    let root_cause_key = format!("policy-{}/pin/{}", rule.id, routine.id);
    let anchor_of =
        |f: &PinFact| crate::engine::l5::detectors::anchor_of(&f.writer.sites[0].anchor, routine);
    let primary_location = anchor_of(violated[0]);
    let fields: Vec<String> = violated
        .iter()
        .map(|f| format!("{}.{}", f.table, f.field))
        .collect();
    let root_cause = rule.message.clone().unwrap_or_else(|| {
        format!(
            "{} writes {} without the rule this policy pins{}",
            routine.name,
            fields.join(", "),
            rule.description
                .as_deref()
                .map(|d| format!(": {d}"))
                .unwrap_or_default()
        )
    });
    let evidence = violated
        .iter()
        .map(|f| crate::engine::l5::finding::EvidenceStep {
            routine_id: routine.id.clone(),
            operation_id: None,
            callsite_id: None,
            loop_id: None,
            source_anchor: anchor_of(f),
            note: format!(
                "writes {}.{} ({}) without a rule that matches requires",
                f.table,
                f.field,
                f.writer.sites[0].kind.as_str()
            ),
        })
        .collect();
    let mut tables: Vec<&str> = violated.iter().map(|f| f.table_id).collect();
    tables.dedup();
    let mut finding = Finding {
        id: root_cause_key.clone(),
        root_cause_key,
        detector: format!("policy-{}", rule.id),
        title: rule.title.clone().unwrap_or_else(|| rule.id.clone()).into(),
        root_cause,
        severity: rule.severity.clone(),
        confidence: FindingConfidence {
            level: "likely".to_string(),
            capped_by: None,
            evidence: Vec::new(),
        },
        primary_location,
        evidence_path: evidence,
        additional_paths: None,
        affected_objects: vec![routine.object_id.as_str().into()],
        affected_tables: tables.into_iter().map(Into::into).collect(),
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
        // ENG-154: a constant subject per rule. The tables are the union the routine
        // violated (a derived set), so one more violated table must not move the key.
        loose_subject: Some(crate::engine::l5::finding::LooseSubject {
            object_id: None,
            key: format!("policy-{}/pin", rule.id),
            own_table: false,
        }),
    };
    finding.fingerprint = Some(model.fingerprint_index.fingerprint_of(&finding));
    finding
}

// ---------------------------------------------------------------------------
// Finding builders (3 variants).
// ---------------------------------------------------------------------------

/// `buildPrimaryLocation(routine)` — `{ ...routine.sourceAnchor, enclosingRoutineId }`.
/// The internal `SourceAnchor` carries the routine's own declaration anchor.
fn build_primary_location(routine: &ModelRoutine) -> SourceAnchor {
    let a = &routine.source_anchor;
    SourceAnchor {
        source_unit_id: a.source_unit_id.to_string(),
        start_line: a.start_line,
        start_column: a.start_column,
        end_line: a.end_line,
        end_column: a.end_column,
        enclosing_routine_id: routine.id.clone(),
        syntax_kind: a.syntax_kind.to_string(),
        normalized_text_hash: None,
        leading_context_hash: None,
        trailing_context_hash: None,
    }
}

/// ENG-809: whether `f` is an HTTP call that is only possible (`l4::http_choice`).
fn is_possible(f: &FactRef<'_>) -> bool {
    extra_is_possible(f.extra())
}

/// How the text of a possible call starts ([`may_send`]).
pub(super) const MAY_SEND: &str = "may send ";

/// ENG-1384: whether `f` is an error that comes only for some values or records.
fn may_raise(f: &FactRef<'_>) -> bool {
    f.op() == "error-implicit"
        && (f.resource_id().and_then(ErrorMarker::of)).is_some_and(ErrorMarker::only_may_raise)
}

/// The text of such an error ([`may_raise`]).
pub(super) const MAY_RAISE: &str =
    "may raise an error: that depends on a value or a record that alsem doesn't know";

/// Whether `rule` asks for the HTTP method. One that doesn't ("any HTTP") gets no word about it: of
/// `if Push then Client.Post(..) else Client.Get(..)` neither method is certain, but a request is.
fn asks_the_method(rule: &Rule) -> bool {
    rule.names("capability.resource.http.method")
}

/// The methods of the HTTP calls in `facts`; another fact has none.
fn methods_of<'a>(facts: impl IntoIterator<Item = FactRef<'a>>) -> BTreeSet<String> {
    (facts.into_iter())
        .filter_map(|f| match f.extra() {
            Some(CapabilityExtra::Http { method, .. }) => Some(method.clone()),
            _ => None,
        })
        .collect()
}

fn listed(methods: &BTreeSet<String>) -> String {
    let methods: Vec<&str> = methods.iter().map(String::as_str).collect();
    methods.join(", ")
}

/// `may send Post, Put: ...`, for the HTTP calls `facts`.
fn may_send(facts: &[FactRef<'_>]) -> String {
    format!(
        "{MAY_SEND}{}: alsem can't prove which method is sent, or whether it is sent",
        listed(&methods_of(facts.iter().copied()))
    )
}

/// How the text of a certain call starts that only a configured workflow reaches.
pub(super) const SENDS: &str = "sends ";

/// What each text about a configured workflow's call says.
const IF_SET_UP: &str = "only if such a workflow is set up";

/// What a configured workflow's HTTP calls add to a report on what code sends.
#[derive(Debug, Default)]
pub struct WorkflowCalls {
    /// The methods that it surely sends, and code doesn't surely.
    pub sends: BTreeSet<String>,
    /// Those that only it may send.
    pub may_send: BTreeSet<String>,
}

fn workflow_calls(model: &PolicyModel, id: &str, matched: &[FactRef<'_>]) -> WorkflowCalls {
    let (configured, code): (Vec<FactRef<'_>>, Vec<FactRef<'_>>) =
        (matched.iter().copied()).partition(|f| model.only_configured(id, f));
    let sure = |facts: &[FactRef<'_>]| -> BTreeSet<String> {
        methods_of(facts.iter().copied().filter(|f| !is_possible(f)))
    };
    let sends = &sure(&configured) - &sure(&code);
    let may_send = &(&methods_of(configured) - &sends) - &methods_of(code);
    WorkflowCalls { sends, may_send }
}

/// ENG-809: a workflow's certain call has a row beside code's possible one with the same method
/// (`compose_arm_facts`), so that the report can name both. It isn't counted for a rule that doesn't
/// ask for the method, nor when code surely sends with that method too. Only among the facts that match:
/// a rule on `capability.via` can match the workflow's row alone.
fn drop_second_rows(
    model: &PolicyModel,
    id: &str,
    by_method: bool,
    matched: &mut Vec<FactRef<'_>>,
) {
    let code: Vec<FactRef<'_>> = (matched.iter().copied())
        .filter(|f| !model.only_configured(id, f))
        .collect();
    let sure = methods_of(code.iter().copied().filter(|f| !is_possible(f)));
    let inherited = |f: &FactRef<'_>| matches!(f, FactRef::Inherited(_));
    matched.retain(|f| {
        let method = methods_of([*f]);
        let second = !method.is_empty()
            && inherited(f)
            && model.only_configured(id, f)
            && !is_possible(f)
            && code.iter().any(|c| {
                inherited(c)
                    && is_possible(c)
                    && c.confidence() == f.confidence()
                    && methods_of([*c]) == method
            });
        !second || (by_method && method.is_disjoint(&sure))
    });
}

/// What the report on routine `id` says of the facts `matched`.
struct MatchNote {
    /// None of the facts that decide is certain.
    possible: bool,
    text: String,
}

/// ENG-809: a certain call that only a configured workflow reaches doesn't make those that code
/// reaches certain, so the text names both. Without a call by code the workflow's decide. `None`:
/// code surely sends, or only a workflow reaches something else that the rule forbids too.
///
/// ENG-1384: an error that [`may_raise`] is possible for every rule, an HTTP call only for one that
/// asks for the method (`by_method`). Beside such an error a workflow's certain effect keeps the
/// report certain, a request too, unlike above: nothing certain may turn possible through it.
fn match_note(
    model: &PolicyModel,
    id: &str,
    by_method: bool,
    matched: &[FactRef<'_>],
) -> Option<MatchNote> {
    let (configured, code): (Vec<FactRef<'_>>, Vec<FactRef<'_>>) =
        (matched.iter().copied()).partition(|f| model.only_configured(id, f));
    let judged = if code.is_empty() { &configured } else { &code };
    let (raises, others): (Vec<FactRef<'_>>, Vec<FactRef<'_>>) =
        (judged.iter().copied()).partition(may_raise);
    let only_may = |f: &FactRef<'_>| may_raise(f) || (by_method && is_possible(f));
    let decide = if raises.is_empty() { judged } else { matched };
    let possible = decide.iter().all(only_may);
    let sends = if by_method {
        workflow_calls(model, id, matched).sends
    } else {
        BTreeSet::new()
    };
    let methods = listed(&sends);
    let may = match (others.is_empty(), raises.is_empty()) {
        (true, _) => MAY_RAISE.to_string(),
        (false, true) => may_send(&others),
        (false, false) => format!("{}; {MAY_RAISE}", may_send(&others)),
    };
    let text = match (possible, code.is_empty()) {
        (false, false) => return None,
        (false, true) if sends.is_empty() => return None,
        (false, true) => format!("{SENDS}{methods} {IF_SET_UP}: reached {ONLY_CONFIGURED}"),
        (true, true) => format!("{may}; reached {ONLY_CONFIGURED}, {IF_SET_UP}"),
        (true, false) if sends.is_empty() => may,
        (true, false) => {
            format!("{may}; a configured workflow ({DISPATCHER}) {SENDS}{methods}, but {IF_SET_UP}")
        }
    };
    Some(MatchNote { possible, text })
}

fn emit_match_finding(
    rule: &Rule,
    routine: &ModelRoutine,
    model: &PolicyModel,
    matched: &[FactRef<'_>],
    note: Option<MatchNote>,
) -> Finding {
    let root_cause_key = format!("policy-{}/match/{}", rule.id, routine.id);
    let primary_location = build_primary_location(routine);
    let by_method = asks_the_method(rule);

    let first_note = rule
        .message
        .clone()
        .or_else(|| rule.title.clone())
        .unwrap_or_else(|| format!("Policy rule {} violation", rule.id));

    let mut evidence = Vec::with_capacity(1 + matched.len());
    evidence.push(crate::engine::l5::finding::EvidenceStep {
        routine_id: routine.id.clone(),
        operation_id: None,
        callsite_id: None,
        loop_id: None,
        source_anchor: primary_location.clone(),
        note: first_note,
    });
    for fact in matched {
        let suffix = match fact.resource_id() {
            Some(rid) => format!(", resourceId={rid}"),
            None => String::new(),
        };
        evidence.push(crate::engine::l5::finding::EvidenceStep {
            routine_id: routine.id.clone(),
            operation_id: fact.witness_operation_id().map(str::to_string),
            callsite_id: fact.witness_callsite_id().map(str::to_string),
            loop_id: None,
            source_anchor: primary_location.clone(),
            note: format!(
                "matched on capability.op={}, resourceKind={}{}{}{}",
                fact.op(),
                fact.resource_kind(),
                suffix,
                if by_method && is_possible(fact) {
                    format!(", {}", may_send(&[*fact]))
                } else if may_raise(fact) {
                    format!(", {MAY_RAISE}")
                } else {
                    String::new()
                },
                if !model.only_configured(&routine.id, fact) {
                    String::new()
                } else if by_method && fact.resource_kind() == "http" && !is_possible(fact) {
                    let methods = listed(&methods_of([*fact]));
                    format!(", {SENDS}{methods} {IF_SET_UP}, reached {ONLY_CONFIGURED}")
                } else {
                    format!(", reached {ONLY_CONFIGURED}")
                }
            ),
        });
    }

    let mut root_cause = rule
        .message
        .clone()
        .or_else(|| rule.description.clone())
        .unwrap_or_else(|| {
            format!(
                "Policy {} matched {} fact(s) on routine {}.",
                rule.id,
                matched.len(),
                routine.id
            )
        });
    if let Some(note) = &note {
        root_cause.push_str(&format!(" [{}]", note.text));
    } else if matched
        .iter()
        .all(|f| model.only_configured(&routine.id, f))
    {
        // ENG-762: no code path breaks the rule. One matched code fact, and the text is as before.
        root_cause.push_str(&format!(" [reached {ONLY_CONFIGURED}]"));
    }

    let mut finding = Finding {
        id: root_cause_key.clone(),
        root_cause_key,
        detector: format!("policy-{}", rule.id),
        title: rule.title.clone().unwrap_or_else(|| rule.id.clone()).into(),
        root_cause,
        severity: rule.severity.clone(),
        confidence: FindingConfidence {
            level: match &note {
                Some(MatchNote { possible: true, .. }) => "possible",
                _ => "likely",
            }
            .to_string(),
            capped_by: None,
            evidence: (note.into_iter())
                .map(|n| ConfidenceEvidence {
                    note: Some(n.text.into()),
                })
                .collect(),
        },
        primary_location,
        evidence_path: evidence,
        additional_paths: None,
        affected_objects: vec![routine.object_id.as_str().into()],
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
    };
    finding.fingerprint = Some(model.fingerprint_index.fingerprint_of(&finding));
    finding
}

fn emit_coverage_finding(
    rule: &Rule,
    routine: &ModelRoutine,
    model: &PolicyModel,
    status: &str,
    effective_gate: &str,
) -> Finding {
    let root_cause_key = format!("policy-{}/coverage/{}", rule.id, routine.id);
    let primary_location = build_primary_location(routine);
    let mut finding = Finding {
        id: root_cause_key.clone(),
        root_cause_key,
        detector: format!("policy-{}", rule.id),
        title: rule.title.clone().unwrap_or_else(|| rule.id.clone()).into(),
        root_cause: format!(
            "Coverage gate (requireCoverage={effective_gate}) failed: routine coverage is {status}."
        ),
        severity: rule.severity.clone(),
        confidence: FindingConfidence {
            level: "possible".to_string(),
            capped_by: None,
            evidence: Vec::new(),
        },
        primary_location: primary_location.clone(),
        evidence_path: vec![crate::engine::l5::finding::EvidenceStep {
            routine_id: routine.id.clone(),
            operation_id: None,
            callsite_id: None,
            loop_id: None,
            source_anchor: primary_location,
            note: format!("coverage={status}"),
        }],
        additional_paths: None,
        affected_objects: vec![routine.object_id.as_str().into()],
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
    };
    finding.fingerprint = Some(model.fingerprint_index.fingerprint_of(&finding));
    finding
}

fn emit_unknown_finding(
    rule: &Rule,
    routine: &ModelRoutine,
    model: &PolicyModel,
    why: &str,
) -> Finding {
    let root_cause_key = format!("policy-{}/unknown/{}", rule.id, routine.id);
    let primary_location = build_primary_location(routine);
    let mut finding = Finding {
        id: root_cause_key.clone(),
        root_cause_key,
        detector: format!("policy-{}", rule.id),
        title: rule.title.clone().unwrap_or_else(|| rule.id.clone()).into(),
        root_cause: format!("The rule could not be judged here: {why} (onUnknown=fail-closed)."),
        severity: rule.severity.clone(),
        confidence: FindingConfidence {
            level: "possible".to_string(),
            capped_by: None,
            evidence: Vec::new(),
        },
        primary_location: primary_location.clone(),
        evidence_path: vec![crate::engine::l5::finding::EvidenceStep {
            routine_id: routine.id.clone(),
            operation_id: None,
            callsite_id: None,
            loop_id: None,
            source_anchor: primary_location,
            note: "policy unknown — fail-closed".to_string(),
        }],
        additional_paths: None,
        affected_objects: vec![routine.object_id.as_str().into()],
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
    };
    finding.fingerprint = Some(model.fingerprint_index.fingerprint_of(&finding));
    finding
}

#[cfg(test)]
#[path = "policy_facts_oracle_tests.rs"]
mod facts_oracle_tests;
