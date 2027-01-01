//! L4 CAPABILITY CONE + COVERAGE (R3a-3) — faithful port of al-sem's
//! `src/engine/capability-cone.ts` (`composeInheritedCones` + the supporting
//! cone-build recurrences) and the cone/coverage wire-in in
//! `src/engine/summary-runner.ts` (~505-680) + the R3a-3 stable projection
//! (`scripts/r3a3-projection.ts` `projectR3a3`).
//!
//! Three layers:
//!   1. DIRECT facts — per-routine `capabilityFactsDirect`, built from the
//!      RESOLVED L3 routine (table family from `record_operations`, dispatch
//!      family from object-run call sites) + the L4 publisher-fact injection
//!      from the resolved event graph. This mirrors al-sem's L4 `extractCapabilities`
//!      (which reads `routine.features.recordOperations` with the L3-RESOLVED
//!      `tableId`) + the publisher-fact injection in summary-runner.ts.
//!   2. The CONE — `compose_inherited_cones`: a single fused bottom-up walk over
//!      the SCC condensation of `typedEdges`. Per SCC it builds a fact cone
//!      (members' direct facts at dist 0 + each successor cone shifted +1) and a
//!      coverage cone, emits per-routine inherited facts (SHORTEST-distance
//!      witness, `inheritedFactKey` dedup, equal-distance tie-breaker, canonical
//!      sort) + the coverage `CoverageRecord` roll-up, then refcount-frees
//!      downstream cones.
//!   3. The PROJECTION — `project_r3a3`: the stable-id comparison surface the
//!      R3a-3 vectors / goldens carry.
//!
//! All ids are INTERNAL until the projection. No `HashMap` iteration reaches the
//! output: the cone fact maps are `BTreeMap` (key-ordered) and every output Vec
//! is explicitly sorted. The walk terminates on cyclic/deep graphs because it
//! runs over the ACYCLIC SCC condensation; within a recursive SCC the BFS visits
//! each member at most once.

use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::combined_graph::{CombinedGraph, TypedEdge, UncertaintyEdge, build_combined_graph};
use super::cone_census;
use super::cone_derived::{
    ConeDerivedBuilder, ConeDerivedStore, ConeScope, DerivedFold, FoldedRow, MemberMode,
    WitnessScope, fact_is_known_physical, fact_is_known_temp, write_op_bit,
};
use super::inherited_facts::{InheritedBuilder, InheritedFacts, InheritedRef};
use super::param_guard::PlatformSites;
use super::scc::{Scc, SccInputGraph, SccResult, tarjan_scc};
use crate::engine::ids::to_stable_object_id;
use crate::program::body::capability::table_commit;
use crate::program::body::features::{PCallSite, PCallee, PExpressionInfo, POperationSite};
use crate::program::model::events::{EventGraph, EventSymbol};
use crate::program::model::role::Role;
use crate::program::model::workspace::{Model, ModelEntities, ModelRoutine};

// ===========================================================================
// Internal CapabilityFact (FULL form — internal ids). Mirrors al-sem
// `model/capability.ts` `CapabilityFact`, dropping `subject` (the projection
// key) and carrying the L3-resolved `resource_id`.
// ===========================================================================

/// A `ValueSource` (internal form — table-field tableId is INTERNAL until
/// projected). Mirrors al-sem `ValueSource`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ValueSource {
    Literal {
        value: String,
    },
    Enum {
        enum_name: String,
        member: Option<String>,
    },
    ConstantVar {
        var_name: String,
        initializer: Box<ValueSource>,
    },
    Parameter {
        index: u32,
        var_name: String,
    },
    TableField {
        table_id: String,
        field_name: String,
    },
    Expression,
    Unknown,
}

/// Per-resourceKind extra semantics (internal form). Only the variants the
/// vector-exercised families produce are modelled with structure; the rest pass
/// through as opaque JSON for projection (so the full corpus in Task 3 can be
/// extended without reshaping the cone).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CapabilityExtra {
    Table {
        record_variable_id: Option<String>,
        temp_state: Option<crate::program::body::features::PTempState>,
        op_subtype: Option<String>,
    },
    Dispatch {
        object_type: String,
        modal: Option<bool>,
    },
    Event {
        event_class: String,
        include_sender: Option<bool>,
    },
    /// HttpExtra (al-sem `model/capability.ts`). `method` + optional `bodyArgSource`.
    Http {
        method: String,
        body_arg_source: Option<ValueSource>,
        /// ENG-809: al-sem can't prove that the routine sends with this method
        /// ([`super::http_choice`]): who reaches it MAY send, not surely.
        possible: bool,
        /// ENG-1303: the parameter that chooses the method, and what each caller passes for it: then
        /// the fact is a producer. Only on the cone's own copy ([`method_choice::mark`]), in no output.
        ///
        /// [`method_choice::mark`]: crate::engine::l5::literal_reach::method_choice::mark
        chosen: Option<Arc<crate::engine::l5::literal_reach::method_choice::MethodChoice>>,
    },
    /// StorageExtra (al-sem `model/capability.ts`). Optional key/value sources +
    /// scope (`User` | `Company` | `Module` | `unknown`).
    Storage {
        key_arg_source: Option<ValueSource>,
        value_arg_source: Option<ValueSource>,
        scope: Option<String>,
    },
}

/// One normalized direct/inherited capability fact (internal form). `subject` is
/// kept for `repKey` tie-break parity but excluded from the projection.
/// `Ord` (#160 step 11b §4.6): a collided id's direct facts are a full-value
/// union, ordered by this total order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CapabilityFact {
    pub subject: String,
    /// ⟨C1 Task 4⟩ `op` / `resource_kind` / `confidence` / `provenance` / `via`
    /// are CLOSED vocabularies — every producer in the engine hands one of a
    /// fixed set of literals (`table_commit::map_op`, `object_type_to_resource_kind`,
    /// `confidence_from_source`, `capability_via_for_edge_kind`, and the direct
    /// extractors' inline literals), so an owned `String` per field bought
    /// nothing but 5 heap allocations and 5 memcpys per fact — on every one of
    /// the millions of `CapabilityFact` clones the cone merge performs. As
    /// `&'static str` they are pointer copies into the binary's read-only data
    /// and the struct itself is 40 B smaller. The six genuinely-open fields
    /// (`subject`, `resource_id`, `resource_arg_source`, `witness_operation_id`,
    /// `witness_callsite_id`, `extra`) stay owned.
    pub op: &'static str,
    pub resource_kind: &'static str,
    /// Internal resourceId (TableId / EventId / ObjectId) — projected to stable.
    pub resource_id: Option<String>,
    pub resource_arg_source: Option<ValueSource>,
    pub confidence: &'static str,
    pub provenance: &'static str,
    pub via: &'static str,
    pub witness_operation_id: Option<String>,
    pub witness_callsite_id: Option<String>,
    /// An inherited fact whose first hop is an `implicit-trigger` edge: that
    /// edge's record operation id (#96 D5). `None` on direct facts and on every
    /// other first hop. `witness_callsite_id` keeps its meaning (a trigger edge
    /// has no call site).
    pub witness_first_hop_operation_id: Option<String>,
    /// An inherited fact whose first hop is an `event-dispatch` edge: that
    /// edge's INTERNAL event id (#98 D1). `None` on direct facts and on every
    /// other first hop (an event edge has no call site and no op).
    pub witness_first_hop_event_id: Option<String>,
    pub extra: Option<CapabilityExtra>,
}

/// ENG-762: every (op, resource kind) a direct fact can have, and, for a kind with no effect row
/// in digest on either side, why it has none. The kinds are made in four places:
/// [`direct_facts_for_routine`] (its own literals, with `object_type_to_resource_kind`),
/// `table_commit::map_op`, [`isolated_storage_op`] and `ui_events_error::ui_dialog_call`.
/// Debug builds check each made fact against this list ([`unlisted_fact_kind`]), and the
/// `configured_answer_tests` table needs a row for each kind with an effect row. The gap: a new
/// kind that no test ever extracts is not caught.
pub(crate) const FACT_KINDS: &[(&str, &str, Option<&str>)] = &[
    // Its row, `DB_READ`, is shown only under `--include-reads`.
    ("read", "table", None),
    ("insert", "table", None),
    ("modify", "table", None),
    ("delete", "table", None),
    ("rename", "table", None),
    ("lock", "table", Some("it changes no data")),
    ("commit", "transaction", None),
    ("execute", "codeunit", Some(EXECUTE_HAS_NO_ROW)),
    ("execute", "page", Some(EXECUTE_HAS_NO_ROW)),
    ("execute", "report", Some(EXECUTE_HAS_NO_ROW)),
    ("send", "http", None),
    ("log", "telemetry", None),
    ("store-read", "isolated-storage", None),
    ("store-write", "isolated-storage", None),
    ("store-delete", "isolated-storage", None),
    ("write-blob", "file", None),
    ("start", "background", None),
    ("ui-confirm", "ui", None),
    ("ui-message", "ui", None),
    ("ui-error", "ui", None),
    ("ui-window-open", "ui", None),
    ("ui-file-dialog", "ui", None),
    ("ui-progress", "ui", None),
    ("open", "ui", None),
    ("subscribe", "event", Some("a declaration: nothing runs")),
    ("publish", "event", None),
    ("error-throw", "error", None),
    ("error-implicit", "error", None),
];

const EXECUTE_HAS_NO_ROW: &str = "the effects of the object that runs count, not the run";

/// The first of `kinds` that [`FACT_KINDS`] does not have. Read by the debug checks of both
/// makers of direct facts: [`direct_facts_for_routine`] and the routine projection's
/// `program::body::capability::extract_capabilities`. An inherited fact copies a direct one's.
pub(crate) fn unlisted_fact_kind<'a>(
    kinds: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<(&'a str, &'a str)> {
    kinds
        .into_iter()
        .find(|&(op, kind)| !FACT_KINDS.iter().any(|k| (k.0, k.1) == (op, kind)))
}

use crate::program::str_pool::SharedStr;

/// One per-routine coverage record (internal form). Mirrors al-sem
/// `CoverageRecord`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageRecord {
    pub subject: String,
    /// ENG-108: the statuses, reasons and unknown targets are shared texts
    /// ([`crate::program::body::features::shared_coverage_text`]): a routine's record repeats
    /// its cone's, and on CDO three stores held them as `String`s (about 139 MiB).
    pub direct_status: SharedStr,
    pub inherited_status: SharedStr,
    pub reasons: Vec<SharedStr>,
    pub unknown_targets: Vec<SharedStr>,
}

// ===========================================================================
// DIRECT facts — per-routine `capabilityFactsDirect`, built over the RESOLVED
// L3 routine + the publisher-fact injection. Mirrors al-sem's L4
// `extractCapabilities` read of the RESOLVED features + summary-runner.ts
// publisher injection.
// ===========================================================================

/// ENG-09: the resource of a checked `Codeunit.Run`'s own commit (the run's
/// transaction), on a `commit`/`transaction` fact. An explicit `Commit()` has
/// none. A marker of the commit's kind, not a table or event id.
pub(crate) const RUN_COMMIT: &str = "checked-run";

/// ENG-10: the resource of the error a try call raises when the server
/// refuses a database write inside it (`PCallSite::try_call`), on an
/// `error-implicit` fact witnessed by the try call site. A marker, not a table
/// or event id.
pub(crate) const WRITE_IN_TRY: &str = "write-in-try";

/// ENG-482: the resources of the errors BC raises at a `Truncate` (measured on
/// BC 28.4, ENG-479 probe r1), on an `error-implicit` fact witnessed by the
/// operation. Markers, not table ids. A record declared temporary
/// ([`ModelRecordOperation::declared_temporary`]): "Temporary tables does not
/// support truncation" (checked before the subscribers).
///
/// [`ModelRecordOperation::declared_temporary`]: crate::program::model::workspace::ModelRecordOperation::declared_temporary
pub(crate) const TRUNCATE_TEMPORARY: &str = "truncate-temporary";
/// A table with a loaded `OnBeforeDeleteEvent` / `OnAfterDeleteEvent`
/// subscriber: "Truncate is not supported when the OnBeforeDelete and/or
/// OnAfterDelete event is subscribed" (no fallback to row deletes).
pub(crate) const TRUNCATE_SUBSCRIBED: &str = "truncate-subscribed";
/// A record whose temporary state is not known here (a `var` parameter, a
/// call's result, one only a guard says is temporary): it raises the first
/// error when it is temporary.
pub(crate) const TRUNCATE_MAY_BE_TEMPORARY: &str = "truncate-may-be-temporary";

/// ENG-345: the resource of an error a platform call raises only for a value the engine does not
/// follow (`CallRaises::NotFollowed`), on an `error-implicit` fact witnessed by the call. ENG-1226: a
/// division by anything but a number written in code too, witnessed by its operation. `prove
/// throws-error` never answers `yes` by it alone.
pub(crate) const CALL_MAY_RAISE: &str = "call-may-raise";

/// ENG-1384: the marker an `error-implicit` fact has as its resource, one variant per text. Such a
/// fact gets its marker only from here ([`Self::resource`]), so that a new one must be classed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorMarker {
    /// [`RUN_COMMIT`]
    CheckedRun,
    /// [`WRITE_IN_TRY`]
    WriteInTry,
    /// [`TRUNCATE_TEMPORARY`]
    TruncateTemporary,
    /// [`TRUNCATE_SUBSCRIBED`]
    TruncateSubscribed,
    /// [`TRUNCATE_MAY_BE_TEMPORARY`]
    TruncateMayBeTemporary,
    /// [`CALL_MAY_RAISE`]
    CallMayRaise,
}

impl ErrorMarker {
    const ALL: [Self; 6] = [
        Self::CheckedRun,
        Self::WriteInTry,
        Self::TruncateTemporary,
        Self::TruncateSubscribed,
        Self::TruncateMayBeTemporary,
        Self::CallMayRaise,
    ];

    const fn text(self) -> &'static str {
        match self {
            Self::CheckedRun => RUN_COMMIT,
            Self::WriteInTry => WRITE_IN_TRY,
            Self::TruncateTemporary => TRUNCATE_TEMPORARY,
            Self::TruncateSubscribed => TRUNCATE_SUBSCRIBED,
            Self::TruncateMayBeTemporary => TRUNCATE_MAY_BE_TEMPORARY,
            Self::CallMayRaise => CALL_MAY_RAISE,
        }
    }

    /// The marker with the text `rid`; `None` for any other resource.
    pub(crate) fn of(rid: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.text() == rid)
    }

    /// Whether the call raises the error only for some values or records, and which one it meets is
    /// not known.
    pub(crate) fn only_may_raise(self) -> bool {
        match self {
            Self::TruncateMayBeTemporary | Self::CallMayRaise => true,
            // No value decides these two, but a write that is pending, or the server's setting. Policy
            // reports have always called them certain (3.1.0 too).
            Self::CheckedRun | Self::WriteInTry => false,
            Self::TruncateTemporary | Self::TruncateSubscribed => false,
        }
    }

    /// The resource of a fact with this marker.
    fn resource(self) -> Option<String> {
        debug_assert_eq!(Self::of(self.text()), Some(self), "add it to `ALL`");
        Some(self.text().to_string())
    }
}

/// ENG-482, ENG-345: whether `rid` is a `Truncate` error marker or [`CALL_MAY_RAISE`] (a marker,
/// no resource the fact touches: digest groups and impact keys keep it apart).
pub(crate) fn is_error_marker(rid: &str) -> bool {
    matches!(
        rid,
        TRUNCATE_TEMPORARY | TRUNCATE_SUBSCRIBED | TRUNCATE_MAY_BE_TEMPORARY | CALL_MAY_RAISE
    )
}

/// ENG-482: the error a record operation of `routine` raises as a `Truncate`
/// ([`TRUNCATE_TEMPORARY`], [`TRUNCATE_SUBSCRIBED`],
/// [`TRUNCATE_MAY_BE_TEMPORARY`]); `None` for any other operation and for a
/// `Truncate` of a record declared physical, or known not temporary, on a table
/// no loaded app subscribes the delete events of.
pub(crate) fn truncate_error(
    op: &crate::program::model::workspace::ModelRecordOperation,
    routine: &ModelRoutine,
) -> Option<ErrorMarker> {
    if op.op != "Truncate" {
        return None;
    }
    // An absent state is not known either: a "may" (a missed error is the
    // risk here, not a false finding).
    let temp = op
        .temp_state
        .get(routine)
        .and_then(crate::program::body::features::PTempState::known_value);
    // sol r1: "temporary" by declaration only. The temp state also takes a routine's
    // entry guard, which proves no record temporary;
    // a declared physical record is one. In a routine opaque to names a name may
    // be a `with` record's, so a temporary declaration is not known; a physical
    // one holds (sol r2 W1: a `with` record cannot shadow a Record variable).
    let declared = op
        .declared_temporary
        .filter(|&d| !d || !routine.names_opaque);
    if declared == Some(true) {
        Some(ErrorMarker::TruncateTemporary)
    } else if op.delete_events_subscribed {
        Some(ErrorMarker::TruncateSubscribed)
    } else if declared == Some(false) {
        None
    } else if temp != Some(false) {
        Some(ErrorMarker::TruncateMayBeTemporary)
    } else {
        None
    }
}

/// Map an object-run kind to the dispatch resourceKind (al-sem `dispatch.ts`).
fn object_type_to_resource_kind(object_type: &str) -> &'static str {
    match object_type {
        "Codeunit" => "codeunit",
        "Page" => "page",
        "Report" => "report",
        _ => "codeunit",
    }
}

/// Map an EventSymbol.eventKind to its CapabilityExtra event class. Faithful port
/// of al-sem `summary-runner.ts` `mapEventKindToClass`: business→Business,
/// internal→Internal, trigger→Trigger, EVERYTHING else (incl. "integration" /
/// "unknown") → Integration. The Rust event graph emits lowercase kinds
/// ("integration" / "business" / "unknown").
fn map_event_kind_to_class(event_kind: &str) -> &'static str {
    match event_kind {
        "business" => "Business",
        "internal" => "Internal",
        "trigger" => "Trigger",
        _ => "Integration",
    }
}

/// Map a lowercased IsolatedStorage method to its capability op (al-sem
/// `isolated-storage.ts` ISOLATED_STORAGE_OPS), or `None`.
fn isolated_storage_op(method_lc: &str) -> Option<&'static str> {
    match method_lc {
        // No `getencrypted`: AL has none (AL0132); `Get` reads encrypted values too.
        "get" | "contains" => Some("store-read"),
        "set" | "setencrypted" => Some("store-write"),
        "delete" => Some("store-delete"),
        _ => None,
    }
}

/// The capability op of call site `cs` when it is a platform `IsolatedStorage`
/// call (the `isolated-storage` facts; the trap search reads it too, ENG-464).
/// ENG-382: an undecided site is no platform call (`platform_firm`), so it is unknown code.
pub(crate) fn isolated_storage_site_op(cs: &PCallSite) -> Option<&'static str> {
    let PCallee::Member { receiver, method } = &cs.callee else {
        return None;
    };
    if receiver.fold_identifier() != "isolatedstorage" || !cs.platform_firm() {
        return None;
    }
    isolated_storage_op(&method.fold_identifier())
}

/// Parse a DataScope enum text → `StorageExtra.scope` (al-sem `parseDataScope`).
fn parse_data_scope(text: &str) -> String {
    let lower = text.fold_identifier();
    if lower.contains("::company") {
        "Company".to_string()
    } else if lower.contains("::user") {
        "User".to_string()
    } else if lower.contains("::module") {
        "Module".to_string()
    } else {
        "unknown".to_string()
    }
}

use crate::program::body::capability::io::{http_method, is_file_write_call};

/// Confidence derivation from a `ValueSource` (al-sem `confidenceFromSource`).
fn confidence_from_source(vs: &ValueSource) -> &'static str {
    match vs {
        ValueSource::Literal { .. } | ValueSource::Enum { .. } => "static",
        ValueSource::ConstantVar { initializer, .. } => confidence_from_source(initializer),
        ValueSource::Parameter { .. } => "userDynamic",
        ValueSource::TableField { .. } => "configDynamic",
        ValueSource::Expression | ValueSource::Unknown => "unresolved",
    }
}

/// A minimal variable index for value-source classification: lowercased name →
/// (is_parameter, parameter_index, declared_type, table_id?). Built from the L3
/// routine's record vars + lexical variables.
struct VarInfo {
    is_parameter: bool,
    parameter_index: u32,
    /// Declared type — `receiverTypeOf` (http/file-blob/ui-window-open receiver
    /// classification) + the member-expression (table-field) record check read it.
    declared_type: String,
    /// Resolved internal TableId when this var is a record variable — feeds the
    /// member-expression (table-field) value-source branch (`classifyMemberExpression`).
    table_id: Option<String>,
    /// The L2-captured one-hop initializer as a `ValueSource` (al-sem
    /// `VariableSymbol.initializer`). Feeds `classifyIdentifier`'s constant-var
    /// resolution + the one-hop var-to-var alias chase.
    initializer: Option<ValueSource>,
}

/// Classify a call-argument `PExpressionInfo` into a `ValueSource`. A focused
/// port of al-sem `value-source.ts` covering the literal / enum / database-ref /
/// parameter / member-expression (table-field) forms the dispatch + background +
/// IO families need. Constant-var initializer chasing requires the L2 captured
/// initializer (dropped at L3); unresolved local identifiers degrade to
/// `Expression` (matching al-sem when no initializer is captured).
fn classify_value_source(
    info: Option<&PExpressionInfo>,
    variables: &HashMap<String, VarInfo>,
) -> ValueSource {
    let Some(info) = info else {
        return ValueSource::Unknown;
    };
    match info.kind.as_str() {
        "string_literal" => ValueSource::Literal {
            value: info
                .value
                .as_ref()
                .map(|s| s.to_string())
                .unwrap_or_else(|| strip_single_quotes(&info.text)),
        },
        "integer" | "decimal" | "boolean" => ValueSource::Literal {
            value: info
                .value
                .as_ref()
                .map(|s| s.to_string())
                .unwrap_or_else(|| info.text.trim().to_string()),
        },
        "qualified_enum_value" | "database_reference" => {
            let enum_name = info
                .qualifier
                .as_deref()
                .map(strip_double_quotes)
                .map(|s| s.to_string());
            // al-sem value-source.ts: `info.member ?? info.value ?? ""` — the `?? ""`
            // floor means `member` is ALWAYS a string (worst case ""), so it is always
            // serialized. Without the floor, a qualified_enum_value/database_reference
            // whose ExpressionInfo carries neither member nor value would omit the key
            // where al-sem emits "". (Corpus-invisible: corpus enum refs are well-formed.)
            let member = info
                .member
                .clone()
                .or_else(|| info.value.clone())
                .map(|s| s.to_string())
                .or(Some(String::new()));
            ValueSource::Enum {
                enum_name: enum_name.unwrap_or_default(),
                member,
            }
        }
        "identifier" | "quoted_identifier" => {
            let name = info
                .value
                .clone()
                .unwrap_or_else(|| info.text.clone())
                .fold_identifier();
            classify_identifier(&name, variables, 0)
        }
        "member_expression" => classify_member_expression(&info.text, variables),
        "unary_expression" => match &info.value {
            Some(v) => ValueSource::Literal {
                value: v.to_string(),
            },
            None => ValueSource::Expression,
        },
        _ => ValueSource::Expression,
    }
}

const MAX_CHASE_DEPTH: u32 = 3;

/// Resolve an identifier name to a `ValueSource`. Faithful port of al-sem
/// `value-source.ts` `classifyIdentifier`: a parameter → `parameter`; a local
/// with a resolved initializer → that initializer (one-hop var-to-var alias
/// chase, capped at `MAX_CHASE_DEPTH`); a local with no / opaque initializer →
/// `constant-var`. Unknown name → `expression`.
fn classify_identifier(
    name_lower: &str,
    variables: &HashMap<String, VarInfo>,
    depth: u32,
) -> ValueSource {
    let Some(sym) = variables.get(name_lower) else {
        return ValueSource::Expression;
    };
    if sym.is_parameter {
        return ValueSource::Parameter {
            index: sym.parameter_index,
            var_name: name_lower.to_string(),
        };
    }
    let init = sym.initializer.clone();
    match &init {
        None | Some(ValueSource::Unknown) | Some(ValueSource::Expression) => {
            // No initializer captured or it's already opaque — emit constant-var.
            ValueSource::ConstantVar {
                var_name: name_lower.to_string(),
                initializer: Box::new(init.unwrap_or(ValueSource::Unknown)),
            }
        }
        Some(init_vs) => {
            if depth >= MAX_CHASE_DEPTH {
                // Depth cap — keep the raw initializer, don't recurse.
                return ValueSource::ConstantVar {
                    var_name: name_lower.to_string(),
                    initializer: Box::new(init_vs.clone()),
                };
            }
            if let ValueSource::ConstantVar {
                var_name: inner, ..
            } = init_vs
            {
                let deeper = classify_identifier(inner, variables, depth + 1);
                if matches!(
                    deeper,
                    ValueSource::Literal { .. }
                        | ValueSource::Enum { .. }
                        | ValueSource::Parameter { .. }
                ) {
                    return deeper;
                }
                return ValueSource::ConstantVar {
                    var_name: name_lower.to_string(),
                    initializer: Box::new(deeper),
                };
            }
            // Initializer already a resolved kind (literal / enum / parameter / table-field).
            init_vs.clone()
        }
    }
}

/// Classify a `member_expression` text (`Receiver.Field`) as a `table-field`
/// ValueSource when the receiver resolves to a record-typed variable; else
/// `expression`. Faithful port of al-sem `value-source.ts`
/// `classifyMemberExpression`. The first `.` separates receiver from field.
fn classify_member_expression(text: &str, variables: &HashMap<String, VarInfo>) -> ValueSource {
    let Some(dot_idx) = text.find('.') else {
        return ValueSource::Expression;
    };
    let receiver_raw = text[..dot_idx].trim();
    let field_raw = text[dot_idx + 1..].trim();
    let receiver_lower = receiver_raw.fold_identifier();
    let Some(sym) = variables.get(&receiver_lower) else {
        return ValueSource::Expression;
    };
    let decl = sym.declared_type.fold_identifier();
    let is_record =
        decl.starts_with("record ") || decl == "record" || decl.starts_with("recordref");
    if !is_record {
        return ValueSource::Expression;
    }
    let field_name = strip_double_quotes(field_raw).to_string();
    let table_id = sym
        .table_id
        .clone()
        .unwrap_or_else(|| "unknown".to_string());
    ValueSource::TableField {
        table_id,
        field_name,
    }
}

/// Parse an L2-captured `VariableSymbol.initializer` JSON value into a
/// `ValueSource`. Mirrors al-sem's `ValueSource` JSON shape. Unknown / malformed
/// shapes degrade to `ValueSource::Unknown` (engine-never-throws).
fn value_source_from_json(v: &serde_json::Value) -> ValueSource {
    let Some(kind) = v.get("kind").and_then(|k| k.as_str()) else {
        return ValueSource::Unknown;
    };
    match kind {
        "literal" => ValueSource::Literal {
            value: v
                .get("value")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string(),
        },
        "enum" => ValueSource::Enum {
            enum_name: v
                .get("enumName")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string(),
            member: v
                .get("member")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        },
        "constant-var" => ValueSource::ConstantVar {
            var_name: v
                .get("varName")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string(),
            initializer: Box::new(
                v.get("initializer")
                    .map(value_source_from_json)
                    .unwrap_or(ValueSource::Unknown),
            ),
        },
        "parameter" => ValueSource::Parameter {
            index: v.get("index").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
            var_name: v
                .get("varName")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string(),
        },
        "table-field" => ValueSource::TableField {
            table_id: v
                .get("tableId")
                .and_then(|x| x.as_str())
                .unwrap_or("unknown")
                .to_string(),
            field_name: v
                .get("fieldName")
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .to_string(),
        },
        "expression" => ValueSource::Expression,
        _ => ValueSource::Unknown,
    }
}

fn strip_single_quotes(s: &str) -> String {
    let t = s.trim();
    let b = t.as_bytes();
    if b.len() >= 2 && b[0] == b'\'' && b[b.len() - 1] == b'\'' {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn strip_double_quotes(s: &str) -> &str {
    let t = s.trim();
    let b = t.as_bytes();
    if b.len() >= 2 && b[0] == b'"' && b[b.len() - 1] == b'"' {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

/// Why `routine`'s own body gives it no complete direct coverage: an opaque
/// dependency routine (no body) or a body the parser did not finish. `None` for
/// a cataloged platform native and a readable body. The one rule
/// [`direct_facts_for_routine`] and [`AbsenceCones`] read (ENG-679).
pub(crate) fn direct_coverage_gap(routine: &ModelRoutine) -> Option<&'static str> {
    if crate::program::model::platform_natives::pure_native(routine).is_some() {
        None
    } else if !routine.body_available {
        Some("opaque-dependency")
    } else if routine.parse_incomplete {
        Some("parse-incomplete")
    } else {
        None
    }
}

/// Build the per-routine direct capability facts in al-sem extractor order
/// (table → dispatch → … → events) for the families the source-only cone needs,
/// PLUS the L4 publisher-fact injection. Returns `(facts, status, reasons)`.
///
/// Opaque / parse-incomplete routines yield `([], "unknown", reasons)` mirroring
/// the summary-runner.ts:553-559 override.
pub(crate) fn direct_facts_for_routine(
    routine: &ModelRoutine,
    publisher_events: &[&EventSymbol],
) -> (Vec<CapabilityFact>, String, Vec<String>) {
    let made = make_direct_facts(routine, publisher_events);
    debug_assert_eq!(
        unlisted_fact_kind(made.0.iter().map(|f| (f.op, f.resource_kind))),
        None,
        "a fact kind FACT_KINDS does not list"
    );
    made
}

fn make_direct_facts(
    routine: &ModelRoutine,
    publisher_events: &[&EventSymbol],
) -> (Vec<CapabilityFact>, String, Vec<String>) {
    // A cataloged platform native: known behaviour, no AL body needed.
    if let Some(n) = crate::program::model::platform_natives::pure_native(routine) {
        let facts = if n.may_error {
            vec![CapabilityFact {
                subject: routine.id.clone(),
                op: "error-implicit",
                resource_kind: "error",
                resource_id: None,
                resource_arg_source: None,
                confidence: "static",
                provenance: "direct",
                via: "self",
                witness_operation_id: None,
                witness_callsite_id: None,
                witness_first_hop_operation_id: None,
                witness_first_hop_event_id: None,
                extra: None,
            }]
        } else {
            Vec::new()
        };
        return (facts, "complete".to_string(), Vec::new());
    }
    if let Some(reason) = direct_coverage_gap(routine) {
        return (Vec::new(), "unknown".to_string(), vec![reason.to_string()]);
    }

    // Variable index for value-source classification + receiverTypeOf. Built from
    // the L3 lexical variables ALONE (which already include the parameters as
    // VariableSymbols with isParameter=true), LAST-wins per lowercased name —
    // mirroring al-sem's orchestrator `for (v of features.variables)
    // variables.set(v.name, v)`. Record-var TableIds are folded in afterwards so
    // the member-expression (table-field) value-source branch can resolve.
    //
    // NOTE: al-sem reads `sym.tableId` off the VariableSymbol, which is NOT
    // populated for source-only routines (the VariableSymbol carries no resolved
    // tableId — only the RecordVariable does), so a `Receiver.Field` member-expr
    // resolves to `table-field` with `tableId: "unknown"`. We therefore DO NOT
    // fold the resolved record-var tableId here: doing so would over-resolve vs
    // al-sem (confirmed by the ws-policy-api-dynamic-dispatch golden, which carries
    // `tableId: "unknown"`).
    let mut variables: HashMap<String, VarInfo> = HashMap::new();
    for v in routine.variables.iter() {
        variables.insert(
            v.name.fold_identifier(),
            VarInfo {
                is_parameter: v.is_parameter,
                parameter_index: v.parameter_index.unwrap_or(0),
                declared_type: v.declared_type.clone(),
                table_id: None,
                initializer: v.initializer.as_ref().map(value_source_from_json),
            },
        );
    }

    // ── Unreachable exclusion (extractor.ts:100-142) ───────────────────────
    // Operation sites / call sites with controlContext === "unreachable" never
    // produce capability facts. recordOperations share IDs with operationSites,
    // so exclude record ops whose id is in the unreachable-op-id set.
    let mut unreachable_op_ids: BTreeSet<String> = BTreeSet::new();
    for op in &routine.operation_sites {
        if op.control_context.as_deref() == Some("unreachable") {
            unreachable_op_ids.insert(op.id.clone());
        }
    }
    let record_ops: Vec<&crate::program::model::workspace::ModelRecordOperation> = routine
        .record_operations
        .iter()
        .filter(|op| !unreachable_op_ids.contains(&op.id))
        .collect();
    let call_sites: Vec<&PCallSite> = routine
        .call_sites
        .iter()
        .filter(|cs| cs.control_context.as_deref() != Some("unreachable"))
        .collect();
    let operation_sites: Vec<&POperationSite> = routine
        .operation_sites
        .iter()
        .filter(|op| op.control_context.as_deref() != Some("unreachable"))
        .collect();

    let mut facts: Vec<CapabilityFact> = Vec::new();
    let reasons: Vec<String> = Vec::new();

    // `receiverTypeOf` — declared type of a named receiver, else "unknown"
    // (extractor.ts:147). Used by http / file-blob / ui-window-open families.
    let receiver_type_of = |name: &str| -> String {
        variables
            .get(&name.fold_identifier())
            .map(|v| v.declared_type.clone())
            .unwrap_or_else(|| "unknown".to_string())
    };

    // ── table family (al-sem table.ts) ─────────────────────────────────────
    // The record operations, then the `FieldRef` operations (engine limits
    // B5; never at an unreachable call site, `flow_fields`).
    for op in record_ops
        .iter()
        .copied()
        .chain(&routine.field_ref_operations)
    {
        // Engine limits B5: a read of each FlowField destination table this
        // operation reads (`program::model::flow_fields`); an undecided one is
        // an unresolved table read, never no read. A `CalcFields` of a
        // FlowField over the record's own table is the host fact below.
        for ffr in &op.flow_field_reads {
            if ffr.repeats_host_read(op, routine) {
                continue;
            }
            let resource_id = match &ffr.source {
                crate::program::model::flow_fields::FlowFieldSource::Table { table_id, .. } => {
                    Some(table_id.clone())
                }
                crate::program::model::flow_fields::FlowFieldSource::Undecided(_) => None,
            };
            let confidence = if resource_id.is_some() {
                "static"
            } else {
                "unresolved"
            };
            facts.push(CapabilityFact {
                subject: routine.id.clone(),
                op: "read",
                resource_kind: "table",
                resource_id,
                resource_arg_source: None,
                confidence,
                provenance: "direct",
                via: "self",
                witness_operation_id: Some(op.id.clone()),
                witness_callsite_id: None,
                witness_first_hop_operation_id: None,
                witness_first_hop_event_id: None,
                extra: Some(CapabilityExtra::Table {
                    record_variable_id: None,
                    temp_state: Some(crate::program::body::features::PTempState {
                        kind: "known".into(),
                        value: Some(ffr.temporary()),
                        parameter_index: None,
                    }),
                    op_subtype: Some("CalcFields".to_string()),
                }),
            });
        }
        // The one table op map shared with L2 (#69 D5, #100).
        let Some(cap_op) = table_commit::map_op(&op.op) else {
            continue;
        };
        // ENG-479: a link-family operation's table is Record Link
        // (`record_types::record_link_operation`).
        let resource_id = op.table_id.clone();
        let confidence = if resource_id.is_some() {
            "static"
        } else {
            "unresolved"
        };
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: cap_op,
            resource_kind: "table",
            resource_id,
            resource_arg_source: None,
            confidence,
            provenance: "direct",
            via: "self",
            witness_operation_id: Some(op.id.clone()),
            witness_callsite_id: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Table {
                record_variable_id: op.record_variable_id.clone(),
                temp_state: op.temp_state.get(routine).cloned(),
                op_subtype: Some(op.op.clone()),
            }),
        });
    }
    // ENG-313: a `DataTransfer` copy writes the table `SetTables` named. That call is not read
    // here, so it is a write to a table that is not known, and no sure write: it may copy no row.
    for cs in &call_sites {
        if !cs.rare.as_ref().is_some_and(|x| x.unmodelled_table_write) {
            continue;
        }
        let PCallee::Member { method, .. } = &cs.callee else {
            continue;
        };
        let (op, name) = match method.fold_identifier().as_str() {
            "copyrows" => ("insert", "CopyRows"),
            "copyfields" => ("modify", "CopyFields"),
            _ => continue,
        };
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op,
            resource_kind: "table",
            resource_id: None,
            resource_arg_source: None,
            confidence: "unresolved",
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Table {
                record_variable_id: None,
                temp_state: None,
                op_subtype: Some(name.to_string()),
            }),
        });
    }

    // ── commit family (al-sem commit.ts) ───────────────────────────────────
    // One fact per operationSite with kind === "commit".
    for op in &operation_sites {
        if op.kind == "commit" {
            facts.push(CapabilityFact {
                subject: routine.id.clone(),
                op: "commit",
                resource_kind: "transaction",
                resource_id: None,
                resource_arg_source: None,
                confidence: "static",
                provenance: "direct",
                via: "self",
                witness_operation_id: Some(op.id.clone()),
                witness_callsite_id: None,
                witness_first_hop_operation_id: None,
                witness_first_hop_event_id: None,
                extra: None,
            });
        }
    }
    // ENG-09: a checked `Codeunit.Run` commits its own changes when it ends
    // without an error (Learn; measured on BC 28: also under
    // `[CommitBehavior(Ignore)]` and `(Error)`), witnessed by its call site.
    // Its resource ([`RUN_COMMIT`]) keeps it apart from a `Commit()`, which
    // `[CommitBehavior]` does change: its own cone entry, its own witness
    // carriers (`is_bfs_carrier`), `commit_scope::is_run_commit`.
    for cs in &call_sites {
        if cs.checked_run {
            facts.push(CapabilityFact {
                subject: routine.id.clone(),
                op: "commit",
                resource_kind: "transaction",
                resource_id: Some(RUN_COMMIT.to_string()),
                resource_arg_source: None,
                confidence: "static",
                provenance: "direct",
                via: "self",
                witness_operation_id: None,
                witness_callsite_id: Some(cs.id.clone()),
                witness_first_hop_operation_id: None,
                witness_first_hop_event_id: None,
                extra: None,
            });
        }
    }

    // ── dispatch family (al-sem dispatch.ts) ───────────────────────────────
    for cs in &call_sites {
        match &cs.callee {
            PCallee::ObjectRun { object_kind, .. } => {
                let object_type = object_kind.clone();
                let target = classify_value_source(cs.argument_infos.first(), &variables);
                let confidence = confidence_from_source(&target);
                facts.push(CapabilityFact {
                    subject: routine.id.clone(),
                    op: "execute",
                    resource_kind: object_type_to_resource_kind(&object_type),
                    resource_id: None,
                    resource_arg_source: Some(target),
                    confidence,
                    provenance: "direct",
                    via: "self",
                    witness_operation_id: None,
                    witness_callsite_id: Some(cs.id.clone()),
                    witness_first_hop_operation_id: None,
                    witness_first_hop_event_id: None,
                    extra: Some(CapabilityExtra::Dispatch {
                        object_type,
                        modal: None,
                    }),
                });
            }
            // ENG-266: a `Page.RunModal` a declaration takes is no run.
            PCallee::Member { .. } if !cs.platform_firm() => {}
            PCallee::Member { receiver, method } => {
                let key = format!(
                    "{}|{}",
                    receiver.fold_identifier(),
                    method.fold_identifier()
                );
                let (object_type, modal): (&str, Option<bool>) = match key.as_str() {
                    "page|runmodal" => ("Page", Some(true)),
                    "report|execute" => ("Report", None),
                    _ => continue,
                };
                let target = classify_value_source(cs.argument_infos.first(), &variables);
                let confidence = confidence_from_source(&target);
                facts.push(CapabilityFact {
                    subject: routine.id.clone(),
                    op: "execute",
                    resource_kind: object_type_to_resource_kind(object_type),
                    resource_id: None,
                    resource_arg_source: Some(target),
                    confidence,
                    provenance: "direct",
                    via: "self",
                    witness_operation_id: None,
                    witness_callsite_id: Some(cs.id.clone()),
                    witness_first_hop_operation_id: None,
                    witness_first_hop_event_id: None,
                    extra: Some(CapabilityExtra::Dispatch {
                        object_type: object_type.to_string(),
                        modal,
                    }),
                });
            }
            _ => {}
        }
    }

    // ── http family (al-sem http.ts) ───────────────────────────────────────
    // HttpClient member calls, by the receiver's declared type in any letter case (ENG-325).
    let http_call = |cs: &PCallSite| match &cs.callee {
        PCallee::Member { receiver, method }
            if receiver_type_of(receiver).eq_fold_identifier("HttpClient") =>
        {
            http_method(method)
        }
        _ => None,
    };
    let http_calls: HashMap<&str, &'static str> = (call_sites.iter())
        .filter_map(|cs| Some((cs.id.as_str(), http_call(cs)?)))
        .collect();
    let possible = super::http_choice::possible_calls(routine, &http_calls, None);
    for cs in &call_sites {
        let Some(http_method) = http_calls.get(cs.id.as_str()).copied() else {
            continue;
        };
        let is_send = http_method == "Send";
        // .Send(Request, Response): arg[0] is the body, no URL.
        // .Post/.Put/.Patch(Url, Request, Response): arg[0] URL, arg[1] body.
        let (url_info, body_info) = if is_send {
            (None, cs.argument_infos.first())
        } else {
            (cs.argument_infos.first(), cs.argument_infos.get(1))
        };
        let url_source = match url_info {
            Some(i) => classify_value_source(Some(i), &variables),
            None => ValueSource::Unknown,
        };
        let body_arg_source = body_info.map(|i| classify_value_source(Some(i), &variables));
        let confidence = confidence_from_source(&url_source);
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "send",
            resource_kind: "http",
            resource_id: None,
            resource_arg_source: Some(url_source),
            confidence,
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Http {
                method: http_method.to_string(),
                body_arg_source,
                possible: possible.contains(cs.id.as_str()),
                chosen: None,
            }),
        });
    }

    // ── telemetry family (al-sem telemetry.ts) ─────────────────────────────
    // Session.LogMessage(...) member OR bare LogMessage(...).
    for cs in &call_sites {
        // ENG-266: a `LogMessage` a declaration takes logs nothing.
        if !cs.platform_firm() {
            continue;
        }
        let matches = match &cs.callee {
            PCallee::Member { receiver, method } => {
                receiver.fold_identifier() == "session" && method.fold_identifier() == "logmessage"
            }
            PCallee::Bare { name } => name.fold_identifier() == "logmessage",
            _ => false,
        };
        if !matches {
            continue;
        }
        let event_id_source = match cs.argument_infos.first() {
            Some(i) => classify_value_source(Some(i), &variables),
            None => ValueSource::Unknown,
        };
        let confidence = confidence_from_source(&event_id_source);
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "log",
            resource_kind: "telemetry",
            resource_id: None,
            resource_arg_source: Some(event_id_source),
            confidence,
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        });
    }

    // ── isolated-storage family (al-sem isolated-storage.ts) ───────────────
    for cs in &call_sites {
        let Some(op) = isolated_storage_site_op(cs) else {
            continue;
        };
        let key_source = match cs.argument_infos.first() {
            Some(i) => classify_value_source(Some(i), &variables),
            None => ValueSource::Unknown,
        };
        let confidence = confidence_from_source(&key_source);
        // store-write: capture value arg (arg[1]) + scope (arg[2]).
        let (value_arg_source, scope) = if op == "store-write" {
            let value = cs
                .argument_infos
                .get(1)
                .map(|i| classify_value_source(Some(i), &variables));
            let scope = cs.argument_infos.get(2).map(|i| parse_data_scope(&i.text));
            (value, scope)
        } else {
            (None, None)
        };
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op,
            resource_kind: "isolated-storage",
            resource_id: None,
            resource_arg_source: Some(key_source.clone()),
            confidence,
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Storage {
                key_arg_source: Some(key_source),
                value_arg_source,
                scope,
            }),
        });
    }

    // ── hyperlink family (al-sem hyperlink.ts) ─────────────────────────────
    // Bare Hyperlink(url) → op=open, resourceKind=ui.
    for cs in &call_sites {
        let PCallee::Bare { name } = &cs.callee else {
            continue;
        };
        if name.fold_identifier() != "hyperlink" || !cs.platform_firm() {
            continue;
        }
        let url_source = match cs.argument_infos.first() {
            Some(i) => classify_value_source(Some(i), &variables),
            None => ValueSource::Unknown,
        };
        let confidence = confidence_from_source(&url_source);
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "open",
            resource_kind: "ui",
            resource_id: None,
            resource_arg_source: Some(url_source),
            confidence,
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        });
    }

    // ── file-blob family (al-sem file-blob.ts) ─────────────────────────────
    // Write-side `File` member methods (`is_file_write_call`; an in-memory
    // `Temp Blob` stream is not file I/O). op=write-blob, resourceKind=file.
    for cs in &call_sites {
        let PCallee::Member { receiver, method } = &cs.callee else {
            continue;
        };
        if !is_file_write_call(&receiver_type_of(receiver), &method.fold_identifier()) {
            continue;
        }
        let arg_source = match cs.argument_infos.first() {
            Some(i) => classify_value_source(Some(i), &variables),
            None => ValueSource::Unknown,
        };
        let confidence = confidence_from_source(&arg_source);
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "write-blob",
            resource_kind: "file",
            resource_id: None,
            resource_arg_source: Some(arg_source),
            confidence,
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        });
    }

    // ── background family ──────────────────────────────────────────────────
    // Every background start in `program::resolve::background::STARTERS`
    // (StartSession, Session.StartSession, TaskScheduler.CreateTask,
    // CurrPage.EnqueueBackgroundTask); the resource argument is the started
    // codeunit. op=start, resourceKind=background.
    for cs in &call_sites {
        // ENG-266: never a start a declaration takes.
        let starter = crate::program::resolve::background::starter_of_site(cs);
        let Some(idx) = starter.map(|s| s.codeunit_arg) else {
            continue;
        };
        let codeunit_source = match cs.argument_infos.get(idx) {
            Some(i) => classify_value_source(Some(i), &variables),
            None => ValueSource::Unknown,
        };
        let confidence = confidence_from_source(&codeunit_source);
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "start",
            resource_kind: "background",
            resource_id: None,
            resource_arg_source: Some(codeunit_source),
            confidence,
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        });
    }

    // ── ui family (al-sem ui.ts) ───────────────────────────────────────────
    // Bare Confirm / Message / Error → ui-confirm / ui-message / ui-error.
    for cs in &call_sites {
        let PCallee::Bare { name } = &cs.callee else {
            continue;
        };
        if !cs.platform_firm() {
            continue;
        }
        let op = match name.fold_identifier().as_str() {
            "confirm" => "ui-confirm",
            "message" => "ui-message",
            "error" => "ui-error",
            _ => continue,
        };
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op,
            resource_kind: "ui",
            resource_id: None,
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        });
    }

    // ── ui-window-open family ───────────────────────────────────────────────
    // `StrMenu` and the runs of a page or report, by the one rule every reader asks.
    for cs in &call_sites {
        if crate::engine::l5::ui_call::window_call(cs, routine).is_none() {
            continue;
        }
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "ui-window-open",
            resource_kind: "ui",
            resource_id: None,
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        });
    }

    // ── client dialogs (G26) ────────────────────────────────────────────────
    // File pickers / download prompts and progress windows: the body
    // extractor's own classifier, so the two cannot drift.
    for cs in &call_sites {
        let Some(op) = crate::program::body::capability::ui_events_error::ui_dialog_call(
            cs,
            &receiver_type_of,
        ) else {
            continue;
        };
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op,
            resource_kind: "ui",
            resource_id: None,
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: Some(cs.id.clone()),
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        });
    }

    // ── events family — SUBSCRIBE side (al-sem events.ts) ──────────────────
    // A routine with an [EventSubscriber(...)] attribute emits one subscribe fact.
    if routine
        .attributes_parsed
        .iter()
        .any(|a| a.name.eq_fold_identifier("EventSubscriber"))
    {
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "subscribe",
            resource_kind: "event",
            resource_id: None,
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Event {
                event_class: "Integration".to_string(),
                include_sender: None,
            }),
        });
    }

    // ── error family (al-sem error.ts) ─────────────────────────────────────
    // One fact per operationSite with kind === "error-call".
    for op in &operation_sites {
        if op.kind == "error-call" {
            facts.push(CapabilityFact {
                subject: routine.id.clone(),
                op: "error-throw",
                resource_kind: "error",
                resource_id: None,
                resource_arg_source: None,
                confidence: "static",
                provenance: "direct",
                via: "self",
                witness_operation_id: Some(op.id.clone()),
                witness_callsite_id: None,
                witness_first_hop_operation_id: None,
                witness_first_hop_event_id: None,
                extra: None,
            });
        }
    }

    // ── implicit runtime errors (G20) ───────────────────────────────────────
    // A record lookup or write in statement position (its Boolean discarded)
    // raises an error when it fails (`implicit_error_record_op`); TestField and FieldError may always raise
    // one. Their own op, not `error-throw`: the ordering engine and the
    // detectors read `error-throw` as an explicit `Error`, and every unguarded
    // `Get` is not that. `prove … throws-error` counts both. No resource id (a
    // resource id is an identity, the snapshot's closure rule): like
    // `error-throw`, the evidence's excerpt names the call.
    {
        use crate::program::body::capability::ui_events_error::{
            agreed_var_facts, implicit_error_call, implicit_error_record_op,
        };
        let var_facts = |name: &str| {
            agreed_var_facts(
                routine.variables.iter().map(|v| {
                    (
                        v.name.as_str(),
                        v.declared_type.as_str(),
                        v.fixed_local.as_ref(),
                    )
                }),
                name,
            )
        };
        let implicit = |op: Option<String>, cs: Option<String>| CapabilityFact {
            subject: routine.id.clone(),
            op: "error-implicit",
            resource_kind: "error",
            resource_id: None,
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: op,
            witness_callsite_id: cs,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: None,
        };
        for op in &record_ops {
            if implicit_error_record_op(&op.op, op.in_statement_position).is_some() {
                facts.push(implicit(Some(op.id.clone()), None));
            }
            // ENG-482: BC refuses a `Truncate` of a temporary record, or on a
            // table with a loaded delete-event subscriber (`truncate_error`).
            if let Some(why) = truncate_error(op, routine) {
                facts.push(CapabilityFact {
                    resource_id: why.resource(),
                    ..implicit(Some(op.id.clone()), None)
                });
            }
        }
        for cs in &call_sites {
            if implicit_error_call(cs, &receiver_type_of, &var_facts).is_some() {
                facts.push(implicit(None, Some(cs.id.clone())));
            } else if cs.rare.as_ref().is_some_and(|x| {
                use crate::program::body::features::CallRaises;
                matches!(
                    x.raises,
                    Some(CallRaises::NotFollowed(_) | CallRaises::Divides)
                )
            }) {
                facts.push(CapabilityFact {
                    resource_id: ErrorMarker::CallMayRaise.resource(),
                    ..implicit(None, Some(cs.id.clone()))
                });
            }
        }
        // ENG-1226: a division by 0 raises an error (BC 28.4), and the divisor's value is not followed.
        for op in &operation_sites {
            if op.kind == crate::program::body::ir_walk::DIVISION {
                facts.push(CapabilityFact {
                    resource_id: ErrorMarker::CallMayRaise.resource(),
                    ..implicit(Some(op.id.clone()), None)
                });
            }
        }
        // ENG-22: a checked `Codeunit.Run` with a write pending raises an
        // error at the run itself, which the checked form does not catch
        // (measured on BC 28, Linux and Windows). Whether a write may be
        // pending is a route property, ruled per root by the trap pass
        // (`literal_reach::LiteralReach::run_error_verdict`). Its resource
        // ([`RUN_COMMIT`]) tells it from the other implicit errors.
        for cs in &call_sites {
            if cs.checked_run {
                facts.push(CapabilityFact {
                    resource_id: ErrorMarker::CheckedRun.resource(),
                    ..implicit(None, Some(cs.id.clone()))
                });
            }
        }
        // ENG-10: a try call raises its own error when the server refuses a
        // database write inside it (on premises, DisableWriteInsideTryFunctions;
        // measured on BC 28), which no try call catches. Whether a write may
        // run inside it is ruled per site by the trap pass
        // (`literal_reach::LiteralReach::try_refusal_verdict`).
        for cs in &call_sites {
            if cs.try_call {
                facts.push(CapabilityFact {
                    resource_id: ErrorMarker::WriteInTry.resource(),
                    ..implicit(None, Some(cs.id.clone()))
                });
            }
        }
    }

    // ── publisher-fact injection (summary-runner.ts:615-632) ───────────────
    // One direct `publish` fact per EventSymbol whose publisherRoutineId is this
    // routine. Appended AFTER the family facts (al-sem `facts = [...facts, f]`).
    for evt in publisher_events {
        facts.push(CapabilityFact {
            subject: routine.id.clone(),
            op: "publish",
            resource_kind: "event",
            resource_id: Some(evt.id.clone()),
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: None,
            witness_callsite_id: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Event {
                event_class: map_event_kind_to_class(&evt.event_kind).to_string(),
                include_sender: None,
            }),
        });
    }

    let status = if reasons.is_empty() {
        "complete"
    } else {
        "partial"
    };
    (facts, status.to_string(), reasons)
}

/// ENG-266/ENG-382: the coverage reason, blocker and note of an undecided call site: the
/// combined graph's uncertainty kind of its `Unknown(BindingUndecided)` edge, read by
/// `coverage_hole_reasons`. One spelling everywhere.
pub use super::combined_graph::BINDING_UNDECIDED;

// ===========================================================================
// The CONE — ports capability-cone.ts. Internal ids throughout.
// ===========================================================================

/// A resolved outgoing typed edge (only edges with a `to`). Mirrors al-sem
/// `TypedOutEdge`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedOutEdge {
    pub(crate) to: String,
    pub(crate) kind: String,
    pub(crate) callsite: Option<String>,
    pub(crate) event_id: Option<String>,
    /// The record operation that fires an `implicit-trigger` edge (`"{routine}/opN"`,
    /// #96 D2); `None` on every other kind. It is part of the edge's identity:
    /// two ops of one caller that fire the same trigger are two edges, each
    /// binding the trigger's `Rec` to its own op's receiver (`pd_solve::bound_site`).
    pub(crate) operation_id: Option<String>,
    /// `edge_sort_key(self)`, computed ONCE at graph build.
    ///
    /// It is both the out-edge sort key and the first-hop tie-breaker in
    /// `inherited_facts_for_singleton`, which used to call `edge_sort_key` TWICE
    /// per comparison — each call a `format!` allocation — inside a loop that runs
    /// per cone entry per out-edge over 100,419 singleton routines. The value is a
    /// pure function of the edge's identity fields, none of which change after
    /// construction, so computing it here is the same string, once.
    pub(crate) sort_key: String,
}

impl TypedOutEdge {
    pub(crate) fn new(
        to: String,
        kind: String,
        callsite: Option<String>,
        event_id: Option<String>,
        operation_id: Option<String>,
    ) -> Self {
        let mut out = TypedOutEdge {
            to,
            kind,
            callsite,
            event_id,
            operation_id,
            sort_key: String::new(),
        };
        out.sort_key = edge_sort_key(&out);
        out
    }

    /// The caller-frame site this edge is made at: its call site, or, for an
    /// `implicit-trigger` edge, the record operation that fires it. A caller's
    /// guards (`FrameGuards::by_site`) are keyed by both kinds of id, so this is
    /// the key for the requirements under which the caller takes this edge
    /// (#96 review CR3).
    pub(crate) fn site(&self) -> Option<&str> {
        self.callsite.as_deref().or(self.operation_id.as_deref())
    }
}

/// The typed-edge graph: per-routine sorted out-edges + the unresolved sources.
/// Mirrors al-sem `TypedEdgeGraph`.
pub(crate) struct TypedEdgeGraph {
    pub(crate) nodes: Vec<String>,
    pub(crate) outgoing: HashMap<String, Vec<TypedOutEdge>>,
    pub(crate) unresolved_sources: BTreeSet<String>,
}

/// `edgeSortKey(e)` = `${kind}|${callsite ?? ""}|${eventId ?? ""}|${to}`, plus
/// `|${operationId}` when the edge has one (only `implicit-trigger` edges do,
/// #96 D2), so every other edge's key is unchanged. Op ids compare as strings
/// (`…/op10` sorts before `…/op2`).
fn edge_sort_key(e: &TypedOutEdge) -> String {
    let mut key = format!(
        "{}|{}|{}|{}",
        e.kind,
        e.callsite.as_deref().unwrap_or(""),
        e.event_id.as_deref().unwrap_or(""),
        e.to
    );
    if let Some(op) = &e.operation_id {
        key.push('|');
        key.push_str(op);
    }
    key
}

/// Map a typed-edge kind to the inherited `via`. Mirrors
/// `capabilityViaForEdgeKind`.
pub(crate) fn capability_via_for_edge_kind(kind: &str) -> &'static str {
    match kind {
        "direct-call" | "variable-typed-call" | "interface-dispatch" => "call",
        "object-run-resolved" | "object-run-unresolved" => "object-run",
        // F1: a platform table event's subscriber runs by event dispatch.
        "event-dispatch" | "table-event" => "event-dispatch",
        // ENG-691: a builtin's platform event runs its subscriber by event dispatch; the test
        // runner runs a handler as the test's own code (a call).
        "platform-event" => "event-dispatch",
        "test-handler" => "call",
        "implicit-trigger" => "implicit-trigger",
        "dependency-export" => "dependency",
        _ => "call",
    }
}

/// The callsiteId carried by a typed out-edge (al-sem `callsiteIdForEdge`).
fn callsite_id_for_edge(e: &TypedEdge) -> Option<String> {
    match e.kind.as_str() {
        "direct-call"
        | "variable-typed-call"
        | "interface-dispatch"
        | "object-run-resolved"
        | "object-run-unresolved"
        | "dependency-export" => e.callsite_id.clone(),
        _ => None,
    }
}

/// Build the typed-edge graph from the typed edges (the Cone payload,
/// `Transfer::Cone`) + the node list. Mirrors al-sem `buildTypedEdgeGraph`.
///
/// An edge from a site in `dead` is left out (#288): dead code adds no facts
/// ([`direct_facts_for_routine`]), so it adds no callee and no unresolved
/// source either. The site is the edge's `callsite_id`, else its
/// `operation_id` (an implicit-trigger edge has no call site). The cone's SCCs
/// are built over this filtered graph.
fn build_typed_edge_graph(
    typed: &[TypedEdge],
    nodes: &[String],
    dead: &DeadSites<'_>,
) -> TypedEdgeGraph {
    typed_edge_graph(typed, nodes, dead, None)
}

/// ENG-762: the configured edges [`build_cut_typed_edge_graph`] left out of its graph `G'`.
/// Every one leaves a catalogued dispatcher `D` from a site in an arm body
/// ([`TypedEdge::configured`]).
#[derive(Debug, Default)]
pub(crate) struct CutEdges {
    /// Dispatcher -> the targets of its configured edges.
    pub(crate) targets: BTreeMap<String, BTreeSet<String>>,
    /// Dispatcher -> the coverage reasons of its configured sites with no target (an
    /// unresolved object run, F2): holes that are only conditional.
    pub(crate) holes: BTreeMap<String, BTreeSet<&'static str>>,
}

/// ENG-762: [`build_typed_edge_graph`] with the `configured` edges CUT: the graph `G'` the
/// fold's code facts are composed over (Tarjan, the fact fold, coverage, the producer solve,
/// the guard frames), and the cut edges beside it. A configured edge runs only when a
/// configuration row picks its arm, so what it reaches is the conditional class
/// ([`apply_configured_overlay`]), never a code fact of `D`'s callers.
pub(crate) fn build_cut_typed_edge_graph(
    typed: &[TypedEdge],
    nodes: &[String],
    dead: &DeadSites<'_>,
) -> (TypedEdgeGraph, CutEdges) {
    let mut cut = CutEdges::default();
    let g = typed_edge_graph(typed, nodes, dead, Some(&mut cut));
    (g, cut)
}

fn typed_edge_graph(
    typed: &[TypedEdge],
    nodes: &[String],
    dead: &DeadSites<'_>,
    mut cut: Option<&mut CutEdges>,
) -> TypedEdgeGraph {
    let mut outgoing: HashMap<String, Vec<TypedOutEdge>> = HashMap::new();
    let mut unresolved_sources: BTreeSet<String> = BTreeSet::new();

    for edge in typed {
        if dead.contains(&edge.from, site_of(&edge.callsite_id, &edge.operation_id)) {
            continue;
        }
        if edge.configured
            && let Some(cut) = cut.as_deref_mut()
        {
            // The same two outcomes as below, on the cut side: a hole, or a target.
            if edge.kind == "object-run-unresolved" {
                cut.holes
                    .entry(edge.from.clone())
                    .or_default()
                    .insert("object-run-unresolved");
            } else if let Some(to) = &edge.to {
                cut.targets
                    .entry(edge.from.clone())
                    .or_default()
                    .insert(to.clone());
            }
            continue;
        }
        if edge.kind == "object-run-unresolved" {
            unresolved_sources.insert(edge.from.clone());
            continue;
        }
        let Some(to) = &edge.to else {
            continue;
        };
        outgoing
            .entry(edge.from.clone())
            .or_default()
            .push(TypedOutEdge::new(
                to.clone(),
                edge.kind.clone(),
                callsite_id_for_edge(edge),
                edge.event_id.clone(),
                edge.operation_id.clone(),
            ));
    }
    for list in outgoing.values_mut() {
        list.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
    }

    let mut sorted_nodes = nodes.to_vec();
    sorted_nodes.sort();

    TypedEdgeGraph {
        nodes: sorted_nodes,
        outgoing,
        unresolved_sources,
    }
}

/// Dedup key for inherited facts —
/// `op|resourceKind|resourceId or HTTP method|confidence|tempClass`.
///
/// ⟨issue 33⟩ The last component is the BINARY temp class
/// ([`fact_is_known_temp`]) — `kt` for a provably-temporary record operation,
/// `nt` for everything else. Without it, a known-temp and a non-known-temp fact
/// about the SAME table collide, one of the two is discarded at every reduction
/// site, and which one survives is decided by distance / `rep_key` / BFS arrival
/// — none of which is about evidence quality. On the pinned CDO baseline
/// (CROSS-APP scope) that hid a physical obligation behind a temp one for
/// writes, and for **many more READS** —
/// the read set is the bigger mover, by roughly 5x. Source-only scope hid
/// about half as many, reads leading there too.
///
/// Splitting the classes is what makes the fix ADDITIVE: no reduction site
/// changes its comparison, the widened key's candidate group is a SUBSET of the
/// old one, and the fact that used to win still wins within its own class. The
/// extra entry costs at most one per key (measured on CDO: +2.0% cone entries
/// cross-app, inside the run-to-run noise band on both wall time and peak RSS).
///
/// ORDERING SAFETY, and for the RIGHT reason. A cone ([`FrozenCone`]) is sorted
/// by this string, so appending a suffix flips iteration order if one base key
/// is a proper string PREFIX of another (`'k' < '|'`). This is NOT safe because
/// `confidence` is always `"static"` — that premise is false: `confidence_from_
/// source` yields `static` / `userDynamic` / `configDynamic` / `unresolved`, and
/// the r3a3 manifest records both `unresolved` and `configDynamic`. It is safe
/// because **no one of those four values is a prefix of another, and
/// `resource_id` is only ever a table id, an event id, [`RUN_COMMIT`], [`WRITE_IN_TRY`], a
/// `Truncate` error marker ([`truncate_error`]) or an HTTP method, none of which can contain `|`.** Add a `dynamic` confidence alongside `dynamicX`, or a rid that
/// can carry a `|`, and this breaks.
///
/// What this buys is CONSERVATIVE FOR THE PHYSICAL-WRITE AND PHYSICAL-READ SETS
/// — never "conservative for permissions". `writes_physical_tables_of` and
/// `physical_table_reads_of` can only grow, but the detectors built on them are
/// not monotone in the same direction: d44 needs non-empty `writers` AND a
/// non-empty `readers \ writers`, so both sets growing moves its findings in
/// both directions independently and can DELETE one; d43 can DOWNGRADE one. All
/// of it needs triage on a real workspace, the READ half included — and note
/// that `physical_table_reads_of` has exactly ONE consumer anywhere (d44), so
/// the larger half of what this unmasks is also the hardest half to observe.
///
/// ENG-464: a fresh-key insert ([`fact_inserts_fresh_platform_key`]) shares its key with the
/// other inserts on its table. Every representative choice prefers a witness that is NOT a
/// fresh-key insert ([`dedup_direct`], [`reduce_candidates`], [`candidate_wins`]), so a key's
/// representative is fresh only when every fact merged into it is.
///
/// ENG-809: an HTTP call names no resource, so its method stands there (one of six names: no `|`).
/// Without it a near GET hides a farther POST, and a policy that forbids POST passes. A call that is
/// only possible gives way as a fresh-key insert does ([`gives_way`]).
fn inherited_fact_key(f: &CapabilityFact) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        f.op,
        f.resource_kind,
        f.resource_id
            .as_deref()
            .or_else(|| http_method_of(f))
            .unwrap_or(""),
        f.confidence,
        if fact_is_known_temp(f) {
            "kt"
        } else if f.resource_id.is_none()
            && write_op_bit(f.op).is_some()
            && fact_is_known_physical(f)
        {
            // ENG-949: a sure write with no table to name, apart from one that may be temporary.
            "np"
        } else {
            "nt"
        }
    )
}

/// ENG-464: a table insert whose key the platform generates fresh (its witness operation is
/// marked by [`crate::program::model::workspace::op_inserts_fresh_platform_key`]: a Media
/// import's Tenant Media row). An inherited fact keeps its representative's witness, and a
/// representative is fresh only when every fact merged into it is (see [`inherited_fact_key`]).
pub fn fact_inserts_fresh_platform_key(f: &CapabilityFact) -> bool {
    f.resource_kind == "table"
        && f.op == "insert"
        && f.witness_operation_id
            .as_deref()
            .is_some_and(crate::program::model::workspace::op_inserts_fresh_platform_key)
}

/// ENG-809: whether a fact with this `extra` is an HTTP call that is only possible.
pub fn extra_is_possible(extra: Option<&CapabilityExtra>) -> bool {
    matches!(extra, Some(CapabilityExtra::Http { possible: true, .. }))
}

/// Whether any other witness of its key stands for the key before `f` does, however far it is.
fn gives_way(f: &CapabilityFact) -> bool {
    fact_inserts_fresh_platform_key(f) || extra_is_possible(f.extra.as_ref())
}

/// Serialize a ValueSource to a stable JSON-ish string for `repKey`
/// (`JSON.stringify(resourceArgSource ?? null)` parity). Uses serde_json on a
/// canonical projection so the byte form matches al-sem's `JSON.stringify`.
fn value_source_json(vs: &Option<ValueSource>) -> String {
    match vs {
        None => "null".to_string(),
        Some(v) => serde_json::to_string(&value_source_to_json(v)).unwrap_or_default(),
    }
}

pub(crate) fn value_source_to_json(vs: &ValueSource) -> serde_json::Value {
    use serde_json::json;
    match vs {
        ValueSource::Literal { value } => json!({"kind":"literal","value":value}),
        ValueSource::Enum { enum_name, member } => match member {
            Some(m) => json!({"kind":"enum","enumName":enum_name,"member":m}),
            None => json!({"kind":"enum","enumName":enum_name}),
        },
        ValueSource::ConstantVar {
            var_name,
            initializer,
        } => {
            json!({"kind":"constant-var","varName":var_name,"initializer":value_source_to_json(initializer)})
        }
        ValueSource::Parameter { index, var_name } => {
            json!({"kind":"parameter","index":index,"varName":var_name})
        }
        ValueSource::TableField {
            table_id,
            field_name,
        } => json!({"kind":"table-field","tableId":table_id,"fieldName":field_name}),
        ValueSource::Expression => json!({"kind":"expression"}),
        ValueSource::Unknown => json!({"kind":"unknown"}),
    }
}

/// Serialize a CapabilityExtra to a stable JSON string for `repKey`
/// (`JSON.stringify(extra ?? null)` parity).
fn extra_json(extra: &Option<CapabilityExtra>) -> String {
    match extra {
        None => "null".to_string(),
        Some(e) => serde_json::to_string(&extra_to_json(e)).unwrap_or_default(),
    }
}

pub(crate) fn extra_to_json(e: &CapabilityExtra) -> serde_json::Value {
    use serde_json::json;
    match e {
        CapabilityExtra::Table {
            record_variable_id,
            temp_state,
            op_subtype,
        } => {
            let mut m = serde_json::Map::new();
            m.insert("kind".into(), json!("table"));
            if let Some(rv) = record_variable_id {
                m.insert("recordVariableId".into(), json!(rv));
            }
            if let Some(ts) = temp_state {
                m.insert("tempState".into(), temp_state_to_json(ts));
            }
            if let Some(os) = op_subtype {
                m.insert("opSubtype".into(), json!(os));
            }
            serde_json::Value::Object(m)
        }
        CapabilityExtra::Dispatch { object_type, modal } => {
            let mut m = serde_json::Map::new();
            m.insert("kind".into(), json!("dispatch"));
            m.insert("objectType".into(), json!(object_type));
            if let Some(md) = modal {
                m.insert("modal".into(), json!(md));
            }
            serde_json::Value::Object(m)
        }
        CapabilityExtra::Event {
            event_class,
            include_sender,
        } => {
            let mut m = serde_json::Map::new();
            m.insert("kind".into(), json!("event"));
            m.insert("eventClass".into(), json!(event_class));
            if let Some(is) = include_sender {
                m.insert("includeSender".into(), json!(is));
            }
            serde_json::Value::Object(m)
        }
        CapabilityExtra::Http {
            method,
            body_arg_source,
            possible,
            chosen: _,
        } => {
            let mut m = serde_json::Map::new();
            m.insert("kind".into(), json!("http"));
            m.insert("method".into(), json!(method));
            if *possible {
                m.insert("possible".into(), json!(true));
            }
            if let Some(bs) = body_arg_source {
                m.insert("bodyArgSource".into(), value_source_to_json(bs));
            }
            serde_json::Value::Object(m)
        }
        CapabilityExtra::Storage {
            key_arg_source,
            value_arg_source,
            scope,
        } => {
            let mut m = serde_json::Map::new();
            m.insert("kind".into(), json!("storage"));
            if let Some(ks) = key_arg_source {
                m.insert("keyArgSource".into(), value_source_to_json(ks));
            }
            if let Some(vs) = value_arg_source {
                m.insert("valueArgSource".into(), value_source_to_json(vs));
            }
            if let Some(sc) = scope {
                m.insert("scope".into(), json!(sc));
            }
            serde_json::Value::Object(m)
        }
    }
}

fn temp_state_to_json(ts: &crate::program::body::features::PTempState) -> serde_json::Value {
    use serde_json::json;
    match ts.kind.as_str() {
        "known" => json!({"kind":"known","value": ts.value.unwrap_or(false)}),
        "parameter-dependent" => {
            json!({"kind":"parameter-dependent","parameterIndex": ts.parameter_index.unwrap_or(0)})
        }
        _ => json!({"kind":"unknown"}),
    }
}

/// Canonical representative key — deterministic, traversal-order-independent.
/// Mirrors `repKey` (the `§`-joined tuple).
fn rep_key(f: &CapabilityFact) -> String {
    [
        inherited_fact_key(f),
        f.subject.clone(),
        f.witness_operation_id.clone().unwrap_or_default(),
        f.witness_callsite_id.clone().unwrap_or_default(),
        value_source_json(&f.resource_arg_source),
        extra_json(&f.extra),
    ]
    .join("§")
}

/// One cone fact entry: the representative DIRECT fact + its min hop distance.
#[derive(Debug, Clone)]
struct ConeFactEntry {
    /// SHARED: a cone entry is copied into every predecessor's cone, and the rep
    /// itself never changes across those merges (only `dist` does), so a merge is
    /// a refcount bump rather than a deep clone of a `CapabilityFact`'s five-plus
    /// `String`s. 6,556,465 merges per BC Base App run went through here.
    rep: Arc<CapabilityFact>,
    /// `rep_key(rep)`, computed ONCE when the entry is minted.
    ///
    /// The cone merge's tie-break used to call `rep_key` on BOTH sides of every
    /// collision — 1,243,002 collisions per 8020 run, so ~2.5 M calls, each one
    /// building a `String` by JSON-serializing `resource_arg_source` and `extra`.
    /// The rep is immutable across merges, so the key is too.
    rep_key: Arc<str>,
    dist: usize,
    /// `Some`: the fact happens only when this cone's routine receives the
    /// required boolean argument values ([`super::param_guard`]); the cone key
    /// carries them as a suffix, so a guarded and an unguarded copy of one fact
    /// never collapse. Only a non-recursive singleton's cone keeps it;
    /// everywhere else it is dropped (the fact becomes unconditional).
    ///
    /// A cone holds no parameter-dependent PRODUCER ([`is_producer`]): those
    /// are resolved per routine by [`super::pd_solve`] (#69 D1), so every
    /// entry's rep already has its key's temp class.
    guard: Option<Arc<EntryGuard>>,
}

/// A guarded cone entry's requirements and its key without the guard suffix.
#[derive(Debug)]
struct EntryGuard {
    reqs: Vec<super::param_guard::Req>,
    base_key: Arc<str>,
}

/// The cone key of a fact with base key `base` under `reqs` (`base` itself
/// when there is no requirement).
fn guarded_key(base: &Arc<str>, reqs: &[super::param_guard::Req]) -> Arc<str> {
    if reqs.is_empty() {
        return Arc::clone(base);
    }
    let mut k = String::with_capacity(base.len() + 4 * reqs.len());
    k.push_str(base);
    k.push_str("|g");
    for (i, v) in reqs {
        k.push_str(&format!("{i}{}", if *v { 't' } else { 'f' }));
    }
    Arc::from(k)
}

/// `(key, guard)` for a fact with base key `base` under `reqs`.
fn with_reqs(
    base: Arc<str>,
    reqs: Vec<super::param_guard::Req>,
) -> (Arc<str>, Option<Arc<EntryGuard>>) {
    if reqs.is_empty() {
        return (base, None);
    }
    let key = guarded_key(&base, &reqs);
    (
        key,
        Some(Arc::new(EntryGuard {
            reqs,
            base_key: base,
        })),
    )
}

/// The key a cone entry has without its guard suffix.
fn base_key_of<'k>(key: &'k Arc<str>, entry: &'k ConeFactEntry) -> &'k Arc<str> {
    entry.guard.as_ref().map_or(key, |g| &g.base_key)
}

/// Whether an entry is bound to its cone routine's frame (its guard is
/// resolved per call edge).
fn frame_bound(entry: &ConeFactEntry) -> bool {
    entry.guard.is_some()
}

/// Whether a raw direct fact is a PRODUCER (#69 D1.1): a table fact whose temp
/// state is `parameter-dependent` in its owner's frame. Producers never enter a
/// shared cone; [`super::pd_solve::solve`] resolves them in every routine that
/// reaches them.
///
/// The test is the temp state alone, like digest's `is_pd_snap`, so the cone
/// and the witness BFS can never disagree on what a producer is. Every table
/// fact carries its operation id (`direct_facts_for_routine`); the producer
/// collection in `compose_inherited_cones` `expect`s it.
fn is_producer(f: &CapabilityFact) -> bool {
    producer_param(f).is_some()
}

/// The parameter that a producer's effect depends on in its owner's frame: whether the record is
/// temporary ([`fact_pd_index`]), or which HTTP method is sent (ENG-1303).
pub(crate) fn producer_param(f: &CapabilityFact) -> Option<u32> {
    fact_pd_index(f).or_else(|| method_choice(f).map(|c| c.param()))
}

/// What chooses the method of an HTTP call (ENG-1303).
pub(crate) fn method_choice(
    f: &CapabilityFact,
) -> Option<&crate::engine::l5::literal_reach::method_choice::MethodChoice> {
    match &f.extra {
        Some(CapabilityExtra::Http { chosen, .. }) => chosen.as_deref(),
        _ => None,
    }
}

/// A routine's raw direct facts deduplicated by [`inherited_fact_key`]
/// (canonical rep per key: min `rep_key`), producers excluded. The ONE builder
/// of the cone's `direct` map.
///
/// Each rep is minted ONCE here as an `Arc` (cone-memory step 1): the cone
/// entries ([`fact_cone_for_scc`]) and the recursive walk's sibling picks share
/// it, so the inherited-facts interner sees one identity per direct rep.
/// ENG-123: a per-routine direct-fact map, read one routine at a time. Both shapes the engine
/// holds answer it: the cone walk's and the cross-app base's `Vec`s, and the det
/// composition's `Arc<[_]>`s (shared with the detector summaries).
pub trait DirectFacts {
    /// `id`'s direct facts, or `None` when the map has no entry for it.
    fn facts(&self, id: &str) -> Option<&[CapabilityFact]>;
}

impl DirectFacts for HashMap<String, Vec<CapabilityFact>> {
    fn facts(&self, id: &str) -> Option<&[CapabilityFact]> {
        self.get(id).map(Vec::as_slice)
    }
}

impl DirectFacts for HashMap<String, Arc<[CapabilityFact]>> {
    fn facts(&self, id: &str) -> Option<&[CapabilityFact]> {
        self.get(id).map(|f| &**f)
    }
}

/// ENG-762: the fold's direct facts, the CODE view of a caller's map: a catalogued
/// dispatcher's facts at a configured site (an arm body's `Commit`, `Error`, record operation
/// or call, by `ResolvedCalls::configured`) are left out; every other routine reads `all`
/// unchanged. Only the dispatchers are copied (a handful), never the map.
pub(crate) struct CodeDirect<'a> {
    pub(crate) all: &'a HashMap<String, Vec<CapabilityFact>>,
    /// The routines with a configured direct fact: their other facts, in order.
    pub(crate) code: HashMap<String, Vec<CapabilityFact>>,
}

impl<'a> CodeDirect<'a> {
    /// `id`'s code facts, or `None` when the map has no entry for it.
    pub(crate) fn get(&self, id: &str) -> Option<&Vec<CapabilityFact>> {
        self.code.get(id).or_else(|| self.all.get(id))
    }

    /// `all` split by `configured`: the code view, and the configured facts per dispatcher
    /// (the conditional class's own facts, [`apply_configured_overlay`]), by
    /// [`configured_fact_test`].
    pub(crate) fn split(
        all: &'a HashMap<String, Vec<CapabilityFact>>,
        configured: &crate::program::model::calls::ConfiguredSites,
    ) -> (Self, HashMap<String, Vec<CapabilityFact>>) {
        let mut code = HashMap::new();
        let mut conditional = HashMap::new();
        for id in configured.sites.keys() {
            let Some(facts) = all.get(id) else {
                continue;
            };
            let is_configured = configured_fact_test(id, configured);
            let (cond, kept): (Vec<CapabilityFact>, Vec<CapabilityFact>) =
                facts.iter().cloned().partition(|f| is_configured(f));
            if !cond.is_empty() {
                code.insert(id.clone(), kept);
                conditional.insert(id.clone(), cond);
            }
        }
        (CodeDirect { all, code }, conditional)
    }
}

/// ENG-762: THE test of whether a direct fact of routine `id` sits at one of its configured
/// sites ([`CodeDirect::split`], and the tree's `TreeConfigured::facts`, so the fold and the
/// digest leave out the same facts): its witness call site is a configured `Call`, or its
/// witness operation a configured `Operation`. Always false for a routine with no configured
/// site.
pub(crate) fn configured_fact_test<'c>(
    id: &str,
    configured: &'c crate::program::model::calls::ConfiguredSites,
) -> impl Fn(&CapabilityFact) -> bool + 'c {
    use crate::program::impact_graph::configured_dispatch::SiteKey;
    let sites = configured.sites.get(id);
    move |f: &CapabilityFact| {
        let Some(sites) = sites else {
            return false;
        };
        f.witness_callsite_id
            .as_ref()
            .is_some_and(|c| sites.contains_key(&SiteKey::Call(c.clone())))
            || f.witness_operation_id
                .as_ref()
                .is_some_and(|o| sites.contains_key(&SiteKey::Operation(o.clone())))
    }
}

/// The method of an HTTP fact (`Get`, `Post`, ...).
fn http_method_of(f: &CapabilityFact) -> Option<&str> {
    match &f.extra {
        Some(CapabilityExtra::Http { method, .. }) => Some(method),
        _ => None,
    }
}

/// ENG-762: the arm part of `code` ([`InheritedFacts::set_arms`]): the inherited facts of its
/// subjects that only a configured dispatch reaches, with the witness, `via` and confidence
/// they have over the uncut graph.
///
/// How: a raw-only composition over the UNCUT edges, `typed` with their `configured` marks
/// cleared, minus the rows `code` has ([`InheritedFacts::into_arms`]). It covers only the
/// subjects that reach a dispatcher and what those reach: a cone reads its members'
/// descendants alone, so leaving the rest out changes no row. Empty, with nothing composed,
/// when the program has no configured site. `direct` is the composition's own map, the
/// dispatchers' facts in their arms included.
///
/// `sure_beside_possible` (ENG-809, for `policy check`): a certain HTTP call stays though code may
/// make one with the same method, as the report names both. The snapshot file leaves it out.
pub(crate) fn compose_arm_facts(
    typed: &[TypedEdge],
    platform: &PlatformSites,
    configured: &crate::program::model::calls::ConfiguredSites,
    direct: &dyn DirectFacts,
    routines: &[ModelRoutine],
    code: &InheritedFacts,
    sure_beside_possible: bool,
) -> InheritedFacts {
    if configured.sites.is_empty() {
        return InheritedFacts::default();
    }
    let _s = crate::engine::perf_trace::span("cone", "cone.arm_facts");
    let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut callees: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in typed {
        if let Some(to) = &e.to {
            callers.entry(to).or_default().push(&e.from);
            callees.entry(&e.from).or_default().push(to);
        }
    }
    let closure = |seeds: Vec<&'_ str>, next: &HashMap<&str, Vec<&str>>| -> HashSet<String> {
        let mut seen: HashSet<String> = seeds.iter().map(|s| (*s).to_string()).collect();
        let mut stack: Vec<String> = seen.iter().cloned().collect();
        while let Some(x) = stack.pop() {
            for n in next.get(x.as_str()).into_iter().flatten() {
                if !seen.contains(*n) {
                    seen.insert((*n).to_string());
                    stack.push((*n).to_string());
                }
            }
        }
        seen
    };
    let reaches = closure(
        configured.sites.keys().map(String::as_str).collect(),
        &callers,
    );
    let subjects: BTreeSet<String> = code
        .keys()
        .filter(|id| reaches.contains(*id))
        .map(str::to_string)
        .collect();
    if subjects.is_empty() {
        return InheritedFacts::default();
    }
    let members = closure(subjects.iter().map(String::as_str).collect(), &callees);
    let uncut: Vec<TypedEdge> = typed
        .iter()
        .filter(|e| members.contains(&e.from))
        .map(|e| TypedEdge {
            configured: false,
            ..e.clone()
        })
        .collect();
    let nodes: Vec<String> = routines
        .iter()
        .filter(|r| members.contains(&r.id))
        .map(|r| r.id.clone())
        .collect();
    let direct_full: HashMap<String, Vec<CapabilityFact>> = members
        .iter()
        .filter_map(|id| Some((id.clone(), direct.facts(id)?.to_vec())))
        .collect();
    // Facts only: the coverage is thrown away.
    let compose = |edges: &[TypedEdge], configured: &_| {
        compose_cone_over_graph_retained(
            edges,
            platform,
            configured,
            &nodes,
            &direct_full,
            &HashMap::new(),
            routines,
            ConeScope {
                derived: false,
                raw: if code.has_ways() {
                    WitnessScope::SubjectsByWay(subjects.clone())
                } else {
                    WitnessScope::Subjects(subjects.clone())
                },
            },
            PdRetain::No,
            1,
        )
        .raw
    };
    // No configured site: the dispatchers' facts in their arms stay in.
    let possible = |f: &CapabilityFact| extra_is_possible(f.extra.as_ref());
    let arms =
        compose(&uncut, &Default::default()).into_arms(code, inherited_fact_key, |by_code, arm| {
            sure_beside_possible && possible(by_code) && !possible(arm)
        });
    if crate::engine::census::enabled() {
        eprintln!(
            "[retained-census] witness.arm_subjects={} witness.arm_facts={} witness.arm_bytes={}",
            arms.len(),
            arms.total_facts(),
            arms.census_bytes()
        );
    }
    arms
}

/// ENG-762 stage (e): every record or `FieldRef` operation at a configured site, as
/// `(routine id, operation id)` ([`configured_fact_test`]'s operation half). Query's db-effect
/// index reads them (`DbEffectQuery::with_configured`): a touch through one is conditional,
/// not code.
pub(crate) fn configured_operations<'m>(
    configured: &crate::program::model::calls::ConfiguredSites,
    routines: &'m [ModelRoutine],
) -> Vec<(&'m str, &'m str)> {
    use crate::program::impact_graph::configured_dispatch::SiteKey;
    let mut out = Vec::new();
    for r in routines {
        let Some(sites) = configured.sites.get(&r.id) else {
            continue;
        };
        for op in r.effect_operations() {
            if sites.contains_key(&SiteKey::Operation(op.id.clone())) {
                out.push((r.id.as_str(), op.id.as_str()));
            }
        }
    }
    out
}

/// Callee → its callers with the edge each calls it by, in no fixed order (a hash map's).
fn callers_of(g: &TypedEdgeGraph) -> HashMap<&str, Vec<(&str, &TypedOutEdge)>> {
    let mut callers: HashMap<&str, Vec<(&str, &TypedOutEdge)>> = HashMap::new();
    for (from, list) in &g.outgoing {
        for e in list {
            callers.entry(&e.to).or_default().push((from, e));
        }
    }
    callers
}

/// The most lists [`needs_to_reach`] keeps per routine before the empty one.
const MAX_NEED_LISTS: usize = 16;

/// Every routine that reaches dispatcher `d` (`d` included) over `callers` (callee → its
/// callers), each with the lists of guard values that open a way ([`apply_configured_overlay`]):
/// at most [`MAX_NEED_LISTS`] and the empty one.
///
/// It goes in rounds, one call further back each, and settles a routine's lists of a round
/// together, so the order of `callers` decides nothing, nor does a caller off the way. A list is
/// left out only when a shorter one is held that needs nothing else: whatever can run with the
/// longer one can run with the shorter. Where lists are cleared (one that grows too long in
/// `conjoin`, too many of them here) the routine counts as needing nothing. So it errs to more
/// routines, never to fewer: an `unknown` too many, never a false `no`. How many is the same on
/// every run, but a longer list that comes a round earlier than the shorter one is kept.
fn needs_to_reach<'g>(
    d: &'g str,
    callers: &HashMap<&'g str, Vec<(&'g str, &'g TypedOutEdge)>>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, super::param_guard::FrameGuards>,
) -> HashMap<&'g str, Vec<Vec<super::param_guard::Req>>> {
    use super::param_guard::Req;
    let covers = |short: &Vec<Req>, long: &Vec<Req>| short.iter().all(|need| long.contains(need));
    let mut held = HashMap::from([(d, vec![Vec::new()])]);
    let mut round = vec![(d, Vec::new())];
    while !round.is_empty() {
        let mut found: HashMap<&str, BTreeSet<Vec<Req>>> = HashMap::new();
        for (to, reqs) in round.drain(..) {
            let callee = routines_by_id.get(to).copied();
            for &(from, e) in callers.get(to).map_or(&[][..], Vec::as_slice) {
                let frame = frames.get(from);
                let own = frame.zip(e.site()).and_then(|(f, s)| f.by_site.get(s));
                let own = own.map_or(&[][..], Vec::as_slice);
                let caller = routines_by_id.get(from).copied();
                let needs = super::pd_solve::carry_reqs(&reqs, e, caller, callee, frame, own);
                if let Some(needs) = needs {
                    found.entry(from).or_default().insert(needs);
                }
            }
        }
        for (from, lists) in found {
            let had = held.entry(from).or_default();
            let mut new: Vec<Vec<Req>> = (lists.iter())
                .filter(|l| !had.iter().any(|h| covers(h, l)))
                .filter(|l| !lists.iter().any(|o| o != *l && covers(o, l)))
                .cloned()
                .collect();
            if had.len() + new.len() > MAX_NEED_LISTS && !new.is_empty() {
                new = vec![Vec::new()];
            }
            round.extend(new.iter().map(|needs| (from, needs.clone())));
            had.extend(new);
        }
    }
    held
}

/// ENG-762: the conditional class over a fold's code outcome (plan F1, F2). For each
/// dispatcher `D` (a source of a cut edge, or of a configured direct fact):
/// - `X_D`: the code rows of `D`'s configured targets and `D`'s own configured direct facts,
///   unioned with `X_E` when a target of `D` reaches dispatcher `E` in `G'` (the least
///   fixpoint, sol P2);
/// - `reachD`: every routine that reaches `D` in `G'` (`D` included), by a reverse walk over
///   states (routine, guard values) with the fold's own guard step
///   ([`super::pd_solve::carry_reqs`]): a caller whose literal argument rules the way to `D` out
///   is not in it, up to the limits of [`needs_to_reach`]; a value not known rules nothing out;
/// - coverage: a routine in `reachD` whose `X_D` coverage (its targets' records, `D`'s
///   configured holes) is not complete becomes `partial`, with `X_D`'s reasons and unknown
///   targets and the reason `configuredDispatch` (F2): a hole behind the cut never turns an
///   unknown into a `no`;
/// - derived: `X_D` and the `reachD` bit go to the store, which subtracts on read at effect
///   identity (`ArmsCone::conditional_physical_writes_of` and its siblings).
///
/// F1: `X_D` is read in each target's own frame. No binding of `D`'s call is applied across
/// the cut (no parameter guard, no producer substitution), so `X_D` may over-claim (a write
/// `D`'s argument would make temporary or rule out). A conditional fact only ever weakens an
/// answer (it blocks a `no`, it never makes a code fact or a `no`), so the over-claim costs
/// precision, never soundness.
///
/// Returns the records it changed, as they were (the code records), for a kept store.
fn apply_configured_overlay(
    g: &TypedEdgeGraph,
    cut: &CutEdges,
    own: &HashMap<String, Vec<CapabilityFact>>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, super::param_guard::FrameGuards>,
    coverage: &mut HashMap<String, CoverageRecord>,
    derived: Option<&mut super::cone_derived::ConeDerivedStore>,
) -> HashMap<String, CoverageRecord> {
    let dispatchers: Vec<&str> = cut
        .targets
        .keys()
        .chain(cut.holes.keys())
        .chain(own.keys())
        .map(String::as_str)
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .collect();
    if dispatchers.is_empty() {
        if let Some(d) = derived {
            // Clears a resident fold's copied bits.
            d.set_configured(Vec::new());
        }
        return HashMap::new();
    }
    let callers = callers_of(g);
    let reach: Vec<HashSet<&str>> = dispatchers
        .iter()
        .map(|&d| {
            let needs = needs_to_reach(d, &callers, routines_by_id, frames);
            needs.into_keys().collect()
        })
        .collect();
    let no_targets = BTreeSet::new();
    let targets_of = |d: &str| cut.targets.get(d).unwrap_or(&no_targets);
    // Dispatcher i's closure: every j whose X joins X_i (a target of a dispatcher already in
    // the closure reaches D_j in G'), i itself included.
    let closure: Vec<Vec<usize>> = (0..dispatchers.len())
        .map(|i| {
            let mut ins = vec![i];
            let mut k = 0;
            while k < ins.len() {
                let a = ins[k];
                for (j, r) in reach.iter().enumerate() {
                    if !ins.contains(&j)
                        && targets_of(dispatchers[a])
                            .iter()
                            .any(|t| r.contains(t.as_str()))
                    {
                        ins.push(j);
                    }
                }
                k += 1;
            }
            ins
        })
        .collect();

    // Coverage: each dispatcher's closed X coverage, read from the code records.
    let shared = crate::program::body::features::shared_coverage_text;
    let x_cov: Vec<Option<(BTreeSet<SharedStr>, BTreeSet<SharedStr>)>> = closure
        .iter()
        .map(|ins| {
            let mut complete = true;
            let mut reasons: BTreeSet<SharedStr> = BTreeSet::new();
            let mut unknown: BTreeSet<SharedStr> = BTreeSet::new();
            for &j in ins {
                let d = dispatchers[j];
                for h in cut.holes.get(d).into_iter().flatten() {
                    complete = false;
                    reasons.insert(shared(h));
                }
                for t in targets_of(d) {
                    let Some(rec) = coverage.get(t) else {
                        continue;
                    };
                    if rec.inherited_status.as_str() != "complete" {
                        complete = false;
                    }
                    reasons.extend(rec.reasons.iter().cloned());
                    unknown.extend(rec.unknown_targets.iter().cloned());
                }
            }
            (!complete).then_some((reasons, unknown))
        })
        .collect();
    let mut before: HashMap<String, CoverageRecord> = HashMap::new();
    for (i, holes) in x_cov.iter().enumerate() {
        let Some((reasons, unknown)) = holes else {
            continue;
        };
        for &r in &reach[i] {
            let Some(rec) = coverage.get_mut(r) else {
                continue;
            };
            before.entry(r.to_string()).or_insert_with(|| rec.clone());
            rec.inherited_status = shared("partial");
            let mut rs: BTreeSet<SharedStr> = rec.reasons.drain(..).collect();
            rs.extend(reasons.iter().cloned());
            rs.insert(shared(
                crate::program::impact_graph::configured_dispatch::CONDITION,
            ));
            rec.reasons = rs.into_iter().collect();
            let mut us: BTreeSet<SharedStr> = rec.unknown_targets.drain(..).collect();
            us.extend(unknown.iter().cloned());
            rec.unknown_targets = us.into_iter().collect();
        }
    }

    // Derived: the closed inputs of each X, folded by the store.
    if let Some(d) = derived {
        let overlays = closure
            .iter()
            .zip(&reach)
            .enumerate()
            .map(|(i, (ins, reach))| super::cone_derived::ConfiguredInput {
                dispatcher: dispatchers[i].to_string(),
                targets: ins
                    .iter()
                    .flat_map(|&j| targets_of(dispatchers[j]).iter().map(String::as_str))
                    .collect(),
                own: ins
                    .iter()
                    .flat_map(|&j| own.get(dispatchers[j]).into_iter().flatten())
                    .collect(),
                reach: reach.clone(),
            })
            .collect();
        d.set_configured(overlays);
    }
    before
}

fn dedup_direct(facts: &[CapabilityFact]) -> BTreeMap<String, Arc<CapabilityFact>> {
    let mut byk: BTreeMap<String, &CapabilityFact> = BTreeMap::new();
    for f in facts.iter().filter(|f| !is_producer(f)) {
        let k = inherited_fact_key(f);
        match byk.get(&k) {
            // (A procedure in two `#if` arms has the facts of both.)
            Some(cur) if (gives_way(f), rep_key(f)) >= (gives_way(cur), rep_key(cur)) => {}
            _ => {
                byk.insert(k, f);
            }
        }
    }
    byk.into_iter()
        .map(|(k, f)| (k, Arc::new(f.clone())))
        .collect()
}

/// The `parameter-dependent` index of a table fact, if it has one.
pub(crate) fn fact_pd_index(f: &CapabilityFact) -> Option<u32> {
    use super::summary::TempState;
    match &f.extra {
        Some(CapabilityExtra::Table {
            temp_state: Some(ts),
            ..
        }) => match TempState::from_p(ts) {
            TempState::ParameterDependent(i) => Some(i),
            _ => None,
        },
        _ => None,
    }
}

/// Carry one GUARDED cone entry of callee `edge.to` across `edge` into the
/// caller's frame ([`super::pd_solve::carry_reqs`], the guard step the
/// producer solve shares), then add `edge_reqs`, the requirements under which
/// the caller makes this call. `None`: an argument contradicts a requirement,
/// so the fact cannot happen through this edge. The rep and its temp state are
/// unchanged: a cone holds no producer.
fn substitute_entry(
    key: &Arc<str>,
    entry: &ConeFactEntry,
    edge: &TypedOutEdge,
    caller: Option<&ModelRoutine>,
    callee: Option<&ModelRoutine>,
    caller_frame: Option<&super::param_guard::FrameGuards>,
    edge_reqs: &[super::param_guard::Req],
) -> Option<(Arc<str>, ConeFactEntry)> {
    let reqs = entry.guard.as_ref().map_or(&[][..], |g| g.reqs.as_slice());
    let reqs = super::pd_solve::carry_reqs(reqs, edge, caller, callee, caller_frame, edge_reqs)?;
    let (key, guard) = with_reqs(Arc::clone(base_key_of(key, entry)), reqs);
    Some((
        key,
        ConeFactEntry {
            rep: Arc::clone(&entry.rep),
            rep_key: Arc::clone(&entry.rep_key),
            dist: entry.dist,
            guard,
        },
    ))
}

/// A fact cone as tests state one: dedup key → entry, frozen with [`FrozenCone::freeze`].
#[cfg(test)]
type ConeFacts = BTreeMap<Arc<str>, ConeFactEntry>;

/// A fact cone: dedup key → entry (min dist, tie-broken by canonical rep), one sorted slice,
/// built once by [`cone_of_candidates`] (ENG-130; ENG-109 froze a `BTreeMap` into it). A
/// stored cone is only read (iterated in key order, folded, counted; no reader looks a key
/// up). The ORDER is load-bearing: it is `str` key order, and the BFS and singleton walks keep
/// the first entry they meet per base key, so a different order would pick another
/// representative (`a_frozen_cone_keeps_key_order_for_an_equal_distance_bfs_pick`).
///
/// The key is `Arc<str>`, not `String`, for the same reason [`ConeFactEntry`]'s
/// `rep`/`rep_key` are: a cone entry is copied into every predecessor's cone, and
/// its key is IMMUTABLE across those copies (`ALSEM_CONES_CENSUS=1` counted 6,556,465 merges
/// per BC Base App 8020 run, of which only ~121,387, one per direct fact, mint a key).
struct FrozenCone(Box<[(Arc<str>, ConeFactEntry)]>);

impl FrozenCone {
    #[cfg(test)]
    fn freeze(cone: ConeFacts) -> Self {
        // A `BTreeMap`'s `into_iter` is in key order and exact-size.
        Self(cone.into_iter().collect())
    }
    /// The entries in key order, as `BTreeMap::iter` gives them.
    fn iter(&self) -> impl ExactSizeIterator<Item = (&Arc<str>, &ConeFactEntry)> + '_ {
        self.0.iter().map(|(k, e)| (k, e))
    }
    fn keys(&self) -> impl Iterator<Item = &Arc<str>> + '_ {
        self.0.iter().map(|(k, _)| k)
    }
    fn values(&self) -> impl ExactSizeIterator<Item = &ConeFactEntry> + '_ {
        self.0.iter().map(|(_, e)| e)
    }
    fn len(&self) -> usize {
        self.0.len()
    }
}

// `retag` (re-tag a rep as an inherited fact on a subject through a first-hop
// edge) and `sort_inherited` (stable, by `inheritedOutputSortKey` joined with
// `|`) now live on the compact form (cone-memory step 1):
// `InheritedFactRef::materialize` is `retag`, its accessors restate the same
// rules, and `InheritedBuilder::sort` is `sort_inherited` over refs. The old
// owned `retag` is frozen in `legacy_raw_oracle::frozen` (test only, T1's
// oracle).

/// Per-routine direct facts grouped by dedup key (canonical rep per key, one
/// shared `Arc` each: [`dedup_direct`]).
type RoutineDirectFacts = HashMap<String, BTreeMap<String, Arc<CapabilityFact>>>;

/// Minimal per-routine direct coverage the cone roll-up needs.
struct DirectCoverage {
    direct_status: String,
    reasons: Vec<String>,
}
type RoutineDirectCoverage = HashMap<String, DirectCoverage>;

impl DirectCoverage {
    /// A direct status that makes every cone holding this routine incomplete
    /// ([`coverage_cone_for_scc`], [`AbsenceCones`]).
    fn is_hole(&self) -> bool {
        self.direct_status == "partial" || self.direct_status == "unknown"
    }
}

/// A coverage cone (includes self). Mirrors `CoverageCone`.
#[derive(Debug, Clone)]
struct CoverageCone {
    complete: bool,
    /// ENG-108: shared texts, so the per-routine records copied from the cone share them.
    reasons: Vec<SharedStr>,
    unknown_targets: Vec<SharedStr>,
}

/// The per-key witness rule of a routine's inherited output: min dist wins;
/// equal dist → smaller edgeSortKey of the first hop wins. Mirrors
/// inheritedFactsForSingleton. `cur`: the current winner's `(rep, dist, first hop)`.
/// ENG-464, ENG-809: before both, one that [`gives_way`] loses to any other witness.
fn candidate_wins(
    rep: &CapabilityFact,
    dist: usize,
    edge: &TypedOutEdge,
    cur: Option<(&CapabilityFact, usize, &TypedOutEdge)>,
) -> bool {
    match cur {
        None => true,
        Some((r, d, e)) => (gives_way(rep), dist, &edge.sort_key) < (gives_way(r), d, &e.sort_key),
    }
}

/// The closed-set memo of one composition (#160 step 7b §4.3): a callee
/// Cone-SCC's index → F(the closed entries of its fact cone), built at the
/// first read and freed with the cone.
type ClosedRowMemo = HashMap<usize, FoldedRow>;

/// The closed-set memo rows a walk reads: the serial walk's
/// [`ClosedRowMemo`], or a parallel task's view of its successors' shared
/// rows (TLS-29, `par::SuccMemo`).
trait MemoRows {
    /// Callee SCC `j`'s row, built by `build` when there is none yet.
    fn row(&mut self, j: usize, build: impl FnOnce() -> FoldedRow) -> &FoldedRow;
    /// The rows alive now (the census's `memo_live_max`).
    fn live(&self) -> usize;
}

impl MemoRows for ClosedRowMemo {
    fn row(&mut self, j: usize, build: impl FnOnce() -> FoldedRow) -> &FoldedRow {
        self.entry(j).or_insert_with(build)
    }

    fn live(&self) -> usize {
        self.len()
    }
}

/// The fact cones a walk reads, by SCC index. Shared (`Arc`): a resident
/// fold's cone store keeps every non-root cone for the next revision, which
/// reads an unchanged SCC's cone instead of rebuilding it (design §6.10).
type ConeMap = HashMap<usize, Arc<FrozenCone>>;

/// The coverage cones a walk reads, by SCC index (shared like [`ConeMap`]).
type CovMap = HashMap<usize, Arc<CoverageCone>>;

/// Singleton non-recursive fast path. Mirrors `inheritedFactsForSingleton`.
///
/// ⟨C1⟩ `best` holds BORROWED representatives/edges (it used to clone both on
/// every win): the winners' fields are read identically whether borrowed or
/// cloned. Cone-memory step 1: a rep is borrowed as its owning `&Arc`, and the
/// survivors are interned into `out` as 8-byte refs (no `CapabilityFact` is
/// built), only when `mode` wants the raw Vec.
///
/// #160 step 7b: `best` is built only for the raw Vec. Under a derived-only
/// [`MemberMode`] there is no scan: the derived row comes from
/// `memo` rows, the open entries and the own entries.
///
/// ENG-1370: with `own_ways` (the own entries per first step, `pd_solve::entries_by_way`) the best row
/// of every other kind of first step goes to `out` too (`InheritedFacts::other_ways`).
#[allow(clippy::too_many_arguments)]
fn inherited_facts_for_singleton<'g>(
    subject: &str,
    g: &'g TypedEdgeGraph,
    scc_id_by_routine: &HashMap<String, usize>,
    cones: &'g ConeMap,
    caller: Option<&ModelRoutine>,
    caller_frame: Option<&super::param_guard::FrameGuards>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    own: &'g [super::pd_solve::ResolvedEntry<'g>],
    own_ways: Option<&'g [super::pd_solve::ResolvedEntry<'g>]>,
    mode: MemberMode,
    derived: &mut impl DerivedFold,
    memo: &mut impl MemoRows,
    stats: &mut ComposeStats,
    out: &mut InheritedBuilder,
) -> Vec<InheritedRef> {
    struct Best<'a> {
        rep: &'a Arc<CapabilityFact>,
        dist: usize,
        edge: &'a TypedOutEdge,
    }
    // ⟨C1 Task 4 hardening⟩ A root SCC's cone is never built
    // (`compose_inherited_cones`'s `root_scc` skip) — the only thing keeping
    // this walk from ever looking one up is that a non-recursive singleton
    // has no self-edge, so `edge.to` can never land back in `subject`'s own
    // SCC. Assert it: a silent `None` here (via the `let else` below) would
    // read as "no inherited facts from this hop" instead of the bug it is.
    let my_scc = scc_id_by_routine.get(subject).copied();
    let out_edges: &'g [TypedOutEdge] =
        g.outgoing.get(subject).map(|v| v.as_slice()).unwrap_or(&[]);
    // Frame-bound (guarded) entries are carried across their edge into this
    // routine's frame FIRST, per edge (`substitute_entry`); the scan below
    // skips them in the cone and reads these instead. A guarded entry an
    // argument contradicts is dropped here. Rare: only sites under a
    // boolean-parameter guard are guarded.
    let _subst_t = crate::engine::l5::detector_context::cones_census::start();
    let subst: Vec<Vec<(Arc<str>, ConeFactEntry)>> = out_edges
        .iter()
        .map(|edge| {
            let Some(ycone) = scc_id_by_routine.get(&edge.to).and_then(|yj| cones.get(yj)) else {
                return Vec::new();
            };
            ycone
                .iter()
                .filter(|(_, e)| frame_bound(e))
                .filter_map(|(k, e)| {
                    substitute_entry(
                        k,
                        e,
                        edge,
                        caller,
                        routines_by_id.get(edge.to.as_str()).copied(),
                        caller_frame,
                        &[],
                    )
                })
                .collect()
        })
        .collect();
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::SGL_SUBST_NANOS,
        _subst_t,
    );
    // #160 step 7b §4.3: the derived row is F(memo rows of the distinct callee
    // SCCs) ∪ F(substituted open entries) ∪ F(own entries); F is a function of
    // the key, so it equals the fold of `best` (spec §4.1).
    if mode.wants_derived() {
        // J(m), in out-edge order. Small (at most 156 on CDO): `contains`.
        let mut callee_sccs: Vec<usize> = Vec::new();
        for edge in out_edges {
            let Some(&yj) = scc_id_by_routine.get(&edge.to) else {
                continue;
            };
            debug_assert_ne!(
                Some(yj),
                my_scc,
                "inherited_facts_for_singleton({subject:?}): out-edge to {:?} maps back to \
                 the subject's own SCC",
                edge.to
            );
            if cones.contains_key(&yj) && !callee_sccs.contains(&yj) {
                callee_sccs.push(yj);
            }
        }
        for j in callee_sccs {
            let _t = crate::engine::l5::detector_context::cones_census::start();
            let mut built = false;
            let row = memo.row(j, || {
                built = true;
                let mut entries = 0u64;
                let row = derived.fold_set(
                    cones[&j]
                        .values()
                        .filter(|e| !frame_bound(e))
                        .inspect(|_| entries += 1)
                        .map(|e| &*e.rep),
                );
                stats.closed_memo_builds += 1;
                stats.closed_memo_entries += entries;
                row
            });
            if built {
                crate::engine::l5::detector_context::cones_census::add_since(
                    &crate::engine::l5::detector_context::cones_census::SGL_MEMO_NANOS,
                    _t,
                );
            }
            let _t = crate::engine::l5::detector_context::cones_census::start();
            derived.fold_row(row);
            stats.closed_memo_reads += 1;
            crate::engine::l5::detector_context::cones_census::add_since(
                &crate::engine::l5::detector_context::cones_census::SGL_ROW_NANOS,
                _t,
            );
            if built && crate::engine::l5::detector_context::cones_census::enabled() {
                crate::engine::l5::detector_context::cones_census::max(
                    &crate::engine::l5::detector_context::cones_census::CLOSED_MEMO_LIVE_MAX,
                    memo.live() as u64,
                );
            }
        }
        let _t = crate::engine::l5::detector_context::cones_census::start();
        for (_, e) in subst.iter().flatten() {
            derived.fold_fact(&e.rep);
        }
        crate::engine::l5::detector_context::cones_census::add_since(
            &crate::engine::l5::detector_context::cones_census::SGL_OPEN_NANOS,
            _t,
        );
        let _t = crate::engine::l5::detector_context::cones_census::start();
        for e in own {
            derived.fold_fact(&e.rep);
        }
        crate::engine::l5::detector_context::cones_census::add_since(
            &crate::engine::l5::detector_context::cones_census::SGL_OWN_FOLD_NANOS,
            _t,
        );
        if !mode.wants_raw() {
            return Vec::new();
        }
    }
    stats.singleton_scans += 1;
    // Keys BORROW from `cones` (and `subst`) instead of being cloned. The
    // census counted 10,522,793 `best` insertions per 8020 run against only
    // 136,952 out-edges — i.e. the walk is cone-ENTRY-bound, and every one of
    // those insertions was allocating a fresh `String` copy of a key that
    // already lives in `cones` for the whole walk.
    // ENG-1370: `own_ways` has each row of `own` too, so it stands in for it.
    let own = own_ways.unwrap_or(own);
    let own_keys: Vec<String> = own.iter().map(|e| inherited_fact_key(&e.rep)).collect();
    let mut best: BTreeMap<&str, Best<'_>> = BTreeMap::new();
    type ByWay<'a> = BTreeMap<(&'a str, &'static str), Best<'a>>;
    fn offer_way<'a>(by_way: &mut ByWay<'a>, key: &'a str, cand: Best<'a>) {
        let key = (key, capability_via_for_edge_kind(&cand.edge.kind));
        let cur = by_way.get(&key).map(|c| (&**c.rep, c.dist, c.edge));
        if candidate_wins(cand.rep, cand.dist, cand.edge, cur) {
            by_way.insert(key, cand);
        }
    }
    /// Whether `cand` is `key`'s best now. Of it and the best so far, the one that loses goes to `by_way`
    /// when its first step is of another kind. So the best row of each kind is in `best` or in `by_way`.
    fn offer<'a>(
        best: &mut BTreeMap<&'a str, Best<'a>>,
        by_way: &mut Option<ByWay<'a>>,
        key: &'a str,
        cand: Best<'a>,
    ) -> bool {
        let cur = best.get(key).map(|c| (&**c.rep, c.dist, c.edge));
        let wins = candidate_wins(cand.rep, cand.dist, cand.edge, cur);
        let other_way = by_way.is_some()
            && cur.is_some_and(|(_, _, e)| {
                let (a, b) = (&e.kind, &cand.edge.kind);
                a != b && capability_via_for_edge_kind(a) != capability_via_for_edge_kind(b)
            });
        let loser = if wins {
            best.insert(key, cand)
        } else {
            Some(cand)
        };
        if other_way && let (Some(by_way), Some(loser)) = (by_way, loser) {
            offer_way(by_way, key, loser);
        }
        wins
    }
    // ENG-1370: what `best` leaves out of the other first steps; `None` without `own_ways`.
    let mut by_way: Option<ByWay<'_>> = own_ways.map(|_| BTreeMap::new());
    // Census populations: plain locals, folded into the atomics ONCE per call.
    let mut c_edges: u64 = 0;
    // Scanned cone entries (closed + open), the open ones among them, and own.
    let mut c_scanned: u64 = 0;
    let mut c_open: u64 = 0;
    let mut c_own: u64 = 0;
    let mut c_wins: u64 = 0;
    let mut c_cone_edges: u64 = 0;
    let _scan_t = crate::engine::l5::detector_context::cones_census::start();
    for (edge, edge_subst) in out_edges.iter().zip(&subst) {
        c_edges += 1;
        let Some(yj) = scc_id_by_routine.get(&edge.to) else {
            continue;
        };
        debug_assert_ne!(
            Some(*yj),
            my_scc,
            "inherited_facts_for_singleton({subject:?}): out-edge to {:?} maps back to \
             the subject's own SCC — a root SCC's cone is never built, so this would \
             silently look up a missing/foreign cone instead of panicking",
            edge.to
        );
        let Some(ycone) = cones.get(yj) else {
            continue;
        };
        c_cone_edges += 1;
        c_open += edge_subst.len() as u64;
        let entries = ycone
            .iter()
            .filter(|(_, e)| !frame_bound(e))
            .chain(edge_subst.iter().map(|(k, e)| (k, e)));
        for (key, entry) in entries {
            c_scanned += 1;
            // A guard does not matter at the subject: its own parameters are
            // unknown here, so a guarded fact is a possible one. One fact, one key.
            let key = base_key_of(key, entry);
            let cand = Best {
                rep: &entry.rep,
                dist: entry.dist + 1,
                edge,
            };
            c_wins += u64::from(offer(&mut best, &mut by_way, key, cand));
        }
    }
    // #69 D1.3 use (a): the subject's own producer-solve entries compete under
    // the same rule. They are its COMPLETE parameter-dependent-origin output:
    // no cone carries a producer.
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::SGL_SCAN_CONE_NANOS,
        _scan_t,
    );
    let _own_t = crate::engine::l5::detector_context::cones_census::start();
    for (e, key) in own.iter().zip(&own_keys) {
        c_own += 1;
        let cand = Best {
            rep: &e.rep,
            dist: e.dist,
            edge: e.first_hop,
        };
        c_wins += u64::from(offer(&mut best, &mut by_way, key, cand));
    }
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::SGL_SCAN_OWN_NANOS,
        _own_t,
    );
    let c_entries = c_scanned + c_own;
    crate::engine::l5::detector_context::cones_census::add(
        &crate::engine::l5::detector_context::cones_census::SGL_EDGES,
        c_edges,
    );
    crate::engine::l5::detector_context::cones_census::add_gated(
        &crate::engine::l5::detector_context::cones_census::SGL_CLOSED_ENTRIES,
        c_scanned - c_open,
    );
    crate::engine::l5::detector_context::cones_census::add_gated(
        &crate::engine::l5::detector_context::cones_census::SGL_OPEN_ENTRIES,
        c_open,
    );
    crate::engine::l5::detector_context::cones_census::add_gated(
        &crate::engine::l5::detector_context::cones_census::SGL_OWN_ENTRIES,
        c_own,
    );
    crate::engine::l5::detector_context::cones_census::add(
        &crate::engine::l5::detector_context::cones_census::SGL_WINS,
        c_wins,
    );
    match c_cone_edges {
        0 => crate::engine::l5::detector_context::cones_census::add(
            &crate::engine::l5::detector_context::cones_census::SGL_CALLS_0_CONES,
            1,
        ),
        1 => crate::engine::l5::detector_context::cones_census::add(
            &crate::engine::l5::detector_context::cones_census::SGL_CALLS_1_CONE,
            1,
        ),
        _ => {
            crate::engine::l5::detector_context::cones_census::add(
                &crate::engine::l5::detector_context::cones_census::SGL_CALLS_N_CONES,
                1,
            );
            crate::engine::l5::detector_context::cones_census::add(
                &crate::engine::l5::detector_context::cones_census::SGL_ENTRIES_N_CONES,
                c_entries,
            );
        }
    }
    crate::engine::l5::detector_context::cones_census::add(
        &crate::engine::l5::detector_context::cones_census::SGL_BESTS,
        best.len() as u64,
    );

    // Only the raw half reaches here (a scope with no raw member returned
    // above).
    let _t = crate::engine::l5::detector_context::cones_census::start();
    let subject_ix = out.subject(subject);
    let mut refs: Vec<InheritedRef> = best
        .values()
        .map(|b| out.fact(subject_ix, b.rep, b.edge))
        .collect();
    out.sort(&mut refs);
    if let Some(mut by_way) = by_way {
        let shown = |key: &str| capability_via_for_edge_kind(&best[key].edge.kind);
        by_way.retain(|&(key, way), _| shown(key) != way);
        out.insert_ways(subject, by_way.values().map(|b| (b.rep, b.edge)));
    }
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::SGL_RAW_NANOS,
        _t,
    );
    refs
}

/// ENG-115: one candidate of [`inherited_facts_by_bfs`] for base key `key`: kept when it is
/// the key's first, or replaces the current pick when [`candidate_wins`] (nearer; at equal
/// distance, the smaller first hop) — the singleton walk's rule. A replaced pick keeps its
/// place in the walk's list (`emit_picks` sorts the output anyway).
fn pick_nearest<'g>(
    seen: &mut BTreeMap<String, usize>,
    picked: &mut Vec<(&'g Arc<CapabilityFact>, usize, &'g TypedOutEdge)>,
    key: &str,
    rep: &'g Arc<CapabilityFact>,
    dist: usize,
    first_hop: &'g TypedOutEdge,
) {
    match seen.get(key) {
        Some(&i) => {
            let (r, d, hop) = picked[i];
            if candidate_wins(rep, dist, first_hop, Some((r, d, hop))) {
                picked[i] = (rep, dist, first_hop);
            }
        }
        None => {
            seen.insert(key.to_string(), picked.len());
            picked.push((rep, dist, first_hop));
        }
    }
}

/// Set-correct path for routines in recursive SCCs. Began as a port of al-sem's
/// `inheritedFactsByBfs`.
///
/// #160 step 7a: this walk feeds the RAW half only (a member the `ConeScope`'s
/// `raw: WitnessScope` keeps). The
/// derived row of a recursive member is folded from its Cone-SCC's set (the
/// SCC's fact cone) plus its own entries, never from these picks.
///
/// ⟨C1⟩ Note the asymmetry: a SIBLING member's facts come from the key-deduped
/// `direct` map (not its raw Vec), while a downstream SCC contributes its cone
/// entries. ⟨issue 33⟩ With the temp class in [`inherited_fact_key`] the fold
/// is dedup-invariant, so the oracle's fold of these picks and the set fold
/// agree (see `cone_derived`'s module docs). The walk returns its picks, one
/// `(representative, first hop)` per key in emission order; [`emit_picks`]
/// retags and sorts them into the raw output.
///
/// ENG-115: every candidate of a key competes under [`candidate_wins`] ([`pick_nearest`]),
/// the singleton walk's rule: a sibling's direct fact (its dist is the walk's hop count), a
/// downstream cone's entry (hop count plus the entry's dist) and, after the walk, the
/// subject's own producer-solve entries (`own`, #69 D1.3 use (a)). Until ENG-115 only `own`
/// competed and the walk kept each key's first encounter. "Nearest" is by these distances:
/// a cone entry's dist counts SCCs, so the members of one downstream SCC are all at its
/// distance (the singleton walk measures the same way). A sibling's producers are not in
/// `direct`, so they are never emitted in the sibling's frame; the subject reaches them
/// through its own entries.
fn inherited_facts_by_bfs<'g>(
    subject: &str,
    g: &'g TypedEdgeGraph,
    direct: &'g RoutineDirectFacts,
    scc_id_by_routine: &HashMap<String, usize>,
    cones: &'g ConeMap,
    own: &'g [super::pd_solve::ResolvedEntry<'g>],
) -> Vec<(&'g Arc<CapabilityFact>, &'g TypedOutEdge)> {
    inherited_facts_by_bfs_over(subject, g, direct, scc_id_by_routine, cones, own, None)
}

/// ENG-1370: what `picks` (the one row per fact) of a recursive subject leaves out: each fact's best row
/// for every other kind of first step, one walk per kind. `own_ways`: `pd_solve::entries_by_way`'s.
fn ways_by_bfs<'g>(
    subject: &str,
    g: &'g TypedEdgeGraph,
    direct: &'g RoutineDirectFacts,
    scc_id_by_routine: &HashMap<String, usize>,
    cones: &'g ConeMap,
    own_ways: &'g [super::pd_solve::ResolvedEntry<'g>],
    picks: &[(&Arc<CapabilityFact>, &TypedOutEdge)],
) -> Vec<(&'g Arc<CapabilityFact>, &'g TypedOutEdge)> {
    let way_of = |e: &TypedOutEdge| capability_via_for_edge_kind(&e.kind);
    let shown: HashSet<(String, &str)> = (picks.iter())
        .map(|(rep, hop)| (inherited_fact_key(rep), way_of(hop)))
        .collect();
    let ways: BTreeSet<&'static str> = (g.outgoing.get(subject).into_iter().flatten())
        .map(way_of)
        .collect();
    if ways.len() < 2 {
        return Vec::new();
    }
    let walk = |way| {
        inherited_facts_by_bfs_over(
            subject,
            g,
            direct,
            scc_id_by_routine,
            cones,
            own_ways,
            Some(way),
        )
    };
    ways.into_iter()
        .flat_map(walk)
        .filter(|(rep, hop)| !shown.contains(&(inherited_fact_key(rep), way_of(hop))))
        .collect()
}

/// [`inherited_facts_by_bfs`]; with `way`, only what `subject` reaches when its first step is of that kind
/// (`capability.via`). Such a walk goes on through `subject` too: from a circle back to it, its other
/// steps are reached by the circle's first step. What it does itself is still not inherited.
fn inherited_facts_by_bfs_over<'g>(
    subject: &str,
    g: &'g TypedEdgeGraph,
    direct: &'g RoutineDirectFacts,
    scc_id_by_routine: &HashMap<String, usize>,
    cones: &'g ConeMap,
    own: &'g [super::pd_solve::ResolvedEntry<'g>],
    way: Option<&'static str>,
) -> Vec<(&'g Arc<CapabilityFact>, &'g TypedOutEdge)> {
    let in_way =
        |e: &TypedOutEdge| way.is_none_or(|way| capability_via_for_edge_kind(&e.kind) == way);
    let my_scc = scc_id_by_routine.get(subject).copied();
    // key -> index into `picked`; `picked` keeps emission order. A pick holds
    // its rep's owning `Arc` (cone-memory step 1), so the interner can keep it.
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut picked: Vec<(&'g Arc<CapabilityFact>, usize, &'g TypedOutEdge)> = Vec::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    if way.is_none() {
        visited.insert(subject.to_string());
    }

    struct QI<'g> {
        id: String,
        first_hop: &'g TypedOutEdge,
        hops: usize,
    }
    let mut queue: std::collections::VecDeque<QI<'g>> = std::collections::VecDeque::new();
    let out_edges = |id: &str| -> &'g [TypedOutEdge] {
        g.outgoing.get(id).map(|v| v.as_slice()).unwrap_or(&[])
    };
    for edge in out_edges(subject).iter().filter(|e| in_way(e)) {
        if !visited.contains(&edge.to) {
            visited.insert(edge.to.clone());
            queue.push_back(QI {
                id: edge.to.clone(),
                first_hop: edge,
                hops: 1,
            });
        }
    }
    while let Some(item) = queue.pop_front() {
        let id = item.id;
        let first_hop = item.first_hop;
        if scc_id_by_routine.get(&id).copied() == my_scc {
            // sibling member: emit its own direct facts (attributed to firstHop).
            if let Some(byk) = direct.get(&id).filter(|_| id != subject) {
                for (key, rep) in byk {
                    pick_nearest(&mut seen, &mut picked, key, rep, item.hops, first_hop);
                }
            }
            for edge in out_edges(&id) {
                if !visited.contains(&edge.to) {
                    visited.insert(edge.to.clone());
                    queue.push_back(QI {
                        id: edge.to.clone(),
                        first_hop,
                        hops: item.hops + 1,
                    });
                }
            }
        } else {
            // downstream entry: pull its whole cone, do NOT recurse.
            let their_scc = scc_id_by_routine.get(&id).copied();
            // ⟨C1 Task 4 hardening⟩ This branch is reached only when the `if`
            // above already found `their_scc != my_scc` — i.e. never for the
            // subject's own (root-eligible) SCC. Assert it explicitly, right
            // at the read, so a future change to the branch condition above
            // trips loudly here instead of silently returning an
            // empty/foreign cone for a root SCC that was never built.
            debug_assert_ne!(
                their_scc, my_scc,
                "inherited_facts_by_bfs({subject:?}): downstream branch reached with a \
                 same-SCC hop ({id:?}) — a root SCC's cone is never built, so pulling it \
                 here would silently drop inherited facts instead of panicking",
            );
            let ycone = their_scc.and_then(|yj| cones.get(&yj));
            if let Some(ycone) = ycone {
                for (key, entry) in ycone.iter() {
                    // No frame here (recursive subject): a guard is dropped,
                    // and the fact keeps its one base key.
                    let key = base_key_of(key, entry);
                    // `key` is the cone's `Arc<str>`; `seen` stays keyed by `String`
                    // because the sibling branch above feeds it `direct`'s own
                    // `String` keys. Since #160 step 7a this walk runs only for the
                    // raw half (a member the scope's `raw` keeps) and the test
                    // oracle, never under `analyze`'s `raw: WitnessScope::None`,
                    // so the one owned copy per newly-seen
                    // key is not on any hot path.
                    pick_nearest(
                        &mut seen,
                        &mut picked,
                        key,
                        &entry.rep,
                        item.hops + entry.dist,
                        first_hop,
                    );
                }
            }
        }
    }
    for e in own.iter().filter(|e| in_way(e.first_hop)) {
        let key = inherited_fact_key(&e.rep);
        pick_nearest(&mut seen, &mut picked, &key, &e.rep, e.dist, e.first_hop);
    }
    picked
        .into_iter()
        .map(|(rep, _, first_hop)| (rep, first_hop))
        .collect()
}

/// A recursive member's RAW inherited output from its BFS picks (interned,
/// sorted). The derived row never reads the picks in production: it folds the
/// member's Cone-SCC set (#160 step 7a). Empty unless the mode wants raw.
fn emit_picks(
    subject: &str,
    picks: Vec<(&Arc<CapabilityFact>, &TypedOutEdge)>,
    mode: MemberMode,
    out: &mut InheritedBuilder,
) -> Vec<InheritedRef> {
    if !mode.wants_raw() {
        return Vec::new();
    }
    let subject_ix = out.subject(subject);
    let mut refs: Vec<InheritedRef> = picks
        .into_iter()
        .map(|(rep, first_hop)| out.fact(subject_ix, rep, first_hop))
        .collect();
    out.sort(&mut refs);
    refs
}

/// Distinct successor SCCs per SCC (cross-SCC edges only). Mirrors
/// `buildSuccSccs`.
fn build_succ_sccs(
    g: &TypedEdgeGraph,
    sccs: &[Scc],
    scc_id_by_routine: &HashMap<String, usize>,
) -> Vec<BTreeSet<usize>> {
    let mut succ: Vec<BTreeSet<usize>> = sccs.iter().map(|_| BTreeSet::new()).collect();
    let empty: Vec<TypedOutEdge> = Vec::new();
    for (i, scc) in sccs.iter().enumerate() {
        for m in &scc.members {
            for e in g.outgoing.get(m).unwrap_or(&empty) {
                if let Some(yj) = scc_id_by_routine.get(&e.to)
                    && *yj != i
                {
                    succ[i].insert(*yj);
                }
            }
        }
    }
    succ
}

/// One candidate entry of a cone being built (ENG-130): its key and its entry, each minted
/// here (a direct fact, or a successor's entry carried across a guarded edge) or BORROWED from
/// a successor cone (the entry then gets its dist one more and its guard dropped). A candidate
/// that loses is never cloned, so it touches no refcount (as the old per-candidate map merge's
/// borrowed lookup did). Key and entry are apart because a merge keeps the key of the FIRST
/// candidate of a key with the entry of its winner, as the old map's insert did (sol, ENG-130
/// review: the key allocation the cone then shares).
struct Cand<'c> {
    key: CandKey<'c>,
    entry: CandEntry<'c>,
}

enum CandKey<'c> {
    Owned(Arc<str>),
    Borrowed(&'c Arc<str>),
}

enum CandEntry<'c> {
    Owned(ConeFactEntry),
    Succ(&'c ConeFactEntry),
}

impl<'c> Cand<'c> {
    /// A key and entry minted here.
    fn owned(key: Arc<str>, entry: ConeFactEntry) -> Self {
        Cand {
            key: CandKey::Owned(key),
            entry: CandEntry::Owned(entry),
        }
    }
    /// A successor cone's entry, under `key` (its base key).
    fn succ(key: &'c Arc<str>, entry: &'c ConeFactEntry) -> Self {
        Cand {
            key: CandKey::Borrowed(key),
            entry: CandEntry::Succ(entry),
        }
    }
    fn key(&self) -> &str {
        match &self.key {
            CandKey::Owned(k) => k,
            CandKey::Borrowed(k) => k,
        }
    }
    fn dist(&self) -> usize {
        match &self.entry {
            CandEntry::Owned(e) => e.dist,
            CandEntry::Succ(e) => e.dist + 1,
        }
    }
    fn rep_key(&self) -> &str {
        match &self.entry {
            CandEntry::Owned(e) => &e.rep_key,
            CandEntry::Succ(e) => &e.rep_key,
        }
    }
    fn gives_way(&self) -> bool {
        match &self.entry {
            CandEntry::Owned(e) => gives_way(&e.rep),
            CandEntry::Succ(e) => gives_way(&e.rep),
        }
    }
    fn into_entry(self) -> (Arc<str>, ConeFactEntry) {
        let key = match self.key {
            CandKey::Owned(k) => k,
            CandKey::Borrowed(k) => Arc::clone(k),
        };
        let entry = match self.entry {
            CandEntry::Owned(e) => e,
            CandEntry::Succ(e) => ConeFactEntry {
                rep: Arc::clone(&e.rep),
                rep_key: Arc::clone(&e.rep_key),
                dist: e.dist + 1,
                // Without an anchor (recursive / multi-member SCC) a
                // successor's guard means nothing here.
                guard: None,
            },
        };
        (key, entry)
    }
}

/// The winners of `cands`, in key order, one per key, with the number of candidates that met
/// an earlier one of their key: per key, as if each candidate were merged in turn (mirrors
/// `mergeCone`: min dist; equal dist, the smaller rep key; a full tie keeps the earlier one),
/// under the key of the FIRST candidate of that key. The sort is stable, so equal keys stay in
/// merge order, and it finds the presorted runs the successor cones contribute (mostly
/// presorted: a guarded entry read under its base key can fall out of its run).
fn reduce_candidates(mut cands: Vec<Cand<'_>>) -> (Vec<Cand<'_>>, u64) {
    cands.sort_by(|a, b| a.key().cmp(b.key()));
    let mut out: Vec<Cand<'_>> = Vec::new();
    let mut it = cands.into_iter().peekable();
    let mut tiebreaks = 0u64;
    while let Some(first) = it.next() {
        let Cand { key, entry } = first;
        let mut win = Cand { key, entry };
        while let Some(next) = it.next_if(|c| c.key() == win.key()) {
            tiebreaks += 1;
            // ENG-464, ENG-809: one that gives way loses to any other witness first.
            if (next.gives_way(), next.dist(), next.rep_key())
                < (win.gives_way(), win.dist(), win.rep_key())
            {
                // The winner's entry under the first candidate's key.
                win.entry = next.entry;
            }
        }
        out.push(win);
    }
    (out, tiebreaks)
}

/// A cone being built from its candidates (ENG-130). It reduces the candidates to their
/// winners whenever they grow past twice the reduced size, so it holds at most about twice the
/// cone's distinct keys plus the entries of the successor being added, not every candidate of
/// a high-overlap fan-in (sol, ENG-130 review: 1,000 successors sharing 10,000 keys were 10
/// million candidates at once). A reduce keeps the merge's answer: the reduced winners sort
/// before every later candidate of their key, and a later one replaces one only when strictly
/// better, so the result is the sequential merge's.
struct ConeBuilder<'c> {
    cands: Vec<Cand<'c>>,
    /// Candidates added in all (the census's merge count).
    added: u64,
    /// Tie-breaks counted by earlier reduces.
    tiebreaks: u64,
    /// The size after the last reduce.
    reduced: usize,
}

/// Fewer candidates than this are never reduced early (the final reduce does them).
const REDUCE_AT_LEAST: usize = 4096;

impl<'c> ConeBuilder<'c> {
    fn new() -> Self {
        ConeBuilder {
            cands: Vec::new(),
            added: 0,
            tiebreaks: 0,
            reduced: 0,
        }
    }
    fn push(&mut self, c: Cand<'c>) {
        self.cands.push(c);
        self.added += 1;
    }
    /// Reduce now if the candidates grew past twice their reduced size.
    fn bound(&mut self) {
        if self.cands.len() >= REDUCE_AT_LEAST && self.cands.len() > 2 * self.reduced {
            let (winners, ties) = reduce_candidates(std::mem::take(&mut self.cands));
            self.tiebreaks += ties;
            self.reduced = winners.len();
            self.cands = winners;
        }
    }
    fn finish(self) -> FrozenCone {
        cone_of_candidates(self.cands, self.added, self.tiebreaks)
    }
}

/// The cone of the candidates ([`reduce_candidates`]' winners, in key order), a merge of
/// sorted runs rather than a B-tree insert per candidate (ENG-130). `added` and
/// `earlier_tiebreaks` are what [`ConeBuilder`] counted across its earlier reduces, for the
/// census's merge counters.
fn cone_of_candidates(cands: Vec<Cand<'_>>, added: u64, earlier_tiebreaks: u64) -> FrozenCone {
    use crate::engine::l5::detector_context::cones_census as census;
    let (winners, tiebreaks) = reduce_candidates(cands);
    census::add_gated(&census::MERGE_CALLS, added);
    census::add_gated(&census::MERGE_TIEBREAKS, earlier_tiebreaks + tiebreaks);
    FrozenCone(winners.into_iter().map(Cand::into_entry).collect())
}

/// Build one SCC's fact cone (members at dist 0 + successor cones at dist+1).
/// Mirrors `factConeForScc`. The candidates are gathered in the old merge order (direct
/// facts, edge-carried entries, then each successor in `succ_ids` order), which decides a
/// full tie ([`cone_of_candidates`]).
fn fact_cone_for_scc(
    members: &[String],
    succ_ids: &BTreeSet<usize>,
    fact_cones: &ConeMap,
    direct: &RoutineDirectFacts,
    anchor: Option<GuardAnchor<'_>>,
) -> FrozenCone {
    let mut cands = ConeBuilder::new();
    let frame = anchor.as_ref().and_then(|a| a.frame);
    for m in members {
        if let Some(byk) = direct.get(m) {
            // The ordinary raw facts and their keys, when this frame has
            // guarded sites: a key's guards are those of the raw facts deduped
            // under it. Producers are not in `direct`, so they are skipped here.
            let raw: Option<Vec<(&CapabilityFact, String)>> = match (&anchor, frame) {
                (Some(a), Some(fg)) if !fg.by_site.is_empty() => Some(
                    a.direct_raw
                        .iter()
                        .filter(|f| !is_producer(f))
                        .map(|f| (f, inherited_fact_key(f)))
                        .collect(),
                ),
                _ => None,
            };
            for (key, f) in byk {
                // One entry per distinct requirement list among the raw facts
                // under this key; any unguarded raw fact makes the key
                // unconditional (it dominates every guarded copy).
                let mut req_sets: Vec<Vec<super::param_guard::Req>> = Vec::new();
                if let (Some(fg), Some(raw)) = (frame, &raw) {
                    for (g, _) in raw.iter().filter(|(_, k)| k == key) {
                        match site_reqs(fg, g) {
                            Some(r) => {
                                if !req_sets.contains(r) {
                                    req_sets.push(r.clone());
                                }
                            }
                            None => {
                                req_sets.clear();
                                break;
                            }
                        }
                    }
                }
                if req_sets.is_empty() {
                    req_sets.push(Vec::new());
                }
                // The ONE place a cone key is minted: `direct`'s keys are
                // `String`s owned by the per-routine dedup map, so a dist-0 entry
                // allocates its `Arc<str>` here. That is once per direct fact
                // (121,387 per 8020 run), not once per merge — every merge below
                // and in every predecessor cone then shares this allocation.
                let base: Arc<str> = Arc::from(key.as_str());
                // The `Arc` `dedup_direct` minted: the BFS sibling path and
                // every cone entry share it (cone-memory step 1).
                let rep = Arc::clone(f);
                let rep_key_s: Arc<str> = Arc::from(rep_key(f));
                for reqs in req_sets {
                    let (k, guard) = with_reqs(Arc::clone(&base), reqs);
                    cands.push(Cand::owned(
                        k,
                        ConeFactEntry {
                            rep: Arc::clone(&rep),
                            rep_key: Arc::clone(&rep_key_s),
                            dist: 0,
                            guard,
                        },
                    ));
                }
            }
        }
        cands.bound();
    }
    // A frame-bound successor entry crosses into this cone per EDGE, through
    // `substitute_entry`; the per-SCC merge below then skips it. So does EVERY
    // entry behind an edge the member makes under a guard (it gains the
    // edge's requirements).
    let mut guarded_only: BTreeSet<usize> = BTreeSet::new();
    if let Some(a) = &anchor {
        let mut unguarded_to: BTreeSet<usize> = BTreeSet::new();
        for edge in a.out_edges {
            let Some(&yj) = a.scc_id_by_routine.get(&edge.to) else {
                continue;
            };
            let Some(yc) = fact_cones.get(&yj) else {
                continue;
            };
            let edge_reqs: &[super::param_guard::Req] = match (frame, edge.site()) {
                (Some(fg), Some(cs)) => fg.by_site.get(cs).map_or(&[], Vec::as_slice),
                _ => &[],
            };
            if edge_reqs.is_empty() {
                unguarded_to.insert(yj);
            } else {
                guarded_only.insert(yj);
            }
            for (key, entry) in yc
                .iter()
                .filter(|(_, e)| !edge_reqs.is_empty() || frame_bound(e))
            {
                if let Some((k, mut e)) = substitute_entry(
                    key,
                    entry,
                    edge,
                    a.caller,
                    a.routines_by_id.get(edge.to.as_str()).copied(),
                    frame,
                    edge_reqs,
                ) {
                    e.dist += 1;
                    cands.push(Cand::owned(k, e));
                }
            }
            // Edge-carried candidates bound the transient too (sol): many guarded edges to
            // one large successor each carry its whole cone.
            cands.bound();
        }
        guarded_only.retain(|y| !unguarded_to.contains(y));
    }
    for y in succ_ids {
        if guarded_only.contains(y) {
            continue; // every edge to it is guarded: carried per edge above
        }
        // ⟨C1 Task 4 hardening⟩ `y` is a successor of the SCC being built, and
        // `compose_inherited_cones` processes SCCs in an order where every
        // successor has already run (Tarjan emits callees before callers) —
        // successors are provably non-root, so their cone was built and has
        // not yet been refcount-freed. A miss here is always a bug (the
        // refcount-free fired before this, its only intended predecessor,
        // read the cone), not a legitimate "not built yet" case.
        debug_assert!(
            fact_cones.contains_key(y),
            "fact_cone_for_scc: successor SCC {y} has no fact cone — successors are \
             provably non-root, so this cone should have been built and not yet freed"
        );
        if let Some(yc) = fact_cones.get(y) {
            for (key, entry) in yc.iter() {
                if anchor.is_some() && frame_bound(entry) {
                    continue; // carried per edge above
                }
                cands.push(Cand::succ(base_key_of(key, entry), entry));
            }
            cands.bound();
        }
    }
    cands.finish()
}

/// The requirements under which raw direct fact `f`'s site runs, by its
/// witness operation or call site. `None`: unguarded.
pub(crate) fn site_reqs<'f>(
    fg: &'f super::param_guard::FrameGuards,
    f: &CapabilityFact,
) -> Option<&'f Vec<super::param_guard::Req>> {
    [&f.witness_operation_id, &f.witness_callsite_id]
        .into_iter()
        .flatten()
        .find_map(|id| fg.by_site.get(id))
}

/// Every routine's guard frame ([`super::param_guard`]), for the routines that
/// have a usable guard parameter, over the typed graph's call edges; a site with none is a
/// platform method only when `platform` holds it (ENG-137).
pub(crate) fn guard_frames<'r>(
    g: &TypedEdgeGraph,
    routines: impl IntoIterator<Item = &'r ModelRoutine> + Clone,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    platform: &PlatformSites,
) -> HashMap<String, super::param_guard::FrameGuards> {
    let mut out = HashMap::new();
    let mut rows: HashMap<&str, usize> = HashMap::new();
    for r in routines.clone() {
        *rows.entry(r.id.as_str()).or_default() += 1;
    }
    for r in routines {
        let edges: &[TypedOutEdge] = g.outgoing.get(&r.id).map_or(&[], Vec::as_slice);
        let callees_at = |cs_id: &str| {
            super::param_guard::SiteCallees::of(
                edges
                    .iter()
                    .filter(|e| e.callsite.as_deref() == Some(cs_id))
                    .map(|e| e.to.as_str())
                    .collect(),
                platform.contains(cs_id),
            )
        };
        // A row with no usable parameter merges as an empty frame, not as no row, or a
        // parameter only that row writes would stay usable (sol, ENG-135).
        let Some(f) = super::param_guard::frame_guards_over(r, callees_at, routines_by_id)
            .or_else(|| (rows[r.id.as_str()] > 1).then(Default::default))
        else {
            continue;
        };
        // Engine limits B2: a routine declared in two `#if` arms is two rows,
        // each with its own sites and its own frame. The id's frame holds every
        // row's sites (a site two rows share: the LAST row's requirements, as
        // before) and the guard parameters usable in every row (fewer usable
        // parameters is the sound over-approximation).
        match out.entry(r.id.clone()) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(f);
            }
            std::collections::hash_map::Entry::Occupied(mut o) => {
                let prev: &mut super::param_guard::FrameGuards = o.get_mut();
                prev.usable.retain(|i| f.usable.contains(i));
                prev.by_site.extend(f.by_site);
            }
        }
    }
    // Only routines with a usable guard parameter have a frame.
    out.retain(|_, f| !f.usable.is_empty());
    out
}

/// What [`fact_cone_for_scc`] needs to keep guarded facts frame-bound: present
/// only for a NON-RECURSIVE SINGLETON SCC, whose cone has exactly one frame
/// (its member's parameters).
struct GuardAnchor<'a> {
    /// The member's RAW (un-deduped) direct facts.
    direct_raw: &'a [CapabilityFact],
    /// The member's out-edges.
    out_edges: &'a [TypedOutEdge],
    scc_id_by_routine: &'a HashMap<String, usize>,
    /// The member's L3 routine (its call sites carry the argument bindings).
    caller: Option<&'a ModelRoutine>,
    /// The member's guard frame, when it has a usable guard parameter.
    frame: Option<&'a super::param_guard::FrameGuards>,
    /// Every routine, for an edge's callee (an event subscriber's parameters).
    routines_by_id: &'a HashMap<&'a str, &'a ModelRoutine>,
}

/// Build one SCC's coverage cone (includes self). Mirrors `coverageConeForScc`.
fn coverage_cone_for_scc(
    members: &[String],
    succ_ids: &BTreeSet<usize>,
    cov_cones: &CovMap,
    cov: &RoutineDirectCoverage,
    unresolved_sources: &BTreeSet<String>,
) -> CoverageCone {
    let mut complete = true;
    // ENG-108: shared texts (a `SharedStr` orders as its text, so the sets enumerate as before).
    let shared = crate::program::body::features::shared_coverage_text;
    let mut reason_set: BTreeSet<SharedStr> = BTreeSet::new();
    let mut unknown_set: BTreeSet<SharedStr> = BTreeSet::new();
    for m in members {
        if unresolved_sources.contains(m) {
            complete = false;
            reason_set.insert(shared("object-run-unresolved"));
        }
        if let Some(c) = cov.get(m)
            && c.is_hole()
        {
            complete = false;
            unknown_set.insert(shared(m));
            for r in &c.reasons {
                reason_set.insert(shared(r));
            }
        }
    }
    for y in succ_ids {
        // ⟨C1 Task 4 hardening⟩ Same successor-non-root invariant as
        // `fact_cone_for_scc` above — a miss here is always a bug, never a
        // legitimate "not built yet".
        debug_assert!(
            cov_cones.contains_key(y),
            "coverage_cone_for_scc: successor SCC {y} has no coverage cone — successors \
             are provably non-root, so this cone should have been built and not yet freed"
        );
        if let Some(yc) = cov_cones.get(y) {
            if !yc.complete {
                complete = false;
            }
            for r in &yc.reasons {
                reason_set.insert(r.clone());
            }
            for t in &yc.unknown_targets {
                unknown_set.insert(t.clone());
            }
        }
    }
    CoverageCone {
        complete,
        reasons: reason_set.into_iter().collect(),
        unknown_targets: unknown_set.into_iter().collect(),
    }
}

/// ENG-679: per routine, the cone facts `query touches` decides an absence
/// with, folded once over the SAME graph the capability cone composes on (the
/// Cone payload `rel.cone()`, dead sites left out, Tarjan over it), so `up`
/// can say "does not touch" for every caller without a cone per caller, and
/// `down` reads the same facts for its root. Per SCC:
/// - `complete`: the cone's inherited coverage is complete, the rule of
///   [`coverage_cone_for_scc`] (a member with an unresolved object run or a
///   [`DirectCoverage::is_hole`] status, or an incomplete successor, makes it
///   partial). Down's counterpart: the digest entry's `coverage_status`.
/// - `dep_reach`: the cone reaches a non-primary routine whose own cone has a
///   db effect ([`super::summary_runner::has_direct_db_effect`]). Down's
///   `dependency-depth` reason reads this same fact for its root.
/// - `unmodelled_write`: the cone holds a live call of a builtin that may write
///   a table no operation fact stands for (`PCallSiteRare::unmodelled_table_write`:
///   `DataTransfer`, an XmlPort import, a .NET call), in any app. No index sees
///   that write, so neither side may say `no` (`unmodelled-write`).
pub(crate) struct AbsenceCones {
    scc_of: HashMap<String, usize>,
    complete: Vec<bool>,
    dep_reach: Vec<bool>,
    unmodelled_write: Vec<bool>,
}

/// One routine's [`AbsenceCones`] facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AbsenceCone {
    pub complete: bool,
    pub dep_reach: bool,
    pub unmodelled_write: bool,
}

impl AbsenceCones {
    pub(crate) fn build(model: &Model, rel: &super::exec_relation::ExecRelation) -> Self {
        let _s = crate::engine::perf_trace::span("query", "query.absence_cones");
        let routines = &model.workspace.routines;
        let dead = DeadSites::of(routines);
        // The direct coverage as `det_cone_inputs_over` builds it: a row is a
        // hole when its body is unreadable or an uncertainty edge out of it
        // (not at a dead site) folds a reason in; an id is one when any row is
        // (`least_complete`).
        let uncertainty = coverage_hole_reasons(rel.uncertainty_all(), &dead);
        let mut hole: HashSet<&str> = HashSet::new();
        let mut effect: HashSet<&str> = HashSet::new();
        let mut foreign: HashSet<&str> = HashSet::new();
        let mut unmodelled: HashSet<&str> = HashSet::new();
        for r in routines {
            let id = r.id.as_str();
            if r.call_sites.iter().any(|cs| {
                cs.rare.as_ref().is_some_and(|x| x.unmodelled_table_write)
                    && !dead.contains(id, Some(cs.id.as_str()))
            }) {
                unmodelled.insert(id);
            }
            if direct_coverage_gap(r).is_some()
                || uncertainty.get(id).is_some_and(|s| !s.is_empty())
            {
                hole.insert(id);
            }
            if super::summary_runner::has_direct_db_effect(r) {
                effect.insert(id);
            }
            if model.routine_role(r) != Role::Primary {
                foreign.insert(id);
            }
        }
        drop(uncertainty);
        let nodes: Vec<String> = routines.iter().map(|r| r.id.clone()).collect();
        // ENG-762 (F5): absence cones stay UNCUT: `complete`, `dep_reach` and
        // `unmodelled_write` keep full-world reach through `configured` edges, so a hole or
        // an effect behind a configured dispatch still blocks a `no`.
        let g = build_typed_edge_graph(rel.cone(), &nodes, &dead);
        drop(nodes);
        let adjacency: HashMap<String, Vec<String>> = g
            .outgoing
            .iter()
            .map(|(from, list)| (from.clone(), list.iter().map(|e| e.to.clone()).collect()))
            .collect();
        let scc = tarjan_scc(&SccInputGraph {
            nodes: &g.nodes,
            edges_by_from: &adjacency,
        });
        drop(adjacency);
        let n = scc.sccs.len();
        let (mut complete, mut touches, mut dep_reach, mut unmodelled_write) = (
            vec![true; n],
            vec![false; n],
            vec![false; n],
            vec![false; n],
        );
        // Reverse-topological: every successor SCC is settled first.
        for (i, s) in scc.sccs.iter().enumerate() {
            let (mut c, mut t, mut d, mut u) = (true, false, false, false);
            for m in &s.members {
                let m = m.as_str();
                if g.unresolved_sources.contains(m) || hole.contains(m) {
                    c = false;
                }
                t |= effect.contains(m);
                u |= unmodelled.contains(m);
                for e in g.outgoing.get(m).into_iter().flatten() {
                    let Some(&y) = scc.scc_id_by_routine.get(&e.to) else {
                        continue;
                    };
                    if y != i {
                        c &= complete[y];
                        t |= touches[y];
                        d |= dep_reach[y];
                        u |= unmodelled_write[y];
                    }
                }
            }
            // A non-primary member reaches its whole SCC's cone.
            d |= t && s.members.iter().any(|m| foreign.contains(m.as_str()));
            (complete[i], touches[i], dep_reach[i], unmodelled_write[i]) = (c, t, d, u);
        }
        AbsenceCones {
            scc_of: scc.scc_id_by_routine,
            complete,
            dep_reach,
            unmodelled_write,
        }
    }

    /// `id`'s facts; `None` for a routine not in the cone graph.
    pub(crate) fn of(&self, id: &str) -> Option<AbsenceCone> {
        self.scc_of.get(id).map(|&i| AbsenceCone {
            complete: self.complete[i],
            dep_reach: self.dep_reach[i],
            unmodelled_write: self.unmodelled_write[i],
        })
    }
}

/// Per-call counts of the cone's SCC shapes and of the recursive branch's
/// work (#160 step 7a §4.5). Plain integers, computed on every call; the
/// census (`cones_census`, `cone_scc:` line) sums them over the process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ComposeStats {
    pub(crate) recursive_sccs: u64,
    /// Every member Tarjan placed in a recursive SCC, emitted or not.
    pub(crate) recursive_members_all: u64,
    /// The recursive members in `routine_ids` (the population `BFS_CALLS` counts).
    pub(crate) recursive_members_emitted: u64,
    pub(crate) recursive_roots: u64,
    pub(crate) self_loops: u64,
    pub(crate) max_recursive_members: u64,
    /// Recursive SCCs by member count: 1, 2, 3-9, 10-99, >= 100.
    pub(crate) size_hist: [u64; 5],
    /// Calls of [`inherited_facts_by_bfs`] (the raw half only; 0 under
    /// `raw: WitnessScope::None`). Their time is the census `walk_total`;
    /// `bfs_walk` also holds the set builds and borrows.
    pub(crate) member_walks: u64,
    /// Own (producer-solve) entries of the emitted recursive members.
    pub(crate) own_entries_recursive: u64,
    /// Emitted recursive members with at least one own entry (§4.1 point 6).
    pub(crate) members_with_own_entry: u64,
    /// Recursive SCCs with at least one successor SCC.
    pub(crate) with_successor: u64,
    /// Recursive SCCs with a successor whose fact cone holds a frame-bound
    /// entry, which the set takes with its base key (§4.1 point 4).
    pub(crate) with_guarded_successor: u64,
    /// Sets taken from a non-root SCC's fact cone.
    pub(crate) scc_sets_borrowed: u64,
    /// Sets built for a root SCC (its fact cone is never built).
    pub(crate) scc_sets_built: u64,
    /// Σ set length over the emitted members that read a set: the entries the
    /// members' rows cover (each member reads the SCC's set row once).
    pub(crate) scc_set_entries_folded: u64,
    /// #160 step 7b §4.8: memo rows built (one per callee Cone-SCC read).
    pub(crate) closed_memo_builds: u64,
    /// `fold_row` calls on memo rows: one per (singleton, distinct callee SCC).
    pub(crate) closed_memo_reads: u64,
    /// Closed entries folded into memo rows.
    pub(crate) closed_memo_entries: u64,
    /// Folds of a recursive SCC's set: one per recursive SCC with a set.
    pub(crate) scc_set_folds: u64,
    /// Singleton calls that built `best` (the raw half only).
    pub(crate) singleton_scans: u64,
}

impl ComposeStats {
    /// Add `o` into these stats (TLS-29: a parallel walk's per-SCC stats):
    /// sums, `max_recursive_members` by max, `size_hist` per bucket.
    /// Destructured so a new field must be placed here.
    pub(crate) fn absorb(&mut self, o: &ComposeStats) {
        let ComposeStats {
            recursive_sccs,
            recursive_members_all,
            recursive_members_emitted,
            recursive_roots,
            self_loops,
            max_recursive_members,
            size_hist,
            member_walks,
            own_entries_recursive,
            members_with_own_entry,
            with_successor,
            with_guarded_successor,
            scc_sets_borrowed,
            scc_sets_built,
            scc_set_entries_folded,
            closed_memo_builds,
            closed_memo_reads,
            closed_memo_entries,
            scc_set_folds,
            singleton_scans,
        } = *o;
        self.recursive_sccs += recursive_sccs;
        self.recursive_members_all += recursive_members_all;
        self.recursive_members_emitted += recursive_members_emitted;
        self.recursive_roots += recursive_roots;
        self.self_loops += self_loops;
        self.max_recursive_members = self.max_recursive_members.max(max_recursive_members);
        for (a, b) in self.size_hist.iter_mut().zip(size_hist) {
            *a += b;
        }
        self.member_walks += member_walks;
        self.own_entries_recursive += own_entries_recursive;
        self.members_with_own_entry += members_with_own_entry;
        self.with_successor += with_successor;
        self.with_guarded_successor += with_guarded_successor;
        self.scc_sets_borrowed += scc_sets_borrowed;
        self.scc_sets_built += scc_sets_built;
        self.scc_set_entries_folded += scc_set_entries_folded;
        self.closed_memo_builds += closed_memo_builds;
        self.closed_memo_reads += closed_memo_reads;
        self.closed_memo_entries += closed_memo_entries;
        self.scc_set_folds += scc_set_folds;
        self.singleton_scans += singleton_scans;
    }
}

#[path = "cone_walk_par.rs"]
mod par;

// ENG-762: the fold over `G'` and its conditional class.
#[cfg(test)]
#[path = "configured_fold_tests.rs"]
mod configured_fold_tests;

// ENG-762 stage (d): the digest tree's code rows and conditional rows.
#[cfg(test)]
#[path = "configured_tree_tests.rs"]
mod configured_tree_tests;

// ENG-762 stage (e): prove's and query's answers over the conditional class.
#[cfg(test)]
#[path = "configured_answer_tests.rs"]
mod configured_answer_tests;

// ENG-762 stage (e): the detectors over the code-only cone, and their two counters.
#[cfg(test)]
#[path = "configured_detector_tests.rs"]
mod configured_detector_tests;

/// #160 step 7b §4.7: the T7'/T8' oracle's streamed raw fold. Test-only, so
/// production builds carry no parameter and no per-routine branch for it.
/// While [`raw_fold_hook::fold`] runs, every routine `compose_inherited_cones`
/// emits is folded at once from its raw inherited Vec ∪ its raw direct facts
/// into the hook's builder, and its raw Vec is dropped, so no raw Vec of all
/// routines is ever held.
#[cfg(test)]
pub(crate) mod raw_fold_hook {
    use super::{CapabilityFact, ConeDerivedBuilder, ConeDerivedStore};
    use crate::engine::l4::inherited_facts::{InheritedRef, InheritedTables, views};
    use std::cell::RefCell;

    thread_local! {
        static ORACLE: RefCell<Option<ConeDerivedBuilder>> = const { RefCell::new(None) };
    }

    /// Run `compose` (a raw-only composition: `ConeScope { derived: false,
    /// raw: WitnessScope::All }`) with the hook on; return its
    /// result and the oracle store.
    pub(crate) fn fold<T>(compose: impl FnOnce() -> T) -> (T, ConeDerivedStore) {
        ORACLE.with(|o| *o.borrow_mut() = Some(ConeDerivedBuilder::default()));
        let out = compose();
        let oracle = ORACLE
            .with(|o| o.borrow_mut().take())
            .expect("the hook's builder");
        (out, oracle.finish())
    }

    /// At emission: with the hook on, fold `raw ∪ direct` for `id` (`raw`
    /// materialized through `tables`) and keep an empty Vec; otherwise return
    /// `raw` unchanged.
    pub(super) fn offer(
        id: &str,
        raw: Vec<InheritedRef>,
        tables: &InheritedTables,
        direct: Option<&Vec<CapabilityFact>>,
    ) -> Vec<InheritedRef> {
        ORACLE.with(|o| match o.borrow_mut().as_mut() {
            Some(b) => {
                let owned = views(tables, &raw).materialize();
                b.fold_routine(id, owned.iter().chain(direct.into_iter().flatten()));
                Vec::new()
            }
            None => raw,
        })
    }
}

// ===========================================================================
// THE CONE STORE (context-server design §6.10, stage 5)
// ===========================================================================

/// A 32-byte digest (BLAKE3): the store's digests are compared only with
/// each other, inside one resident session, never serialized.
type Digest32 = [u8; 32];

/// An incremental BLAKE3 over length-delimited parts. (BLAKE3, not SHA-256:
/// a cold fold fingerprints every non-root cone, millions of entries, and
/// SHA-256 over them cost about 2 s of the cold fold.)
struct Hasher(blake3::Hasher);

impl Hasher {
    fn new() -> Self {
        Hasher(blake3::Hasher::new())
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.0.update(&(b.len() as u64).to_le_bytes());
        self.0.update(b);
        self
    }
    fn str(&mut self, s: &str) -> &mut Self {
        self.bytes(s.as_bytes())
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.update(&v.to_le_bytes());
        self
    }
    /// `v`'s `Debug` text, streamed into the hash (length-delimited by a
    /// terminator the text cannot contain unescaped).
    fn debug(&mut self, v: &impl std::fmt::Debug) -> &mut Self {
        use std::fmt::Write;
        struct W<'h>(&'h mut blake3::Hasher);
        impl Write for W<'_> {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                self.0.update(s.as_bytes());
                Ok(())
            }
        }
        write!(W(&mut self.0), "{v:?}").expect("hashing never fails");
        self.0.update(&[0xff]);
        self
    }
    fn finish(&mut self) -> Digest32 {
        *std::mem::take(&mut self.0).finalize().as_bytes()
    }
}

/// The full content hash of a representative fact.
fn rep_digest(f: &CapabilityFact) -> Digest32 {
    Hasher::new().debug(f).finish()
}

/// What a resident fold keeps of one SCC for the next revision's fold.
#[derive(Clone)]
struct SccRecord {
    /// Everything the SCC's products and its members' rows read, besides
    /// each member's own producer-solve entries ([`scc_input_digest`]).
    input: Digest32,
    /// The product fingerprint ([`Fingerprints::of`]): what a predecessor
    /// reads of this SCC. Zero for a root (no predecessor reads it).
    fingerprint: Digest32,
    /// The fact cone; `None` for a root SCC (never built, as in a one-shot
    /// composition).
    fact: Option<Arc<FrozenCone>>,
    /// The coverage cone; `None` for a root SCC.
    cov: Option<Arc<CoverageCone>>,
}

/// The per-SCC cone store of one resident fold (design §6.10): every SCC's
/// input digest, product fingerprint and non-root cones, keyed by the SCC's
/// member set. The next revision's fold re-folds an SCC only when its input
/// digest differs — a member's facts, coverage input, rows, frame or typed
/// out-edges, an out-edge's transfer digest, its member order, or a
/// successor's product fingerprint (cut-off: an SCC re-folded to equal
/// products leaves its predecessors clean) — and copies every other SCC's
/// cones and its members' rows (derived row, coverage record) from the
/// previous fold. A member in Δ_pd_output (its own producer-solve entries
/// changed) has its rows re-folded regardless. A resident fold emits no raw
/// facts: a subject's are emitted on demand ([`ConeStore::emit_raw`]), and
/// an entry emitted over the previous fold stays valid for every member
/// this walk did not re-fold ([`ConeStore::changed`]; plan 2026-11-03 L6).
///
/// The memo rows are not kept: a memo row is a function of its SCC's fact
/// cone (F over the cone's closed entries), which the fingerprint covers
/// entry by entry; a re-folded predecessor rebuilds the memo rows it reads.
#[derive(Default)]
pub struct ConeStore {
    sccs: HashMap<Digest32, SccRecord>,
    /// What [`ConeStore::emit_raw`] reads: a resident fold emits no raw
    /// facts, so a subject's are emitted on demand from the fold's retained
    /// cones (plan 2026-11-03 L6). `None` only for an empty store.
    emit: Option<EmitSource>,
    /// ENG-762: the records the configured overlay changed, as the fold made them (code
    /// coverage over `G'`): a reused member's record is copied from here, else from the
    /// previous outcome, so a stale overlay is never carried ([`apply_configured_overlay`]
    /// lays the current one again).
    coverage_code: HashMap<String, CoverageRecord>,
}

/// What one [`ConeStore::emit_raw`] did: the subjects it emitted from the
/// cones and the ones it adopted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RawEmitReport {
    pub emitted: u64,
    pub adopted: u64,
}

/// The walk's inputs and cones a subject's raw emission reads, kept by a
/// resident fold (plan 2026-11-03 L6): the typed-edge graph, its SCCs and
/// each SCC's successors, every non-root SCC's fact cone by SCC index (the
/// store's own `Arc`s), the guard frames, and the routines whose rows the
/// walk re-folded against the previous fold. A member's raw facts read its
/// out-edges, its successor SCCs' fact cones, its own producer-solve
/// entries, its frame and its callees' rows (a singleton), or its SCC's
/// siblings' direct facts and out-edges (a recursive member): every input
/// is here, in the fold's arena, or in the model.
struct EmitSource {
    g: TypedEdgeGraph,
    scc: SccResult,
    succ: Vec<BTreeSet<usize>>,
    cones: Vec<Option<Arc<FrozenCone>>>,
    frames: HashMap<String, super::param_guard::FrameGuards>,
    /// The members re-folded against the previous fold (its SCC re-folded,
    /// or its own producer-solve entries changed: Δ_pd_output); `None`: no
    /// previous fold, so every member. A raw entry emitted over the previous
    /// fold is this fold's entry for every member NOT here: exactly the
    /// rule stage 5b adopted a raw entry by (`refold`).
    changed: Option<HashSet<String>>,
    /// ENG-762: the fold's code view of the dispatchers' direct facts
    /// ([`CodeDirect::code`]): a recursive member's emission reads its siblings' facts here
    /// before the caller's `direct_raw`, as the walk did.
    code_direct: HashMap<String, Vec<CapabilityFact>>,
}

/// ENG-107: the store's byte census (`tools/census-probe resident`). Read-only; no behaviour.
#[doc(hidden)]
impl ConeStore {
    /// Counts taken before anything is dropped: the fact cones are SHARED between the SCC
    /// records and the emit source (and their keys between cones), so a drop delta lands on
    /// the last holder; these say what the parts hold, each allocation once.
    pub fn census_lines(&self) -> Vec<String> {
        use std::collections::HashSet as Set;
        let mut out = Vec::new();
        let records = self.sccs.len();
        let (mut with_fact, mut with_cov) = (0usize, 0usize);
        let mut facts: Vec<&Arc<FrozenCone>> = Vec::new();
        let mut covs: Vec<&Arc<CoverageCone>> = Vec::new();
        for r in self.sccs.values() {
            if let Some(f) = &r.fact {
                with_fact += 1;
                facts.push(f);
            }
            if let Some(c) = &r.cov {
                with_cov += 1;
                covs.push(c);
            }
        }
        let emit_cones: Vec<&Arc<FrozenCone>> = self
            .emit
            .iter()
            .flat_map(|e| e.cones.iter().flatten())
            .collect();
        let mut seen = Set::new();
        let distinct: Vec<&Arc<FrozenCone>> = facts
            .iter()
            .chain(emit_cones.iter())
            .copied()
            .filter(|f| seen.insert(Arc::as_ptr(f)))
            .collect();
        let only_emit = emit_cones
            .iter()
            .filter(|f| !facts.iter().any(|g| Arc::ptr_eq(f, g)))
            .count();
        let entries: usize = distinct.iter().map(|f| f.len()).sum();
        let mut keys = Set::new();
        let mut key_bytes = 0usize;
        for f in &distinct {
            for k in f.keys() {
                if keys.insert(Arc::as_ptr(k) as *const u8) {
                    key_bytes += k.len();
                }
            }
        }
        out.push(format!(
            "    ENG-107 cones: {records} SCC records ({with_fact} with a fact cone, {with_cov} with a coverage cone); \
             {} distinct fact cones ({} in the emit source, {only_emit} only there), {entries} entries \
             (size_of key+entry {} B), {} distinct keys ({:.2} MiB text)",
            distinct.len(),
            emit_cones.len(),
            size_of::<Arc<str>>() + size_of::<ConeFactEntry>(),
            keys.len(),
            key_bytes as f64 / 1048576.0
        ));
        let mut seen = Set::new();
        let covs: Vec<&Arc<CoverageCone>> = covs
            .into_iter()
            .filter(|c| seen.insert(Arc::as_ptr(c)))
            .collect();
        let tally = |pick: fn(&CoverageCone) -> &Vec<SharedStr>| {
            let (mut n, mut bytes, mut texts) = (0usize, 0usize, Set::new());
            for c in &covs {
                for s in pick(c) {
                    n += 1;
                    // ENG-108: a shared text's length (counted per occurrence: the text a
                    // `String` per occurrence would hold).
                    bytes += s.len();
                    texts.insert(s.as_str());
                }
            }
            let distinct_bytes: usize = texts.iter().map(|s| s.len()).sum();
            (n, bytes, texts.len(), distinct_bytes)
        };
        for (what, (n, bytes, d, dbytes)) in [
            ("reasons", tally(|c| &c.reasons)),
            ("unknown targets", tally(|c| &c.unknown_targets)),
        ] {
            out.push(format!(
                "      coverage {what}: {n} strings in {} distinct cones ({:.2} MiB heap), {d} distinct texts ({:.2} MiB)",
                covs.len(),
                bytes as f64 / 1048576.0,
                dbytes as f64 / 1048576.0
            ));
        }
        if let Some(e) = &self.emit {
            let succ: usize = e.succ.iter().map(BTreeSet::len).sum();
            let out_edges: usize = e.g.outgoing.values().map(Vec::len).sum();
            out.push(format!(
                "      emit: graph {} nodes, {out_edges} out-edges, {} unresolved; scc {} sccs; succ {} sets {succ} links; frames {}; changed {}",
                e.g.nodes.len(),
                e.g.unresolved_sources.len(),
                e.scc.sccs.len(),
                e.succ.len(),
                e.frames.len(),
                e.changed.as_ref().map_or(0, HashSet::len)
            ));
        }
        out
    }

    /// The store's parts in the order a byte census drops them: the emit source's cones first
    /// (so their delta is only the cones no SCC record holds), then the records' fact cones,
    /// coverage cones and digests, then the emit source's graph, SCCs, `succ`, frames, `changed`.
    pub fn into_census_parts(self) -> Vec<(&'static str, Box<dyn std::any::Any>)> {
        let ConeStore {
            mut sccs,
            emit,
            coverage_code,
        } = self;
        // Taken out in place, so the map (its table and the digests) stays one part. The two
        // lists are new allocations, exactly 8 B a record each (0.25 MiB on CDO), freed with
        // their cones: the census's two record lines each carry that.
        let (mut facts, mut covs) = (
            Vec::with_capacity(sccs.len()),
            Vec::with_capacity(sccs.len()),
        );
        for r in sccs.values_mut() {
            let SccRecord {
                input: _,
                fingerprint: _,
                fact,
                cov,
            } = r;
            facts.push(fact.take());
            covs.push(cov.take());
        }
        let mut parts: Vec<(&'static str, Box<dyn std::any::Any>)> = Vec::new();
        let emit_rest = emit.map(|e| {
            let EmitSource {
                g,
                scc,
                succ,
                cones,
                frames,
                changed,
                code_direct,
            } = e;
            parts.push((
                "cones.emit.cones (only the cones no record holds)",
                Box::new(cones),
            ));
            parts.push(("cones.emit.code_direct", Box::new(code_direct)));
            (g, scc, succ, frames, changed)
        });
        parts.push(("cones.records.fact", Box::new(facts)));
        parts.push(("cones.records.cov", Box::new(covs)));
        parts.push(("cones.records.map (table + digests)", Box::new(sccs)));
        parts.push(("cones.coverage_code", Box::new(coverage_code)));
        if let Some((g, scc, succ, frames, changed)) = emit_rest {
            let TypedEdgeGraph {
                nodes,
                outgoing,
                unresolved_sources,
            } = g;
            parts.push(("cones.emit.g.nodes", Box::new(nodes)));
            parts.push(("cones.emit.g.outgoing", Box::new(outgoing)));
            parts.push(("cones.emit.g.unresolved", Box::new(unresolved_sources)));
            parts.push(("cones.emit.scc", Box::new(scc)));
            parts.push(("cones.emit.succ", Box::new(succ)));
            parts.push(("cones.emit.frames", Box::new(frames)));
            parts.push(("cones.emit.changed", Box::new(changed)));
        }
        parts
    }
}

impl ConeStore {
    /// Whether `id`'s raw facts may have changed since the previous fold
    /// (see [`EmitSource::changed`]); true without one.
    pub fn changed(&self, id: &str) -> bool {
        self.emit
            .as_ref()
            .is_none_or(|e| e.changed.as_ref().is_none_or(|c| c.contains(id)))
    }

    /// The raw inherited facts of `subjects` (internal ids) over this fold's
    /// retained cones (plan 2026-11-03 L6): for each subject that is a node
    /// of the fold's graph, the entry a composition over any scope holding
    /// it emits (an empty one included); a subject outside the graph gets
    /// no entry, as in a composition. `direct_raw`, `arena` and `routines`
    /// are the fold's (`CapabilityAnalysis::direct_full`, `pd`) and the
    /// model's rows. A subject `reuse` hands an entry for is adopted from it
    /// instead of emitted (its table set shared, `InheritedBuilder::adopt`):
    /// the caller hands only entries that are this fold's. Also returns how
    /// many subjects were emitted and adopted.
    pub fn emit_raw<'r>(
        &self,
        routines: &[ModelRoutine],
        direct_raw: &dyn DirectFacts,
        arena: Option<&super::pd_solve::ConeArena>,
        subjects: &BTreeSet<String>,
        reuse: &dyn Fn(&str) -> Option<&'r InheritedFacts>,
    ) -> (InheritedFacts, RawEmitReport) {
        let _s = crate::engine::perf_trace::span("cone", "cone.emit_raw");
        let mut out = InheritedBuilder::default();
        let Some(src) = &self.emit else {
            return (out.finish(), RawEmitReport::default());
        };
        let no_arena = super::pd_solve::ConeArena::default();
        let arena = arena.unwrap_or(&no_arena);
        // Engine limits B2: a collided id's row holds every arm's sites.
        let unions = crate::program::model::projection::merged_site_rows(routines);
        let routines_by_id =
            crate::program::model::projection::by_id_with_site_unions(routines, &unions);
        let mut reps = super::pd_solve::EntryReps::new();
        let mode = MemberMode {
            derived: false,
            raw: true,
        };
        let (mut emitted, mut adopted) = (0u64, 0u64);
        for m in subjects {
            let Some(&i) = src.scc.scc_id_by_routine.get(m) else {
                continue;
            };
            if let Some(old) = reuse(m)
                && out.adopt(old, m)
            {
                adopted += 1;
                continue;
            }
            emitted += 1;
            // The successor SCCs' cones: every cone the member's walk reads
            // (`compose_inherited_cones`'s note on a cone's readers).
            let cones: ConeMap = src.succ[i]
                .iter()
                .map(|&y| {
                    let cone = src.cones[y]
                        .as_ref()
                        .expect("a successor SCC is not a root, so its cone is kept");
                    (y, Arc::clone(cone))
                })
                .collect();
            let own = super::pd_solve::resolved_entries_of(arena, m, &mut reps);
            let scc_entry = &src.scc.sccs[i];
            let refs = if scc_entry.recursive {
                // The walk reads only its siblings' direct facts.
                let direct: RoutineDirectFacts = scc_entry
                    .members
                    .iter()
                    .filter_map(|id| {
                        // ENG-762: the fold's code view of a dispatcher's direct facts.
                        let facts = match src.code_direct.get(id) {
                            Some(code) => code.as_slice(),
                            None => direct_raw.facts(id)?,
                        };
                        let byk = dedup_direct(facts);
                        (!byk.is_empty()).then(|| (id.clone(), byk))
                    })
                    .collect();
                let picks = inherited_facts_by_bfs(
                    m,
                    &src.g,
                    &direct,
                    &src.scc.scc_id_by_routine,
                    &cones,
                    &own,
                );
                emit_picks(m, picks, mode, &mut out)
            } else {
                let mut derived = ConeDerivedBuilder::default();
                let mut memo = ClosedRowMemo::new();
                let mut stats = ComposeStats::default();
                inherited_facts_for_singleton(
                    m,
                    &src.g,
                    &src.scc.scc_id_by_routine,
                    &cones,
                    routines_by_id.get(m.as_str()).copied(),
                    src.frames.get(m),
                    &routines_by_id,
                    &own,
                    None,
                    mode,
                    &mut derived,
                    &mut memo,
                    &mut stats,
                    &mut out,
                )
            };
            out.insert(m.clone(), refs);
        }
        crate::engine::perf_trace::counter_delta("raw.emitted", emitted);
        crate::engine::perf_trace::counter_delta("raw.adopted", adopted);
        (out.finish(), RawEmitReport { emitted, adopted })
    }

    /// SCCs held, and how many of them carry a fact cone.
    pub fn len(&self) -> (usize, usize) {
        (
            self.sccs.len(),
            self.sccs.values().filter(|r| r.fact.is_some()).count(),
        )
    }

    /// Whether the store holds nothing.
    pub fn is_empty(&self) -> bool {
        self.sccs.is_empty()
    }

    /// Σ entries over the kept fact cones (memory accounting).
    pub fn cone_entries(&self) -> usize {
        self.sccs
            .values()
            .filter_map(|r| r.fact.as_deref())
            .map(FrozenCone::len)
            .sum()
    }
}

/// The previous resident fold, read by the next one's walk (design §6.10).
pub struct ConeSeed<'a> {
    pub store: &'a ConeStore,
    pub derived: &'a ConeDerivedStore,
    pub coverage: &'a HashMap<String, CoverageRecord>,
}

/// What a re-folding walk did (`census-probe incr`, the tests).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConeReport {
    /// SCCs of the walk.
    pub sccs: usize,
    /// SCCs whose products were re-folded (input digest changed or new).
    pub refolded: usize,
    /// Re-folded SCCs whose product fingerprint came out equal (a cut-off).
    pub cut_off: usize,
    /// Members whose rows were re-folded inside a reused SCC because their
    /// own producer-solve entries changed (Δ_pd_output).
    pub pd_rows: usize,
    /// Routines in Δ_pd_output.
    pub pd_delta: usize,
    /// Members whose rows were copied from the previous fold.
    pub copied_rows: usize,
}

/// The key of an SCC: its member set (sorted).
fn scc_key(members: &[String]) -> Digest32 {
    let mut sorted: Vec<&str> = members.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut h = Hasher::new();
    for m in sorted {
        h.str(m);
    }
    h.finish()
}

/// Each routine's own inputs to the walk, hashed (design §6.10 "Dirty"):
/// its producer-solve digest (every model row of the id, its guard frame,
/// its typed out-edges: [`pd_input_digests`]), its raw direct facts, its
/// direct coverage input, whether it is an unresolved object-run source, its
/// scope mode, and per out-edge the **transfer digest** — what the guard
/// step reads on the callee across that edge: the callee's parameters
/// (name, index, type, by-ref; read by the publisher ↔ subscriber mapping
/// on an `event-dispatch` edge) and the callee's guard frame. The caller's
/// site requirements and argument bindings are in its own rows and frame.
/// A validity rule, never subject to cut-off. Hashed in parallel.
#[allow(clippy::too_many_arguments)]
fn member_digests(
    g: &TypedEdgeGraph,
    direct_raw: &CodeDirect<'_>,
    cov: &RoutineDirectCoverage,
    frames: &HashMap<String, super::param_guard::FrameGuards>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    pd_digests: &HashMap<String, Digest32>,
    routine_ids: &BTreeSet<String>,
    scope: &ConeScope,
) -> HashMap<String, Digest32> {
    use rayon::prelude::*;
    let _s = crate::engine::perf_trace::span("cone", "cone.member_digests");
    let frame_digest = |id: &str| {
        frames.get(id).map(|f| {
            let sites: BTreeMap<&String, &Vec<super::param_guard::Req>> =
                f.by_site.iter().collect();
            Hasher::new().debug(&(&f.usable, sites)).finish()
        })
    };
    let ids: BTreeSet<&str> = g.nodes.iter().map(String::as_str).collect();
    ids.into_par_iter()
        .map(|id| {
            let mut h = Hasher::new();
            match pd_digests.get(id) {
                Some(d) => h.bytes(d),
                None => h.bytes(&[]),
            };
            h.debug(&direct_raw.get(id));
            match cov.get(id) {
                Some(c) => {
                    h.u64(1).str(&c.direct_status).debug(&c.reasons);
                }
                None => {
                    h.u64(0);
                }
            }
            let mode = scope.member(id);
            h.u64(u64::from(g.unresolved_sources.contains(id)))
                .u64(u64::from(routine_ids.contains(id)))
                .u64(u64::from(mode.wants_derived()))
                .u64(u64::from(mode.wants_raw()));
            for e in g.outgoing.get(id).map_or(&[][..], Vec::as_slice) {
                h.str(&e.sort_key);
                let callee = routines_by_id.get(e.to.as_str()).copied();
                h.u64(u64::from(callee.is_some()));
                // Both bind by the subscriber's parameters
                // (`table_event_param_temp_state` reads which are records).
                if crate::engine::l4::combined_graph::is_subscriber_edge(&e.kind)
                    && let Some(c) = callee
                {
                    h.debug(&c.parameters);
                }
                h.debug(&frame_digest(&e.to));
            }
            (id.to_string(), h.finish())
        })
        .collect()
}

/// The input digest of SCC `members` (in walk order): its shape, its
/// members' digests, and each successor's key and product fingerprint
/// (sorted by key: the walk's successor order is storage).
fn scc_input_digest(
    members: &[String],
    recursive: bool,
    root: bool,
    member_digest: &HashMap<String, Digest32>,
    succ: &mut [(Digest32, Digest32)],
) -> Digest32 {
    let mut h = Hasher::new();
    h.u64(u64::from(recursive)).u64(u64::from(root));
    for m in members {
        h.str(m);
        match member_digest.get(m) {
            Some(d) => h.bytes(d),
            None => h.bytes(&[]),
        };
    }
    succ.sort_unstable();
    for (k, f) in succ.iter() {
        h.bytes(k).bytes(f);
    }
    h.finish()
}

/// Product fingerprints, with a per-walk memo of each representative's full
/// content hash (by `Arc` address; the memo holds the `Arc`, so an address
/// cannot be reused while it lives).
#[derive(Default)]
struct Fingerprints {
    reps: HashMap<*const CapabilityFact, (Arc<CapabilityFact>, Digest32)>,
}

impl Fingerprints {
    /// The product fingerprint (design §6.10): every fact-cone entry's
    /// representative (its full content hash, which `rep_key` is a function
    /// of), `dist` and guard, in key order; then the coverage cone. The
    /// entry's key is not hashed: it is a function of the representative
    /// (`inherited_fact_key`) and the guard (`guarded_key`).
    fn of(&mut self, fact: &FrozenCone, cov: &CoverageCone) -> Digest32 {
        let mut h = Hasher::new();
        h.u64(fact.len() as u64);
        for e in fact.values() {
            let rep = &self
                .reps
                .entry(Arc::as_ptr(&e.rep))
                .or_insert_with(|| (Arc::clone(&e.rep), rep_digest(&e.rep)))
                .1;
            h.bytes(rep).u64(e.dist as u64);
            match &e.guard {
                Some(g) => {
                    h.u64(g.reqs.len() as u64);
                    for (i, v) in &g.reqs {
                        h.u64(u64::from(*i)).u64(u64::from(*v));
                    }
                }
                None => {
                    h.u64(u64::MAX);
                }
            }
        }
        h.u64(u64::from(cov.complete))
            .debug(&cov.reasons)
            .debug(&cov.unknown_targets);
        h.finish()
    }
}

/// A walk that keeps a cone store (a resident fold): every routine's member
/// digest and the previous fold, if any.
struct KeepCones<'a> {
    member_digest: HashMap<String, Digest32>,
    seed: Option<ConeSeed<'a>>,
}

/// What [`compose_inherited_cones`] returns.
struct ComposedCones {
    coverage: HashMap<String, CoverageRecord>,
    raw: InheritedFacts,
    derived: ConeDerivedStore,
    arena: super::pd_solve::ConeArena,
    stats: ComposeStats,
    pd_report: super::pd_solve::PdSolveReport,
    /// The cone store, when the walk was asked to keep one (its emission
    /// source still empty: the caller adds the graph and frames it owns).
    store: Option<ConeStore>,
    cone_report: ConeReport,
    /// With a store: each SCC's successors, each SCC's kept fact cone, and
    /// the members re-folded against the seed (plan 2026-11-03 L6).
    emit_parts: Option<EmitParts>,
}

/// What [`compose_inherited_cones`] hands over for an [`EmitSource`].
struct EmitParts {
    succ: Vec<BTreeSet<usize>>,
    cones: Vec<Option<Arc<FrozenCone>>>,
    changed: Option<HashSet<String>>,
}

/// Compute capabilityFactsInherited + coverage for EVERY routine via a single
/// fused bottom-up SCC-cone pass. Mirrors `composeInheritedCones`. The engine
/// never throws: on internal inconsistency it still returns whatever it built.
///
/// ⟨C1⟩ `direct_raw` is the RAW, un-deduped per-routine direct-fact map (the
/// same Vec `FullRoutineSummary.capability_facts_direct` holds). It is the SELF
/// half of the derived fold: the reachable sequence scans every direct fact, so
/// the fold must too — unlike the inherited half, which folds key-deduped
/// representatives. `scope` decides which outputs are produced, per member
/// (#160 step 6 D1): every emitted member gets its coverage record; its derived
/// row when `scope.derived`; its raw Vec only when `scope.raw` contains it.
///
/// Returns coverage and raw APART (one raw entry per member whose raw half
/// ran), the derived store, the producer arena and the stats.
#[allow(clippy::too_many_arguments)]
fn compose_inherited_cones(
    g: &TypedEdgeGraph,
    scc: &SccResult,
    direct: &RoutineDirectFacts,
    direct_raw: &CodeDirect<'_>,
    cov: &RoutineDirectCoverage,
    routine_ids: &BTreeSet<String>,
    routines_by_id: &HashMap<&str, &ModelRoutine>,
    frames: &HashMap<String, super::param_guard::FrameGuards>,
    scope: &ConeScope,
    pd_reuse: Option<&super::pd_solve::PdReuse<'_>>,
    keep: Option<KeepCones<'_>>,
    workers: usize,
) -> ComposedCones {
    let mut stats = ComposeStats::default();
    let mut cone_report = ConeReport {
        sccs: scc.sccs.len(),
        ..ConeReport::default()
    };
    // #160 §4.1.1: the per-call untimed remainder. Entry snapshot only under
    // the census (one OnceLock read otherwise); the function has one exit.
    let rest_entry = crate::engine::l5::detector_context::cones_census::enabled().then(|| {
        (
            std::time::Instant::now(),
            crate::engine::l5::detector_context::cones_census::component_snapshot(),
        )
    });
    let mut coverage_out: HashMap<String, CoverageRecord> = HashMap::new();
    // Cone-memory step 1: the raw half is interned as 8-byte refs into shared
    // rep / hop / subject tables; no inherited `CapabilityFact` is built.
    let mut raw_out = InheritedBuilder::new(scope.raw.by_way());
    // The previous fold, when this walk re-folds only what changed (§6.10).
    let seed: Option<&ConeSeed<'_>> = keep.as_ref().and_then(|k| k.seed.as_ref());
    let mut derived = match seed {
        Some(s) => ConeDerivedBuilder::continuing(s.derived),
        None => ConeDerivedBuilder::default(),
    };

    // #69 D1: the producers (raw direct facts, in node order) leave the shared
    // cone and are resolved per routine by the transitive producer solve.
    // A producer's identity is `(owner, operation_id)`: `g.nodes` repeats a
    // routine id once per declaration (two `#if` arms, one id), and each repeat
    // reads the same `direct_raw` entry, so a repeat must not make a second
    // producer (the solve keys states by producer, so its states would be
    // twins).
    let mut seen: std::collections::HashSet<(&str, &str)> = std::collections::HashSet::new();
    let producers: Vec<super::pd_solve::Producer> = g
        .nodes
        .iter()
        .flat_map(|id| {
            direct_raw
                .get(id)
                .into_iter()
                .flatten()
                .filter(|f| is_producer(f))
                .map(move |f| {
                    // An HTTP call has only its call site (ENG-1303).
                    let op = (f.witness_operation_id.as_deref())
                        .or(f.witness_callsite_id.as_deref())
                        .expect("a producer has a witness operation or call site");
                    (id.as_str(), op, f)
                })
        })
        .filter(|&(id, op, _)| seen.insert((id, op)))
        .map(|(id, op, f)| super::pd_solve::Producer {
            fact: Arc::new(f.clone()),
            owner: Arc::from(id),
            operation_id: op.to_string(),
        })
        .collect();
    #[cfg(test)]
    let producers = super::pd_solve::test_shuffle::apply(producers);
    let _t_pd = crate::engine::l5::detector_context::cones_census::start();
    // A span beside the census timer (context-server design r3 §6.10: the
    // whole re-solve's cost decides whether the per-producer rule ships).
    let pd_span = crate::engine::perf_trace::span("cone", "pd.solve");
    let (arena, resolved, pd_report, fresh) =
        super::pd_solve::solve_seeded_fresh(producers, g, routines_by_id, frames, pd_reuse);
    drop(pd_span);
    // Δ_pd_output (§6.10): the routines whose own producer-solve entries
    // may have changed. Their rows are re-folded even inside a reused SCC.
    // Without the previous arena every routine counts as changed.
    let pd_delta: Option<HashSet<Arc<str>>> = match (seed, pd_reuse) {
        (Some(_), Some(r)) => {
            let _s = crate::engine::perf_trace::span("cone", "pd.output_delta");
            Some(super::pd_solve::pd_output_delta(r.old, &arena, &fresh))
        }
        _ => None,
    };
    drop(fresh);
    cone_report.pd_delta = pd_delta.as_ref().map_or(0, HashSet::len);
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::PD_SOLVE_NANOS,
        _t_pd,
    );
    crate::engine::l5::detector_context::cones_census::add_gated(
        &crate::engine::l5::detector_context::cones_census::PD_SOLVE_CALLS,
        1,
    );
    let own_entries = |m: &str| resolved.get(m).map_or(&[][..], Vec::as_slice);

    // The SCC walk (fact and coverage cones, memo rows, derived rows, raw
    // emission) under one span, the rest of the fold under their own.
    let walk_span = crate::engine::perf_trace::span("cone", "cone.walk");
    let succ_sccs = build_succ_sccs(g, &scc.sccs, &scc.scc_id_by_routine);
    let mut remaining_uses: Vec<usize> = scc.sccs.iter().map(|_| 0usize).collect();
    for set in &succ_sccs {
        for y in set {
            remaining_uses[*y] += 1;
        }
    }

    let mut fact_cones: ConeMap = HashMap::new();
    let mut cov_cones: CovMap = HashMap::new();
    // #160 step 7b §4.4: a memo row lives exactly as long as its cone.
    let mut memo: ClosedRowMemo = HashMap::new();
    // §6.10: the cone store this walk keeps, and per SCC index its key and
    // product fingerprint (read by its predecessors' input digests).
    let mut store = ConeStore::default();
    let (mut scc_keys, mut scc_fps): (Vec<Digest32>, Vec<Digest32>) = if keep.is_some() {
        (vec![[0; 32]; scc.sccs.len()], vec![[0; 32]; scc.sccs.len()])
    } else {
        (Vec::new(), Vec::new())
    };
    let mut fingerprints = Fingerprints::default();
    // Plan 2026-11-03 L6: per SCC index, the fact cone the store keeps (for
    // the on-demand raw emission), and the members whose rows this walk
    // re-folded against the seed (`None`: no seed, every member).
    let mut kept_cones: Vec<Option<Arc<FrozenCone>>> = if keep.is_some() {
        vec![None; scc.sccs.len()]
    } else {
        Vec::new()
    };
    let mut changed: Option<HashSet<String>> = seed.map(|_| HashSet::new());

    // TLS-29 census: each SCC's time and kept fact-cone size.
    let census_on = crate::engine::l5::detector_context::cones_census::enabled();
    let mut scc_nanos: Vec<u64> = vec![0; if census_on { scc.sccs.len() } else { 0 }];
    let mut cone_len: Vec<u64> = scc_nanos.clone();
    // TLS-29: a walk with no cone store (not a resident fold) and no raw
    // member runs in parallel (`par`); the serial loop below then visits no
    // SCC. Its leak check and tail hold for both.
    let parallel = keep.is_none() && scope.raw.names_none();
    let sched = parallel.then(|| par::sched_for(workers)).flatten();
    if let Some(sched) = sched {
        let walked = par::walk(
            &par::Inputs {
                g,
                scc,
                succ: &succ_sccs,
                direct,
                direct_raw,
                cov,
                routine_ids,
                routines_by_id,
                frames,
                scope,
                resolved: &resolved,
            },
            sched,
        );
        coverage_out = walked.coverage;
        derived = walked.derived;
        stats.absorb(&walked.stats);
        if census_on {
            scc_nanos = walked.scc_nanos;
            cone_len = walked.cone_len;
        }
    }
    let serial_sccs = if sched.is_some() { 0 } else { scc.sccs.len() };
    let empty_succ: BTreeSet<usize> = BTreeSet::new();
    for i in 0..serial_sccs {
        let _t_scc = crate::engine::l5::detector_context::cones_census::start();
        let scc_entry = &scc.sccs[i];
        let succ_ids = succ_sccs.get(i).unwrap_or(&empty_succ);

        // ⟨C1 Task 4⟩ An SCC's cone has two readers. (1) Its PREDECESSORS:
        // `fact_cone_for_scc` reads `fact_cones[y]` only for `y ∈ succ_sccs[j]`,
        // and both per-routine walks (`inherited_facts_for_singleton` /
        // `inherited_facts_by_bfs`) read a cone only for a routine whose SCC
        // differs from the subject's (`build_succ_sccs` excludes self, and the
        // BFS treats a same-SCC hop as a sibling and expands it instead of
        // pulling a cone; a non-recursive singleton has no self-edge by
        // `tarjan_scc`'s `recursive` rule). Since #160 step 7b this includes,
        // in every mode that wants derived rows, the singleton's memo-row build
        // (`memo[y]` = F(closed entries of `fact_cones[y]`)), whose row is freed
        // together with the cone below. (2) Since step 7a, a non-root RECURSIVE
        // SCC's own members, which fold `fact_cones[i]` as their Cone-SCC set
        // during `i`'s member loop. Both readers are done before `i`'s cone is
        // freed: the free below runs after the member loop, and only once every
        // predecessor has run.
        //
        // `remaining_uses[i]` is the number of SCCs holding `i` as a successor,
        // decremented once per predecessor as that predecessor finishes. Tarjan
        // emits callees before callers, so none of `i`'s predecessors has run
        // yet when `i` is reached: `remaining_uses[i] == 0` here means `i` is a
        // call-graph ROOT (nothing calls it) and no predecessor will ever read
        // its cone from the cached `fact_cones` map, so caching it is pure
        // waste. (A recursive root's set is built locally instead, for its own
        // members, and dropped after them: #160 step 7a §4.2.) On the 8020
        // corpus caching was 17,864 root SCCs holding 2,224,901 fact entries (~1,599 MB) alive for the
        // whole walk, because the refcount-free below fires only for a
        // successor and a root is nobody's successor. (Even if the emission
        // order were ever NOT reverse-topological, a zero here would still mean
        // every predecessor has already run and already read whatever this map
        // held, so skipping stays sound.)
        let root_scc = remaining_uses[i] == 0;
        // §6.10: this SCC's record in the previous fold, reused when its
        // input digest is unchanged and the previous fold holds every row
        // its members need (a scope change is in the digest, so the check is
        // a guard, not a rule).
        let (key, input) = match &keep {
            Some(k) => {
                let mut succ: Vec<(Digest32, Digest32)> = succ_ids
                    .iter()
                    .map(|y| (scc_keys[*y], scc_fps[*y]))
                    .collect();
                (
                    scc_key(&scc_entry.members),
                    scc_input_digest(
                        &scc_entry.members,
                        scc_entry.recursive,
                        root_scc,
                        &k.member_digest,
                        &mut succ,
                    ),
                )
            }
            None => ([0; 32], [0; 32]),
        };
        let old_record = seed.and_then(|s| s.store.sccs.get(&key));
        // A seed keeps no raw entries (a resident fold emits none, plan
        // 2026-11-03 L6), so a member that wants raw facts is never copied.
        let reused: Option<&SccRecord> = old_record.filter(|r| {
            let s = seed.expect("a record comes from a seed");
            r.input == input
                && (root_scc || (r.fact.is_some() && r.cov.is_some()))
                && scc_entry.members.iter().all(|m| {
                    let mode = scope.member(m);
                    !routine_ids.contains(m)
                        || (s.coverage.contains_key(m.as_str())
                            && (!mode.wants_derived() || s.derived.has_row(m))
                            && !mode.wants_raw())
                })
        });
        // A member's rows are re-folded when its SCC is, or when its own
        // producer-solve entries changed (Δ_pd_output).
        let refold = |m: &str| reused.is_none() || pd_delta.as_ref().is_none_or(|d| d.contains(m));
        if let Some(old) = reused {
            if !root_scc {
                fact_cones.insert(i, Arc::clone(old.fact.as_ref().expect("checked above")));
                cov_cones.insert(i, Arc::clone(old.cov.as_ref().expect("checked above")));
            }
        } else if !root_scc {
            let _t_fc = crate::engine::l5::detector_context::cones_census::start();
            let anchor = match scc_entry.members.as_slice() {
                [m] if !scc_entry.recursive => Some(GuardAnchor {
                    direct_raw: direct_raw.get(m).map(|v| v.as_slice()).unwrap_or(&[]),
                    out_edges: g.outgoing.get(m).map(|v| v.as_slice()).unwrap_or(&[]),
                    scc_id_by_routine: &scc.scc_id_by_routine,
                    caller: routines_by_id.get(m.as_str()).copied(),
                    frame: frames.get(m),
                    routines_by_id,
                }),
                _ => None,
            };
            let fcone =
                fact_cone_for_scc(&scc_entry.members, succ_ids, &fact_cones, direct, anchor);
            crate::engine::l5::detector_context::cones_census::add_gated(
                &crate::engine::l5::detector_context::cones_census::FACTCONE_ENTRIES,
                fcone.len() as u64,
            );
            fact_cones.insert(i, Arc::new(fcone));
            crate::engine::l5::detector_context::cones_census::add_since(
                &crate::engine::l5::detector_context::cones_census::FACTCONE_NANOS,
                _t_fc,
            );
            crate::engine::l5::detector_context::cones_census::add(
                &crate::engine::l5::detector_context::cones_census::FACTCONE_CALLS,
                1,
            );
        }
        // The coverage cone is computed for every re-folded SCC — `ccone` is
        // what this SCC's own members' `CoverageRecord`s are built from below
        // — but a root's copy is never published for the same reason. A
        // reused SCC's members copy their records.
        let ccone: Option<Arc<CoverageCone>> = if reused.is_some() {
            None
        } else {
            let _t_cov = crate::engine::l5::detector_context::cones_census::start();
            let ccone = Arc::new(coverage_cone_for_scc(
                &scc_entry.members,
                succ_ids,
                &cov_cones,
                cov,
                &g.unresolved_sources,
            ));
            crate::engine::l5::detector_context::cones_census::add_since(
                &crate::engine::l5::detector_context::cones_census::COVERAGE_NANOS,
                _t_cov,
            );
            if !root_scc {
                cov_cones.insert(i, Arc::clone(&ccone));
            }
            Some(ccone)
        };
        // The record this fold keeps (§6.10), and the fingerprint its
        // predecessors' input digests read.
        if keep.is_some() {
            let fingerprint = match (reused, &ccone) {
                (Some(old), _) => old.fingerprint,
                (None, Some(cc)) if !root_scc => fingerprints.of(&fact_cones[&i], cc),
                _ => [0; 32],
            };
            if reused.is_none() {
                cone_report.refolded += 1;
                if !root_scc && old_record.is_some_and(|r| r.fingerprint == fingerprint) {
                    cone_report.cut_off += 1;
                }
            }
            scc_keys[i] = key;
            scc_fps[i] = fingerprint;
            kept_cones[i] = (!root_scc).then(|| Arc::clone(&fact_cones[&i]));
            store.sccs.insert(
                key,
                SccRecord {
                    input,
                    fingerprint,
                    fact: (!root_scc).then(|| Arc::clone(&fact_cones[&i])),
                    cov: (!root_scc).then(|| Arc::clone(&cov_cones[&i])),
                },
            );
        }

        crate::engine::l5::detector_context::cones_census::max(
            &crate::engine::l5::detector_context::cones_census::MAX_SCC_MEMBERS,
            scc_entry.members.len() as u64,
        );
        let recursive = scc_entry.recursive;
        // The shape counts; a singleton SCC pays no `routine_ids` lookup.
        let emitted = if recursive {
            let n = scc_entry.members.len() as u64;
            let emitted = scc_entry
                .members
                .iter()
                .filter(|m| routine_ids.contains(*m))
                .count() as u64;
            stats.recursive_sccs += 1;
            stats.recursive_members_all += n;
            stats.recursive_members_emitted += emitted;
            stats.recursive_roots += u64::from(root_scc);
            stats.self_loops += u64::from(n == 1);
            stats.max_recursive_members = stats.max_recursive_members.max(n);
            stats.size_hist[match n {
                1 => 0,
                2 => 1,
                3..=9 => 2,
                10..=99 => 3,
                _ => 4,
            }] += 1;
            stats.with_successor += u64::from(!succ_ids.is_empty());
            // A scan of every successor cone: only where it is read (the census,
            // and T7'/T8' in tests), not on every production compose.
            if cfg!(test) || crate::engine::l5::detector_context::cones_census::enabled() {
                stats.with_guarded_successor += u64::from(succ_ids.iter().any(|y| {
                    fact_cones
                        .get(y)
                        .is_some_and(|c| c.values().any(frame_bound))
                }));
            }
            emitted
        } else {
            0
        };
        // §4.2 step 1: ONE set per recursive SCC with an emitted member, read
        // by every member's derived fold. A non-root borrows its fact cone
        // (built above, freed after the member loop); a root, whose cone is
        // never built, gets the same build here, dropped after the loop.
        let use_set = recursive
            && emitted > 0
            && scope.derived
            && scc_entry
                .members
                .iter()
                .any(|m| routine_ids.contains(m) && refold(m));
        let _t_set = use_set
            .then(crate::engine::l5::detector_context::cones_census::start)
            .flatten();
        let root_set = (use_set && root_scc)
            .then(|| fact_cone_for_scc(&scc_entry.members, succ_ids, &fact_cones, direct, None));
        let scc_set: Option<&FrozenCone> = if !use_set {
            None
        } else if let Some(set) = &root_set {
            stats.scc_sets_built += 1;
            Some(set)
        } else {
            stats.scc_sets_borrowed += 1;
            Some(&fact_cones[&i])
        };
        crate::engine::l5::detector_context::cones_census::add_since(
            &crate::engine::l5::detector_context::cones_census::BFS_WALK_NANOS,
            _t_set,
        );
        // 7b §4.5: F(the SCC set), folded ONCE per SCC, after the set window
        // (timed as fold only); each member `fold_row`s it.
        let set_row = scc_set.map(|set| {
            let _t = crate::engine::l5::detector_context::cones_census::start();
            let row = derived.fold_set(set.values().map(|e| &*e.rep));
            stats.scc_set_folds += 1;
            crate::engine::l5::detector_context::cones_census::add_since(
                &crate::engine::l5::detector_context::cones_census::BFS_FOLD_NANOS,
                _t,
            );
            row
        });
        for m in &scc_entry.members {
            if !routine_ids.contains(m) {
                continue;
            }
            let mode = scope.member(m);
            // A member's coverage record: from this walk's coverage cone, or
            // the previous fold's when its SCC was reused (the record reads
            // only the member's direct coverage and its SCC's coverage cone,
            // both in the input digest).
            let record = |m: &str| match &ccone {
                Some(cc) => coverage_record(m, cov, cc),
                None => {
                    let s = seed.expect("a reused SCC has a seed");
                    // ENG-762: the code record, without the previous fold's overlay.
                    s.store
                        .coverage_code
                        .get(m)
                        .unwrap_or(&s.coverage[m])
                        .clone()
                }
            };
            if !refold(m) {
                // §6.10: nothing this member's rows read changed.
                let s = seed.expect("a reused SCC has a seed");
                coverage_out.insert(m.clone(), record(m));
                if mode.wants_derived() {
                    derived.copy_row(s.derived, m);
                }
                cone_report.copied_rows += 1;
                continue;
            }
            if let Some(c) = &mut changed {
                c.insert(m.clone());
            }
            if reused.is_some() {
                cone_report.pd_rows += 1;
            }
            if !mode.wants_derived() && !mode.wants_raw() {
                // Neither half: no walk, singleton or BFS (D1); coverage only.
                coverage_out.insert(m.clone(), record(m));
                continue;
            }
            if mode.wants_derived() {
                let _t_der0 = crate::engine::l5::detector_context::cones_census::start();
                derived.begin_routine();
                crate::engine::l5::detector_context::cones_census::add_since(
                    &crate::engine::l5::detector_context::cones_census::DERIVED_NANOS,
                    _t_der0,
                );
            }
            let _t_walk = crate::engine::l5::detector_context::cones_census::start();
            let own_ways = (mode.wants_raw() && scope.raw.by_way())
                .then(|| super::pd_solve::entries_by_way(&arena, own_entries(m)));
            let inherited = if recursive {
                stats.own_entries_recursive += own_entries(m).len() as u64;
                stats.members_with_own_entry += u64::from(!own_entries(m).is_empty());
                // The walk runs only for the raw half: never for a member the
                // scope's `raw` drops.
                let picks = if mode.wants_raw() {
                    stats.member_walks += 1;
                    let picks = inherited_facts_by_bfs(
                        m,
                        g,
                        direct,
                        &scc.scc_id_by_routine,
                        &fact_cones,
                        own_entries(m),
                    );
                    // One reading feeds the component and the `walk_total` report.
                    if let Some(t) = _t_walk {
                        let ns = t.elapsed().as_nanos() as u64;
                        crate::engine::l5::detector_context::cones_census::add(
                            &crate::engine::l5::detector_context::cones_census::BFS_WALK_NANOS,
                            ns,
                        );
                        crate::engine::l5::detector_context::cones_census::add(
                            &crate::engine::l5::detector_context::cones_census::WALK_TOTAL_NANOS,
                            ns,
                        );
                    }
                    crate::engine::l5::detector_context::cones_census::add_gated(
                        &crate::engine::l5::detector_context::cones_census::BFS_PICKS,
                        picks.len() as u64,
                    );
                    Some(picks)
                } else {
                    None
                };
                let _t_fold = crate::engine::l5::detector_context::cones_census::start();
                // §4.2 step 2: the SCC set's row, then the member's own entries.
                if let (Some(set), Some(row)) = (scc_set, &set_row) {
                    derived.fold_row(row);
                    for entry in own_entries(m) {
                        derived.fold_fact(&entry.rep);
                    }
                    stats.scc_set_entries_folded += set.len() as u64;
                }
                let out = match picks {
                    Some(picks) => {
                        if let Some(own_ways) = &own_ways {
                            let (ids, cones) = (&scc.scc_id_by_routine, &fact_cones);
                            let ways = ways_by_bfs(m, g, direct, ids, cones, own_ways, &picks);
                            raw_out.insert_ways(m, ways);
                        }
                        emit_picks(m, picks, mode, &mut raw_out)
                    }
                    None => Vec::new(),
                };
                crate::engine::l5::detector_context::cones_census::add_since(
                    &crate::engine::l5::detector_context::cones_census::BFS_FOLD_NANOS,
                    _t_fold,
                );
                out
            } else {
                inherited_facts_for_singleton(
                    m,
                    g,
                    &scc.scc_id_by_routine,
                    &fact_cones,
                    routines_by_id.get(m.as_str()).copied(),
                    frames.get(m),
                    routines_by_id,
                    own_entries(m),
                    own_ways.as_deref(),
                    mode,
                    &mut derived,
                    &mut memo,
                    &mut stats,
                    &mut raw_out,
                )
            };
            if recursive {
                crate::engine::l5::detector_context::cones_census::add(
                    &crate::engine::l5::detector_context::cones_census::BFS_CALLS,
                    1,
                );
            } else {
                crate::engine::l5::detector_context::cones_census::add_since(
                    &crate::engine::l5::detector_context::cones_census::SINGLETON_NANOS,
                    _t_walk,
                );
                crate::engine::l5::detector_context::cones_census::add(
                    &crate::engine::l5::detector_context::cones_census::SINGLETON_CALLS,
                    1,
                );
            }
            if mode.wants_derived() {
                // The SELF half — the routine's RAW direct facts, one fold each
                // (they are stored un-deduped and the reachable sequence scans
                // every one of them).
                let _t_der1 = crate::engine::l5::detector_context::cones_census::start();
                if let Some(own) = direct_raw.get(m) {
                    for f in own {
                        derived.fold_fact(f);
                    }
                }
                derived.finish_routine(m);
                crate::engine::l5::detector_context::cones_census::add_since(
                    &crate::engine::l5::detector_context::cones_census::DERIVED_NANOS,
                    _t_der1,
                );
            }
            #[cfg(test)]
            let inherited = raw_fold_hook::offer(m, inherited, raw_out.tables(), direct_raw.get(m));
            let _t_emit = crate::engine::l5::detector_context::cones_census::start();
            coverage_out.insert(m.clone(), record(m));
            // Every member in raw scope gets an entry, an empty one included:
            // "composed, nothing inherited" is not "never composed".
            if mode.wants_raw() {
                raw_out.insert(m.clone(), inherited);
            }
            crate::engine::l5::detector_context::cones_census::add_since(
                &crate::engine::l5::detector_context::cones_census::EMIT_NANOS,
                _t_emit,
            );
        }
        // 7b §4.5: the set row's destruction is recursive fold work, charged to
        // `BFS_FOLD_NANOS` (the B1 timer `bfs_fold`), not left untimed.
        if let Some(row) = set_row {
            let _t = crate::engine::l5::detector_context::cones_census::start();
            drop(row);
            crate::engine::l5::detector_context::cones_census::add_since(
                &crate::engine::l5::detector_context::cones_census::BFS_FOLD_NANOS,
                _t,
            );
        }

        // refcount-free downstream cones whose last predecessor (this SCC) is done.
        for y in succ_ids {
            if remaining_uses[*y] > 0 {
                remaining_uses[*y] -= 1;
            }
            if remaining_uses[*y] == 0 {
                fact_cones.remove(y);
                // 7b §4.4: a memo row's destruction is singleton work, charged
                // to `SINGLETON_NANOS` (the B1 timer `singleton`) and to its
                // `SGL_MEMO_NANOS` sub-timer, from one reading.
                let _t = crate::engine::l5::detector_context::cones_census::start();
                let dropped = memo.remove(y).is_some(); // the row drops at this `;`
                if dropped && let Some(t) = _t {
                    let ns = t.elapsed().as_nanos() as u64;
                    crate::engine::l5::detector_context::cones_census::add(
                        &crate::engine::l5::detector_context::cones_census::SINGLETON_NANOS,
                        ns,
                    );
                    crate::engine::l5::detector_context::cones_census::add(
                        &crate::engine::l5::detector_context::cones_census::SGL_MEMO_NANOS,
                        ns,
                    );
                }
                cov_cones.remove(y);
            }
        }
        if let Some(t) = _t_scc {
            scc_nanos[i] = t.elapsed().as_nanos() as u64;
            cone_len[i] = fact_cones.get(&i).map_or(0, |c| c.len() as u64);
        }
    }

    drop(walk_span);
    if census_on {
        crate::engine::l5::detector_context::cones_census::add_schedule(
            &succ_sccs, &scc_nanos, &cone_len,
        );
    }
    // ⟨C1 Task 4⟩ Both maps MUST be empty here. Every non-root SCC's cone is
    // refcount-freed by its last predecessor (each of its predecessors runs
    // exactly once and decrements exactly once, so the counter always reaches
    // 0), and a root's cone is never inserted at all (see `root_scc` above). A
    // non-empty map means a cone escaped both mechanisms — the 1,599 MB leak
    // this task closed, returning.
    debug_assert!(
        fact_cones.is_empty() && cov_cones.is_empty() && memo.is_empty(),
        "cone leak: {} fact cone(s) / {} coverage cone(s) / {} closed-set memo row(s) \
         survived the SCC walk",
        fact_cones.len(),
        cov_cones.len(),
        memo.len()
    );

    // ⟨C1 census⟩ `ALSEM_RETAINED_CENSUS=1` — report what's LEFT in `fact_cones`/
    // `cov_cones` at function exit. BEFORE Task 4 this measured the root-SCC
    // residual — an SCC with no caller (a true call-graph root: an entry point
    // / public API nothing else in the workspace calls) never had its refcount
    // driven to zero by the loop above, so its cone survived until these two
    // locals dropped at this function's return (17,864 SCCs / 1,598.87 MB on
    // the 8020 corpus). Task 4 stopped building a root's cone in the first
    // place, so this census now reports ZERO — kept as the cheap standing
    // check that it stays that way (the release-profile counterpart of the
    // `debug_assert!` above). It was never a peak sample either way: mid-walk,
    // before earlier SCCs were refcount-freed, the maps hold more.
    if cone_census::enabled() {
        let mut fc_entries: u64 = 0;
        let mut fc_bytes: u64 = 0;
        for cone in fact_cones.values() {
            for (key, entry) in cone.iter() {
                fc_entries += 1;
                fc_bytes += key.len() as u64
                    + std::mem::size_of::<ConeFactEntry>() as u64
                    + cone_census::capability_fact_heap_bytes(&entry.rep);
            }
        }
        let mut cc_reasons: u64 = 0;
        let mut cc_reasons_bytes: u64 = 0;
        let mut cc_unknown: u64 = 0;
        let mut cc_unknown_bytes: u64 = 0;
        for cone in cov_cones.values() {
            cc_reasons += cone.reasons.len() as u64;
            cc_reasons_bytes += cone.reasons.iter().map(|s| s.len() as u64).sum::<u64>();
            cc_unknown += cone.unknown_targets.len() as u64;
            cc_unknown_bytes += cone
                .unknown_targets
                .iter()
                .map(|s| s.len() as u64)
                .sum::<u64>();
        }
        eprintln!("[retained-census] --------------------------------------------------");
        eprintln!(
            "[retained-census] section: fact_cones/cov_cones residual at compose_inherited_cones \
             exit (root SCCs only, never refcount-freed — NOT a peak sample, NOT part of any \
             grand_total_bytes)"
        );
        eprintln!(
            "[retained-census]   fact_cones_residual_sccs={} fact_cones_residual_entries={fc_entries} fact_cones_residual_bytes={fc_bytes} ({:.2} MB)",
            fact_cones.len(),
            fc_bytes as f64 / 1_048_576.0
        );
        eprintln!(
            "[retained-census]   cov_cones_residual_sccs={} cov_cones_residual_reasons={cc_reasons} reasons_bytes={cc_reasons_bytes} cov_cones_residual_unknown_targets={cc_unknown} unknown_targets_bytes={cc_unknown_bytes} ({:.2} MB total)",
            cov_cones.len(),
            (cc_reasons_bytes + cc_unknown_bytes) as f64 / 1_048_576.0
        );
    }

    crate::engine::l5::detector_context::cones_census::add_compose_stats(&stats);
    // A parallel walk's component timers sum over its workers, so wall minus
    // components would go negative: not charged.
    if let Some((t0, before)) = rest_entry.filter(|_| sched.is_none()) {
        let after = crate::engine::l5::detector_context::cones_census::component_snapshot();
        let comp: i64 = after
            .iter()
            .zip(before.iter())
            .map(|(a, b)| *a as i64 - *b as i64)
            .sum();
        crate::engine::l5::detector_context::cones_census::COMPOSE_REST_NANOS.fetch_add(
            t0.elapsed().as_nanos() as i64 - comp,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    let s_finish = crate::engine::perf_trace::span("cone", "cone.finish");
    let raw = raw_out.finish();
    let derived = derived.finish();
    // The producer solve's per-routine entry lists, freed inside the span.
    drop(resolved);
    drop(s_finish);
    ComposedCones {
        coverage: coverage_out,
        raw,
        derived,
        arena,
        stats,
        pd_report,
        emit_parts: keep.is_some().then(|| EmitParts {
            succ: succ_sccs,
            cones: kept_cones,
            changed,
        }),
        store: keep.is_some().then_some(store),
        cone_report,
    }
}

/// Member `m`'s coverage record from its direct coverage and its SCC's cone.
fn coverage_record(m: &str, cov: &RoutineDirectCoverage, ccone: &CoverageCone) -> CoverageRecord {
    CoverageRecord {
        subject: m.to_string(),
        direct_status: crate::program::body::features::shared_coverage_text(
            cov.get(m).map_or("unknown", |c| c.direct_status.as_str()),
        ),
        inherited_status: crate::program::body::features::shared_coverage_text(if ccone.complete {
            "complete"
        } else {
            "partial"
        }),
        reasons: ccone.reasons.clone(),
        unknown_targets: ccone.unknown_targets.clone(),
    }
}

/// Cone-memory design T1's oracle: `retag` and `capability_via_for_edge_kind`
/// as they were before step 1, frozen. Test only. (The T3(b) emission oracle
/// `legacy_raw_oracle`, a frozen copy of the pre-step-1 selection run beside
/// the production emission, was deleted in step 3 once the CDO comparisons for
/// steps 1 and 2 were recorded, as the design's §8 plans.)
#[cfg(test)]
pub(crate) mod legacy_raw_oracle {
    pub(crate) mod frozen {
        use super::super::{CapabilityFact, TypedOutEdge};

        fn capability_via_for_edge_kind(kind: &str) -> &'static str {
            match kind {
                "direct-call" | "variable-typed-call" | "interface-dispatch" => "call",
                "object-run-resolved" | "object-run-unresolved" => "object-run",
                "event-dispatch" => "event-dispatch",
                "implicit-trigger" => "implicit-trigger",
                "dependency-export" => "dependency",
                _ => "call",
            }
        }

        pub(in super::super) fn retag(
            rep: &CapabilityFact,
            subject: &str,
            edge: &TypedOutEdge,
        ) -> CapabilityFact {
            CapabilityFact {
                subject: subject.to_string(),
                provenance: "inherited",
                via: capability_via_for_edge_kind(&edge.kind),
                witness_callsite_id: edge.callsite.clone(),
                witness_first_hop_operation_id: edge.operation_id.clone(),
                witness_first_hop_event_id: edge.event_id.clone(),
                ..rep.clone()
            }
        }
    }
}

// ===========================================================================
// CONE ENTRY — a public cone entry (it once served R3b's Salsa layer, deleted
// with salsa in #221). WRAPS the full cone (typed-edge graph build + Tarjan SCC +
// `compose_inherited_cones`) over the typed edges (`&[TypedEdge]`, the Cone
// payload; #160 step 4) + per-routine direct facts +
// direct coverage. Byte-identical to the cone path inside `project_r3a3` /
// `project_r3a5_cross_app` (it IS that path, factored out). No re-port.
// ===========================================================================

/// What one cone composition produced. Which halves are populated is decided by
/// the [`ConeScope`]: coverage always, raw for the subjects, derived when asked.
pub struct ConeOutcome {
    /// Per-routine coverage, for every routine of the universe (it is not the
    /// memory problem).
    pub coverage: HashMap<String, CoverageRecord>,
    /// Per-routine RAW inherited facts, one entry per member whose raw half
    /// ran (`scope.raw` contains it), APART from coverage (#160 step 6 D1).
    /// Compact (cone-memory step 1): 8-byte refs into shared tables.
    pub raw: InheritedFacts,
    /// The compact derived substrate. Empty unless `scope.derived`.
    pub derived: ConeDerivedStore,
    /// The transitive producer solve (#69 D1), in cone (internal) ids.
    pub pd_solution: super::pd_solve::ConeArena,
    /// The per-routine inputs the producer solve read
    /// ([`pd_input_digests`]); empty unless the composition was asked to
    /// retain them ([`PdRetain`]).
    pub pd_digests: HashMap<String, [u8; 32]>,
    /// What the producer solve reused.
    pub pd_report: super::pd_solve::PdSolveReport,
    /// The cone store, when the composition was asked to keep one
    /// ([`PdRetain::Yes`] with `cones`).
    pub cone_store: Option<ConeStore>,
    /// What the walk re-folded and copied.
    pub cone_report: ConeReport,
    /// This call's SCC-shape and recursive-branch counts (#160 step 7a), for
    /// tests; production reads them through the census.
    #[cfg(test)]
    pub(crate) stats: ComposeStats,
}

/// Compute every routine's `capabilityFactsInherited` + `coverage` over the given
/// typed edges (incl. any injected intra-app dep edges) + the per-routine direct
/// facts + direct coverage. `typed` is the Cone payload (`Transfer::Cone`,
/// [`crate::engine::l4::exec_relation::ExecRelation::cone`]): the cone reads
/// nothing else of the graph, so it cannot read the Primary payload. The `nodes` list is
/// the routine universe; `direct_in` maps routineId → its direct facts (ordered),
/// `coverage_in` maps routineId → `(direct_status, reasons)`. `platform`: the call sites the
/// resolver classified as platform methods, every caller's (ENG-137: the guard frames read a
/// target-less site as a platform method only there; the relation's
/// `UnknownFacts::platform`).
///
/// This is the EXACT cone substrate `project_r3a3` / `project_r3a5_cross_app`
/// build inline, factored out.
///
/// ⟨C1⟩ `scope` selects the output(s). `direct_in` doubles as the derived fold's
/// SELF half — it is the raw, un-deduped direct-fact Vec every caller also stores
/// on `FullRoutineSummary.capability_facts_direct` (verified at all three call
/// sites), which is exactly the self half of the reachable sequence.
///
/// ENG-762: with no configured sites; a production caller over a model calls
/// [`compose_cone_over_graph_retained`] with the model's, so only tests call this.
#[cfg(test)]
pub(crate) fn compose_cone_over_graph(
    typed: &[TypedEdge],
    platform: &PlatformSites,
    nodes: &[String],
    direct_in: &HashMap<String, Vec<CapabilityFact>>,
    coverage_in: &HashMap<String, (String, Vec<String>)>,
    routines: &[ModelRoutine],
    scope: ConeScope,
) -> ConeOutcome {
    compose_cone_over_graph_retained(
        typed,
        platform,
        // ENG-762: no configured direct facts; a `configured` edge in `typed` is still cut.
        &Default::default(),
        nodes,
        direct_in,
        coverage_in,
        routines,
        scope,
        PdRetain::No,
        1,
    )
}

/// Whether a composition keeps what the NEXT revision's producer solve
/// reuses (context-server design §6.10, stage 5), and the previous
/// revision's solve to reuse.
pub enum PdRetain<'a> {
    /// A one-shot composition: no digests (they cost a pass over every row).
    No,
    /// Compute [`ConeOutcome::pd_digests`]; reuse `seed`'s producers that
    /// Δ leaves untouched (`pd_solve::solve_seeded`). With `cones`, also
    /// keep a cone store ([`ConeOutcome::cone_store`]) and, when the seed
    /// carries the previous fold's, re-fold only the SCCs whose inputs
    /// changed (design §6.10).
    Yes {
        seed: Option<FoldSeed<'a>>,
        cones: bool,
    },
}

/// The previous resident fold's parts a composition reuses.
pub struct FoldSeed<'a> {
    pub arena: &'a super::pd_solve::ConeArena,
    pub pd_digests: &'a HashMap<String, [u8; 32]>,
    /// The previous fold's cone store and rows, when it kept one.
    pub cones: Option<ConeSeed<'a>>,
}

/// Each routine's producer-solve inputs, hashed (design §6.10 "Producers"):
/// every model row of the id (`Debug`, model order), its guard frame
/// (usable parameters and per-site requirements, sites sorted) and its typed
/// out-edges. The solve reads nothing else of a routine: `cross_edge` reads
/// the caller's row and frame and the callee's row, its expansion the
/// incoming edges (the callers' out-edges), a producer's seed its owner's
/// frame; the producer facts are compared whole. Ids of the graph's nodes
/// and of the rows; hashed in parallel.
pub(crate) fn pd_input_digests(
    g: &TypedEdgeGraph,
    routines: &[ModelRoutine],
    frames: &HashMap<String, super::param_guard::FrameGuards>,
) -> HashMap<String, [u8; 32]> {
    use rayon::prelude::*;
    let _s = crate::engine::perf_trace::span("cone", "pd.digests");
    let mut rows_of: BTreeMap<&str, Vec<&ModelRoutine>> = BTreeMap::new();
    for r in routines {
        rows_of.entry(r.id.as_str()).or_default().push(r);
    }
    for id in &g.nodes {
        rows_of.entry(id.as_str()).or_default();
    }
    let rows_of: Vec<(&str, Vec<&ModelRoutine>)> = rows_of.into_iter().collect();
    rows_of
        .into_par_iter()
        .map(|(id, rows)| {
            let frame = frames.get(id).map(|f| {
                let sites: BTreeMap<&String, &Vec<super::param_guard::Req>> =
                    f.by_site.iter().collect();
                (&f.usable, sites)
            });
            let digest = super::summary_runner::sha256_of_debug(&(rows, frame, g.outgoing.get(id)));
            (id.to_string(), digest)
        })
        .collect()
}

/// [`compose_cone_over_graph`], keeping (and reusing) the producer solve's
/// inputs as `pd` says. The outcome equals a plain composition's in every
/// other field. With `workers > 1`, a composition that keeps no cone store
/// and emits no raw facts walks its SCCs in parallel (TLS-29, `par`); its
/// outcome equals the serial walk's.
///
/// ENG-762: `configured` is the resolution's configured-dispatch sites
/// (`ResolvedCalls::configured`, both halves). The fold composes CODE facts over `G'`, the
/// typed-edge graph with the `configured` edges cut ([`build_cut_typed_edge_graph`]), with a
/// dispatcher's own facts at a configured site left out of its direct facts
/// ([`CodeDirect`]); `direct_in` itself is untouched. What the cut leaves out is the
/// conditional class, laid over the outcome by [`apply_configured_overlay`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn compose_cone_over_graph_retained(
    typed: &[TypedEdge],
    platform: &PlatformSites,
    configured: &crate::program::model::calls::ConfiguredSites,
    nodes: &[String],
    direct_in: &HashMap<String, Vec<CapabilityFact>>,
    coverage_in: &HashMap<String, (String, Vec<String>)>,
    routines: &[ModelRoutine],
    scope: ConeScope,
    pd: PdRetain<'_>,
    workers: usize,
) -> ConeOutcome {
    crate::engine::perf_trace::counter_delta("build.cone", 1);
    let _t_graph = crate::engine::l5::detector_context::cones_census::start();
    let s_graph = crate::engine::perf_trace::span("cone", "cone.graph");
    // ENG-762: the fold CUTS `configured` edges (code facts over G'), and splits a
    // dispatcher's own facts in its arms out of its direct facts (Opus P1-3).
    let (g, cut) = build_cut_typed_edge_graph(typed, nodes, &DeadSites::of(routines));
    let (mut code_direct, own_configured) = CodeDirect::split(direct_in, configured);
    // Engine limits B2: a collided id's row holds every arm's sites, for the
    // PD substitution's bindings and the guard carry.
    let unions = crate::program::model::projection::merged_site_rows(routines);
    let routines_by_id =
        crate::program::model::projection::by_id_with_site_unions(routines, &unions);
    // ENG-1303: the calls whose method a parameter chooses, resolved per caller as producers.
    let chosen = crate::engine::l5::literal_reach::method_choice::mark(
        &code_direct,
        &g,
        routines,
        &routines_by_id,
        platform,
    );
    code_direct.code.extend(chosen);
    let direct_in = &code_direct;
    let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
    for (from, list) in &g.outgoing {
        adjacency.insert(from.clone(), list.iter().map(|e| e.to.clone()).collect());
    }
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::WALK_GRAPH_NANOS,
        _t_graph,
    );
    drop(s_graph);
    let _t_scc = crate::engine::l5::detector_context::cones_census::start();
    let s_scc = crate::engine::perf_trace::span("cone", "cone.tarjan");
    crate::engine::perf_trace::counter_delta("build.graph_scc", 1);
    let scc = tarjan_scc(&SccInputGraph {
        nodes: &g.nodes,
        edges_by_from: &adjacency,
    });
    // ⟨C1 Task 4⟩ `adjacency` is a whole second copy of every edge target id
    // (`g.outgoing` still holds the originals) and is dead the moment Tarjan
    // returns. Rust would otherwise hold it for the entire cone walk below.
    drop(adjacency);

    // Per-routine dedup-keyed direct facts (canonical rep per key) + direct
    // coverage + the routine-id set — mirrors the assembly in project_r3a3.
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::WALK_SCC_NANOS,
        _t_scc,
    );
    drop(s_scc);
    let _t_dedup = crate::engine::l5::detector_context::cones_census::start();
    let s_dedup = crate::engine::perf_trace::span("cone", "cone.dedup");
    let mut direct: RoutineDirectFacts = HashMap::new();
    let mut cov: RoutineDirectCoverage = HashMap::new();
    let mut routine_ids: BTreeSet<String> = BTreeSet::new();
    for id in nodes {
        routine_ids.insert(id.clone());
        if let Some(facts) = direct_in.get(id) {
            let byk = dedup_direct(facts);
            if !byk.is_empty() {
                direct.insert(id.clone(), byk);
            }
        }
        if let Some((status, reasons)) = coverage_in.get(id) {
            cov.insert(
                id.clone(),
                DirectCoverage {
                    direct_status: status.clone(),
                    reasons: reasons.clone(),
                },
            );
        }
    }

    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::WALK_DEDUP_NANOS,
        _t_dedup,
    );
    drop(s_dedup);
    let _t_compose = crate::engine::l5::detector_context::cones_census::start();
    let s_frames = crate::engine::perf_trace::span("cone", "cone.frames");
    // ENG-762: over G', so a dispatcher's configured site has no callee here (its frame reads
    // it as `Unknown`: sound, less precise), and the producer solve links no producer across
    // the cut; both are code-only, as the fold.
    let frames = guard_frames(&g, routines.iter(), &routines_by_id, platform);
    drop(s_frames);
    let (pd_digests, seed, keep_cones) = match pd {
        PdRetain::No => (HashMap::new(), None, false),
        PdRetain::Yes { seed, cones } => (pd_input_digests(&g, routines, &frames), seed, cones),
    };
    let reuse = seed.as_ref().map(|s| super::pd_solve::PdReuse {
        old: s.arena,
        old_digests: s.pd_digests,
        new_digests: &pd_digests,
    });
    let keep = keep_cones.then(|| KeepCones {
        member_digest: member_digests(
            &g,
            direct_in,
            &cov,
            &frames,
            &routines_by_id,
            &pd_digests,
            &routine_ids,
            &scope,
        ),
        seed: seed.and_then(|s| s.cones),
    });
    let ComposedCones {
        mut coverage,
        raw,
        mut derived,
        arena: pd_solution,
        stats: _stats,
        pd_report,
        store: mut cone_store,
        cone_report,
        emit_parts,
    } = compose_inherited_cones(
        &g,
        &scc,
        &direct,
        direct_in,
        &cov,
        &routine_ids,
        &routines_by_id,
        &frames,
        &scope,
        reuse.as_ref(),
        keep,
        workers,
    );
    // ENG-480: the routines that may return with a table marked inconsistent, and every
    // routine whose cone (these edges) reaches one: no fact stands for a mark, so the fold
    // cannot carry it. A checked run is no path (Fable r1 P2-1): it runs its target in its
    // own transaction, which the run ends, so a mark set there does not reach the caller (the
    // pending readers skip it the same way, `pending_writes::is_checked_run`).
    // ENG-762: over G', so code-only on purpose: a mark left behind a configured dispatch is
    // not carried to the dispatcher's callers (no conditional twin of this bit).
    if !derived.is_empty() {
        let seeds: Vec<&str> = routines
            .iter()
            .filter(|r| crate::engine::l5::pending_writes::mark_open_at(r, None, true))
            .map(|r| r.id.as_str())
            .collect();
        let mut reach: std::collections::HashSet<&str> = seeds.iter().copied().collect();
        if !seeds.is_empty() {
            let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
            for (from, list) in &g.outgoing {
                let sites = routines_by_id.get(from.as_str()).map(|r| &r.call_sites);
                for e in list {
                    let run = e
                        .callsite
                        .as_deref()
                        .and_then(|s| sites.and_then(|cs| cs.iter().find(|c| c.id == s)))
                        .is_some_and(|cs| {
                            crate::engine::l5::pending_writes::is_checked_run(
                                cs,
                                routines_by_id.get(e.to.as_str()).copied(),
                            )
                        });
                    if !run {
                        callers
                            .entry(e.to.as_str())
                            .or_default()
                            .push(from.as_str());
                    }
                }
            }
            let mut q = seeds;
            while let Some(x) = q.pop() {
                for &c in callers.get(x).map_or(&[][..], Vec::as_slice) {
                    if reach.insert(c) {
                        q.push(c);
                    }
                }
            }
        }
        derived.set_reach_flag(super::cone_derived::MAY_PENDING_INCONSISTENT, &reach);
    }
    // ENG-762: the conditional class over the code outcome, recomputed whole on every fold
    // (a resident fold's copied rows and records carry the previous fold's).
    let coverage_code = apply_configured_overlay(
        &g,
        &cut,
        &own_configured,
        &routines_by_id,
        &frames,
        &mut coverage,
        (!derived.is_empty()).then_some(&mut derived),
    );
    // Plan 2026-11-03 L6: a kept store also keeps what a subject's raw
    // emission reads, the graph, its SCCs and the frames among them (their
    // last use was the walk).
    if let (Some(store), Some(parts)) = (&mut cone_store, emit_parts) {
        store.emit = Some(EmitSource {
            g,
            scc,
            succ: parts.succ,
            cones: parts.cones,
            frames,
            changed: parts.changed,
            code_direct: code_direct.code,
        });
    }
    // ENG-762: the next fold copies a reused member's record without the overlay.
    if let Some(store) = &mut cone_store {
        store.coverage_code = coverage_code;
    }
    if !raw.is_empty() {
        crate::engine::perf_trace::counter_delta("build.witness_pass", 1);
    }
    crate::engine::l5::detector_context::cones_census::add_since(
        &crate::engine::l5::detector_context::cones_census::WALK_COMPOSE_NANOS,
        _t_compose,
    );

    // ⟨C1 census⟩ `direct` — the SCC walk's per-routine DEDUP-KEYED direct-fact
    // map (`inherited_fact_key` -> canonical rep) — is alive for the whole
    // `compose_inherited_cones` call above (borrowed throughout), a SECOND copy
    // of the direct-facts population alongside the caller's own raw map (which
    // becomes `capability_facts_direct` in `summaries`). Task 4 drops it at
    // last use, immediately below, instead of at this function's return.
    if cone_census::enabled() {
        let mut inner_entries: u64 = 0;
        let mut struct_bytes: u64 = 0;
        let mut heap_bytes: u64 = 0;
        let mut outer_key_bytes: u64 = 0;
        for (outer_key, byk) in &direct {
            outer_key_bytes += outer_key.len() as u64;
            for (inner_key, fact) in byk {
                inner_entries += 1;
                struct_bytes += std::mem::size_of::<CapabilityFact>() as u64;
                heap_bytes +=
                    inner_key.len() as u64 + cone_census::capability_fact_heap_bytes(fact);
            }
        }
        let total = struct_bytes + heap_bytes + outer_key_bytes;
        eprintln!("[retained-census] --------------------------------------------------");
        eprintln!(
            "[retained-census] section: `direct` dedup-keyed facts map (compose_cone_over_graph's \
             own SCC-walk input — alive for the whole cone walk, a SECOND copy alongside the \
             final capability_facts_direct; NOT part of any grand_total_bytes)"
        );
        eprintln!(
            "[retained-census]   outer_entries={} inner_entries={inner_entries} outer_key_heap_bytes={outer_key_bytes} struct_bytes={struct_bytes} heap_bytes={heap_bytes}",
            direct.len()
        );
        eprintln!(
            "[retained-census]   direct_dedup_total_bytes={total} ({:.2} MB)  # BTreeMap node overhead NOT modeled (only key+value payload bytes) — a further under-count",
            total as f64 / 1_048_576.0
        );
    }

    // ⟨C1 Task 4⟩ Last use of all three walk inputs was the call above (the
    // census read `direct` one more time). `direct` measured 63.70 MB on the
    // 8020 corpus and `routine_ids` is a full extra copy of every routine id;
    // freeing them here — rather than at this function's closing brace — keeps
    // them out of the peak that the `ConeOutcome` rebuild below adds to.
    drop(direct);
    drop(cov);
    drop(routine_ids);

    ConeOutcome {
        coverage,
        raw,
        derived,
        pd_solution,
        pd_digests,
        pd_report,
        cone_store,
        cone_report,
        #[cfg(test)]
        stats: _stats,
    }
}

// ===========================================================================
// R3a-3 STABLE PROJECTION — mirrors scripts/r3a3-projection.ts `projectR3a3`.
// ===========================================================================

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub enum PValueSource {
    #[serde(rename = "literal")]
    Literal { value: String },
    #[serde(rename = "enum")]
    Enum {
        #[serde(rename = "enumName")]
        enum_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        member: Option<String>,
    },
    #[serde(rename = "constant-var")]
    ConstantVar {
        #[serde(rename = "varName")]
        var_name: String,
        initializer: Box<PValueSource>,
    },
    #[serde(rename = "parameter")]
    Parameter {
        index: u32,
        #[serde(rename = "varName")]
        var_name: String,
    },
    #[serde(rename = "table-field")]
    TableField {
        #[serde(rename = "tableId")]
        table_id: String,
        #[serde(rename = "fieldName")]
        field_name: String,
    },
    #[serde(rename = "expression")]
    Expression,
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PCapabilityFact {
    pub op: String,
    #[serde(rename = "resourceKind")]
    pub resource_kind: String,
    pub confidence: String,
    pub provenance: String,
    pub via: String,
    #[serde(rename = "resourceId", skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    #[serde(rename = "resourceArgSource", skip_serializing_if = "Option::is_none")]
    pub resource_arg_source: Option<PValueSource>,
    #[serde(rename = "witnessOperationId", skip_serializing_if = "Option::is_none")]
    pub witness_operation_id: Option<String>,
    #[serde(rename = "witnessCallsiteId", skip_serializing_if = "Option::is_none")]
    pub witness_callsite_id: Option<String>,
    /// Only on trigger-first inherited facts (#96 D5).
    #[serde(
        rename = "witnessFirstHopOperationId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub witness_first_hop_operation_id: Option<String>,
    /// Only on event-dispatch-first inherited facts (#98 D1), stable form.
    #[serde(
        rename = "witnessFirstHopEventId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub witness_first_hop_event_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Value>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PCoverageRecord {
    pub subject: String,
    #[serde(rename = "directStatus")]
    pub direct_status: String,
    #[serde(rename = "inheritedStatus")]
    pub inherited_status: String,
    pub reasons: Vec<String>,
    #[serde(rename = "unknownTargets")]
    pub unknown_targets: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PRoutineConeCoverage {
    #[serde(rename = "routineId")]
    pub routine_id: String,
    #[serde(rename = "capabilityFactsDirect")]
    pub capability_facts_direct: Vec<PCapabilityFact>,
    #[serde(rename = "capabilityFactsInherited")]
    pub capability_facts_inherited: Vec<PCapabilityFact>,
    pub coverage: PCoverageRecord,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct R3a3Projection {
    pub summaries: Vec<PRoutineConeCoverage>,
}

/// Internal RoutineId → StableRoutineId; pass through if unmapped.
pub(crate) fn stable_routine_id(internal: &str, map: &HashMap<String, String>) -> String {
    map.get(internal)
        .cloned()
        .unwrap_or_else(|| internal.to_string())
}

/// Rewrite `${routineId}/<suffix>` → stable form (the suffix is everything after
/// the SECOND `/`). Mirrors `stableSubId`.
fn stable_sub_id(internal_sub_id: &str, map: &HashMap<String, String>) -> String {
    let first = internal_sub_id.find('/');
    let second = first.and_then(|f| internal_sub_id[f + 1..].find('/').map(|s| f + 1 + s));
    match second {
        Some(sec) => {
            let routine_id = &internal_sub_id[..sec];
            let suffix = &internal_sub_id[sec..];
            match map.get(routine_id) {
                Some(stable) => format!("{stable}{suffix}"),
                None => internal_sub_id.to_string(),
            }
        }
        None => internal_sub_id.to_string(),
    }
}

/// Internal TableId (`appGuid/table/N`) → StableTableId (`appGuid:Table:N`).
fn stable_table_id(internal: &str) -> String {
    if internal == "unknown" {
        return "unknown".to_string();
    }
    let parts: Vec<&str> = internal.split('/').collect();
    if parts.len() == 3 && parts[1] == "table" {
        format!("{}:Table:{}", parts[0], parts[2])
    } else {
        internal.to_string()
    }
}

/// Project an internal EventId to StableEventId via the EventSymbol. Mirrors
/// `stableEventId` (dumb `/`→`:` fallback when the symbol is absent).
fn stable_event_id(internal: &str, event_by_id: &HashMap<String, &EventSymbol>) -> String {
    match event_by_id.get(internal) {
        Some(evt) => format!(
            "{}::{}::{}",
            to_stable_object_id(&evt.publisher_object_id),
            evt.event_name,
            evt.signature_hash
        ),
        None => internal.replace('/', ":"),
    }
}

/// Project a CapabilityFact.resourceId to stable form (by resourceKind). Mirrors
/// `stableResourceId`.
fn stable_resource_id(
    internal: &str,
    resource_kind: &str,
    event_by_id: &HashMap<String, &EventSymbol>,
) -> String {
    match resource_kind {
        "table" | "transaction" => {
            if internal.contains("/table/") {
                stable_table_id(internal)
            } else {
                internal.replace('/', ":")
            }
        }
        "event" => stable_event_id(internal, event_by_id),
        "codeunit" | "page" | "report" => to_stable_object_id(internal),
        _ => internal.replace('/', ":"),
    }
}

/// Project an internal ValueSource → stable form (table-field tableId → stable).
fn project_value_source(vs: &ValueSource) -> PValueSource {
    match vs {
        ValueSource::Literal { value } => PValueSource::Literal {
            value: value.clone(),
        },
        ValueSource::Enum { enum_name, member } => PValueSource::Enum {
            enum_name: enum_name.clone(),
            member: member.clone(),
        },
        ValueSource::ConstantVar {
            var_name,
            initializer,
        } => PValueSource::ConstantVar {
            var_name: var_name.clone(),
            initializer: Box::new(project_value_source(initializer)),
        },
        ValueSource::Parameter { index, var_name } => PValueSource::Parameter {
            index: *index,
            var_name: var_name.clone(),
        },
        ValueSource::TableField {
            table_id,
            field_name,
        } => PValueSource::TableField {
            table_id: if table_id == "unknown" {
                "unknown".to_string()
            } else {
                stable_table_id(table_id)
            },
            field_name: field_name.clone(),
        },
        ValueSource::Expression => PValueSource::Expression,
        ValueSource::Unknown => PValueSource::Unknown,
    }
}

pub(crate) fn project_capability_fact(
    f: &CapabilityFact,
    map: &HashMap<String, String>,
    event_by_id: &HashMap<String, &EventSymbol>,
) -> PCapabilityFact {
    PCapabilityFact {
        op: f.op.to_string(),
        resource_kind: f.resource_kind.to_string(),
        confidence: f.confidence.to_string(),
        provenance: f.provenance.to_string(),
        via: f.via.to_string(),
        resource_id: f
            .resource_id
            .as_ref()
            .map(|r| stable_resource_id(r, f.resource_kind, event_by_id)),
        resource_arg_source: f.resource_arg_source.as_ref().map(project_value_source),
        witness_operation_id: f
            .witness_operation_id
            .as_ref()
            .map(|w| stable_sub_id(w, map)),
        witness_callsite_id: f
            .witness_callsite_id
            .as_ref()
            .map(|w| stable_sub_id(w, map)),
        witness_first_hop_operation_id: f
            .witness_first_hop_operation_id
            .as_ref()
            .map(|w| stable_sub_id(w, map)),
        witness_first_hop_event_id: f
            .witness_first_hop_event_id
            .as_ref()
            .map(|e| stable_event_id(e, event_by_id)),
        extra: f.extra.as_ref().map(extra_to_json),
    }
}

/// Sort key for projected capability facts (al-sem `capabilityFactSortKey`).
pub(crate) fn capability_fact_sort_key(f: &PCapabilityFact) -> String {
    [
        f.op.clone(),
        f.resource_kind.clone(),
        f.resource_id.clone().unwrap_or_default(),
        f.confidence.clone(),
        f.via.clone(),
        f.witness_callsite_id.clone().unwrap_or_default(),
        f.witness_operation_id.clone().unwrap_or_default(),
    ]
    .join("|")
}

/// Per-routine coverage reasons from call-site uncertainty (#160 steps 3 and 5;
/// ENG-283): the kind of EVERY uncertainty edge, keyed by the edge's `from`.
/// The reason text is the kind text.
///
/// ENG-283: every kind the combined graph emits is a hole (none of them means
/// "resolved"), so there is no kind filter, and a kind added later is a hole by
/// default. Until ENG-283 this read
/// [`is_callsite_local_kind`](super::db_effect_solver::is_callsite_local_kind),
/// the solver's list of kinds it keeps on their own routine, so an
/// `unresolved-call` or a `dynamic-dispatch` that is no object run left the
/// cone `complete`: `diff` said `capability-lost` and the detectors' `presence()`
/// said `No` where `prove` said unknown. The solver keeps that list for its own
/// question; the cone (not the solver) carries a hole up to every caller.
///
/// Every coverage producer calls it once over its edges, with
/// `DeadSites::of(&ws.routines)`, and folds each row with
/// [`fold_uncertainty_reasons`]: the detector context and the cross-app base
/// over `ExecRelation::uncertainty_all` (both halves), the r3a3 projection and
/// the snapshot base over their own graph's edges.
///
/// An edge whose site is in `dead` ([`DeadSites`]) adds nothing (#288): that
/// site never runs, so it is no gap, as it is no fact in
/// [`direct_facts_for_routine`]. The site is [`site_of`] (as in the cone); an
/// edge with neither a call site nor an operation is kept.
///
/// A routine's own edges are its whole contribution: the cone roll-up
/// ([`coverage_cone_for_scc`]) carries each member's reasons to every caller,
/// so nothing is read from the L4 solve's shared uncertainty sets.
///
/// A `from` with no coverage row may get a key; readers look up row ids only.
/// The map borrows from `edges`.
pub(crate) fn coverage_hole_reasons<'e>(
    edges: impl IntoIterator<Item = &'e UncertaintyEdge>,
    dead: &DeadSites<'_>,
) -> HashMap<&'e str, BTreeSet<&'e str>> {
    let mut out: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for ue in edges {
        let kind = ue.uncertainty.kind.as_str();
        if !dead.contains(
            &ue.from,
            site_of(&ue.uncertainty.callsite_id, &ue.uncertainty.operation_id),
        ) {
            out.entry(ue.from.as_str()).or_default().insert(kind);
        }
    }
    out
}

/// The call and operation sites that never run (#288), for the coverage fold
/// and the cone's edges. A (routine id, site id) pair is dead when EVERY row of
/// that id that holds the site marks it `unreachable`. The mark is sound
/// (ENG-14/ENG-80: an untrusted row has no marks; only an `Error` proven to raise
/// on every run ends a path). Rows that lack the site do not vote: an edge for
/// the site came from a row that holds it. A site no row holds, and an edge with
/// no site, are never dead.
#[derive(Default)]
pub(crate) struct DeadSites<'a>(HashSet<(&'a str, &'a str)>);

impl<'a> DeadSites<'a> {
    pub(crate) fn of(routines: &'a [ModelRoutine]) -> Self {
        // Built once per producer and once in d35; the span shows its cost.
        let _span = crate::engine::perf_trace::span("cone", "dead_sites");
        // A row's call and operation sites with their control context. A call
        // site counts under its own id AND its operation id: the combined graph
        // keys a call's `dynamic-dispatch` uncertainty by the operation id
        // (ENG-283: that kind became a coverage hole, so a dead dynamic run
        // must be found by it).
        fn sites(r: &ModelRoutine) -> impl Iterator<Item = (&str, Option<&str>)> {
            let calls = r.call_sites.iter();
            let ops = r.operation_sites.iter();
            calls
                .flat_map(|cs| {
                    let cc = cs.control_context.as_deref();
                    [(cs.id.as_str(), cc), (cs.operation_id.as_str(), cc)]
                })
                .chain(ops.map(|op| (op.id.as_str(), op.control_context.as_deref())))
        }
        // The candidates: every site a row believes dead.
        let mut dead: HashSet<(&str, &str)> = routines
            .iter()
            .flat_map(|r| {
                sites(r)
                    .filter(|(_, cc)| r.site_is_dead_marked(*cc))
                    .map(|(site, _)| (r.id.as_str(), site))
            })
            .collect();
        // The veto: another row of a collided id that holds the site and does
        // not believe it dead.
        let ids: HashSet<&str> = dead.iter().map(|(id, _)| *id).collect();
        for r in routines.iter().filter(|r| ids.contains(r.id.as_str())) {
            for (site, cc) in sites(r) {
                if !r.site_is_dead_marked(cc) {
                    dead.remove(&(r.id.as_str(), site));
                }
            }
        }
        DeadSites(dead)
    }

    pub(crate) fn contains(&self, from: &str, site: Option<&str>) -> bool {
        // Covariance shortens the key lifetime to the arguments'.
        let set: &HashSet<(&str, &str)> = &self.0;
        site.is_some_and(|s| set.contains(&(from, s)))
    }
}

/// The site an edge or an uncertainty stands at: its call site, else its
/// operation (an implicit-trigger edge has no call site). The one key the
/// coverage fold, the cone and d35 look up in [`DeadSites`].
pub(crate) fn site_of<'e>(
    callsite_id: &'e Option<String>,
    operation_id: &'e Option<String>,
) -> Option<&'e str> {
    callsite_id.as_deref().or(operation_id.as_deref())
}

/// Fold a routine's call-site-local coverage reasons (`extra`, from
/// [`coverage_hole_reasons`], which has already left out dead sites)
/// into its direct coverage. A reason that
/// is new implies incomplete resolution, so `complete` drops to `partial` and
/// the reasons come back sorted; with nothing new, both come back unchanged.
pub(crate) fn fold_uncertainty_reasons(
    mut status: String,
    reasons: Vec<String>,
    extra: Option<&BTreeSet<&str>>,
) -> (String, Vec<String>) {
    let mut reason_set: BTreeSet<String> = reasons.iter().cloned().collect();
    let base_len = reason_set.len();
    for rr in extra.into_iter().flatten() {
        reason_set.insert((*rr).to_string());
    }
    if reason_set.len() > base_len {
        if status == "complete" {
            status = "partial".to_string();
        }
        (status, reason_set.into_iter().collect())
    } else {
        (status, reasons)
    }
}

// ===========================================================================
// R3a-5 — the FULL cross-app RoutineSummary projection (core + cone/coverage).
//
// Ports al-sem's `analyzeWorkspace` order over the cross-app corpus WITH the dep
// hooks (`scripts/r3a5-projection.ts` `projectR3a5FullSummary`):
//   indexWorkspace(+deps) → withDependencyArtifacts → resolveModel
//   → buildCombinedGraph → injectIntraAppCallEdges → computeSummaries → cone
//
// What's new vs R3a-3 (source-only):
//   - The MERGED model carries dep routines (EMPTY merged features, like al-sem's
//     `EMPTY_FEATURES`) plus their RETAINED summary (the dep's own `via:"direct"`
//     dbEffects) + RETAINED direct capability facts (the dep's own intrinsic
//     facts), recovered from each dep's embedded-source analysis (the R3a-4
//     producer path). Dep routines are LEAVES (the `_with_leaves` solver entry
//     point, today `compute_summaries_v2_bundle_with_leaves`).
//   - injectIntraAppCallEdges adds the dep intra-app `direct-call` edges to the
//     typed-edge graph so the cone propagates the dep's `capabilityFactsDirect`
//     through intra-dep chains AND to primary callers.
// ===========================================================================

/// One projected FULL RoutineSummary (R3a-2 core + R3a-3 cone/coverage + the
/// `isDepRoutine` flag). Field order + key names mirror al-sem
/// `PRoutineFullSummary` (`scripts/r3a5-projection.ts`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PRoutineFullSummary {
    #[serde(rename = "routineId")]
    pub routine_id: String,
    #[serde(rename = "isDepRoutine")]
    pub is_dep_routine: bool,
    #[serde(rename = "dbEffects")]
    pub db_effects: Vec<crate::engine::l4::summary::PDbEffect>,
    pub uncertainties: Vec<crate::engine::l4::summary::PUncertainty>,
    #[serde(rename = "parameterRoles")]
    pub parameter_roles: Vec<crate::engine::l4::summary::PRecordRoleSummary>,
    #[serde(rename = "inRecursiveCycle")]
    pub in_recursive_cycle: bool,
    #[serde(rename = "hasUnresolvedCalls")]
    pub has_unresolved_calls: bool,
    #[serde(rename = "capabilityFactsDirect")]
    pub capability_facts_direct: Vec<PCapabilityFact>,
    #[serde(rename = "capabilityFactsInherited")]
    pub capability_facts_inherited: Vec<PCapabilityFact>,
    pub coverage: PCoverageRecord,
}

/// The full R3a-5 cross-app projection — per-routine full summary + the
/// anti-degenerate matrix counts. Mirrors al-sem `R3a5FullSummaryProjection`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct R3a5FullSummaryProjection {
    #[serde(rename = "fixtureName")]
    pub fixture_name: String,
    pub summaries: Vec<PRoutineFullSummary>,
    #[serde(rename = "primaryRoutinesWithInheritedDepFacts")]
    pub primary_routines_with_inherited_dep_facts: usize,
    #[serde(rename = "primaryRoutinesWithDepDbEffects")]
    pub primary_routines_with_dep_db_effects: usize,
    #[serde(rename = "coveragesWithOpaqueAppsReason")]
    pub coverages_with_opaque_apps_reason: usize,
    #[serde(rename = "totalCrossAppInheritedFacts")]
    pub total_cross_app_inherited_facts: usize,
}

/// The FULLY-ASSEMBLED cross-app L4 BASE — every from-scratch intermediate the
/// R3a-5 projection consumes, before the core/cone + projection.
pub struct R3a5CrossAppBase {
    /// The program build's dependency coverage and ledger (`alsem analyze`'s
    /// preflight, engine-switch S8.3).
    pub coverage: crate::program::resolve::full::FreshCoverage,
    /// `internalsVisibleTo`, lower-case guids: exposing app -> friend apps (d13).
    pub friends: HashMap<String, BTreeSet<String>>,
    /// The cross-app model itself (engine-switch S7.6), with its calls cut to the
    /// relation's primary half (workspace callers only). The detectors get it as their
    /// `resolved`, and the context reads its root classifications and ordering
    /// facts from it. [`Self::ws_routines`] and [`Self::objects`] are views onto
    /// it.
    pub resolved: crate::program::model::workspace::Model,
    /// The ids of the routines whose role is `Dependency`
    /// (`Model::routine_role`, #220): the string-keyed projection of the role
    /// rule, built once here.
    pub dep_routine_ids: BTreeSet<String>,
    /// The view's ONE execution relation (#160 step 4): the Primary payload
    /// (workspace callers' calls plus every event dispatch) drives the solve
    /// and the detector traversals, the Cone payload (its typed edges, the
    /// dependency code's own calls included) drives the cone, and its SCC is
    /// the one every cross-app `build_l4` shares by pointer. Read through
    /// [`Self::rel`]; `None` once [`Self::release_past_prepare`] ran.
    rel: Option<std::sync::Arc<crate::engine::l4::exec_relation::ExecRelation>>,
    /// The calls dependency routines make, in emission order: the `rel`
    /// split's dependency half, read only by digest's tree (its call-site
    /// ledger, #160 step 6 D6). The view takes it in its first `prepare` and
    /// drops it there unless that prepare composes the tree (final panel
    /// F1-C2), so no other command holds it past its first fill. Behind an
    /// `Arc` (context-server design r3 §4.1): a resident revision lends it to
    /// every tree instead of giving it up; the one-shot view's taken handle
    /// is the only one, so it still frees the calls after its last tree.
    pub dependency_calls: Option<std::sync::Arc<Vec<crate::program::model::calls::CallEdge>>>,
    /// The solver field index: the leaf summaries' and every cross-app
    /// `build_l4` solve's (through [`Self::cross_app_inputs`]), built once.
    pub field_index: crate::engine::l4::summary_runner::FieldIndex,
    /// Fixed-leaf (dep) RETAINED summaries: every source-bearing dependency
    /// routine with no out-edge in the relation's Primary payload.
    pub leaf_summaries: HashMap<String, crate::engine::l4::summary::RoutineSummary>,
    /// Source-bearing dependency routines WITH an out-edge (an event publisher's
    /// subscriber dispatch, #70): solved for their db-effect rows, but their
    /// parameter roles stay the leaf's: the five path-sensitive fields
    /// (`requiresLoadedAtEntry`, `requiredLoadedFieldsAtEntry`,
    /// `mutatesBeforeLoad`, `dirtyAtExit`, `currentLoadedFieldsAtExit`) unknown,
    /// the body-local ones (`persistsCurrentRecord`, `writesFields`,
    /// `validatesParam`, …) from the publisher's own body, exactly as for every
    /// dependency leaf, plus the presence facts their dispatch composes (#107
    /// Design 6). The path facts do not follow the dispatch edges.
    pub fixed_roles: HashSet<String>,
    /// Per-routine direct capability facts (full, ordered).
    pub direct_full: HashMap<String, Vec<CapabilityFact>>,
    /// Per-routine direct coverage `(status, reasons)`.
    pub direct_coverage: HashMap<String, (String, Vec<String>)>,
    /// The DECLARED workspace dependencies `{appGuid, name, minVersion}` (app.json
    /// `dependencies[]`). The d17 MinVersion side. ADDITIVE — only the cross-app L5
    /// detector context reads it; NOT serialized into the r3a5 gate.
    pub declared_dependencies: Vec<crate::program::model::workspace::DeclaredDependencyDecl>,
    /// Every dependency app the build loaded (the model's), `.app` path order:
    /// the cross-app snapshot's `apps[]` dependency rows (#220).
    pub dependency_apps: Vec<crate::program::model::workspace::DependencyApp>,
    /// Resolved dep `.app` versions keyed by appGuid (`model.apps[].version`). The d17
    /// resolved-version side. ADDITIVE — same gate-additivity note as above.
    pub resolved_app_versions: HashMap<String, String>,
    /// Which dependency apps the build loaded, and how (`alsem graph`'s
    /// `meta.apps` rows); `alsem digest` / `alsem query` state it (#66).
    pub loaded_apps: Vec<serde_json::Value>,
}

impl R3a5CrossAppBase {
    /// The view's execution relation (see the field).
    pub fn rel(&self) -> &std::sync::Arc<crate::engine::l4::exec_relation::ExecRelation> {
        self.held_rel()
            .expect("the base's relation was released past its view's prepare")
    }

    /// The dependency calls while the base still holds them, else none.
    pub fn dependency_calls_or_empty(&self) -> &[crate::program::model::calls::CallEdge] {
        self.dependency_calls.as_deref().map_or(&[], Vec::as_slice)
    }

    /// The relation, `None` once released past the view's prepare (a census
    /// reads it either way, #277 final r1 FR-4).
    pub fn held_rel(
        &self,
    ) -> Option<&std::sync::Arc<crate::engine::l4::exec_relation::ExecRelation>> {
        self.rel.as_ref()
    }

    /// Drop everything only a view's `prepare` reads (#160 Task 27 I1, #277
    /// R6-1): the relation handle, the solver and cone inputs, the d13/d17
    /// rows. Kept: the model (`resolved`), `loaded_apps` (every command's
    /// `dependencies()` statement) and `coverage` (small). `View::release(
    /// Cell::Base)` calls it once the view's one prepare is done.
    pub(crate) fn release_past_prepare(&mut self) {
        self.rel = None;
        self.dependency_calls = None;
        self.friends = HashMap::new();
        self.dep_routine_ids = BTreeSet::new();
        self.field_index = Default::default();
        self.leaf_summaries = HashMap::new();
        self.fixed_roles = HashSet::new();
        self.direct_full = HashMap::new();
        self.direct_coverage = HashMap::new();
        self.declared_dependencies = Vec::new();
        self.dependency_apps = Vec::new();
        self.resolved_app_versions = HashMap::new();
    }

    /// Each loaded dependency app's name, by lowercase guid: the `<App>` of
    /// digest's rule-B groups (#160 step 6, spec §14.3.5 item 2).
    pub(crate) fn loaded_app_names(&self) -> HashMap<String, String> {
        self.dependency_apps
            .iter()
            .map(|a| (a.guid.to_ascii_lowercase(), a.name.clone()))
            .collect()
    }

    /// Every model routine: the workspace's, then each dependency's.
    pub fn ws_routines(&self) -> &Vec<ModelRoutine> {
        &self.resolved.workspace.routines
    }

    pub fn objects(&self) -> &Vec<crate::program::model::workspace::ModelObject> {
        &self.resolved.workspace.objects
    }

    /// What every cross-app detector context takes from this base; the ONE
    /// constructor, so its callers cannot drift.
    pub(crate) fn cross_app_inputs(
        &self,
    ) -> crate::engine::l5::detector_context::CrossAppInputs<'_> {
        crate::engine::l5::detector_context::CrossAppInputs {
            dep_routine_ids: &self.dep_routine_ids,
            leaf_summaries: &self.leaf_summaries,
            fixed_roles: &self.fixed_roles,
            declared_dependencies: &self.declared_dependencies,
            app_versions: &self.resolved_app_versions,
            friends: &self.friends,
            field_index: &self.field_index,
        }
    }
}

/// ENG-440: the dependency routines whose `has_unresolved_calls` the solver
/// would set if it saw the dependency code's own calls. The solve sees a
/// dependency leaf only through its leaf summary, so the callee-to-caller rule
/// (no kind filter) runs here over the Cone's edges out of dependency code. A
/// seed has its own dependency-half uncertainty edge, or calls a target with
/// no body (the solver's opaque callee) or outside the model; every
/// dependency caller of a flagged dependency routine is flagged.
fn dependency_unresolved<'a>(
    rel: &'a crate::engine::l4::exec_relation::ExecRelation,
    dep_routine_ids: &BTreeSet<String>,
    routines_by_id: &HashMap<String, &ModelRoutine>,
    own_uncertainty: &HashMap<&'a str, Vec<&'a UncertaintyEdge>>,
) -> HashSet<&'a str> {
    let mut flagged: HashSet<&str> = own_uncertainty.keys().copied().collect();
    let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in rel.cone() {
        let Some(to) = e.to.as_deref() else { continue };
        if !dep_routine_ids.contains(&e.from) {
            continue;
        }
        if !routines_by_id.get(to).is_some_and(|r| r.body_available) {
            flagged.insert(e.from.as_str());
        } else if dep_routine_ids.contains(to) {
            callers.entry(to).or_default().push(e.from.as_str());
        }
    }
    let mut queue: Vec<&str> = flagged.iter().copied().collect();
    while let Some(n) = queue.pop() {
        for &c in callers.get(n).into_iter().flatten() {
            if flagged.insert(c) {
                queue.push(c);
            }
        }
    }
    flagged
}

/// The cross-app L4 BASE (engine-switch S7.4): every intermediate the R3a-5
/// projection and the cross-app detectors read, from ONE program-backed model
/// (`assemble_and_resolve_cross_app_program`): the workspace and every dependency,
/// each body's calls and the event graph from the program engine. Returns `Err`
/// for a fail-closed workspace, naming why (#160 §4.4.5).
///
/// Before S7.4 there were two bases, both L3: a symbol-only one (r3a5) whose
/// source-bearing dependency routines were empty rows with `body_available`
/// flipped on, and a source-parsing one (r4); each also re-parsed every `.app`
/// twice more (`build_dep_artifact_l4`, `recover_dep_retained`) for facts the model
/// now carries itself. Kept contracts:
/// - a source-bearing dependency routine with no out-edge in the combined graph
///   is a FIXED solver leaf holding its own direct dbEffects
///   (`base_intraprocedural_summary`), so a workspace caller does not inherit
///   what the dependency routine's own callees write (those calls are cut from
///   the combined graph). The only out-edges a dependency routine keeps are an
///   event publisher's subscriber dispatches (#70): such a publisher is solved,
///   so the store follows its dispatch as the cone does, but it keeps the leaf's
///   parameter roles (`fixed_roles`: the five path-sensitive fields unknown, the
///   body-local fields from its own body, as for every dependency leaf), plus
///   the presence facts its dispatch composes (#107 Design 6; path facts stay
///   unknown);
/// - a symbol-only dependency routine is no leaf: its summary is the `opaque-body`
///   self-uncertainty;
/// - every routine's direct capability facts and coverage come from
///   `direct_facts_for_routine` (a bodyless routine: `opaque-dependency`).
///
/// - the relation's Primary payload (solver, SCC, detector traversals) takes the
///   calls of WORKSPACE callers only; a dependency's own calls reach the CONE alone, as
///   typed edges built by the same rules as the workspace's (engine-switch S8.6):
///   object runs and calls from one dependency into another included. S7 fed the
///   cone only the R3a-4 artifact's admitted own-app edges, because the whole
///   dependency world took CDO's r3a5 projection from 329 MB to 9.8 GB; since
///   S8.2 the model holds only the DEMANDED dependency code, and S8.6 measured
///   +1 s and no memory on CDO/DO.
pub(crate) fn build_cross_app_base(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
) -> Result<R3a5CrossAppBase, crate::program::model::program_calls::CrossAppFailure> {
    build_cross_app_base_with(inputs, false)
}

/// [`build_cross_app_base`] with `--no-roots-config` (#160 step 9 D1): the
/// overlay is skipped when `no_roots_config`. Both build what a default `analyze`
/// builds ([`crate::engine::l5::registry::default_assembly_needs`]); a view that needs more goes through
/// [`build_cross_app_base_from`] with its own needs.
pub(crate) fn build_cross_app_base_with(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    no_roots_config: bool,
) -> Result<R3a5CrossAppBase, crate::program::model::program_calls::CrossAppFailure> {
    build_cross_app_base_from(
        crate::program::resolved::ResolvedProgram::build(
            inputs,
            crate::program::resolved::ProgramScope::CrossApp,
        ),
        inputs,
        no_roots_config,
        crate::engine::l5::registry::default_assembly_needs(),
    )
}

/// [`build_cross_app_base_with`] over a program built (or failed) already:
/// the batch view builder lends it to `alsem graph` first (#277 D9).
pub(crate) fn build_cross_app_base_from(
    program: Result<
        crate::program::resolved::ResolvedProgram,
        crate::program::resolve::full::ProgramBuildError,
    >,
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    no_roots_config: bool,
    needs: crate::program::model::workspace::AssemblyNeeds,
) -> Result<R3a5CrossAppBase, crate::program::model::program_calls::CrossAppFailure> {
    cross_app_base_of(
        crate::program::model::program_calls::cross_app_program_from(
            program,
            inputs,
            no_roots_config,
            needs,
        )?,
    )
}

/// The base over a cross-app model built already: the cold path's
/// ([`build_cross_app_base_from`]) or a workspace session's refresh (the
/// resident revision, context-server design §6), the same steps after it.
pub(crate) fn cross_app_base_of(
    mut x: crate::program::model::program_calls::CrossAppProgram,
) -> Result<R3a5CrossAppBase, crate::program::model::program_calls::CrossAppFailure> {
    use crate::engine::l4::summary_runner::base_intraprocedural_summary;
    if x.resolved.primary_app.is_none() {
        return Err(
            crate::program::model::program_calls::CrossAppFailure::NoPrimaryApp {
                fresh: Box::new(x.coverage),
            },
        );
    }
    let ws: &ModelEntities = &x.resolved.workspace;
    let dep_routine_ids: BTreeSet<String> = ws
        .routines
        .iter()
        .filter(|r| x.resolved.routine_role(r) == Role::Dependency)
        .map(|r| r.id.clone())
        .collect();

    // The one call split (#160 step 4), in emission order: the workspace
    // callers' calls (the Primary payload, and the cut model's calls) and the
    // dependency code's own calls, cone-only (see the doc above): every
    // resolved call a dependency routine makes, typed by the same rules as the
    // workspace's (object runs, resolved methods, interface `Maybe`, calls into
    // another dependency). Event dispatch is in the Primary payload.
    //
    // The split MOVES the model's calls out (a clone only if another owner
    // shares them), so no `CallEdge` exists twice; `partition` keeps each
    // half in emission order.
    // ENG-835: the cut store says so (`Coverage::Cut`), so a query for a dependency
    // caller answers `NotKept`, never "no edges". ENG-137: the platform sites stay whole
    // (both halves) across the split; so do the configured sites (ENG-762).
    let primary_guid = x
        .resolved
        .primary_app
        .as_ref()
        .map(|p| p.app_guid.clone())
        .expect("checked above");
    let placeholder = std::sync::Arc::new(crate::program::model::calls::ResolvedCalls::new(
        Vec::new(),
        crate::program::model::calls::Coverage::Complete,
    ));
    let (calls, dependency_calls) =
        std::sync::Arc::try_unwrap(std::mem::replace(&mut x.resolved.calls, placeholder))
            .unwrap_or_else(|shared| (*shared).clone())
            .cut(&primary_guid, &x.resolved.workspace.routines);
    let ws: &ModelEntities = &x.resolved.workspace;
    // ENG-835: the split and `keeps` are one rule, and it is the model's role rule.
    debug_assert!(
        calls.kept_edges().iter().all(|e| {
            let r = &ws.routines[e.from_ix.get()];
            calls.keeps(r) && x.resolved.routine_role(r) == Role::Primary
        }),
        "a kept edge's caller is a kept, primary row"
    );
    debug_assert!(
        dependency_calls.iter().all(|e| {
            let r = &ws.routines[e.from_ix.get()];
            !calls.keeps(r) && x.resolved.routine_role(r) == Role::Dependency
        }),
        "a dependency edge's caller is a dependency row the store does not keep"
    );
    let rel = crate::engine::l4::exec_relation::ExecRelation::new(
        ws,
        Some(primary_guid.as_str()),
        calls.kept_edges(),
        &dependency_calls,
        &x.resolved.events.graph,
        std::sync::Arc::clone(&calls.platform_sites),
        &calls.configured,
    );

    let _s_index = crate::engine::perf_trace::span("crossapp", "crossapp.field_index");
    // The solve's index (summaries-census counted here, not in `build_l4`).
    let field_index = crate::engine::l4::analysis::solver_field_index(ws);
    drop(_s_index);

    let _s_facts = crate::engine::perf_trace::span("crossapp", "crossapp.base_facts");
    let event_graph = &x.resolved.events.graph;
    let mut publisher_events_by_routine: HashMap<String, Vec<&EventSymbol>> = HashMap::new();
    for evt in &event_graph.events {
        if let Some(pr) = &evt.publisher_routine_id {
            publisher_events_by_routine
                .entry(pr.clone())
                .or_default()
                .push(evt);
        }
    }
    // #160 step 11b §4.6: R2b, per row, then the projection: the routine row is
    // class P (LAST); a collided id's leaf summary, direct facts and coverage
    // are the full-value union (coverage: the least complete).
    let rows = crate::program::model::projection::RowsOfId::build(&ws.routines);
    let routines_by_id: HashMap<String, &ModelRoutine> =
        crate::program::model::projection::last_per_id(
            &rows,
            ws.routines.iter().map(Some).collect(),
        );
    let mut leaf_per_row = Vec::with_capacity(ws.routines.len());
    let mut fixed_roles: HashSet<String> = HashSet::new();
    let mut facts_per_row = Vec::with_capacity(ws.routines.len());
    let mut coverage_per_row = Vec::with_capacity(ws.routines.len());
    let empty_pub: Vec<&EventSymbol> = Vec::new();
    // #160 step 5: the one coverage fold, both uncertainty halves.
    let uncertainty_reasons =
        coverage_hole_reasons(rel.uncertainty_all(), &DeadSites::of(&ws.routines));
    let mut dep_uncertainty_by_from: HashMap<&str, Vec<&UncertaintyEdge>> = HashMap::new();
    for e in rel.dependency_uncertainty() {
        dep_uncertainty_by_from
            .entry(e.from.as_str())
            .or_default()
            .push(e);
    }
    let dep_unresolved = dependency_unresolved(
        &rel,
        &dep_routine_ids,
        &routines_by_id,
        &dep_uncertainty_by_from,
    );
    for r in &ws.routines {
        let mut leaf = None;
        if dep_routine_ids.contains(&r.id) && r.body_available {
            let has_out_edge = rel
                .primary()
                .edges_by_from
                .get(&r.id)
                .is_some_and(|e| !e.is_empty());
            if has_out_edge {
                fixed_roles.insert(r.id.clone());
            } else {
                let mut s = base_intraprocedural_summary(r, &routines_by_id, &field_index);
                // ENG-440: the solve sees a leaf only through this summary, so it
                // carries the leaf's own dependency-half uncertainty edges the way
                // the solver folds a Primary routine's own edges (kept here;
                // callers get the flag, never a callsite-local kind), and the flag
                // of the dependency code it calls.
                if dep_unresolved.contains(r.id.as_str()) {
                    s.has_unresolved_calls = true;
                }
                if let Some(own) = dep_uncertainty_by_from.get(r.id.as_str()) {
                    s.uncertainties = crate::engine::l4::summary::dedupe_uncertainties(
                        s.uncertainties
                            .into_iter()
                            .chain(own.iter().map(|e| (&e.uncertainty).into()))
                            .collect(),
                    );
                }
                leaf = Some(s);
            }
        }
        leaf_per_row.push(leaf);
        let pubs = publisher_events_by_routine.get(&r.id).unwrap_or(&empty_pub);
        let (facts, status, reasons) = direct_facts_for_routine(r, pubs);
        let coverage =
            fold_uncertainty_reasons(status, reasons, uncertainty_reasons.get(r.id.as_str()));
        coverage_per_row.push(Some(coverage));
        facts_per_row.push(Some(facts));
    }
    let leaf_summaries: HashMap<String, crate::engine::l4::summary::RoutineSummary> =
        crate::program::model::projection::merge_per_id(
            &rows,
            leaf_per_row,
            super::summary_runner::union_summaries,
        );
    let direct_coverage = crate::program::model::projection::merge_per_id(
        &rows,
        coverage_per_row,
        crate::program::model::projection::least_complete,
    );
    let direct_full = crate::program::model::projection::merge_per_id(&rows, facts_per_row, |v| {
        crate::program::model::projection::union_by_value(v, |_| ())
    });
    drop(rows);

    let declared_dependencies = std::mem::take(&mut x.declared_dependencies);
    let dependency_apps = std::mem::take(&mut x.dependency_apps);
    let resolved_app_versions = dependency_apps
        .iter()
        .map(|a| (a.guid.clone(), a.version.clone()))
        .collect();
    let loaded_apps = std::mem::take(&mut x.loaded_apps);
    let mut resolved = x.resolved;
    resolved.calls = std::sync::Arc::new(calls);
    let base = R3a5CrossAppBase {
        coverage: x.coverage.clone(),
        friends: x.friends.clone(),
        resolved,
        dep_routine_ids,
        rel: Some(std::sync::Arc::new(rel)),
        dependency_calls: Some(std::sync::Arc::new(dependency_calls)),
        field_index,
        leaf_summaries,
        fixed_roles,
        direct_full,
        direct_coverage,
        declared_dependencies,
        dependency_apps,
        resolved_app_versions,
        loaded_apps,
    };
    if crate::engine::census::enabled() {
        crate::census_hook::mark("census.base");
        census_cross_app_base(&base);
    }
    Ok(base)
}

/// #160 §4.1.5: one `base.<field>` bucket per field of [`R3a5CrossAppBase`],
/// shallow. `resolved` is the model, moved in with its calls replaced by the
/// cut set: its rows and events (`base.resolved.rows`, the part of the `model`
/// bucket that survives) and the replacement calls (`base.resolved.calls`) are
/// charged apart, so nothing the model still owns is missing from the base.
/// `rel` prints its own `rel.*` buckets here, after `census.base`, where
/// `base.graph` / `base.combined_scc` printed before #160 step 4.
fn census_cross_app_base(b: &R3a5CrossAppBase) {
    use crate::engine::census::{Kind, Tally};
    use crate::program::model::program_calls::{census_calls, census_model_rows};
    b.rel().emit_census();
    let emit = |name: &str, t: &mut Tally| t.emit(name, Kind::Shallow);
    emit(
        "base.coverage",
        Tally::default()
            .buf::<String>(b.coverage.opaque_apps.len())
            .strs(&b.coverage.opaque_apps)
            .buf::<crate::program::resolve::full::LedgerEntry>(b.coverage.ledger.len())
            .buf::<String>(b.coverage.unidentified_packages.len())
            .strs(&b.coverage.unidentified_packages),
    );
    emit(
        "base.friends",
        Tally::default()
            .buf::<(String, BTreeSet<String>)>(b.friends.len())
            .strs(b.friends.keys())
            .strs(b.friends.values().flatten()),
    );
    emit("base.resolved.rows", &mut census_model_rows(&b.resolved));
    emit("base.resolved.calls", &mut census_calls(&b.resolved.calls));
    emit(
        "base.dependency_calls",
        Tally::default().buf::<crate::program::model::calls::CallEdge>(
            b.dependency_calls.as_ref().map_or(0, |c| c.len()),
        ),
    );
    emit(
        "base.dep_routine_ids",
        Tally::default()
            .buf::<String>(b.dep_routine_ids.len())
            .strs(&b.dep_routine_ids),
    );
    emit(
        "base.field_index",
        Tally::default()
            .buf::<(
                (String, String),
                crate::engine::l4::summary_runner::IndexedField,
            )>(b.field_index.len())
            .strs(
                b.field_index
                    .iter()
                    .flat_map(|((t, f), x)| [t.as_str(), f.as_str(), x.id.as_str()]),
            ),
    );
    emit(
        "base.leaf_summaries",
        Tally::default()
            .buf::<(String, crate::engine::l4::summary::RoutineSummary)>(b.leaf_summaries.len())
            .strs(b.leaf_summaries.keys()),
    );
    emit(
        "base.fixed_roles",
        Tally::default()
            .buf::<String>(b.fixed_roles.len())
            .strs(&b.fixed_roles),
    );
    let mut direct = Tally::default();
    direct
        .buf::<(String, Vec<CapabilityFact>)>(b.direct_full.len())
        .strs(b.direct_full.keys());
    for facts in b.direct_full.values() {
        let (sb, hb) = cone_census::facts_bytes(facts);
        direct.bytes += (sb + hb) as usize;
        direct.allocs += usize::from(!facts.is_empty());
    }
    emit("base.direct_full", &mut direct);
    emit(
        "base.direct_coverage",
        Tally::default()
            .buf::<(String, (String, Vec<String>))>(b.direct_coverage.len())
            .strs(b.direct_coverage.keys())
            .strs(b.direct_coverage.values().map(|(s, _)| s))
            .bufs(b.direct_coverage.values().map(|(_, r)| r))
            .strs(b.direct_coverage.values().flat_map(|(_, r)| r)),
    );
    emit(
        "base.declared_dependencies",
        Tally::default().buf::<crate::program::model::workspace::DeclaredDependencyDecl>(
            b.declared_dependencies.len(),
        ),
    );
    emit(
        "base.dependency_apps",
        Tally::default()
            .buf::<crate::program::model::workspace::DependencyApp>(b.dependency_apps.len())
            .strs(
                b.dependency_apps
                    .iter()
                    .flat_map(|a| [&a.guid, &a.publisher, &a.name, &a.version]),
            ),
    );
    emit(
        "base.resolved_app_versions",
        Tally::default()
            .buf::<(String, String)>(b.resolved_app_versions.len())
            .strs(b.resolved_app_versions.keys())
            .strs(b.resolved_app_versions.values()),
    );
    emit(
        "base.loaded_apps",
        Tally::default().buf::<serde_json::Value>(b.loaded_apps.len()),
    );
}

/// Run the FULL cross-app L4 summary pipeline (merged model + dep hooks + cone)
/// and project every routine's full RoutineSummary in stable form. The R3a-5
/// EXIT-GATE differential surface. Engine-never-throws: a fail-closed / dep-less
/// workspace yields an empty projection.
pub fn project_r3a5_cross_app(
    workspace: &std::path::Path,
    fixture_name: &str,
) -> R3a5FullSummaryProjection {
    use crate::engine::l4::summary_runner::compute_summaries_v2_with_leaves_core;

    let empty = R3a5FullSummaryProjection {
        fixture_name: fixture_name.to_string(),
        summaries: Vec::new(),
        primary_routines_with_inherited_dep_facts: 0,
        primary_routines_with_dep_db_effects: 0,
        coverages_with_opaque_apps_reason: 0,
        total_cross_app_inherited_facts: 0,
    };

    let inputs = crate::program::inputs::WorkspaceInputs::read(workspace, &Default::default());
    let Some(base) = build_cross_app_base(&inputs).ok() else {
        return empty;
    };
    let ws_routines = base.ws_routines();
    let dep_routine_ids = &base.dep_routine_ids;
    let graph = base.rel().primary();
    let event_graph = &base.resolved.events.graph;
    let direct_full = &base.direct_full;
    // The cone's routine universe: the relation's node ids, every model
    // routine's id, sorted. The cone sorts its graph's nodes itself and reads
    // the list otherwise only into a set and keyed maps, so the order cannot
    // move its output (the r3a5 goldens pin it).
    let nodes = &graph.nodes;

    // From-scratch core (v2 db-effect solver, Phase-1-parity) + cone over the
    // assembled base. Trace + roles-cap diagnostics ignored here, so since #160
    // step 2 (§4.4.7) `aldump --r3a5-cross-app-summary` prints no
    // non-convergence line (only `build_l4` prints).
    let (core_summaries, _) = compute_summaries_v2_with_leaves_core(
        ws_routines,
        graph,
        base.rel().scc(),
        &base.resolved.calls.upgraded_bindings,
        &base.field_index,
        &base.leaf_summaries,
        &base.fixed_roles,
    );
    // ⟨C1 Task 3⟩ Raw only (`derived: false`, `raw: WitnessScope::All`) — this
    // projection path consumes the RAW cone (its exact `sort_inherited` byte
    // order IS the R3a-5 golden surface, Global Constraint 7). It never reads
    // `ConeOutcome::derived`, so folding one here was build-then-drop;
    // `derived: false` skips the fold outright. The raw Vec and its ordering
    // are untouched.
    let ConeOutcome { coverage, raw, .. } = compose_cone_over_graph_retained(
        base.rel().cone(),
        &base.rel().unknown_facts().platform,
        // ENG-762: the sites that marked the cone's configured edges, both halves.
        &base.resolved.calls.configured,
        nodes,
        &base.direct_full,
        &base.direct_coverage,
        base.ws_routines(),
        ConeScope {
            derived: false,
            raw: WitnessScope::All,
        },
        PdRetain::No,
        1,
    );

    project_r3a5_from_parts(
        ws_routines,
        dep_routine_ids,
        &core_summaries,
        &coverage,
        &raw,
        direct_full,
        event_graph,
        fixture_name,
    )
}

/// The R3a-5 PROJECTION TAIL — project the (core JACOBI summaries + cone) over the
/// merged model into the stable full-RoutineSummary surface + the anti-degenerate
/// counts. A pure function of its parts, used by `project_r3a5_cross_app`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_r3a5_from_parts(
    ws_routines: &[ModelRoutine],
    dep_routine_ids: &BTreeSet<String>,
    core_summaries: &HashMap<String, crate::engine::l4::summary::RoutineSummary>,
    cone_coverage: &HashMap<String, CoverageRecord>,
    cone_raw: &InheritedFacts,
    direct_full: &HashMap<String, Vec<CapabilityFact>>,
    event_graph: &EventGraph,
    fixture_name: &str,
) -> R3a5FullSummaryProjection {
    use crate::engine::l4::summary::project_routine_summary_core_pub;

    let map: HashMap<String, String> = ws_routines
        .iter()
        .map(|r| (r.id.clone(), r.stable_routine_id.clone()))
        .collect();
    let event_by_id: HashMap<String, &EventSymbol> = event_graph
        .events
        .iter()
        .map(|e| (e.id.clone(), e))
        .collect();

    let mut summaries: Vec<PRoutineFullSummary> = Vec::new();
    for r in ws_routines {
        let is_dep = dep_routine_ids.contains(&r.id);

        // R3a-2 core (dbEffects / uncertainties / parameterRoles / cycle / unresolved).
        let core = core_summaries
            .get(&r.id)
            .map(|s| project_routine_summary_core_pub(s, &map));

        let (db_effects, uncertainties, parameter_roles, in_recursive_cycle, has_unresolved_calls) =
            match core {
                Some(c) => (
                    c.db_effects,
                    c.uncertainties,
                    c.parameter_roles,
                    c.in_recursive_cycle,
                    c.has_unresolved_calls,
                ),
                None => (Vec::new(), Vec::new(), Vec::new(), false, false),
            };

        // R3a-3 cone + coverage.
        let empty_facts: Vec<CapabilityFact> = Vec::new();
        let mut direct_facts: Vec<PCapabilityFact> = direct_full
            .get(&r.id)
            .unwrap_or(&empty_facts)
            .iter()
            .map(|f| project_capability_fact(f, &map, &event_by_id))
            .collect();
        direct_facts.sort_by_key(capability_fact_sort_key);

        let (inherited_facts, coverage) = match cone_coverage.get(&r.id) {
            Some(cov) => {
                // Materialized per subject (the projection reads every field).
                let mut inh: Vec<PCapabilityFact> = cone_raw
                    .code_only()
                    .get(&r.id)
                    .map(|s| s.materialize())
                    .into_iter()
                    .flatten()
                    .map(|f| project_capability_fact(&f, &map, &event_by_id))
                    .collect();
                inh.sort_by_key(capability_fact_sort_key);

                let mut reasons: Vec<String> = cov.reasons.iter().map(|s| s.to_string()).collect();
                reasons.sort();
                let mut unknown_targets: Vec<String> = cov
                    .unknown_targets
                    .iter()
                    .map(|t| stable_routine_id(t, &map))
                    .collect();
                unknown_targets.sort();

                (
                    inh,
                    PCoverageRecord {
                        subject: stable_routine_id(&cov.subject, &map),
                        direct_status: cov.direct_status.to_string(),
                        inherited_status: cov.inherited_status.to_string(),
                        reasons,
                        unknown_targets,
                    },
                )
            }
            None => (
                Vec::new(),
                PCoverageRecord {
                    subject: stable_routine_id(&r.id, &map),
                    direct_status: "unknown".to_string(),
                    inherited_status: "unknown".to_string(),
                    reasons: Vec::new(),
                    unknown_targets: Vec::new(),
                },
            ),
        };

        summaries.push(PRoutineFullSummary {
            routine_id: stable_routine_id(&r.id, &map),
            is_dep_routine: is_dep,
            db_effects,
            uncertainties,
            parameter_roles,
            in_recursive_cycle,
            has_unresolved_calls,
            capability_facts_direct: direct_facts,
            capability_facts_inherited: inherited_facts,
            coverage,
        });
    }
    summaries.sort_by(|a, b| a.routine_id.cmp(&b.routine_id));

    // --- Anti-degenerate matrix counts (over the PRIMARY routines). ---
    let primary: Vec<&PRoutineFullSummary> =
        summaries.iter().filter(|s| !s.is_dep_routine).collect();
    let primary_routines_with_inherited_dep_facts = primary
        .iter()
        .filter(|s| !s.capability_facts_inherited.is_empty())
        .count();
    let primary_routines_with_dep_db_effects =
        primary.iter().filter(|s| !s.db_effects.is_empty()).count();
    let coverages_with_opaque_apps_reason = summaries
        .iter()
        .filter(|s| {
            s.coverage.reasons.iter().any(|r| {
                r == "opaque-dependency" || r == "external-target" || r == "missing-dep-package"
            })
        })
        .count();
    let total_cross_app_inherited_facts: usize = primary
        .iter()
        .map(|s| s.capability_facts_inherited.len())
        .sum();

    R3a5FullSummaryProjection {
        fixture_name: fixture_name.to_string(),
        summaries,
        primary_routines_with_inherited_dep_facts,
        primary_routines_with_dep_db_effects,
        coverages_with_opaque_apps_reason,
        total_cross_app_inherited_facts,
    }
}

// ===========================================================================
// project_r3a3 — the Model entry point.
// ===========================================================================

/// Run the full source-only pipeline (call-resolve → combined graph → typed-edge
/// graph + SCC → direct facts → cone) and project the post-computeSummaries
/// cone+coverage surface. READ-once; no dep hooks; no JACOBI summary core
/// (the cone reads ONLY the direct facts + the typed edges, exactly as al-sem's
/// post-fixed-point cone pass does over the source-only model).
pub fn project_r3a3(resolved: &Model) -> R3a3Projection {
    let ws: &ModelEntities = &resolved.workspace;
    let calls = &resolved.calls;
    let event_graph = &resolved.events.graph;
    let graph = build_combined_graph(ws, calls, event_graph);

    // Typed-edge graph (cone substrate) + Tarjan SCC over it.
    let nodes: Vec<String> = ws.routines.iter().map(|r| r.id.clone()).collect();
    let dead = DeadSites::of(&ws.routines);
    // ENG-762: CUTS `configured` edges, as the fold does (it projects the fold's cone). The
    // projection shows code facts only; a dispatcher's own facts in its arms stay in its
    // direct facts here (a workspace-only projection holds no catalogued dispatcher).
    let (g, _cut) = build_cut_typed_edge_graph(&graph.typed_edges, &nodes, &dead);
    let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
    for (from, list) in &g.outgoing {
        adjacency.insert(from.clone(), list.iter().map(|e| e.to.clone()).collect());
    }
    crate::engine::perf_trace::counter_delta("build.graph_scc", 1);
    let scc = tarjan_scc(&SccInputGraph {
        nodes: &g.nodes,
        edges_by_from: &adjacency,
    });

    // Publisher events indexed by routine (for the publisher-fact injection).
    let mut publisher_events_by_routine: HashMap<String, Vec<&EventSymbol>> = HashMap::new();
    for evt in &event_graph.events {
        if let Some(pr) = &evt.publisher_routine_id {
            publisher_events_by_routine
                .entry(pr.clone())
                .or_default()
                .push(evt);
        }
    }

    // Per-routine UNCERTAINTY-DERIVED coverage reasons.
    // A scan of the combined graph's uncertainty edges for the four call-site-local
    // kinds (ambiguous-overload / member-not-found / external-target /
    // interface-open-world); no L4 solve (#160 step 3). A routine carrying any of
    // these has its directStatus downgraded complete→partial so the coverage cone
    // forwards the reason (+ adds the routine to unknownTargets). Source-only
    // `interfaceImplsKnowledgePartial` is false, so the
    // `interface-impls-unknown-in-deps` add-on never fires.
    let uncertainty_reasons = coverage_hole_reasons(&graph.uncertainty_edges, &dead);

    // Per-routine direct facts (full) + direct coverage + the dedup-keyed map.
    // #160 step 11b §4.6: R2c, per row, then the projection: a collided id's
    // direct facts are the full-value union, its coverage the least complete.
    let mut routine_ids: BTreeSet<String> = BTreeSet::new();
    let empty_pub: Vec<&EventSymbol> = Vec::new();
    let mut facts_per_row = Vec::with_capacity(ws.routines.len());
    let mut cov_per_row = Vec::with_capacity(ws.routines.len());

    for r in &ws.routines {
        routine_ids.insert(r.id.clone());
        let pubs = publisher_events_by_routine.get(&r.id).unwrap_or(&empty_pub);
        let (facts, status, reasons) = direct_facts_for_routine(r, pubs);

        // Fold uncertainty-derived coverage reasons (identical to the snapshot base).
        let (status, final_reasons) =
            fold_uncertainty_reasons(status, reasons, uncertainty_reasons.get(r.id.as_str()));

        cov_per_row.push(Some((status, final_reasons)));
        facts_per_row.push(Some(facts));
    }
    let rows = crate::program::model::projection::RowsOfId::build(&ws.routines);
    let direct_full: HashMap<String, Vec<CapabilityFact>> =
        crate::program::model::projection::merge_per_id(&rows, facts_per_row, |v| {
            crate::program::model::projection::union_by_value(v, |_| ())
        });
    let cov: RoutineDirectCoverage = crate::program::model::projection::merge_per_id(
        &rows,
        cov_per_row,
        crate::program::model::projection::least_complete,
    )
    .into_iter()
    .map(|(id, (direct_status, reasons))| {
        (
            id,
            DirectCoverage {
                direct_status,
                reasons,
            },
        )
    })
    .collect();
    drop(rows);
    // Canonical rep per dedup key (min repKey wins) — the
    // composeInheritedCones direct-fact dedup, over the per-id facts.
    let direct: RoutineDirectFacts = direct_full
        .iter()
        .filter_map(|(id, facts)| {
            let byk = dedup_direct(facts);
            (!byk.is_empty()).then(|| (id.clone(), byk))
        })
        .collect();

    // ⟨C1 Task 3⟩ Raw only (`derived: false`) — this projection consumes the RAW cone (its
    // `sort_inherited` byte order IS the R3a-3 golden surface, Global Constraint
    // 7) and discards the derived store. Folding one was build-then-drop.
    // Engine limits B2: a collided id's row holds every arm's sites.
    let unions = crate::program::model::projection::merged_site_rows(&ws.routines);
    let routines_by_id =
        crate::program::model::projection::by_id_with_site_unions(&ws.routines, &unions);
    let frames = guard_frames(
        &g,
        ws.routines.iter(),
        &routines_by_id,
        &calls.platform_sites,
    );
    let ComposedCones {
        coverage: cone_coverage,
        raw: cone_raw,
        ..
    } = compose_inherited_cones(
        &g,
        &scc,
        &direct,
        // ENG-762: no code view here (see the cut above).
        &CodeDirect {
            all: &direct_full,
            code: HashMap::new(),
        },
        &cov,
        &routine_ids,
        &routines_by_id,
        &frames,
        &ConeScope {
            derived: false,
            raw: WitnessScope::All,
        },
        None,
        None,
        1,
    );

    // ── Project ───────────────────────────────────────────────────────────
    let map: HashMap<String, String> = ws
        .routines
        .iter()
        .map(|r| (r.id.clone(), r.stable_routine_id.clone()))
        .collect();
    let event_by_id: HashMap<String, &EventSymbol> = event_graph
        .events
        .iter()
        .map(|e| (e.id.clone(), e))
        .collect();

    let mut summaries: Vec<PRoutineConeCoverage> = Vec::new();
    for r in &ws.routines {
        let Some(cov) = cone_coverage.get(&r.id) else {
            continue;
        };

        let empty_facts: Vec<CapabilityFact> = Vec::new();
        let mut direct_facts: Vec<PCapabilityFact> = direct_full
            .get(&r.id)
            .unwrap_or(&empty_facts)
            .iter()
            .map(|f| project_capability_fact(f, &map, &event_by_id))
            .collect();
        direct_facts.sort_by_key(capability_fact_sort_key);

        // Materialized per subject (the projection reads every field).
        let mut inherited_facts: Vec<PCapabilityFact> = cone_raw
            .code_only()
            .get(&r.id)
            .map(|s| s.materialize())
            .into_iter()
            .flatten()
            .map(|f| project_capability_fact(&f, &map, &event_by_id))
            .collect();
        inherited_facts.sort_by_key(capability_fact_sort_key);

        let mut reasons: Vec<String> = cov.reasons.iter().map(|s| s.to_string()).collect();
        reasons.sort();
        let mut unknown_targets: Vec<String> = cov
            .unknown_targets
            .iter()
            .map(|t| stable_routine_id(t, &map))
            .collect();
        unknown_targets.sort();

        summaries.push(PRoutineConeCoverage {
            routine_id: stable_routine_id(&r.id, &map),
            capability_facts_direct: direct_facts,
            capability_facts_inherited: inherited_facts,
            coverage: PCoverageRecord {
                subject: stable_routine_id(&cov.subject, &map),
                direct_status: cov.direct_status.to_string(),
                inherited_status: cov.inherited_status.to_string(),
                reasons,
                unknown_targets,
            },
        });
    }
    summaries.sort_by(|a, b| a.routine_id.cmp(&b.routine_id));

    R3a3Projection { summaries }
}

// ===========================================================================
// R4-F Stage-2b — SOURCE-ONLY cone/graph BASE for the CapabilitySnapshot.
//
// The snapshot's consumed-core derivers (capabilityFacts / typedEdges /
// operation+callsite evidence / callsiteResolutions / coverage / eventDeclarations)
// all RE-PROJECT the SAME source-only R3a-3 substrate the cone path assembles. This
// helper exposes that substrate's RAW (internal-id) parts so `engine::l5::snapshot`
// reshapes + rewrites-to-stable + sorts WITHOUT re-deriving any fact/edge/cone.
//
// Mirrors the inline assembly of `project_r3a3` (the model's calls and events
// → build_combined_graph → direct_facts_for_routine + uncertainty-folded coverage →
// compose_cone_over_graph), but returns the parts instead of projecting them.
// ===========================================================================

/// The RAW source-only L4 cone/graph base — every internal-id part the R4-F
/// snapshot derivers consume. Built by `build_r3a3_source_only_base`.
pub struct R3a3SourceBase {
    /// Workspace routines (clone) — the universe + per-routine features.
    pub ws_routines: Vec<ModelRoutine>,
    /// The combined graph (typed edges + call substrate).
    pub graph: CombinedGraph,
    /// The resolved call edges (for the callsite-resolution ledger).
    pub calls: crate::program::model::calls::ResolvedCalls,
    /// The event graph (publisher symbols + subscriber edges).
    pub event_graph: EventGraph,
    /// Per-routine RAW direct capability facts (full, ordered — NOT deduped).
    pub direct_full: HashMap<String, Vec<CapabilityFact>>,
    /// Per-routine cone coverage, internal-id form (every routine of the cone).
    pub coverage: HashMap<String, CoverageRecord>,
    /// Per-routine RAW inherited facts, internal-id form (compact refs into
    /// shared tables, cone-memory step 1).
    pub raw: InheritedFacts,
    /// Internal RoutineId → StableRoutineId (shared texts, ENG-129).
    pub routine_to_stable: RoutineIdMap,
    /// The producer solve (#69 D1), internal ids; the snapshot maps it (D2).
    pub pd_solution: super::pd_solve::ConeArena,
}

/// Assemble the RAW source-only cone/graph base (mirrors `project_r3a3`'s inline
/// assembly, returning the parts). Fail-closed callers get an empty base via the
/// resolved workspace having zero routines.
///
/// The cut graph (#160 step 4, amendment M9): this base builds its own graph
/// over `resolved.calls`, which cross-app is the primary half only, without
/// the dependency typed edges the view's `ExecRelation` carries. Digest left it
/// at #160 step 6 (`compose_tree` over `rel.cone()`); its one cross-app
/// production reader is the ordering cell (d47/d49/d51, `fill_ordering`),
/// which moves to the cone graph in the #161 follow-up.
pub fn build_r3a3_source_only_base(resolved: &Model) -> R3a3SourceBase {
    use crate::engine::perf_trace as pt;
    // Not `r3a3.calls_graph`: that span also covered the input clones, now
    // `r3a3.clone_inputs` (a changed span gets a new name, spec §4.1.1).
    let _s0 = pt::span("r3a3", "r3a3.graph_build");
    let graph = build_combined_graph(&resolved.workspace, &resolved.calls, &resolved.events.graph);
    drop(_s0);
    build_r3a3_source_only_base_over(resolved, graph)
}

/// [`build_r3a3_source_only_base`] with its arm part composed (`raw.code_and_arms()`), for the
/// snapshot writer (`snapshot_full::compose_full_snapshot`): a written file states what a
/// configured dispatch reaches, marked. Every other reader of the base pays nothing for it.
pub(crate) fn build_r3a3_source_base_with_arms(resolved: &Model) -> R3a3SourceBase {
    let mut base = build_r3a3_source_only_base(resolved);
    let arms = compose_arm_facts(
        &base.graph.typed_edges,
        &base.calls.platform_sites,
        &base.calls.configured,
        &base.direct_full,
        &base.ws_routines,
        &base.raw,
        false,
    );
    base.raw.set_arms(arms);
    base
}

/// Internal routine id → stable routine id over every routine of `ws`: the
/// one builder (`R3a3SourceBase::routine_to_stable`, the snapshot closure).
pub fn routine_to_stable_of(ws: &ModelEntities) -> RoutineIdMap {
    ws.routines
        .iter()
        .map(|r| {
            (
                SharedStr::from(r.id.as_str()),
                SharedStr::from(r.stable_routine_id.as_str()),
            )
        })
        .collect()
}

/// ENG-129: internal routine id → stable routine id, each text allocated once here and
/// shared by every holder downstream (the snapshot base's groups and subjects, the evidence
/// rows, the view's copy of this map). Looked up by `&str` (`SharedStr: Borrow<str>`).
pub type RoutineIdMap = HashMap<SharedStr, SharedStr>;

/// [`build_r3a3_source_only_base`] with the graph taken as a parameter (#160
/// §4.1.6): calls and event graph still cloned from `resolved`, the direct facts,
/// the uncertainty fold (a scan of `graph`'s uncertainty edges, no L4 solve) and
/// the cone computed over `graph`. Only the full-graph
/// timings mode passes a graph other than the one the wrapper builds.
pub fn build_r3a3_source_only_base_over(resolved: &Model, graph: CombinedGraph) -> R3a3SourceBase {
    use crate::engine::perf_trace as pt;
    let ws: &ModelEntities = &resolved.workspace;
    let _s0 = pt::span("r3a3", "r3a3.clone_inputs");
    let calls = (*resolved.calls).clone();
    let event_graph: EventGraph = resolved.events.graph.clone();
    drop(_s0);
    // Not `r3a3.direct_facts`: that span also covered the coverage fold's L4
    // solve, now a scan (a changed span gets a new name, #160 step 3).
    let _s1 = pt::span("r3a3", "r3a3.direct_facts_scan");

    // Publisher events indexed by routine (for the publisher-fact injection).
    let mut publisher_events_by_routine: HashMap<String, Vec<&EventSymbol>> = HashMap::new();
    for evt in &event_graph.events {
        if let Some(pr) = &evt.publisher_routine_id {
            publisher_events_by_routine
                .entry(pr.clone())
                .or_default()
                .push(evt);
        }
    }

    // Per-routine UNCERTAINTY-DERIVED coverage reasons: a scan of `graph`'s
    // uncertainty edges, no L4 solve (#160 step 3).
    let uncertainty_reasons =
        coverage_hole_reasons(&graph.uncertainty_edges, &DeadSites::of(&ws.routines));

    // Per-routine direct facts (full) + uncertainty-folded direct coverage.
    // #160 step 11b §4.6: R2c, per row, then the projection (full-value union;
    // coverage the least complete).
    let empty_pub: Vec<&EventSymbol> = Vec::new();
    let mut facts_per_row = Vec::with_capacity(ws.routines.len());
    let mut coverage_per_row = Vec::with_capacity(ws.routines.len());
    for r in &ws.routines {
        let pubs = publisher_events_by_routine.get(&r.id).unwrap_or(&empty_pub);
        let (facts, status, reasons) = direct_facts_for_routine(r, pubs);

        // Fold uncertainty-derived coverage reasons (identical to project_r3a3).
        let (status, final_reasons) =
            fold_uncertainty_reasons(status, reasons, uncertainty_reasons.get(r.id.as_str()));

        coverage_per_row.push(Some((status, final_reasons)));
        facts_per_row.push(Some(facts));
    }
    let rows = crate::program::model::projection::RowsOfId::build(&ws.routines);
    let direct_coverage: HashMap<String, (String, Vec<String>)> =
        crate::program::model::projection::merge_per_id(
            &rows,
            coverage_per_row,
            crate::program::model::projection::least_complete,
        );
    let direct_full: HashMap<String, Vec<CapabilityFact>> =
        crate::program::model::projection::merge_per_id(&rows, facts_per_row, |v| {
            crate::program::model::projection::union_by_value(v, |_| ())
        });
    drop(rows);

    drop(_s1);
    let _s2 = pt::span("r3a3", "r3a3.compose_cone");
    let nodes: Vec<String> = ws.routines.iter().map(|r| r.id.clone()).collect();
    // ⟨C1 Task 3⟩ raw for every routine, no derived — the snapshot/digest/prove
    // derivers read the RAW cone off this base and never touch
    // `ConeOutcome::derived` (see `project_r3a5_cross_app`). Raw bytes and
    // ordering unchanged.
    let ConeOutcome {
        coverage,
        raw,
        pd_solution,
        ..
    } = compose_cone_over_graph_retained(
        &graph.typed_edges,
        // The resolution's whole set (both halves, cross-app).
        &calls.platform_sites,
        // ENG-762: likewise.
        &calls.configured,
        &nodes,
        &direct_full,
        &direct_coverage,
        &ws.routines,
        ConeScope {
            derived: false,
            raw: WitnessScope::All,
        },
        PdRetain::No,
        1,
    );

    let routine_to_stable = routine_to_stable_of(ws);

    R3a3SourceBase {
        ws_routines: ws.routines.clone(),
        graph,
        calls,
        event_graph,
        direct_full,
        coverage,
        raw,
        routine_to_stable,
        pd_solution,
    }
}

// ===========================================================================
// REAL anti-degenerate matrix counts (review note 1). An INDEPENDENT oracle:
// re-derives the typed-edge graph + per-routine direct-fact keys, then runs a
// clean multi-source BFS over the typed edges to compute, per routine + per
// inheritedFactKey, the GENUINE shortest call-distance witness and whether ≥2
// DISTINCT first-hop edges reach that key at the same shortest distance (an
// equal-distance tie). It does NOT reuse the production singleton/BFS retag
// path, so it cross-validates the cone rather than echoing it.
// ===========================================================================

/// Real BFS-derived matrix counts for one workspace.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct R3a3RealMatrix {
    /// Routines emitting ≥1 inherited capability fact (genuine, distance ≥ 1).
    pub routines_with_inherited_facts: usize,
    /// Inherited facts whose GENUINE shortest witness distance is ≥ 2 hops.
    pub facts_with_more_than_1_hop_witness: usize,
    /// Inherited facts reached at their shortest distance by ≥2 DISTINCT first-hop
    /// edges (the equal-distance tie-breaker genuinely fired).
    pub equal_distance_ties: usize,
}

/// Compute the REAL (BFS-derived) anti-degenerate counts over a resolved
/// source-only workspace. Independent of `project_r3a3`'s cone path.
pub fn compute_r3a3_real_matrix(resolved: &Model) -> R3a3RealMatrix {
    let ws: &ModelEntities = &resolved.workspace;
    let calls = &resolved.calls;
    let event_graph = &resolved.events.graph;
    let graph = build_combined_graph(ws, calls, event_graph);

    let nodes: Vec<String> = ws.routines.iter().map(|r| r.id.clone()).collect();
    // The same filter as the cone, so this oracle cannot check it (#288's
    // acceptance tests do). ENG-762: CUTS `configured` edges, as the fold does, so the
    // oracle's counts stay comparable with the cone it checks.
    let (g, _cut) =
        build_cut_typed_edge_graph(&graph.typed_edges, &nodes, &DeadSites::of(&ws.routines));

    // Publisher events for the direct-fact key set.
    let mut publisher_events_by_routine: HashMap<String, Vec<&EventSymbol>> = HashMap::new();
    for evt in &event_graph.events {
        if let Some(pr) = &evt.publisher_routine_id {
            publisher_events_by_routine
                .entry(pr.clone())
                .or_default()
                .push(evt);
        }
    }

    // Per-routine SET of direct-fact dedup keys (inheritedFactKey).
    // #160 step 11b §4.6: R2c, per row, then the projection (a collided id's
    // key sets are unioned).
    let empty_pub: Vec<&EventSymbol> = Vec::new();
    let mut keys_per_row = Vec::with_capacity(ws.routines.len());
    for r in &ws.routines {
        let pubs = publisher_events_by_routine.get(&r.id).unwrap_or(&empty_pub);
        let (facts, _, _) = direct_facts_for_routine(r, pubs);
        let mut keys: BTreeSet<String> = BTreeSet::new();
        for f in &facts {
            keys.insert(inherited_fact_key(f));
        }
        keys_per_row.push((!keys.is_empty()).then_some(keys));
    }
    let direct_keys: HashMap<String, BTreeSet<String>> =
        crate::program::model::projection::merge_per_id(
            &crate::program::model::projection::RowsOfId::build(&ws.routines),
            keys_per_row,
            |sets| sets.into_iter().flatten().collect(),
        );

    let empty_edges: Vec<TypedOutEdge> = Vec::new();
    let mut m = R3a3RealMatrix::default();

    for r in &ws.routines {
        let subject = &r.id;
        // Multi-source BFS over the typed-edge graph from `subject`. For each
        // reachable node we record its BFS distance from subject. We then, per
        // inheritedFactKey, find the MIN distance at which it first becomes
        // available (a callee at BFS distance d contributes its direct keys at
        // call-distance d+... — but the inheritedFactKey witness distance is the
        // shortest path on which the key appears). We compute, per key, the set of
        // FIRST-HOP edges that reach it at the genuine minimum total distance.

        // node -> shortest BFS distance from subject (excluding subject itself).
        let mut node_dist: HashMap<String, usize> = HashMap::new();
        // (firstHopKey, node) used to attribute first-hop edges.
        let mut queue: std::collections::VecDeque<(String, usize)> =
            std::collections::VecDeque::new();
        let mut visited: BTreeSet<String> = BTreeSet::new();
        visited.insert(subject.clone());
        for e in g.outgoing.get(subject).unwrap_or(&empty_edges) {
            if visited.insert(e.to.clone()) {
                node_dist.insert(e.to.clone(), 0);
                queue.push_back((e.to.clone(), 0));
            }
        }
        while let Some((id, d)) = queue.pop_front() {
            for e in g.outgoing.get(&id).unwrap_or(&empty_edges) {
                if visited.insert(e.to.clone()) {
                    node_dist.insert(e.to.clone(), d + 1);
                    queue.push_back((e.to.clone(), d + 1));
                }
            }
        }

        // For each inheritedFactKey reachable through any callee, the witness
        // distance is `min over nodes carrying that key of (node_dist + 1)`. The
        // first-hop edges achieving that min are those whose target node lies on a
        // shortest path of that length. We approximate the first-hop SET by: for
        // each DIRECT successor edge `e`, run the key's reachable min-distance
        // *through that edge's subtree* — but the simplest sound tie test is: a
        // key is a tie iff ≥2 distinct first-hop edges each reach a key-carrying
        // node at the SAME minimal total distance.
        // Min witness distance per key:
        let mut key_min: BTreeMap<String, usize> = BTreeMap::new();
        for (node, nd) in &node_dist {
            if let Some(keys) = direct_keys.get(node) {
                for k in keys {
                    let cand = nd + 1;
                    key_min
                        .entry(k.clone())
                        .and_modify(|cur| {
                            if cand < *cur {
                                *cur = cand;
                            }
                        })
                        .or_insert(cand);
                }
            }
        }

        if key_min.is_empty() {
            continue;
        }
        m.routines_with_inherited_facts += 1;

        // Per first-hop edge: BFS within that edge's reachable subtree to find the
        // distance at which each key first appears VIA that first hop.
        // firstHopId -> (key -> minDistViaThisHop).
        let mut per_hop_key_dist: Vec<BTreeMap<String, usize>> = Vec::new();
        for fe in g.outgoing.get(subject).unwrap_or(&empty_edges) {
            let mut hop_node_dist: HashMap<String, usize> = HashMap::new();
            let mut hop_visited: BTreeSet<String> = BTreeSet::new();
            hop_visited.insert(subject.clone());
            let mut hq: std::collections::VecDeque<(String, usize)> =
                std::collections::VecDeque::new();
            if hop_visited.insert(fe.to.clone()) {
                hop_node_dist.insert(fe.to.clone(), 0);
                hq.push_back((fe.to.clone(), 0));
            }
            while let Some((id, d)) = hq.pop_front() {
                for e in g.outgoing.get(&id).unwrap_or(&empty_edges) {
                    if hop_visited.insert(e.to.clone()) {
                        hop_node_dist.insert(e.to.clone(), d + 1);
                        hq.push_back((e.to.clone(), d + 1));
                    }
                }
            }
            let mut hk: BTreeMap<String, usize> = BTreeMap::new();
            for (node, nd) in &hop_node_dist {
                if let Some(keys) = direct_keys.get(node) {
                    for k in keys {
                        let cand = nd + 1;
                        hk.entry(k.clone())
                            .and_modify(|cur| {
                                if cand < *cur {
                                    *cur = cand;
                                }
                            })
                            .or_insert(cand);
                    }
                }
            }
            per_hop_key_dist.push(hk);
        }

        for (k, &min_d) in &key_min {
            if min_d >= 2 {
                m.facts_with_more_than_1_hop_witness += 1;
            }
            // Tie: ≥2 distinct first-hop edges reach this key at the global min.
            let hop_count = per_hop_key_dist
                .iter()
                .filter(|hk| hk.get(k).copied() == Some(min_d))
                .count();
            if hop_count >= 2 {
                m.equal_distance_ties += 1;
            }
        }
    }

    m
}

/// #69 D1.3: the two cone walks read the subject's own producer-solve entries.
#[cfg(test)]
mod pd_uses_tests {
    use std::collections::{BTreeSet, HashMap};
    use std::sync::Arc;

    use super::*;
    use crate::engine::l4::cone_derived::{ConeDerivedBuilder, MemberMode};
    use crate::engine::l4::db_effect_solver::tests::pd_ts_known;
    use crate::engine::l4::pd_solve::ResolvedEntry;

    /// An own entry for subject `C`: a physical (known/false) insert into
    /// `app/Table/1`, reached through `cs1` at distance 1. No cone and no graph
    /// edge supplies it, so only the `own` merge can put it in the output.
    fn own_entry() -> ResolvedEntry<'static> {
        let rep = CapabilityFact {
            subject: "H".to_string(),
            op: "insert",
            resource_kind: "table",
            resource_id: Some("app/Table/1".to_string()),
            resource_arg_source: None,
            confidence: "static",
            provenance: "direct",
            via: "self",
            witness_operation_id: Some("H/op1".to_string()),
            witness_callsite_id: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            extra: Some(CapabilityExtra::Table {
                record_variable_id: None,
                temp_state: Some(pd_ts_known(false)),
                op_subtype: None,
            }),
        };
        ResolvedEntry {
            state: 1,
            rep: Arc::new(rep),
            dist: 1,
            first_hop: Box::leak(Box::new(TypedOutEdge::new(
                "H".to_string(),
                "direct-call".to_string(),
                Some("cs1".to_string()),
                None,
                None,
            ))),
        }
    }

    fn empty_graph() -> TypedEdgeGraph {
        TypedEdgeGraph {
            nodes: Vec::new(),
            outgoing: HashMap::new(),
            unresolved_sources: BTreeSet::new(),
        }
    }

    fn singleton(mode: MemberMode, derived: &mut ConeDerivedBuilder) -> Vec<CapabilityFact> {
        let own = [own_entry()];
        let scc: HashMap<String, usize> = [("C".to_string(), 0)].into();
        let mut out = InheritedBuilder::default();
        let refs = inherited_facts_for_singleton(
            "C",
            &empty_graph(),
            &scc,
            &HashMap::new(),
            None,
            None,
            &HashMap::new(),
            &own,
            None,
            mode,
            derived,
            &mut HashMap::new(),
            &mut ComposeStats::default(),
            &mut out,
        );
        crate::engine::l4::inherited_facts::views(out.tables(), &refs).materialize()
    }

    /// `rep` reached by subject `subject` through `edge`, through the
    /// production interner and `materialize` (what `retag` was).
    fn retag(rep: &CapabilityFact, subject: &str, edge: &TypedOutEdge) -> CapabilityFact {
        let mut b = InheritedBuilder::default();
        let s = b.subject(subject);
        let r = b.fact(s, &Arc::new(rep.clone()), edge);
        crate::engine::l4::inherited_facts::views(b.tables(), &[r]).materialize()[0].clone()
    }

    /// Use (a), singleton walk: the own entry is a candidate, and (b) the raw
    /// output retags it onto the subject through its first hop.
    #[test]
    fn singleton_walk_emits_own_entries_retagged() {
        let mut derived = ConeDerivedBuilder::default();
        let out = singleton(
            MemberMode {
                derived: false,
                raw: true,
            },
            &mut derived,
        );
        assert_eq!(out.len(), 1);
        let f = &out[0];
        assert_eq!(f.subject, "C");
        assert_eq!(f.provenance, "inherited");
        assert_eq!(f.witness_callsite_id.as_deref(), Some("cs1"));
        assert_eq!(f.witness_operation_id.as_deref(), Some("H/op1"));
    }

    /// Use (b), singleton walk: the derived fold sees the own entry, so a
    /// physical write reaches the routine's derived row.
    #[test]
    fn singleton_walk_folds_own_entries() {
        let mut derived = ConeDerivedBuilder::default();
        derived.begin_routine();
        let out = singleton(
            MemberMode {
                derived: true,
                raw: false,
            },
            &mut derived,
        );
        assert!(out.is_empty(), "raw: WitnessScope::None builds no raw Vec");
        derived.finish_routine("C");
        let store = derived.finish();
        assert_eq!(
            store.code_only().writes_physical_tables_of("C"),
            vec!["app/Table/1".to_string()]
        );
    }

    /// Use (a), recursive walk: the own entry is picked even though no member
    /// or downstream cone carries it.
    #[test]
    fn bfs_walk_picks_own_entries() {
        let own = [own_entry()];
        let scc: HashMap<String, usize> = [("C".to_string(), 0)].into();
        let g = empty_graph();
        let direct: RoutineDirectFacts = HashMap::new();
        let cones: ConeMap = HashMap::new();
        let picks = inherited_facts_by_bfs("C", &g, &direct, &scc, &cones, &own);
        assert_eq!(picks.len(), 1);
        assert_eq!(picks[0].0.witness_operation_id.as_deref(), Some("H/op1"));
        assert_eq!(picks[0].1.callsite.as_deref(), Some("cs1"));
    }

    /// #96 D5 (N4): `retag` sets `witness_first_hop_operation_id` from the
    /// edge for EVERY edge: a trigger edge's op id, and `None` on any other
    /// edge even when the representative carries a stale one.
    #[test]
    fn retag_sets_the_first_hop_op_from_the_edge() {
        let mut rep = (*own_entry().rep).clone();
        rep.witness_first_hop_operation_id = Some("stale/op7".to_string());
        let call = TypedOutEdge::new(
            "H".to_string(),
            "direct-call".to_string(),
            Some("cs1".to_string()),
            None,
            None,
        );
        assert_eq!(retag(&rep, "C", &call).witness_first_hop_operation_id, None);
        let trig = TypedOutEdge::new(
            "H".to_string(),
            "implicit-trigger".to_string(),
            None,
            None,
            Some("C/op2".to_string()),
        );
        let f = retag(&rep, "C", &trig);
        assert_eq!(f.witness_first_hop_operation_id.as_deref(), Some("C/op2"));
        assert_eq!(f.witness_callsite_id, None);
        assert_eq!(f.via, "implicit-trigger");
    }

    /// #98 D1 (A1): `retag` sets `witness_first_hop_event_id` from the edge
    /// for EVERY edge: an event-dispatch edge's event id, and `None` on any
    /// other edge even when the representative carries a stale one.
    #[test]
    fn retag_sets_the_first_hop_event_from_the_edge() {
        let mut rep = (*own_entry().rep).clone();
        rep.witness_first_hop_event_id = Some("stale/event/e".to_string());
        let call = TypedOutEdge::new(
            "H".to_string(),
            "direct-call".to_string(),
            Some("cs1".to_string()),
            None,
            None,
        );
        assert_eq!(retag(&rep, "C", &call).witness_first_hop_event_id, None);
        let ev = TypedOutEdge::new(
            "H".to_string(),
            "event-dispatch".to_string(),
            None,
            Some("app/Codeunit/1/event/onx".to_string()),
            None,
        );
        let f = retag(&rep, "C", &ev);
        assert_eq!(
            f.witness_first_hop_event_id.as_deref(),
            Some("app/Codeunit/1/event/onx")
        );
        assert_eq!(f.witness_callsite_id, None);
        assert_eq!(f.witness_first_hop_operation_id, None);
        assert_eq!(f.via, "event-dispatch");
    }

    /// #98 A4: the projection writes the first-hop event id in the stable
    /// event form, the same form the fact's own event `resourceId` uses.
    #[test]
    fn projection_writes_the_first_hop_event_in_stable_form() {
        let internal = "app/Codeunit/1/event/onx";
        let sym = EventSymbol {
            id: internal.to_string(),
            publisher_object_id: "app/Codeunit/1".to_string(),
            publisher_routine_id: None,
            publisher_stable_routine_id: None,
            event_name: "OnX".to_string(),
            event_kind: "integration".to_string(),
            element_name: None,
            signature_hash: "h1".to_string(),
            parameters: Vec::new(),
            isolated: None,
            provenance: Vec::new(),
            publisher_ref: None,
        };
        let event_by_id: HashMap<String, &EventSymbol> = [(internal.to_string(), &sym)].into();
        let mut f = (*own_entry().rep).clone();
        f.witness_first_hop_event_id = Some(internal.to_string());
        let p = project_capability_fact(&f, &HashMap::new(), &event_by_id);
        assert_eq!(
            p.witness_first_hop_event_id.as_deref(),
            Some("app:Codeunit:1::OnX::h1")
        );
        f.witness_first_hop_event_id = None;
        let p = project_capability_fact(&f, &HashMap::new(), &event_by_id);
        assert_eq!(p.witness_first_hop_event_id, None);
        assert!(
            !serde_json::to_string(&p)
                .unwrap()
                .contains("witnessFirstHopEventId")
        );
    }
}

/// #70 row 3c: a solved dependency publisher keeps UNKNOWN parameter roles.
#[cfg(test)]
mod issue70_publisher_roles_tests {
    use super::*;
    use crate::engine::l4::effect_lattice::EffectPresence;
    use crate::engine::l4::summary::FieldList;
    use std::io::Write;

    const WS_GUID: &str = "aaaa7071-0000-0000-0000-000000000070";
    const DEP_GUID: &str = "bbbb7071-0000-0000-0000-000000000070";

    const DEP_AL: &str = r#"codeunit 12 "Dep Rec Lib"
{
    [IntegrationEvent(false, false)]
    procedure OnDepRec(var Rec: Record Customer)
    begin
    end;
}

codeunit 13 "Dep Rec Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Rec Lib", 'OnDepRec', '', false, false)]
    local procedure HandleRec(var Rec: Record Customer)
    begin
        Rec.Modify();
    end;
}
"#;

    const WS_AL: &str = r#"codeunit 50180 "Ws Fwd"
{
    procedure Fwd(var Rec: Record Customer)
    var
        Lib: Codeunit "Dep Rec Lib";
    begin
        Lib.OnDepRec(Rec);
    end;
}
"#;

    /// The workspace (`Fwd` only) and its embedded-source dependency, written
    /// as `tests/common/symbol_app.rs` does (40-byte header + zip).
    fn write_fixture(ws: &std::path::Path) {
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"{WS_GUID}","name":"Ws71","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50100,"to":50199}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XRec","publisher":"probe","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(ws.join("src/Fwd.al"), WS_AL).unwrap();

        let manifest = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><Package xmlns="http://schemas.microsoft.com/navx/2015/manifest"><App Id="{DEP_GUID}" Name="XRec" Publisher="probe" Version="1.0.0.0" Runtime="13.0" /></Package>"#
        );
        let rec_param = r#"{"Name":"Rec","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}"#;
        let symbols = format!(
            r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":18,"Name":"Customer","Fields":[{{"Id":1,"Name":"No.","TypeDefinition":{{"Name":"Code"}}}}]}}],"Codeunits":[{{"Id":12,"Name":"Dep Rec Lib","Methods":[{{"Name":"OnDepRec","Parameters":[{rec_param}],"Attributes":[{{"Name":"IntegrationEvent","Arguments":[{{"Value":"False"}},{{"Value":"False"}}]}}]}}]}},{{"Id":13,"Name":"Dep Rec Sub","Methods":[]}}],"AppId":"{DEP_GUID}","Name":"XRec","Publisher":"probe","Version":"1.0.0.0"}}"#
        );
        let customer = "table 18 Customer\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20])\n        {\n        }\n    }\n}\n";
        let mut bytes = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut bytes);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, text) in [
                ("NavxManifest.xml", manifest.as_str()),
                ("SymbolReference.json", symbols.as_str()),
                ("src/Customer.al", customer),
                ("src/Lib.al", DEP_AL),
            ] {
                zip.start_file(name, opts).unwrap();
                zip.write_all(text.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let pkgs = ws.join(".alpackages");
        std::fs::create_dir_all(&pkgs).unwrap();
        let mut out = std::fs::File::create(pkgs.join("probe_XRec_1.0.0.0.app")).unwrap();
        out.write_all(&[0u8; 40]).unwrap();
        out.write_all(bytes.get_ref()).unwrap();
    }

    fn routine_id(base: &R3a5CrossAppBase, name: &str) -> String {
        let ids: Vec<&ModelRoutine> = base
            .ws_routines()
            .iter()
            .filter(|r| r.name == name)
            .collect();
        assert_eq!(ids.len(), 1, "{name}: {}", ids.len());
        ids[0].id.clone()
    }

    /// The five path-sensitive role fields of a CORE role, as
    /// (requiresLoadedAtEntry, requiredLoadedFieldsAtEntry, mutatesBeforeLoad,
    /// dirtyAtExit, currentLoadedFieldsAtExit).
    fn five(
        r: &crate::engine::l4::summary::RecordRoleSummary,
    ) -> (
        EffectPresence,
        FieldList,
        EffectPresence,
        EffectPresence,
        FieldList,
    ) {
        (
            r.requires_loaded_at_entry,
            r.required_loaded_fields_at_entry.clone(),
            r.mutates_before_load,
            r.dirty_at_exit,
            r.current_loaded_fields_at_exit.clone(),
        )
    }

    /// The same five fields of a PROJECTED role (`project_r3a5_cross_app`).
    fn five_projected(r: &crate::engine::l4::summary::PRecordRoleSummary) -> [String; 5] {
        let v = serde_json::to_value(r).unwrap();
        [
            "requiresLoadedAtEntry",
            "requiredLoadedFieldsAtEntry",
            "mutatesBeforeLoad",
            "dirtyAtExit",
            "currentLoadedFieldsAtExit",
        ]
        .map(|k| v[k].as_str().unwrap_or("<not a string>").to_string())
    }

    /// Row 3c. A dependency publisher `OnDepRec(var Rec: Record Customer)` whose
    /// dependency subscriber `HandleRec` does `Rec.Modify()`, and a workspace
    /// forwarder `Fwd(var Rec)` whose body is ONLY `Lib.OnDepRec(Rec)`.
    /// Hand-stated expectations, checked through the production paths that
    /// expose each fact:
    ///   (i)   DB rows, through the store `build_l4` builds cross-app:
    ///         `OnDepRec` has its subscriber's `Modify` row;
    ///   (ii)  parameter roles, through the detector context analyze uses
    ///         (`build_detector_context_with` + the base's cross-app inputs,
    ///         `ctx.parameter_roles_by_routine`);
    ///   (iii) roles, through `project_r3a5_cross_app`.
    /// In (ii) and (iii): `OnDepRec`'s five path-sensitive role fields are all
    /// unknown; `Fwd`'s entry fields (`requiresLoadedAtEntry`,
    /// `requiredLoadedFieldsAtEntry`, `mutatesBeforeLoad`) are unknown, its exit
    /// fields keep the walker's behaviour (`dirtyAtExit: no`,
    /// `currentLoadedFieldsAtExit: full`).
    ///
    /// Mutations: (a) the solver writes back roles for `fixed_roles` members ->
    /// concrete roles -> fails; (b) an EMPTY `fixed_roles` only at the
    /// detector-context call -> (ii) fails while (iii) passes.
    ///
    /// (ii) takes its inputs from `base.cross_app_inputs()`, the one
    /// constructor every cross-app caller uses, so mutation (b) reaches it.
    ///
    /// (i) since #160 Task 27 (2026-10-19): `build_l4` called the cross-app
    /// way. Removing `edges_by_from` for the `fixed_roles` members inside
    /// `build_l4` fails (i) (`[]`); restored, it passes. Stated limit: passing
    /// `None` instead of the cross-app inputs to (i)'s `build_l4` stays GREEN.
    /// Fixed roles change roles only, and the one leaf (`HandleRec`, no
    /// out-edge) equals its solved direct rows, so the rows do not see it.
    #[test]
    fn dependency_publisher_roles_stay_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture(&ws);
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let base = build_cross_app_base(&inputs).expect("cross-app base");
        let publisher = routine_id(&base, "OnDepRec");
        let fwd = routine_id(&base, "Fwd");
        assert!(
            base.dep_routine_ids.contains(&publisher),
            "precondition: OnDepRec is a dependency routine"
        );
        let mut failures: Vec<String> = Vec::new();

        // (i) DB rows through the store, solved the cross-app way (the base's
        // relation and cross-app inputs, so the leaves and fixed roles are in).
        let (l4, _) = crate::engine::l4::analysis::build_l4(
            &base.resolved,
            base.rel(),
            crate::engine::l4::analysis::L4Request {
                extra_diagnostics: vec![],
                control: None,
            },
            Some(&base.cross_app_inputs()),
        );
        let bundle = l4.bundle;
        let ops: Vec<String> = bundle
            .routine_ix(&publisher)
            .map(|ix| bundle.db_effects(ix).map(|e| e.op.to_string()).collect())
            .unwrap_or_default();
        if !ops.iter().any(|op| op.eq_fold_identifier("modify")) {
            failures.push(format!(
                "(i) OnDepRec has no subscriber Modify row in the store: {ops:?}"
            ));
        }

        let all_unknown = (
            EffectPresence::Unknown,
            FieldList::Unknown,
            EffectPresence::Unknown,
            EffectPresence::Unknown,
            FieldList::Unknown,
        );
        let fwd_want = (
            EffectPresence::Unknown,
            FieldList::Unknown,
            EffectPresence::Unknown,
            EffectPresence::No,
            FieldList::Full,
        );

        // (ii) The detector context analyze uses.
        let owned = crate::engine::l5::detector_context::build_detector_context_with(
            &base.resolved,
            crate::engine::l5::registry::substrate::ALL,
            Some(&base),
        );
        let ctx = owned.ctx();
        for (name, id, want) in [
            ("OnDepRec", &publisher, &all_unknown),
            ("Fwd", &fwd, &fwd_want),
        ] {
            match ctx.parameter_roles_by_routine.get(id).map(|v| v.as_slice()) {
                Some([role]) => {
                    if &five(role) != want {
                        failures.push(format!("(ii) {name}: want {want:?}, got {:?}", five(role)));
                    }
                }
                other => failures.push(format!("(ii) {name}: want one role, got {other:?}")),
            }
        }

        // (iii) project_r3a5_cross_app.
        let proj = project_r3a5_cross_app(&ws, "issue70");
        let u = "unknown".to_string();
        for (name, want) in [
            (
                "OnDepRec",
                [u.clone(), u.clone(), u.clone(), u.clone(), u.clone()],
            ),
            (
                "Fwd",
                [
                    u.clone(),
                    u.clone(),
                    u.clone(),
                    "no".to_string(),
                    "full".to_string(),
                ],
            ),
        ] {
            let stable = base
                .ws_routines()
                .iter()
                .find(|r| r.name == name)
                .map(|r| r.stable_routine_id.clone())
                .unwrap();
            match proj.summaries.iter().find(|s| s.routine_id == stable) {
                Some(s) => match s.parameter_roles.as_slice() {
                    [role] => {
                        if five_projected(role) != want {
                            failures.push(format!(
                                "(iii) {name}: want {want:?}, got {:?}",
                                five_projected(role)
                            ));
                        }
                    }
                    other => failures.push(format!("(iii) {name}: want one role, got {other:?}")),
                },
                None => failures.push(format!("(iii) {name}: no projected summary")),
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// #160 Task 27 review I1 (restored by #277 R6-1): cross-app `alsem query`
    /// keeps the model, the graph and the `l4` analysis, and drops the rest
    /// of the base and the view's relation before the render. The relation
    /// (the view's cell and the base's handle) owns the graph and the SCC, so
    /// a live one shows as a second owner of each. Run through the batch
    /// driver: a wrapper job over `QueryJob` reads the owners off the query's
    /// own substrate.
    #[test]
    fn cross_app_query_drops_the_base() {
        use crate::engine::batch::job::{
            Job, JobFailure, PlanPart, ResolveCx, SideDoc, SideIx, ViewCx, ViewDemand, ViewFailure,
        };
        use crate::engine::l4::effect_query_cli::{QueryJob, released_substrate};
        struct Owners<'a>(QueryJob<'a>);
        impl Job for Owners<'_> {
            fn name(&self) -> &'static str {
                "query"
            }
            fn demands(&self) -> Vec<ViewDemand> {
                self.0.demands()
            }
            fn resolve(&self, s: SideIx, cx: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
                self.0.resolve(s, cx)
            }
            fn compute(&self, _: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
                Ok(SideDoc::new(released_substrate(cx).shared_owners()))
            }
            fn view_failed(&self, _: SideIx, f: &ViewFailure) -> Result<SideDoc, JobFailure> {
                panic!("precondition: the cross-app view builds: {f:?}")
            }
            fn serialize(
                &self,
                _: crate::engine::batch::job::Doc,
            ) -> crate::engine::batch::output::JobOutput {
                unreachable!()
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture(&ws);
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let job = Owners(QueryJob::effects(&inputs, "X", "t", true, false));
        let owners: (usize, usize) = crate::engine::batch::run_doc(&job)
            .one()
            .expect("query fails no side");
        assert_eq!(owners, (1, 1), "(graph, scc) owners");
    }

    /// #160 Task 27 review #2: the cross-app shim solves over the base's
    /// relation, so it takes the relation's SCC instead of running a second
    /// Tarjan.
    #[test]
    fn cross_app_shim_reuses_the_base_scc() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture(&ws);
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let base = build_cross_app_base(&inputs).expect("cross-app base");
        let owned = crate::engine::l5::detector_context::build_detector_context_with(
            &base.resolved,
            crate::engine::l5::registry::substrate::CORE_SUMMARIES,
            Some(&base),
        );
        let l4 = owned.l4().expect("CORE_SUMMARIES solves");
        assert!(
            std::sync::Arc::ptr_eq(&l4.scc, base.rel().scc()),
            "the shim computed its own SCC"
        );
    }

    /// #160 final panel P1-1: (ii) through the `View`, the path every command
    /// takes since step 2. A cross-app `View` prepared with a plan whose probe
    /// demands `CORE_SUMMARIES` keeps `OnDepRec`'s five path-sensitive role
    /// fields `unknown` in `view.det()`, as (ii) does through the shim.
    ///
    /// DISCRIMINATION: passing `None` instead of `target.cross_app_inputs()`
    /// to the det fill in `View::prepare` fails this, while the shim-path
    /// tests above stay green.
    #[test]
    fn dependency_publisher_roles_stay_unknown_through_the_view() {
        use crate::engine::l5::registry::{Detector, DetectorOutput, DetectorStats, substrate};
        use crate::engine::session::{Plan, View};
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture(&ws);
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let base = build_cross_app_base(&inputs).expect("cross-app base");
        let publisher = routine_id(&base, "OnDepRec");
        let probe = Detector {
            name: "probe".to_string(),
            run: |_, _| {
                Ok(DetectorOutput::no_diag(
                    vec![],
                    DetectorStats::new("probe", 0, 0),
                ))
            },
            requires: substrate::CORE_SUMMARIES,
            rule_name: "Probe",
            short_description: "test probe",
            concern: crate::engine::l5::registry::Concern::Behaviour,
        };
        let mut view = View::new(crate::engine::gate::run::AnalysisTarget::CrossApp(
            Box::new(base),
        ));
        view.prepare(&Plan::for_test(vec![vec![probe]], true, false, 0));
        let all_unknown = (
            EffectPresence::Unknown,
            FieldList::Unknown,
            EffectPresence::Unknown,
            EffectPresence::Unknown,
            FieldList::Unknown,
        );
        match view
            .det()
            .parameter_roles_by_routine
            .get(&publisher)
            .map(|v| v.as_slice())
        {
            Some([role]) => assert_eq!(five(role), all_unknown, "OnDepRec through the View"),
            other => panic!("OnDepRec: want one role, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // #107: a dependency publisher's presence facts compose its subscribers.
    // -----------------------------------------------------------------------

    const DEP_AL_107: &str = r#"codeunit 12 "Dep Rec Lib"
{
    [IntegrationEvent(false, false)]
    procedure OnDepRec(var Rec: Record Customer)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnDepRec2(var Rec: Record Customer)
    begin
    end;
}

codeunit 13 "Dep Rec Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Rec Lib", 'OnDepRec', '', false, false)]
    local procedure HandleRec(var Rec: Record Customer)
    begin
        Rec.Modify();
    end;
}
"#;

    const WS_AL_107: &str = r#"codeunit 50180 "Ws Fwd"
{
    procedure Fwd(var Rec: Record Customer)
    var
        Lib: Codeunit "Dep Rec Lib";
    begin
        Lib.OnDepRec(Rec);
    end;

    procedure Fwd2(var Rec: Record Customer)
    var
        Lib: Codeunit "Dep Rec Lib";
    begin
        Lib.OnDepRec2(Rec);
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Rec Lib", 'OnDepRec2', '', false, false)]
    local procedure HandleWs(var Rec: Record Customer)
    begin
        Rec.Modify();
    end;
}
"#;

    /// The `probes/gen/mkdep.py` fixture: `OnDepRec` (dependency subscriber
    /// `Modify`), `OnDepRec2` (WORKSPACE subscriber `HandleWs` doing `Modify`),
    /// workspace forwarders `Fwd`/`Fwd2`. `with_src = false` is the symbol-only
    /// dependency (`ws-dep-sym`): no embedded source, so both publishers are
    /// bodyless.
    fn write_fixture_107(ws: &std::path::Path, with_src: bool) {
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"{WS_GUID}","name":"Ws107","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50100,"to":50199}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XRec","publisher":"probe","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(ws.join("src/Fwd.al"), WS_AL_107).unwrap();

        let manifest = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><Package xmlns="http://schemas.microsoft.com/navx/2015/manifest"><App Id="{DEP_GUID}" Name="XRec" Publisher="probe" Version="1.0.0.0" Runtime="13.0" /></Package>"#
        );
        let rec_param = r#"{"Name":"Rec","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}"#;
        let ev =
            r#"[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]"#;
        let symbols = format!(
            r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":18,"Name":"Customer","Fields":[{{"Id":1,"Name":"No.","TypeDefinition":{{"Name":"Code"}}}}]}}],"Codeunits":[{{"Id":12,"Name":"Dep Rec Lib","Methods":[{{"Name":"OnDepRec","Parameters":[{rec_param}],"Attributes":{ev}}},{{"Name":"OnDepRec2","Parameters":[{rec_param}],"Attributes":{ev}}}]}},{{"Id":13,"Name":"Dep Rec Sub","Methods":[]}}],"AppId":"{DEP_GUID}","Name":"XRec","Publisher":"probe","Version":"1.0.0.0"}}"#
        );
        let customer = "table 18 Customer\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20])\n        {\n        }\n    }\n}\n";
        let mut entries: Vec<(&str, &str)> = vec![
            ("NavxManifest.xml", manifest.as_str()),
            ("SymbolReference.json", symbols.as_str()),
        ];
        if with_src {
            entries.push(("src/Customer.al", customer));
            entries.push(("src/Lib.al", DEP_AL_107));
        }
        let mut bytes = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut bytes);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, text) in entries {
                zip.start_file(name, opts).unwrap();
                zip.write_all(text.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        let pkgs = ws.join(".alpackages");
        std::fs::create_dir_all(&pkgs).unwrap();
        let mut out = std::fs::File::create(pkgs.join("probe_XRec_1.0.0.0.app")).unwrap();
        out.write_all(&[0u8; 40]).unwrap();
        out.write_all(bytes.get_ref()).unwrap();
    }

    /// One role field of an INTERNAL role, by its projected JSON key, in the
    /// projection's spelling (`yes`/`no`/`unknown`; a field list `unknown`/`full`).
    fn internal_fact(r: &crate::engine::l4::summary::RecordRoleSummary, key: &str) -> String {
        let field_list = |l: &FieldList| match l {
            FieldList::Unknown => "unknown".to_string(),
            FieldList::Full => "full".to_string(),
            FieldList::Known(v) => format!("{v:?}"),
        };
        let p = |e: EffectPresence| format!("{e:?}").fold_identifier();
        match key {
            "persistsCurrentRecord" => p(r.persists_current_record),
            "validatesParam" => p(r.validates_param),
            "copiesIntoParam" => p(r.copies_into_param),
            "resetsFiltersOnParam" => p(r.resets_filters_on_param),
            "loadsFromDbParam" => p(r.loads_from_db_param),
            "initialisesParam" => p(r.initialises_param),
            "mutatesParam" => p(r.mutates_param),
            "requiresLoadedAtEntry" => p(r.requires_loaded_at_entry),
            "requiredLoadedFieldsAtEntry" => field_list(&r.required_loaded_fields_at_entry),
            "mutatesBeforeLoad" => p(r.mutates_before_load),
            "dirtyAtExit" => p(r.dirty_at_exit),
            "currentLoadedFieldsAtExit" => field_list(&r.current_loaded_fields_at_exit),
            other => panic!("unknown key {other}"),
        }
    }

    /// One role field of a PROJECTED role, by its JSON key.
    fn projected_fact(r: &crate::engine::l4::summary::PRecordRoleSummary, key: &str) -> String {
        serde_json::to_value(r).unwrap()[key]
            .as_str()
            .unwrap_or("<not a string>")
            .to_string()
    }

    /// `(routine name, source, json key -> value)`.
    type RoleRow = (String, &'static str, Vec<(String, String)>);

    /// Each named routine's single role, through the detector context
    /// (`ctx.parameter_roles_by_routine`) and through `project_r3a5_cross_app`,
    /// as `(name, source, json key -> value)` for the keys asked.
    fn roles_both_paths(
        ws: &std::path::Path,
        base: &R3a5CrossAppBase,
        names: &[&str],
        keys: &[&str],
    ) -> Vec<RoleRow> {
        let owned = crate::engine::l5::detector_context::build_detector_context_with(
            &base.resolved,
            crate::engine::l5::registry::substrate::ALL,
            Some(base),
        );
        let ctx = owned.ctx();
        let proj = project_r3a5_cross_app(ws, "issue107");
        let mut out = Vec::new();
        for name in names {
            let id = routine_id(base, name);
            match ctx
                .parameter_roles_by_routine
                .get(&id)
                .map(|v| v.as_slice())
            {
                Some([role]) => {
                    out.push((
                        name.to_string(),
                        "ctx",
                        keys.iter()
                            .map(|k| (k.to_string(), internal_fact(role, k)))
                            .collect(),
                    ));
                }
                other => out.push((
                    name.to_string(),
                    "ctx",
                    vec![("<roles>".to_string(), format!("{other:?}"))],
                )),
            }
            let stable = base
                .ws_routines()
                .iter()
                .find(|r| &r.name == name)
                .map(|r| r.stable_routine_id.clone())
                .unwrap();
            match proj
                .summaries
                .iter()
                .find(|s| s.routine_id == stable)
                .map(|s| s.parameter_roles.as_slice())
            {
                Some([role]) => out.push((
                    name.to_string(),
                    "r3a5",
                    keys.iter()
                        .map(|k| (k.to_string(), projected_fact(role, k)))
                        .collect(),
                )),
                other => out.push((
                    name.to_string(),
                    "r3a5",
                    vec![("<roles>".to_string(), format!("{other:?}"))],
                )),
            }
        }
        out
    }

    /// #107 acceptance item 2 ("... and dependency publishers alike"), cross-app.
    /// `OnDepRec` (dependency subscriber `Modify`) and `OnDepRec2` (WORKSPACE
    /// subscriber `HandleWs` doing `Modify`) are source-bearing `fixed_roles`
    /// publishers: their presence facts compose the subscriber
    /// (`persistsCurrentRecord yes`, `mutatesParam yes`) while their five
    /// path-sensitive fields stay `unknown` (#70 row 3c unchanged); the
    /// forwarders `Fwd`/`Fwd2` inherit `persistsCurrentRecord yes` and keep
    /// `dirtyAtExit no` (Persisted is not dirty). Checked through both the
    /// detector context and `project_r3a5_cross_app`.
    ///
    /// Mutation to record at implementation (with #70's two): "skip the
    /// dispatch fold for `fixed_roles` members" -> this test fails.
    #[test]
    fn issue107_dependency_publisher_presence_composes_subscribers() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture_107(&ws, true);
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let base = build_cross_app_base(&inputs).expect("cross-app base");
        for p in ["OnDepRec", "OnDepRec2"] {
            assert!(
                base.dep_routine_ids.contains(&routine_id(&base, p)),
                "precondition: {p} is a dependency routine"
            );
            assert!(
                base.fixed_roles.contains(&routine_id(&base, p)),
                "precondition: {p} is a fixed_roles publisher"
            );
        }
        let keys = [
            "persistsCurrentRecord",
            "mutatesParam",
            "requiresLoadedAtEntry",
            "requiredLoadedFieldsAtEntry",
            "mutatesBeforeLoad",
            "dirtyAtExit",
            "currentLoadedFieldsAtExit",
        ];
        let want_pub = [
            "yes", "yes", "unknown", "unknown", "unknown", "unknown", "unknown",
        ];
        let mut failures = Vec::new();
        for (name, src, got) in
            roles_both_paths(&ws, &base, &["OnDepRec", "OnDepRec2", "Fwd", "Fwd2"], &keys)
        {
            let is_pub = name.starts_with("On");
            for (i, (k, v)) in got.iter().enumerate() {
                let want = if is_pub {
                    want_pub.get(i).copied()
                } else {
                    match k.as_str() {
                        "persistsCurrentRecord" | "mutatesParam" => Some("yes"),
                        "dirtyAtExit" => Some("no"),
                        _ => None,
                    }
                };
                if k == "<roles>" {
                    failures.push(format!("({src}) {name}: want one role, got {v}"));
                } else if let Some(w) = want
                    && v != w
                {
                    failures.push(format!("({src}) {name}.{k}: want {w}, got {v}"));
                }
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// #107 row 8 (Design 6): a symbol-only (bodyless) dependency publisher is
    /// skipped by both composition steps, so its own role and its callers'
    /// roles stay what base gives (pinned from the base `8405f96d` output,
    /// probe b2): the publishers carry their all-`no` presence facts, and the
    /// forwarders see an opaque callee (presence `unknown`).
    #[test]
    fn issue107_symbol_only_dependency_publisher_roles_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture_107(&ws, false);
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let base = build_cross_app_base(&inputs).expect("cross-app base");
        let keys = [
            "persistsCurrentRecord",
            "validatesParam",
            "copiesIntoParam",
            "resetsFiltersOnParam",
            "loadsFromDbParam",
            "initialisesParam",
            "mutatesParam",
        ];
        let mut failures = Vec::new();
        for (name, src, got) in
            roles_both_paths(&ws, &base, &["OnDepRec", "OnDepRec2", "Fwd", "Fwd2"], &keys)
        {
            let want = if name.starts_with("On") {
                "no"
            } else {
                "unknown"
            };
            for (k, v) in got {
                if v != want {
                    failures.push(format!("({src}) {name}.{k}: want {want}, got {v}"));
                }
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }
}

/// #160 step 4 (spec §5.2-§5.4): the epic row-4 behaviours the one
/// `ExecRelation` must keep, pinned on the base code before it exists.
#[cfg(test)]
mod step4_tests {
    use super::*;
    use crate::engine::gate::run::AnalysisTarget;
    use crate::engine::l5::detectors::registered_detectors;
    use crate::engine::l5::registry::Detector;
    use crate::engine::l5::test_support::{
        dependency_half, write_fixture_dep_uncertainty_both_halves, write_fixture_step4,
    };
    use crate::engine::session::{View, analyze_plan, digest_plan};
    use std::path::Path;

    fn id_of(base: &R3a5CrossAppBase, name: &str) -> String {
        let ids: Vec<&ModelRoutine> = base
            .ws_routines()
            .iter()
            .filter(|r| r.name == name)
            .collect();
        assert_eq!(ids.len(), 1, "{name}: {}", ids.len());
        ids[0].id.clone()
    }

    fn detector(name: &str) -> Detector {
        registered_detectors()
            .into_iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("no detector {name}"))
    }

    fn base_of(ws: &Path) -> R3a5CrossAppBase {
        let inputs = crate::program::inputs::WorkspaceInputs::read(ws, &Default::default());
        build_cross_app_base(&inputs).expect("cross-app base")
    }

    /// Spec §5.2: the Primary payload takes WORKSPACE callers only. A
    /// dependency caller (`Post`) of a dependency publisher (`OnDepPost`)
    /// stays out of the subscriber's reverse graph and its commit span, and a
    /// dependency `local` helper (`Touch`) with only a dependency caller is
    /// never proven closed-world temporary. The preconditions read immutable
    /// inputs only (model rows, the model's event graph, an independent
    /// [`dependency_half`]), so a break inside the relation cannot fail them.
    #[test]
    fn step4_dependency_publisher_primary_rule() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture_step4(&ws);
        let base = base_of(&ws);
        let [on_dep_post, post, call_touch, touch, handle_ws] =
            ["OnDepPost", "Post", "CallTouch", "Touch", "HandleWs"].map(|n| id_of(&base, n));
        for (name, id) in [
            ("OnDepPost", &on_dep_post),
            ("Post", &post),
            ("CallTouch", &call_touch),
            ("Touch", &touch),
        ] {
            assert!(
                base.dep_routine_ids.contains(id),
                "precondition: {name} is a dependency routine"
            );
        }
        let t = base.ws_routines().iter().find(|r| r.id == touch).unwrap();
        assert_eq!(t.kind, "procedure", "precondition: Touch's kind");
        assert_eq!(
            t.widest_access(),
            Some("local"),
            "precondition: Touch is local"
        );
        let r = t
            .record_variables
            .iter()
            .find(|v| v.is_parameter && v.name == "R")
            .expect("precondition: Touch has the record parameter R");
        assert_eq!(
            r.temp_state.kind, "parameter-dependent",
            "precondition: R's temp state"
        );
        let eg = &base.resolved.events.graph;
        let evt = eg
            .events
            .iter()
            .find(|e| e.publisher_routine_id.as_deref() == Some(on_dep_post.as_str()))
            .expect("precondition: an event published by OnDepPost");
        assert!(
            eg.edges
                .iter()
                .any(|e| e.event_id == evt.id && e.subscriber_routine_id == handle_ws),
            "precondition: OnDepPost's event reaches HandleWs"
        );
        let dep = dependency_half(&ws);
        for (from, to) in [(&post, &on_dep_post), (&call_touch, &touch)] {
            assert!(
                dep.iter()
                    .any(|e| &e.from == from && e.one() == Some(to.as_str())),
                "precondition: the dependency half holds {from} -> {to}"
            );
        }

        let mut view = View::new(AnalysisTarget::CrossApp(Box::new(base)));
        view.prepare(&digest_plan(
            crate::engine::l5::detectors::default_detectors(),
            std::collections::BTreeSet::new(),
            false,
        ));
        let det = view.det();
        let name = |id: &str| -> String {
            let m = view.model();
            m.workspace
                .routines
                .iter()
                .find(|r| r.id == id)
                .map_or_else(|| id.to_string(), |r| r.name.clone())
        };
        // All three are checked and reported together, so a break shows
        // which of them it moves.
        let mut failures: Vec<String> = Vec::new();
        // (1)
        let callers: Vec<(String, String)> = det
            .reverse_call_graph
            .get(&handle_ws)
            .map(|v| v.iter().map(|e| (e.kind.clone(), name(&e.from))).collect())
            .unwrap_or_default();
        let want = vec![("event-dispatch".to_string(), "OnDepPost".to_string())];
        if callers != want {
            failures.push(format!(
                "(1) HandleWs's reverse callers: want {want:?}, got {callers:?}"
            ));
        }
        // (2)
        let roots: Vec<Vec<String>> = det
            .transaction_spans
            .iter()
            .filter(|s| s.commit_routine_id == handle_ws)
            .map(|s| s.span_roots.iter().map(|r| name(r)).collect())
            .collect();
        if roots != vec![vec!["OnDepPost".to_string()]] {
            failures.push(format!(
                "(2) HandleWs's commit span roots: want [[OnDepPost]], got {roots:?}"
            ));
        }
        // (3)
        let proven: Vec<&(String, u32)> = det
            .closed_world_temp_params
            .iter()
            .filter(|(id, _)| id == &touch)
            .collect();
        if !proven.is_empty() {
            failures.push(format!("(3) Touch proven closed-world temp: {proven:?}"));
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// Spec §5.3: when two workspace callers reach one dependency, d17's
    /// sample is the FIRST caller in call-emission order (`edges_from_order`).
    /// The precondition reads the call list handed to the graph build, not
    /// the graph, so reversing `edges_from_order` there leaves it true.
    #[test]
    fn step4_from_order_picks_the_first_caller() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus/ws-d17-drift");
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
        std::fs::copy(src.join("app.json"), ws.join("app.json")).unwrap();
        for p in std::fs::read_dir(src.join(".alpackages")).unwrap() {
            let p = p.unwrap().path();
            std::fs::copy(&p, ws.join(".alpackages").join(p.file_name().unwrap())).unwrap();
        }
        for (file, id, name) in [("A.al", 50171, "A"), ("B.al", 50172, "B")] {
            std::fs::write(
                ws.join("src").join(file),
                format!(
                    "codeunit {id} {name}\n{{\n    procedure Do{name}()\n    begin\n        Codeunit.Run(Codeunit::D17DepNewer);\n    end;\n}}\n"
                ),
            )
            .unwrap();
        }
        let base = base_of(&ws);
        let (a, b) = (id_of(&base, "DoA"), id_of(&base, "DoB"));
        let first = |id: &str| {
            base.resolved
                .calls
                .kept_edges()
                .iter()
                .position(|e| e.from == id)
        };
        let (fa, fb) = (first(&a), first(&b));
        assert!(
            matches!((fa, fb), (Some(x), Some(y)) if x < y),
            "precondition: A's first edge before B's: {fa:?} {fb:?}"
        );
        let a_object = base
            .ws_routines()
            .iter()
            .find(|r| r.id == a)
            .unwrap()
            .object_id
            .clone();

        let plan = analyze_plan(vec![detector("d17-min-version-drift")], true);
        let key = plan.keys().remove(0);
        let mut view = View::new(AnalysisTarget::CrossApp(Box::new(base)));
        view.prepare(&plan);
        let out = view.run(&key);
        let got: Vec<(&str, Vec<&str>, Vec<&str>)> = out
            .findings
            .iter()
            .map(|f| {
                (
                    f.id.as_str(),
                    f.evidence_path
                        .iter()
                        .map(|s| s.routine_id.as_str())
                        .collect(),
                    f.affected_objects.iter().map(|o| &**o).collect(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![(
                "d17/dddddddd-0000-0000-0000-0000000000d17",
                vec![a.as_str()],
                vec![a_object.as_str()],
            )],
            "the d17 sample is A (B is {b})"
        );
    }

    /// Spec §5.4: a dependency routine's to-less calls are kept, apart from
    /// the Primary payload. (1) `rel.dependency_uncertainty` holds exactly
    /// one edge per to-less call of `DepCaller` (two since #287), the
    /// `unresolved-call` each maps to (observed on the base `c554b704`), at
    /// that call's site, in call order; (2) neither
    /// `rel.primary().uncertainty_edges` nor the detector context's PRIMARY
    /// index (a plan holding d1, so the context is built) carries them; the
    /// dependency index holds them (3).
    /// #287 (the fixture adds `WsUnc` with two edges of its own, so both
    /// halves are non-empty and each caller's edges have an order): (3) the
    /// context's `dependency_uncertainty_edges_by_from` holds exactly
    /// DepCaller's kept edges, in order, and `own_uncertainty_edges(DepCaller)`
    /// yields them; (4) `uncertainty_edges_by_from` is the Primary half grouped
    /// by `from`, in edge order, and `own_uncertainty_edges(WsUnc)` yields
    /// WsUnc's Primary edges in that order; (5) a single-app context's
    /// dependency map is empty.
    #[test]
    fn step4_dependency_uncertainty_stays_out_of_primary() {
        use crate::engine::l4::combined_graph::Uncertainty;
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        write_fixture_dep_uncertainty_both_halves(&ws);
        let base = base_of(&ws);
        let dep_caller = id_of(&base, "DepCaller");
        let ws_unc = id_of(&base, "WsUnc");
        assert!(
            base.dep_routine_ids.contains(&dep_caller),
            "precondition: DepCaller is a dependency routine"
        );
        let dep = dependency_half(&ws);
        let to_less: Vec<&crate::program::model::calls::CallEdge> = dep
            .iter()
            .filter(|e| e.from == dep_caller && e.one().is_none())
            .collect();
        assert!(
            to_less.len() == 2 && to_less[0].callsite_id != to_less[1].callsite_id,
            "precondition: the dependency half holds two to-less edges from DepCaller, at \
             distinct sites: {dep:?}"
        );
        // All checked and reported together.
        let mut failures: Vec<String> = Vec::new();
        // (1)
        let kept: Vec<(&str, &str, Option<&str>)> = base
            .rel()
            .dependency_uncertainty()
            .iter()
            .map(|u| {
                (
                    u.from.as_str(),
                    u.uncertainty.kind.as_str(),
                    u.uncertainty.callsite_id.as_deref(),
                )
            })
            .collect();
        let want: Vec<(&str, &str, Option<&str>)> = to_less
            .iter()
            .map(|e| {
                (
                    dep_caller.as_str(),
                    "unresolved-call",
                    Some(e.callsite_id.as_str()),
                )
            })
            .collect();
        if kept != want {
            failures.push(format!(
                "(1) rel.dependency_uncertainty: want {want:?}, got {kept:?}"
            ));
        }
        // (2)
        let in_graph: Vec<&crate::engine::l4::combined_graph::UncertaintyEdge> = base
            .rel()
            .primary()
            .uncertainty_edges
            .iter()
            .filter(|u| u.from == dep_caller)
            .collect();
        if !in_graph.is_empty() {
            failures.push(format!(
                "(2) rel.primary().uncertainty_edges from DepCaller: {in_graph:?}"
            ));
        }
        let primary_edges = base.rel().primary().uncertainty_edges.clone();
        let dep_edges = base.rel().dependency_uncertainty().to_vec();
        let mut view = View::new(AnalysisTarget::CrossApp(Box::new(base)));
        view.prepare(&analyze_plan(
            vec![detector(crate::engine::l5::detectors::d1::DETECTOR)],
            true,
        ));
        if let Some(u) = view.det().uncertainty_edges_by_from.get(&dep_caller) {
            failures.push(format!(
                "(2) context uncertainty_edges_by_from[DepCaller]: {u:?}"
            ));
        }
        // (3) #287: the dependency map holds exactly DepCaller's kept edges,
        // in edge order, and the accessor yields exactly those.
        let want_dep: HashMap<String, Vec<Uncertainty>> = HashMap::from([(
            dep_caller.clone(),
            dep_edges.iter().map(|u| u.uncertainty.clone()).collect(),
        )]);
        if dep_edges.len() != 2 || dep_edges.iter().any(|u| u.from != dep_caller) {
            failures.push(format!(
                "(3) precondition: two kept edges, both from DepCaller: {dep_edges:?}"
            ));
        }
        let det = view.det();
        if det.dependency_uncertainty_edges_by_from != want_dep {
            failures.push(format!(
                "(3) context dependency_uncertainty_edges_by_from: want {want_dep:?}, got {:?}",
                det.dependency_uncertainty_edges_by_from
            ));
        }
        let own: Vec<&Uncertainty> = det.own_uncertainty_edges(&dep_caller).collect();
        let want_own: Vec<&Uncertainty> = dep_edges.iter().map(|u| &u.uncertainty).collect();
        if own != want_own {
            failures.push(format!(
                "(3) own_uncertainty_edges(DepCaller): want {want_own:?}, got {own:?}"
            ));
        }
        // (4) #287: the Primary map is the Primary half grouped by `from`, in
        // edge order, multiplicity kept: `WsUnc`'s two edges are there.
        let mut want_primary: HashMap<String, Vec<Uncertainty>> = HashMap::new();
        for u in &primary_edges {
            want_primary
                .entry(u.from.clone())
                .or_default()
                .push(u.uncertainty.clone());
        }
        let ws_unc_edges: &[Uncertainty] = want_primary.get(&ws_unc).map_or(&[], Vec::as_slice);
        if ws_unc_edges.len() != 2 || ws_unc_edges[0] == ws_unc_edges[1] {
            failures.push(format!(
                "(4) precondition: WsUnc has two distinct Primary edges: {primary_edges:?}"
            ));
        }
        if det.uncertainty_edges_by_from != want_primary {
            failures.push(format!(
                "(4) context uncertainty_edges_by_from: want {want_primary:?}, got {:?}",
                det.uncertainty_edges_by_from
            ));
        }
        // (4) #287 C9: the accessor's Primary half, in order.
        let own_ws: Vec<&Uncertainty> = det.own_uncertainty_edges(&ws_unc).collect();
        let want_own_ws: Vec<&Uncertainty> = ws_unc_edges.iter().collect();
        if own_ws != want_own_ws {
            failures.push(format!(
                "(4) own_uncertainty_edges(WsUnc): want {want_own_ws:?}, got {own_ws:?}"
            ));
        }
        // (5) #287: a single-app context over the same workspace has an empty
        // dependency map (its Primary map is filled, so the context was built).
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
        let single = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
            &inputs,
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("single-app model");
        let mut single = View::new(AnalysisTarget::SingleApp(Box::new(single)));
        single.prepare(&analyze_plan(
            vec![detector(crate::engine::l5::detectors::d1::DETECTOR)],
            true,
        ));
        if !single.det().uncertainty_edges_by_from.contains_key(&ws_unc) {
            failures.push(format!(
                "(5) precondition: the single-app Primary map holds WsUnc: {:?}",
                single.det().uncertainty_edges_by_from
            ));
        }
        if !single.det().dependency_uncertainty_edges_by_from.is_empty() {
            failures.push(format!(
                "(5) single-app dependency_uncertainty_edges_by_from: {:?}",
                single.det().dependency_uncertainty_edges_by_from
            ));
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }
}

/// #160 steps 3 and 5: the coverage reasons come from a scan of uncertainty
/// edges ([`coverage_hole_reasons`]), with no L4 solve; the snapshot
/// base folds it into direct coverage and prints no roles-cap line. The other
/// producers' folds are pinned in `detector_context_step5_tests`.
#[cfg(test)]
pub(crate) mod callsite_local_scan_tests {
    use super::*;
    use crate::engine::l4::combined_graph::{PrimaryGraph, Uncertainty};
    use crate::engine::l4::summary_runner::with_roles_iteration_cap;
    use crate::program::model::program_calls::{
        assemble_and_resolve_inline_program_default, assemble_and_resolve_workspace_program,
    };
    use std::path::{Path, PathBuf};

    const APP: &str = "11111111-0000-0000-0000-000000160003";

    /// `table` + `src`, the shape of `summary_runner`'s private test `model`.
    pub(super) fn model(src: &str) -> Model {
        let table = "table 50100 Cust\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n    }\n    keys { key(PK; \"No.\") { } }\n}\n";
        assemble_and_resolve_inline_program_default(
            &[
                ("src/Tab.al".to_string(), table.to_string()),
                ("src/Code.al".to_string(), src.to_string()),
            ],
            APP,
        )
    }

    /// [`model`] with one table per name instead of `Cust`, in the same text
    /// shape, ids 50101.. (#160 step 7a §5.4).
    pub(super) fn model_with_tables(names: &[&str], src: &str) -> Model {
        let mut files: Vec<(String, String)> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                (
                    format!("src/Tab{}.al", i + 1),
                    format!(
                        "table {} {name}\n{{\n    fields\n    {{\n        field(1; \"No.\"; Code[20]) {{ }}\n    }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n",
                        50101 + i
                    ),
                )
            })
            .collect();
        files.push(("src/Code.al".to_string(), src.to_string()));
        assemble_and_resolve_inline_program_default(&files, APP)
    }

    pub(crate) fn workspace_model(dir: &Path) -> Option<Model> {
        assemble_and_resolve_workspace_program(
            &crate::program::inputs::WorkspaceInputs::read(dir, &Default::default()),
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
    }

    /// The scan's borrowed map, owned, to compare with a literal map.
    fn owned(m: HashMap<&str, BTreeSet<&str>>) -> HashMap<String, BTreeSet<String>> {
        m.into_iter()
            .map(|(k, v)| (k.to_string(), v.into_iter().map(str::to_string).collect()))
            .collect()
    }

    /// A copy of `summary_runner`'s `CYC_SRC` (the SCC `{OnCyc, HandleCyc}`
    /// caps at one roles round) whose `HandleCyc` also makes an
    /// `external-target` call (the `ws-r2b-external` shape) and a
    /// `member-not-found` call. Neither adds a resolved edge.
    /// [`snapshot_base_prints_no_capped_line`] builds the base on it.
    const CAP_SRC: &str = r#"
codeunit 50103 "Cyc Other"
{
    procedure Known()
    begin
    end;
}

codeunit 50102 Cyc
{
    var
        Ext: Codeunit "External Dep Helper";
        Other: Codeunit "Cyc Other";

    [IntegrationEvent(false, false)]
    procedure OnCyc(var Rec: Record Cust; Depth: Integer)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Cyc, 'OnCyc', '', false, false)]
    local procedure HandleCyc(var Rec: Record Cust; Depth: Integer)
    begin
        if Depth > 0 then
            OnCyc(Rec, Depth - 1);
        Ext.RunIt();
        Other.Missing();
        Rec.Modify();
    end;
}
"#;

    /// Each of the four kinds in a non-recursive routine (`Plain`), a
    /// self-loop (`Loop`) and a two-member cycle (`Ping`/`Pong`), so the fold is
    /// checked in every SCC shape without depending on corpus luck.
    const CELLS_SRC: &str = r#"
interface "Cell IFace"
{
    procedure Touch();
}

codeunit 50110 "Cell Target"
{
    procedure P(N: Integer): Integer
    begin
        exit(1);
    end;

    procedure P(S: Text): Integer
    begin
        exit(0);
    end;
}

codeunit 50111 "Cell Calls"
{
    var
        Ext: Codeunit "External Dep Helper";
        Face: Interface "Cell IFace";

    procedure Plain(Depth: Integer; C: Char)
    var
        T: Codeunit "Cell Target";
    begin
        Ext.RunIt();
        T.Missing();
        T.P(C);
        Face.Touch();
    end;

    procedure Loop(Depth: Integer; C: Char)
    var
        T: Codeunit "Cell Target";
    begin
        if Depth > 0 then
            Loop(Depth - 1, C);
        Ext.RunIt();
        T.Missing();
        T.P(C);
        Face.Touch();
    end;

    procedure Ping(Depth: Integer; C: Char)
    var
        T: Codeunit "Cell Target";
    begin
        if Depth > 0 then
            Pong(Depth - 1, C);
        Ext.RunIt();
        T.Missing();
        T.P(C);
        Face.Touch();
    end;

    procedure Pong(Depth: Integer; C: Char)
    begin
        if Depth > 0 then
            Ping(Depth - 1, C);
    end;
}
"#;

    /// The four kinds [`CELLS_SRC`]'s routines make, written out (not read from
    /// the code). Since ENG-283 the fold maps every kind; these four are the
    /// ones this fixture has sites for. (`unreadable-event-subscriber` is
    /// produced at a publisher, and tests/cli's B2 tests pin it; the two kinds
    /// ENG-283 added are pinned by `coverage_holes_tests`.)
    const KINDS: [&str; 4] = [
        "ambiguous-overload",
        "external-target",
        "interface-open-world",
        "member-not-found",
    ];

    /// The fixture roots under `tests/` that `scc_set_tests`'s fixture oracle
    /// (`derived_only_matches_raw_fold_on_fixtures`) visits, with the app dirs
    /// each holds today: a dir that stops being visited fails that oracle, and
    /// a new fixture changes this one list (`exec_relation`'s parity test reads
    /// it too).
    pub(crate) const FIXTURE_ROOTS: [(&str, usize); 5] = [
        // 222: + `ws-grammar-v4-shapes` (TLS-41, 2026-11-13).
        // 223: + `ws-nordic-identifiers` (TLS-43, 2026-11-13).
        // 224: + `ws-event-dual-role` (ENG-494, 2026-12-08).
        ("r0-corpus", 224),
        // 64: + `write-order` (output validation r3 §7 R6, 2026-11-08).
        // 65: + `isolated-events/ws` (engine limits B3, 2026-11-09).
        // 66: + `up-parallel/ws` (TLS-21, 2026-11-12).
        // 67: + `tls117/ws` (TLS-117 review r1, 2026-11-23: the release key check's workspace).
        // 70: + `table-events/{ws,dep-src,dep-sym}` (ENG-167, 2026-11-25).
        // 72: + `table-events-lookalike/{ws,dep}` (ENG-167 sol r9, 2026-11-26).
        // 74: + `declared-refs/ws`, `declared-refs/ws-niw` (ENG-163, 2026-11-24).
        // 79: + `test-universe-events/{Prod,Dep,ProdTest,ProdTest2,ProdTest3}` (ENG-255, 2026-12-02).
        // 80: + `coverage-holes/ws` (ENG-283, 2026-12-02).
        // 90: + `raise-diff/{dropped,moved,holes,unknown,pairing}/{old,new}`
        // (ENG-253, 2026-12-02).
        // 92: + `configured-detectors/{ws,lib}` (ENG-762)
        // 93: + `baseline-before-loops/ws` (ENG-1024)
        // 94: + `page-errors/ws` (ENG-322)
        // 97: + three under `eng848-page-rec` (ENG-848)
        // 100: + `eng848-page-rec/{bare,bare-own,loops}` (ENG-1306)
        // 108: + eight under `eng1307-own-record` (ENG-1307)
        ("fixtures", 108),
        ("r3a4-fixtures", 1),
        ("r3a5-fixtures", 1),
        ("r2-5b-fixtures", 1),
    ];

    /// Sorted dirs at most `max_depth` levels under `root` holding an `app.json`.
    pub(crate) fn app_dirs(root: &Path, max_depth: usize) -> Vec<PathBuf> {
        let walk = walkdir::WalkDir::new(root).max_depth(max_depth);
        let mut dirs: Vec<PathBuf> = walk
            .into_iter()
            .map(|e| e.unwrap().into_path())
            .filter(|p| p.join("app.json").is_file())
            .collect();
        dirs.sort();
        dirs
    }

    /// A3.7: the scan against a hand-built graph. `A` carries all six kinds
    /// the builder emits (`member-not-found` at two call sites), `B` one
    /// `external-target`, and an id that is no workspace routine one
    /// `ambiguous-overload`. The expected map is written literally. ENG-283:
    /// `dynamic-dispatch` and `unresolved-call` are holes too (until then this
    /// test pinned them as NOT reasons, the defect).
    #[test]
    fn coverage_hole_scan_hand_stated() {
        let ue = |from: &str, kind: &str, cs: &str| UncertaintyEdge {
            from: from.to_string(),
            uncertainty: Uncertainty {
                kind: kind.to_string(),
                callsite_id: Some(cs.to_string()),
                operation_id: None,
                routine_id: None,
                interface_name: None,
            },
        };
        let graph = PrimaryGraph {
            nodes: vec!["A".to_string(), "B".to_string()],
            edges_by_from: HashMap::new(),
            edges_from_order: Vec::new(),
            uncertainty_edges: vec![
                ue("A", "interface-open-world", "a1"),
                ue("A", "dynamic-dispatch", "a2"),
                ue("A", "ambiguous-overload", "a3"),
                ue("A", "member-not-found", "a4"),
                ue("A", "member-not-found", "a5"),
                ue("A", "external-target", "a6"),
                ue("A", "unresolved-call", "a7"),
                ue("B", "external-target", "b1"),
                ue("Orphan", "ambiguous-overload", "o1"),
            ],
            collided_site_callee: HashMap::new(),
        };
        let set = |ks: &[&str]| {
            ks.iter()
                .map(|k| k.to_string())
                .collect::<BTreeSet<String>>()
        };
        let want: HashMap<String, BTreeSet<String>> = HashMap::from([
            (
                "A".to_string(),
                set(&[
                    "ambiguous-overload",
                    "dynamic-dispatch",
                    "external-target",
                    "interface-open-world",
                    "member-not-found",
                    "unresolved-call",
                ]),
            ),
            ("B".to_string(), set(&["external-target"])),
            ("Orphan".to_string(), set(&["ambiguous-overload"])),
        ]);
        assert_eq!(
            owned(coverage_hole_reasons(
                &graph.uncertainty_edges,
                &DeadSites::default()
            )),
            want
        );
    }

    /// The snapshot base USES the scan: built by production code on
    /// [`CELLS_SRC`], each routine that makes the four call-site-local calls
    /// has all four as direct coverage reasons and a `partial` direct status.
    #[test]
    fn snapshot_base_folds_the_scan_into_direct_coverage() {
        let m = model(CELLS_SRC);
        let base = build_r3a3_source_only_base(&m);
        let mut failures = Vec::new();
        for name in ["Plain", "Loop", "Ping"] {
            let ids: Vec<&str> = m
                .workspace
                .routines
                .iter()
                .filter(|r| r.name == name)
                .map(|r| r.id.as_str())
                .collect();
            assert_eq!(ids.len(), 1, "precondition: one routine {name}");
            let coverage = &base.coverage[ids[0]];
            if coverage.direct_status != "partial" {
                failures.push(format!("{name}: direct status {}", coverage.direct_status));
            }
            for kind in KINDS {
                if !coverage.reasons.iter().any(|r| r == kind) {
                    failures.push(format!(
                        "{name}: no reason {kind} in {:?}",
                        coverage.reasons
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// The marker of [`snapshot_base_prints_no_capped_line_child`]; only that
    /// `#[ignore]`d child reads it (TLS-243: an exported marker skips nothing).
    const CHILD: &str = "AL_SEM_SNAPSHOT_BASE_PRINT_CHILD";

    /// The child half of [`snapshot_base_prints_no_capped_line`].
    #[test]
    #[ignore = "run by snapshot_base_prints_no_capped_line as a child"]
    fn snapshot_base_prints_no_capped_line_child() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let m = model(CAP_SRC);
        let base = with_roles_iteration_cap(1, || build_r3a3_source_only_base(&m));
        assert!(
            !base.ws_routines.is_empty(),
            "precondition: a base was built"
        );
    }

    /// A3.3 (ii): the snapshot base prints no non-convergence line. A child
    /// copy of this test binary ([`snapshot_base_prints_no_capped_line_child`])
    /// builds the base on [`CAP_SRC`] under a forced
    /// cap with `--nocapture` (the pattern of `summary_runner`'s
    /// `build_l4_prints_the_capped_line_once`); its stderr must hold zero
    /// `warning: summarize:` lines.
    #[test]
    fn snapshot_base_prints_no_capped_line() {
        const NAME: &str = "engine::l4::capability_cone::callsite_local_scan_tests::snapshot_base_prints_no_capped_line_child";
        // Precondition: under the same cap, the L4 solve on CAP_SRC does cap
        // (non-empty diagnostics, a `fixpoint-capped` member), so a base that
        // ran the solve and printed its warnings would print a line here.
        let m = model(CAP_SRC);
        let graph = build_combined_graph(&m.workspace, &m.calls, &m.events.graph);
        let scc = crate::engine::l4::analysis::graph_scc(&graph);
        let fields = crate::engine::l4::analysis::field_index(&m.workspace);
        let (summaries, diags) = with_roles_iteration_cap(1, || {
            crate::engine::l4::summary_runner::compute_summaries_v2(
                &m.workspace.routines,
                &graph,
                &scc,
                &m.calls.upgraded_bindings,
                &fields,
            )
        });
        assert!(!diags.is_empty(), "precondition: the cap fires");
        assert!(
            summaries
                .values()
                .any(|s| s.uncertainties.iter().any(|u| u.kind == "fixpoint-capped")),
            "precondition: a cycle member carries fixpoint-capped"
        );
        assert!(
            crate::engine::l4::analysis::render_warnings(&diags)
                .iter()
                .any(|l| l.starts_with("warning: summarize:")),
            "precondition: the cap renders a `warning: summarize:` line"
        );
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                NAME,
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "the child ran the test\nstdout: {stdout}\nstderr: {stderr}"
        );
        let printed: Vec<&str> = stderr
            .lines()
            .filter(|l| l.starts_with("warning: summarize:"))
            .collect();
        assert_eq!(printed, Vec::<&str>::new(), "stderr: {stderr}");
    }
}

/// #160 step 7a: one inherited set per Cone-SCC. The tests of the spec's §5
/// (`docs/superpowers/specs/2026-10-20-issue-160-step7a-scc-membership-design.md`),
/// T1-T11 and the §5.1 row comparator. Each asserts its precondition before
/// its main assertions. Since step 7b's last commit the oracle is the fold of
/// a raw-only composition (`derived: false`; raw inherited Vec ∪ raw direct facts per
/// routine), the witness engine step 6 keeps (7b spec §4.7).
#[cfg(test)]
mod scc_set_tests {
    use super::callsite_local_scan_tests::{
        FIXTURE_ROOTS, app_dirs, model, model_with_tables, workspace_model,
    };
    use super::*;
    use crate::engine::l4::cone_derived::scope_of;
    use crate::engine::l4::cone_derived::test_facts::{call_edge, fact, temp_fact};
    use crate::engine::l4::cone_derived::{
        MAY_COMMIT, MAY_PENDING_INCONSISTENT, TOUCHES_PHYSICAL_TABLE, TOUCHES_TABLE,
    };
    use crate::engine::l4::exec_relation::ExecRelation;
    use crate::engine::l5::detector_context::det_cone_inputs;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::Path;

    type Direct = HashMap<String, Vec<CapabilityFact>>;

    fn strs(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    // -- §5.1 the row comparator ---------------------------------------------

    /// The first field in which two stores' rows differ, compared by resolved
    /// content (never by `ResId`), or `None` when every row is equal.
    fn rows_diff(a: &ConeDerivedStore, b: &ConeDerivedStore) -> Option<String> {
        rows_diff_reach(a, b, None)
    }

    /// [`rows_diff`], with `b`'s [`MAY_PENDING_INCONSISTENT`] bit read from `b_reach` when given
    /// (the oracle's own reach, [`oracle_mark_reach`]: the fold never sets that bit). Then `b` is
    /// a raw fold, which may know fewer parameters, never more: it holds one fact per
    /// [`inherited_fact_key`], and a key names no parameter. What it lacks,
    /// [`OpenRoutes::too_little_through`] checks.
    fn rows_diff_reach(
        a: &ConeDerivedStore,
        b: &ConeDerivedStore,
        b_reach: Option<&HashSet<String>>,
    ) -> Option<String> {
        if a.row_ids() != b.row_ids() {
            return Some(format!("row ids: {:?} vs {:?}", a.row_ids(), b.row_ids()));
        }
        let ids = a.row_ids();
        let (a, b) = (a.code_only(), b.code_only());
        let b_flags = |id: &str| match b_reach {
            Some(reach) => {
                let bit = if reach.contains(id) {
                    MAY_PENDING_INCONSISTENT
                } else {
                    0
                };
                (b.flags_of(id) & !MAY_PENDING_INCONSISTENT) | bit
            }
            None => b.flags_of(id),
        };
        // ENG-762: no fact sets a configured reach bit, so a fold of facts has none to compare.
        let reach = crate::engine::l4::cone_derived::CONFIGURED_REACH;
        let through_differs = |id: &str| {
            let (a, b) = (a.through_of(id), b.through_of(id));
            let within = |x: &[u32], y: &[u32]| x.iter().all(|i| y.contains(i));
            match b_reach {
                None => a != b,
                Some(_) => {
                    !within(&b.0, &a.0)
                        || !within(&b.1, &a.1)
                        || !a.2.iter().all(|t| b.2.contains(t))
                }
            }
        };
        for id in ids {
            let field = if a.flags_of(id) & !reach != b_flags(id) & !reach {
                "flags_of"
            } else if a.writes_tables_of(id) != b.writes_tables_of(id) {
                "writes_tables_of"
            } else if a.writes_physical_tables_of(id) != b.writes_physical_tables_of(id) {
                "writes_physical_tables_of"
            } else if a.physical_table_write_ops_of(id) != b.physical_table_write_ops_of(id) {
                "physical_table_write_ops_of"
            } else if a.fresh_key_insert_only_tables_of(id) != b.fresh_key_insert_only_tables_of(id)
            {
                "fresh_key_insert_only_tables_of"
            } else if a.physical_table_reads_of(id) != b.physical_table_reads_of(id) {
                "physical_table_reads_of"
            } else if a.publishes_events_of(id) != b.publishes_events_of(id) {
                "publishes_events_of"
            } else if a.kinds_of(id) != b.kinds_of(id) {
                "kinds_of"
            } else if through_differs(id) {
                "through_of"
            } else {
                continue;
            };
            // The exact text `rows_comparator_sees_each_field` pins: no flag dump (it broke that test).
            return Some(format!("{id}: {field} differs"));
        }
        None
    }

    /// The oracle for [`MAY_PENDING_INCONSISTENT`]: the routines that may return with a table
    /// marked (a literal `Consistent(false)` left open: `mark_open_at`, the seed's definition) and
    /// every caller that reaches one, by a plain BFS of its own over the cone's raw typed edges.
    /// It restates the edge rules instead of calling production's: every edge with a target is
    /// followed, except one whose site is dead (every row holding that site marks it
    /// unreachable) and one that is a checked `Codeunit.Run` (the run's own transaction ends the
    /// mark). No SCC, no condensation, no shared reach code.
    fn oracle_mark_reach(typed: &[TypedEdge], routines: &[ModelRoutine]) -> HashSet<String> {
        // The edge kinds whose `callsite_id` names a call site of the caller's row.
        const CALL_SITE_KINDS: [&str; 5] = [
            "direct-call",
            "variable-typed-call",
            "interface-dispatch",
            "object-run-resolved",
            "dependency-export",
        ];
        let dead = |from: &str, site: &str| {
            let mut holding = routines
                .iter()
                .filter(|r| r.id == from)
                .filter_map(|r| {
                    let cc = r
                        .call_sites
                        .iter()
                        .find(|c| c.id == site || c.operation_id == site)
                        .map(|c| c.control_context.as_deref())
                        .or_else(|| {
                            r.operation_sites
                                .iter()
                                .find(|o| o.id == site)
                                .map(|o| o.control_context.as_deref())
                        })?;
                    Some(r.site_is_dead_marked(cc))
                })
                .peekable();
            holding.peek().is_some() && holding.all(|d| d)
        };
        let checked_run = |from: &str, site: &str, to: &str| {
            let callee = routines.iter().find(|r| r.id == to);
            routines
                .iter()
                .filter(|r| r.id == from)
                .flat_map(|r| r.call_sites.iter())
                .filter(|c| c.id == site)
                .any(|c| {
                    c.checked_run
                        || match &c.callee {
                            PCallee::ObjectRun { object_kind, .. } => {
                                object_kind == "Codeunit" && c.object_run_return_used == Some(true)
                            }
                            PCallee::Member { method, .. } => {
                                method.eq_fold_identifier("run")
                                    && !c.in_statement_position
                                    && callee.is_some_and(|t| {
                                        t.kind == "trigger" && t.name.eq_fold_identifier("onrun")
                                    })
                            }
                            _ => false,
                        }
                })
        };
        let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
        for e in typed {
            // An unresolved run names no target routine. A configured arm is not followed: the
            // engine sets this bit over code routes only, on purpose (ENG-762), since a mark an
            // arm may leave is no answer about the code.
            if e.kind == "object-run-unresolved" || e.configured {
                continue;
            }
            let Some(to) = e.to.as_deref() else { continue };
            let site = e.callsite_id.as_deref().or(e.operation_id.as_deref());
            if site.is_some_and(|s| dead(&e.from, s)) {
                continue;
            }
            let call_site = e
                .callsite_id
                .as_deref()
                .filter(|_| CALL_SITE_KINDS.contains(&e.kind.as_str()));
            if call_site.is_some_and(|s| checked_run(&e.from, s, to)) {
                continue;
            }
            callers.entry(to).or_default().push(e.from.as_str());
        }
        let mut reach: HashSet<String> = HashSet::new();
        let mut queue: Vec<&str> = Vec::new();
        for r in routines {
            if crate::engine::l5::pending_writes::mark_open_at(r, None, true)
                && reach.insert(r.id.clone())
            {
                queue.push(r.id.as_str());
            }
        }
        while let Some(x) = queue.pop() {
            for &c in callers.get(x).map_or(&[][..], Vec::as_slice) {
                if reach.insert(c.to_string()) {
                    queue.push(c);
                }
            }
        }
        reach
    }

    fn assert_rows_equal(label: &str, a: &ConeDerivedStore, b: &ConeDerivedStore) {
        if let Some(d) = rows_diff(a, b) {
            panic!("{label}: {d}");
        }
    }

    type Rows<'a> = Vec<(&'a str, Vec<CapabilityFact>)>;

    /// One store from hand-built rows, each `begin_routine` → fold → finish.
    fn store(rows: &[(&str, Vec<CapabilityFact>)]) -> ConeDerivedStore {
        let mut b = ConeDerivedBuilder::default();
        for (id, facts) in rows {
            b.begin_routine();
            for f in facts {
                b.fold_fact(f);
            }
            b.finish_routine(id);
        }
        b.finish()
    }

    /// §5.1: eight pairs, each differing in one thing; the comparator panics
    /// on each and names the field (or "row ids"). Equal stores pass.
    #[test]
    fn rows_comparator_sees_each_field() {
        let phys = |op: &'static str, t: &str| fact("X", op, "table", Some(t));
        let fresh = |t: &str| CapabilityFact {
            witness_operation_id: Some("cs/media".into()),
            ..phys("insert", t)
        };
        let tmp = |op: &'static str, t: &str| temp_fact("X", op, t, "known", Some(true));
        let commit = fact("X", "commit", "transaction", None);
        let publish = |e: &str| fact("X", "publish", "event", Some(e));
        let unnamed = |state: &'static str, temp: Option<bool>| CapabilityFact {
            resource_id: None,
            ..temp_fact("X", "insert", "t/A", state, temp)
        };
        let through = |index: u32| {
            let mut f = temp_fact("X", "insert", "t/A", "parameter-dependent", None);
            if let Some(CapabilityExtra::Table { temp_state, .. }) = &mut f.extra {
                temp_state.as_mut().unwrap().parameter_index = Some(index);
            }
            f
        };
        let pairs: Vec<(&str, Rows, Rows)> = vec![
            (
                "flags_of",
                vec![("X", vec![commit.clone()])],
                vec![("X", vec![])],
            ),
            (
                "writes_tables_of",
                vec![("X", vec![tmp("insert", "t/A"), tmp("insert", "t/B")])],
                vec![("X", vec![tmp("insert", "t/A")])],
            ),
            (
                "writes_physical_tables_of",
                vec![("X", vec![phys("insert", "t/A"), tmp("insert", "t/B")])],
                vec![("X", vec![tmp("insert", "t/A"), phys("insert", "t/B")])],
            ),
            (
                "physical_table_write_ops_of",
                vec![("X", vec![phys("insert", "t/A")])],
                vec![("X", vec![phys("modify", "t/A")])],
            ),
            (
                "fresh_key_insert_only_tables_of",
                vec![("X", vec![fresh("t/A")])],
                vec![("X", vec![phys("insert", "t/A")])],
            ),
            (
                "physical_table_reads_of",
                vec![("X", vec![phys("read", "t/R")])],
                vec![("X", vec![phys("read", "t/S")])],
            ),
            (
                "publishes_events_of",
                vec![("X", vec![publish("e/1")])],
                vec![("X", vec![publish("e/2")])],
            ),
            // ENG-949: the same write on an unknown table, surely not temporary against not known.
            (
                "kinds_of",
                vec![("X", vec![unnamed("known", Some(false))])],
                vec![("X", vec![unnamed("unknown", None)])],
            ),
            // ENG-1026: the same write through another parameter.
            (
                "through_of",
                vec![("X", vec![through(0)])],
                vec![("X", vec![through(1)])],
            ),
            (
                "row ids",
                vec![("X", vec![phys("insert", "t/A")])],
                vec![("X", vec![phys("insert", "t/A")]), ("Y", vec![])],
            ),
        ];
        for (field, a, b) in &pairs {
            let (sa, sb) = (store(a), store(b));
            // Positive control: each side equals its own rebuild.
            assert_rows_equal("control", &sa, &store(a));
            assert_rows_equal("control", &sb, &store(b));
            // A neutral label: the field must come from the diagnostic itself.
            let msg = catch_unwind(AssertUnwindSafe(|| assert_rows_equal("pair", &sa, &sb)))
                .err()
                .map(|p| {
                    p.downcast_ref::<String>()
                        .cloned()
                        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default()
                });
            match msg {
                Some(m) => assert!(
                    if *field == "row ids" {
                        m.starts_with("pair: row ids: ")
                    } else {
                        m == format!("pair: X: {field} differs")
                    },
                    "pair {field}: the comparator panicked naming something else: {m}"
                ),
                None => panic!("pair {field}: the comparator did not panic"),
            }
        }
    }

    // -- helpers over synthetic graphs ----------------------------------------

    fn compose(
        typed: &[TypedEdge],
        nodes: &[String],
        direct_in: &Direct,
        mode: ConeScope,
    ) -> ConeOutcome {
        compose_cone_over_graph(
            typed,
            &PlatformSites::default(),
            nodes,
            direct_in,
            &HashMap::new(),
            &[],
            mode,
        )
    }

    /// The oracle store (7b §4.7): per routine, F(its raw-only inherited Vec
    /// ∪ its raw direct facts).
    fn raw_fold(raw: &ConeOutcome, direct_in: &Direct) -> ConeDerivedStore {
        let mut b = ConeDerivedBuilder::default();
        for (id, r) in raw.raw.code_only().iter() {
            let r = r.materialize();
            b.fold_routine(id, r.iter().chain(direct_in.get(id).into_iter().flatten()));
        }
        b.finish()
    }

    /// The production path (`raw: WitnessScope::None`), the raw-only
    /// (`derived: false`) witness engine, and
    /// the oracle store folded from the latter.
    fn derived_and_raw_fold(
        typed: &[TypedEdge],
        nodes: &[String],
        direct_in: &Direct,
    ) -> (ConeOutcome, ConeOutcome, ConeDerivedStore) {
        let new = compose(typed, nodes, direct_in, scope_of::derived_only());
        let raw = compose(typed, nodes, direct_in, scope_of::raw_only());
        let oracle = raw_fold(&raw, direct_in);
        (new, raw, oracle)
    }

    fn insert(subject: &str, t: &str) -> CapabilityFact {
        fact(subject, "insert", "table", Some(t))
    }

    const TABLE_FLAGS: u16 = TOUCHES_TABLE | TOUCHES_PHYSICAL_TABLE;

    /// T1's graph: A <-> B (one SCC), B -> C; A writes `t/A`, B publishes
    /// `e/B`, C writes `t/C`.
    fn t1_graph() -> (Vec<TypedEdge>, Vec<String>, Direct) {
        let typed = vec![
            call_edge("A", "B", "cs/AB"),
            call_edge("B", "A", "cs/BA"),
            call_edge("B", "C", "cs/BC"),
        ];
        let direct: Direct = [
            ("A".to_string(), vec![insert("A", "t/A")]),
            (
                "B".to_string(),
                vec![fact("B", "publish", "event", Some("e/B"))],
            ),
            ("C".to_string(), vec![insert("C", "t/C")]),
        ]
        .into();
        (typed, strs(&["A", "B", "C"]), direct)
    }

    // -- T1 -------------------------------------------------------------------

    /// §5.2 T1: hand-stated rows over A <-> B, B -> C.
    #[test]
    fn scc_set_rows_hand_stated() {
        let (typed, nodes, direct) = t1_graph();
        let (new, _raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        assert_eq!(
            new.stats.recursive_sccs, 1,
            "precondition: one recursive SCC, {{A, B}}"
        );
        let d = new.derived.code_only();
        for m in ["A", "B"] {
            assert_eq!(d.writes_tables_of(m), ["t/A", "t/C"], "{m}: writes");
            assert_eq!(
                d.writes_physical_tables_of(m),
                ["t/A", "t/C"],
                "{m}: physical writes"
            );
            assert_eq!(d.publishes_events_of(m), ["e/B"], "{m}: events");
            assert_eq!(d.flags_of(m), TABLE_FLAGS, "{m}: flags");
        }
        assert_eq!(d.writes_tables_of("C"), ["t/C"], "C: writes");
        assert_eq!(d.publishes_events_of("C"), Vec::<String>::new());
        assert_eq!(d.flags_of("C"), TABLE_FLAGS, "C: flags");
        assert_rows_equal("T1", &new.derived, &oracle);
    }

    /// ENG-464: a fresh-key insert (N, near) and an ordinary insert (T, farther) on one table
    /// share a key; the merged fact is fresh only when every merged witness is. Singleton
    /// path: S -> Hub, Hub -> N, Hub -> F -> T. Recursive path: R1 <-> R2, R1 -> N, R2 -> F.
    /// Direct: D does both itself, P -> D. Every caller of both is not fresh-only, N alone is,
    /// and the derived rows equal the raw fold's. Breaks: `reduce_candidates` ignores
    /// freshness -> `S` fresh-only; `candidate_wins` ignores it -> `Hub (raw)` fresh-only;
    /// `dedup_direct` ignores it -> `P` fresh-only (D's fresh witness sorts first).
    #[test]
    fn a_fresh_key_insert_merges_as_an_and_on_both_paths() {
        let fresh_of = |s: &str| CapabilityFact {
            witness_operation_id: Some(format!("{s}/cs1/media")),
            ..insert(s, "t/M")
        };
        let plain_of = |s: &str| CapabilityFact {
            witness_operation_id: Some(format!("{s}/op1")),
            ..insert(s, "t/M")
        };
        let (fresh, plain) = (fresh_of("N"), plain_of("T"));
        let typed = vec![
            call_edge("S", "Hub", "cs/S"),
            call_edge("Hub", "N", "cs/HN"),
            call_edge("Hub", "F", "cs/HF"),
            call_edge("F", "T", "cs/FT"),
            call_edge("R1", "R2", "cs/R12"),
            call_edge("R2", "R1", "cs/R21"),
            call_edge("R1", "N", "cs/R1N"),
            call_edge("R2", "F", "cs/R2F"),
            call_edge("P", "D", "cs/PD"),
        ];
        let direct: Direct = [
            ("N".to_string(), vec![fresh]),
            ("T".to_string(), vec![plain]),
            ("D".to_string(), vec![plain_of("D"), fresh_of("D")]),
        ]
        .into();
        let nodes = strs(&["S", "Hub", "N", "F", "T", "R1", "R2", "P", "D"]);
        let (new, _raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        let d = new.derived.code_only();
        let m = BTreeSet::from(["t/M".to_string()]);
        assert_eq!(d.fresh_key_insert_only_tables_of("N"), m, "N");
        for r in ["S", "Hub", "F", "T", "R1", "R2", "P", "D"] {
            assert!(d.fresh_key_insert_only_tables_of(r).is_empty(), "{r}");
            assert!(
                oracle
                    .code_only()
                    .fresh_key_insert_only_tables_of(r)
                    .is_empty(),
                "{r} (raw)"
            );
        }
        assert_rows_equal("ENG-464 AND", &new.derived, &oracle);
    }

    // -- helpers over inline AL -----------------------------------------------

    /// Compose over the det cone's exact inputs ([`det_cone_inputs`]).
    fn compose_model(m: &Model, rel: &ExecRelation, mode: ConeScope) -> ConeOutcome {
        let i = det_cone_inputs(m, rel);
        compose_cone_over_graph(
            rel.cone(),
            &rel.unknown_facts().platform,
            &i.nodes,
            &i.direct_full,
            &i.coverage_in,
            &m.workspace.routines,
            mode,
        )
    }

    /// [`derived_and_raw_fold`] over a model's det cone inputs.
    fn derived_and_raw_fold_model(
        m: &Model,
        rel: &ExecRelation,
    ) -> (ConeOutcome, ConeOutcome, ConeDerivedStore) {
        let new = compose_model(m, rel, scope_of::derived_only());
        let raw = compose_model(m, rel, scope_of::raw_only());
        let oracle = raw_fold(&raw, &det_cone_inputs(m, rel).direct_full);
        (new, raw, oracle)
    }

    /// The id of the one routine named `name`.
    fn routine_id(m: &Model, name: &str) -> String {
        let ids: Vec<&str> = m
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == name)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(ids.len(), 1, "fixture: one routine {name}, got {ids:?}");
        ids[0].to_string()
    }

    /// The resource id the model gives table `name` (a fixture input).
    fn table_id(m: &Model, name: &str) -> String {
        let ids: Vec<&str> = m
            .workspace
            .tables
            .iter()
            .filter(|t| t.name == name)
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids.len(), 1, "fixture: one table {name}, got {ids:?}");
        ids[0].to_string()
    }

    /// The producer solve's non-seed states at routine `id`.
    fn non_seed_states(pd: &super::super::pd_solve::ConeArena, id: &str) -> usize {
        pd.by_routine
            .get(id)
            .map_or(0, |v| v.iter().filter(|&&s| !pd.states[s].seed).count())
    }

    // -- T3, T3b --------------------------------------------------------------

    const T3_SRC: &str = r#"
codeunit 50100 C
{
    procedure W(Flag: Boolean; var R: Record Cust)
    begin
        if Flag then
            R.Insert();
    end;

    procedure Q(Flag: Boolean)
    var
        R: Record Cust;
    begin
        W(Flag, R);
        P();
    end;

    procedure P()
    begin
        Q(false);
    end;
}
"#;

    /// §5.4 T3: P and Q form one SCC; Q holds a physical state of W's
    /// producer under `[Q.Flag = true]`, and P's literal `false` contradicts
    /// it, so the members' own entries differ.
    #[test]
    fn scc_set_keeps_own_entries_per_member() {
        let m = model(T3_SRC);
        let rel = ExecRelation::single_app(&m);
        let (q, p, cust) = (
            routine_id(&m, "Q"),
            routine_id(&m, "P"),
            table_id(&m, "Cust"),
        );
        let (new, _raw, oracle) = derived_and_raw_fold_model(&m, &rel);
        assert!(
            non_seed_states(&new.pd_solution, &q) >= 1,
            "precondition: Q holds a state of W's producer"
        );
        assert_eq!(
            non_seed_states(&new.pd_solution, &p),
            0,
            "precondition: P's Q(false) contradicts W's guard"
        );
        assert_eq!(
            new.stats.own_entries_recursive, 1,
            "own entries of the recursive members (Q's state of W's producer)"
        );
        assert_eq!(
            new.derived.code_only().writes_physical_tables_of(&q),
            [cust],
            "Q's row"
        );
        assert_eq!(
            new.derived.code_only().writes_physical_tables_of(&p),
            Vec::<String>::new(),
            "P's row"
        );
        assert_rows_equal("T3", &new.derived, &oracle);
    }

    // -- T4 -------------------------------------------------------------------

    const T4_SRC: &str = r#"
codeunit 50100 C
{
    var
        Rec2: Record Cust;

    procedure A()
    begin
        B();
    end;

    procedure B()
    begin
        G(true);
        A();
    end;

    procedure G(Flag: Boolean)
    begin
        if Flag then
            Rec2.Modify();
    end;

    procedure N()
    begin
        G(false);
    end;

    procedure M()
    begin
        G(true);
    end;
}
"#;

    /// §5.5 T4: the recursive SCC {A, B} reaches G's guarded write; its set
    /// merges G's frame-bound entry with its base key.
    #[test]
    fn scc_set_carries_guarded_successor_entries() {
        let m = model(T4_SRC);
        let rel = ExecRelation::single_app(&m);
        let cust = table_id(&m, "Cust");
        let [a, b, n, mm] = ["A", "B", "N", "M"].map(|r| routine_id(&m, r));
        let (new, _raw, oracle) = derived_and_raw_fold_model(&m, &rel);
        assert_eq!(
            new.derived.code_only().writes_tables_of(&n),
            Vec::<String>::new(),
            "precondition: N's G(false) contradicts the guard, so G's entry is guarded"
        );
        assert_eq!(
            new.derived.code_only().writes_tables_of(&mm),
            std::slice::from_ref(&cust),
            "precondition: M's G(true) satisfies it"
        );
        for (name, id) in [("A", &a), ("B", &b)] {
            assert_eq!(
                new.derived.code_only().writes_tables_of(id),
                std::slice::from_ref(&cust),
                "{name}: the T2 write"
            );
        }
        assert_rows_equal("T4", &new.derived, &oracle);
    }

    /// ENG-762: [`OpenRoutes`]: a literal that contradicts the guard and a temporary record close
    /// a route, also behind a cycle and through a routine that passes the value on. A value not
    /// known, one the routine sets itself and one it hands out by `var` close none.
    ///
    /// Break: let a contradicted edge through (`None` keeps the state) -> `No` is reached.
    #[test]
    fn open_routes_stop_at_a_contradicted_guard_and_a_temporary_record() {
        const SRC: &str = r#"
codeunit 50101 "Routes"
{
    procedure Loop(Flag: Boolean)
    begin
        Write(Flag);
        Loop(Flag);
    end;

    procedure Write(Flag: Boolean)
    var
        C: Record "Cust";
    begin
        if Flag then
            C.Modify();
    end;

    procedure No()
    begin
        Loop(false);
    end;

    procedure Yes()
    begin
        Loop(true);
    end;

    procedure Maybe(Flags: Dictionary of [Integer, Boolean])
    begin
        Loop(Flags.Get(1));
    end;

    procedure Reassigned(Flag: Boolean)
    begin
        Flag := not Flag;
        Loop(Flag);
    end;

    procedure ReassignedRoot()
    begin
        Reassigned(false);
    end;

    procedure Changed(Flag: Boolean)
    begin
        Change(Flag);
        Loop(Flag);
    end;

    procedure Change(var Flag: Boolean)
    begin
        Flag := true;
    end;

    procedure ChangedRoot()
    begin
        Changed(false);
    end;

    procedure Kept(Flag: Boolean)
    begin
        Loop(Flag);
    end;

    procedure KeptRoot()
    begin
        Kept(false);
    end;

    procedure Put(var C: Record "Cust")
    begin
        C.Insert();
    end;

    procedure Temp()
    var
        TempC: Record "Cust" temporary;
    begin
        Put(TempC);
    end;

    procedure Real()
    var
        C: Record "Cust";
    begin
        Put(C);
    end;
}
"#;
        let m = model(SRC);
        let rel = ExecRelation::single_app(&m);
        let i = det_cone_inputs(&m, &rel);
        let unions = crate::program::model::projection::merged_site_rows(&m.workspace.routines);
        let routes = OpenRoutes::over(&m, &unions, &rel, &i, rel.cone());
        let cust = table_id(&m, "Cust");
        let names = |op| {
            let (ids, _) = routes.reached(&(op, cust.clone()));
            let named = (m.workspace.routines.iter()).filter(|r| ids.contains(r.id.as_str()));
            named.map(|r| r.name.as_str()).collect::<BTreeSet<_>>()
        };
        // Not `No`, `KeptRoot`; not `Temp`.
        let modify = [
            "Changed",
            "ChangedRoot",
            "Kept",
            "Loop",
            "Maybe",
            "Reassigned",
            "ReassignedRoot",
            "Write",
            "Yes",
        ];
        assert_eq!(names("modify"), BTreeSet::from(modify));
        assert_eq!(names("insert"), BTreeSet::from(["Put", "Real"]));
    }

    // -- T11 ------------------------------------------------------------------

    /// §5.5b T11: `nodes = [A, C]`, edges A -> B, B -> A, B -> C; B is in the
    /// SCC but not in `nodes`, so it gets no row.
    #[test]
    fn scc_set_skips_members_outside_nodes() {
        let typed = vec![
            call_edge("A", "B", "cs/AB"),
            call_edge("B", "A", "cs/BA"),
            call_edge("B", "C", "cs/BC"),
        ];
        let nodes = strs(&["A", "C"]);
        let direct: Direct = [
            ("B".to_string(), vec![insert("B", "t/B")]),
            ("C".to_string(), vec![insert("C", "t/C")]),
        ]
        .into();
        let (new, _raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        assert_eq!(
            new.stats.recursive_members_all, 2,
            "precondition: Tarjan puts A and B in one SCC"
        );
        assert_eq!(
            new.stats.recursive_members_emitted, 1,
            "precondition: only A is in nodes"
        );
        assert_eq!(
            new.derived.row_ids(),
            ["A", "C"].into_iter().collect::<BTreeSet<&str>>()
        );
        assert_eq!(
            new.derived.code_only().writes_tables_of("A"),
            ["t/C"],
            "A reaches t/C through B"
        );
        assert_rows_equal("T11", &new.derived, &oracle);
    }

    // -- T10 ------------------------------------------------------------------

    /// §5.9 T10: one 3-member root SCC, one non-root self-loop, one
    /// non-recursive singleton.
    #[test]
    fn compose_stats_counts_scc_shapes() {
        let typed = vec![
            call_edge("X", "Y", "cs/XY"),
            call_edge("Y", "Z", "cs/YZ"),
            call_edge("Z", "X", "cs/ZX"),
            call_edge("Z", "L", "cs/ZL"),
            call_edge("L", "L", "cs/LL"),
            call_edge("L", "S", "cs/LS"),
        ];
        let nodes = strs(&["X", "Y", "Z", "L", "S"]);
        let out = compose(&typed, &nodes, &HashMap::new(), scope_of::derived_only());
        let s = out.stats;
        assert_eq!(s.recursive_sccs, 2, "recursive_sccs");
        assert_eq!(s.recursive_members_all, 4, "recursive_members_all");
        assert_eq!(s.recursive_roots, 1, "recursive_roots");
        assert_eq!(s.self_loops, 1, "self_loops");
        assert_eq!(s.size_hist, [1, 0, 1, 0, 0], "size_hist");
        assert_eq!(s.recursive_members_emitted, 4, "recursive_members_emitted");
        assert_eq!(s.max_recursive_members, 3, "max_recursive_members");
        assert_eq!(
            s.member_walks, 0,
            "member_walks (raw: WitnessScope::None folds the sets)"
        );
        assert_eq!(
            (s.scc_sets_built, s.scc_sets_borrowed),
            (1, 1),
            "one set built (the root), one borrowed (the self-loop)"
        );
    }

    // -- T7', T8': the oracle over fixtures and CDO ----------------------------

    /// T7'/T8''s classes, summed over the compositions checked (§5.8), from the
    /// new path's [`ComposeStats`]: the cone's own counts, no second walk.
    #[derive(Default, Debug)]
    struct Classes {
        compositions: usize,
        routines: usize,
        self_loops: u64,
        multi_member: u64,
        roots: u64,
        non_roots: u64,
        with_successor: u64,
        with_guarded_successor: u64,
        members_with_own_entry: u64,
        /// #160 step 7b: memo builds summed (asserted `> 0` over T7''s corpus
        /// and on T8''s CDO cross-app universe, never per composition).
        closed_memo_builds: u64,
        /// ENG-762: the recursive members of the graph with its arms ([`check_arms`]), and the
        /// routines that have a conditional write, read or event.
        members_with_arms: u64,
        conditional_routines: usize,
        /// ENG-762: the effects only the graph with its arms has, in some routine.
        closed: Vec<Item>,
    }

    impl Classes {
        fn add(&mut self, s: &ComposeStats, routines: usize) {
            self.compositions += 1;
            self.routines += routines;
            self.self_loops += s.self_loops;
            self.multi_member += s.recursive_sccs - s.self_loops;
            self.roots += s.recursive_roots;
            self.non_roots += s.recursive_sccs - s.recursive_roots;
            self.with_successor += s.with_successor;
            self.with_guarded_successor += s.with_guarded_successor;
            self.members_with_own_entry += s.members_with_own_entry;
            self.closed_memo_builds += s.closed_memo_builds;
        }

        fn line(&self) -> String {
            format!(
                "self-loops {} multi-member {} roots {} non-roots {} with-successor {} with-guarded-successor {} members-with-own-entry {} closed-memo-builds {}",
                self.self_loops,
                self.multi_member,
                self.roots,
                self.non_roots,
                self.with_successor,
                self.with_guarded_successor,
                self.members_with_own_entry,
                self.closed_memo_builds
            )
        }
    }

    /// #160 step 7b §4.7 T7'/T8': one model, `DerivedOnly` on the production
    /// path against the fold of the streamed `RawOnly` Vec plus `direct_raw`,
    /// per routine; counts classes and returns the production path's stats.
    /// Survives step 6 (no `Both`, no second derived path).
    fn check_model(
        m: &Model,
        rel: &ExecRelation,
        where_: &str,
        classes: &mut Classes,
        failures: &mut Vec<String>,
    ) -> ComposeStats {
        let i = det_cone_inputs(m, rel);
        // Side by side: each is a raw fold of the whole graph, minutes on CDO.
        let (stats, arms_failures) = std::thread::scope(|s| {
            let arms = s.spawn(|| {
                let mut failures = Vec::new();
                let has_arms = !m.calls.configured.sites.is_empty();
                let of = has_arms.then(|| check_arms(m, rel, &i, where_, &mut failures));
                (of, failures)
            });
            let (stats, _) = check_graph(m, rel, &i, rel.cone(), where_, failures);
            let (of, arms_failures) = arms.join().expect("the graph with its arms");
            if let Some((members, conditional, closed)) = of {
                classes.members_with_arms += members;
                classes.conditional_routines += conditional;
                classes.closed.extend(closed);
            }
            (stats, arms_failures)
        });
        failures.extend(arms_failures);
        classes.add(&stats, i.nodes.len());
        stats
    }

    /// ENG-762: the cone above leaves the configured dispatch's arms out, so the same oracle
    /// also runs over the graph WITH them (the marks cleared): every routine and cycle the
    /// oracle covered before the arms were cut. Then the conditional class itself, for every
    /// routine of the production composition (the model's configured sites given): its code row
    /// is within the raw fold of that whole graph, and what that fold has beyond the code row and
    /// the conditional rows has no open route ([`OpenRoutes`]). The conditional rows may hold more
    /// than the fold: each arm is read in its own frame, without the call's arguments. Returns the
    /// recursive members of that graph, the routines with a conditional row, and the effects only
    /// that graph has.
    fn check_arms(
        m: &Model,
        rel: &ExecRelation,
        i: &crate::engine::l5::detector_context::DetConeInputs,
        where_: &str,
        failures: &mut Vec<String>,
    ) -> (u64, usize, Vec<Item>) {
        let whole_edges: Vec<TypedEdge> = rel
            .cone()
            .iter()
            .map(|e| TypedEdge {
                configured: false,
                ..e.clone()
            })
            .collect();
        let at = format!("{where_} (with arms)");
        let (stats, whole) = check_graph(m, rel, i, &whole_edges, &at, failures);
        let mut conditional_routines = 0;
        let split = compose_cone_over_graph_retained(
            rel.cone(),
            &rel.unknown_facts().platform,
            &m.calls.configured,
            &i.nodes,
            &i.direct_full,
            &i.coverage_in,
            &m.workspace.routines,
            scope_of::derived_only(),
            PdRetain::No,
            1,
        )
        .derived;
        let whole = whole.code_only();
        let crate::engine::l4::cone_derived::CodeAndArms { code, arms } = split.code_and_arms();
        let items = |writes: BTreeMap<String, Vec<&'static str>>, reads, events| {
            let writes = (writes.into_iter()).flat_map(|(t, ops)| {
                let of = move |op| (op, t.clone());
                ops.into_iter().map(of).collect::<Vec<Item>>()
            });
            let named = |op, ids: Vec<String>| ids.into_iter().map(move |r| (op, r));
            let out = writes.chain(named("read", reads));
            out.chain(named("publish", events)).collect::<BTreeSet<_>>()
        };
        let start = std::time::Instant::now();
        let unions = crate::program::model::projection::merged_site_rows(&m.workspace.routines);
        let routes = OpenRoutes::over(m, &unions, rel, i, &whole_edges);
        drop(whole_edges);
        // ENG-1026: a table the code touches only through parameters and no conditional row names has
        // no other route with the arms either. On the pinned project alone there is nothing to
        // compare: its dispatcher is in Base App.
        let said = |id: &str| {
            let Some(mut o) = code.only_through_parameters(id) else {
                return Default::default();
            };
            let in_arms = arms.conditional_physical_writes_of(id);
            o.writes.retain(|t| !in_arms.contains_key(t));
            for t in arms.conditional_physical_reads_of(id) {
                o.reads.remove(&t);
            }
            let unnamed = o.unnamed_write.then(String::new);
            [
                (o.read.to_vec(), o.reads.into_iter().collect()),
                (
                    o.written.to_vec(),
                    o.writes.into_iter().chain(unnamed).collect(),
                ),
            ]
        };
        let (wrong, _) = routes.too_little_through(said, true);
        failures.extend(wrong.into_iter().map(|w| format!("{at}, both: {w}")));
        // What the whole graph has beyond the two lists, and the conditional rows beyond it:
        // how many routines each.
        let mut closed: BTreeMap<Item, BTreeSet<&str>> = BTreeMap::new();
        let mut more: BTreeMap<Item, usize> = BTreeMap::new();
        for id in split.row_ids() {
            let conditional = items(
                arms.conditional_physical_writes_of(id)
                    .into_iter()
                    .collect(),
                arms.conditional_physical_reads_of(id),
                arms.conditional_events_of(id),
            );
            conditional_routines += usize::from(!conditional.is_empty());
            let of = |c: crate::engine::l4::cone_derived::CodeCone<'_>| {
                items(
                    c.physical_table_write_ops_of(id),
                    c.physical_table_reads_of(id),
                    c.publishes_events_of(id),
                )
            };
            let (code, whole) = (of(code), of(whole));
            for (op, r) in code.difference(&whole) {
                failures.push(format!(
                    "{at}: {id}: code has {op} {r}, the whole graph not"
                ));
            }
            for item in conditional.difference(&whole) {
                *more.entry(item.clone()).or_default() += 1;
            }
            for item in &whole - &(&code | &conditional) {
                closed.entry(item).or_default().insert(id);
            }
        }
        for (item, without) in &closed {
            let (reached, mut shut) = routes.reached(item);
            for id in without.iter().filter(|id| reached.contains(**id)) {
                failures.push(format!(
                    "{at}: {id}: an open route runs {} {}, and neither list has it",
                    item.0, item.1
                ));
            }
            shut.retain(|(from, _)| without.contains(from));
            println!(
                "{at}: only the whole graph has {item:?}: {} routines; the edges into them that \
                 close it: {shut:#?}",
                without.len()
            );
        }
        println!(
            "{at}: {} effects are conditional beyond the whole graph, in up to {} routines; the \
             lists and routes took {:.1?}",
            more.len(),
            more.values().max().unwrap_or(&0),
            start.elapsed()
        );
        let members = stats.recursive_members_emitted;
        (members, conditional_routines, closed.into_keys().collect())
    }

    /// A physical write `(insert | modify | delete, table)`, a read `(read, table)` or an event
    /// `(publish, event)`.
    type Item = (&'static str, String);

    /// A routine, how it reaches the effect's record, and the guard values that takes.
    type RouteState<'s> = (
        &'s str,
        crate::engine::l4::summary::TempState,
        Vec<crate::engine::l4::param_guard::Req>,
    );

    /// Parameters, and the tables touched only through them.
    type ThroughSaid = (Vec<u32>, Vec<String>);

    /// ENG-762: which routines run an effect on a route no argument closes, over the graph with
    /// its arms. The fold cannot say: inside a cycle it drops the guards and the temporary
    /// states it cannot anchor, so the whole graph, whose largest cycle only the arms close,
    /// holds effects no call reaches. This walks back from the effect call by call, each state
    /// (routine, temporary state, guard values) once, by the cone's own edge step
    /// ([`crate::engine::l4::pd_solve::cross_edge`]), where a value not known closes nothing.
    struct OpenRoutes<'a> {
        i: &'a crate::engine::l5::detector_context::DetConeInputs,
        /// The edges by callee, each with its caller.
        callers: HashMap<String, Vec<(String, TypedOutEdge)>>,
        frames: HashMap<String, crate::engine::l4::param_guard::FrameGuards>,
        rows: HashMap<&'a str, &'a ModelRoutine>,
    }

    impl<'a> OpenRoutes<'a> {
        /// `unions` is the model's `merged_site_rows`. The rows are borrowed (ENG-1103): a copy
        /// would hold every routine of the model twice.
        fn over(
            m: &'a Model,
            unions: &'a [ModelRoutine],
            rel: &ExecRelation,
            i: &'a crate::engine::l5::detector_context::DetConeInputs,
            edges: &[TypedEdge],
        ) -> Self {
            let routines = &m.workspace.routines;
            let graph = build_typed_edge_graph(edges, &i.nodes, &DeadSites::of(routines));
            let rows = crate::program::model::projection::by_id_with_site_unions(routines, unions);
            let frames = guard_frames(&graph, routines, &rows, &rel.unknown_facts().platform);
            let mut callers: HashMap<String, Vec<(String, TypedOutEdge)>> = HashMap::new();
            for (from, list) in graph.outgoing {
                for e in list {
                    let of = callers.entry(e.to.clone()).or_default();
                    of.push((from.clone(), e));
                }
            }
            OpenRoutes {
                i,
                callers,
                frames,
                rows,
            }
        }

        /// The routines with an open route to `item`, and the edges that closed one: the caller,
        /// and where and why.
        fn reached(&self, item: &Item) -> (HashSet<&str>, BTreeSet<(&str, String)>) {
            let mut shut = BTreeSet::new();
            let states = self.states(item, Some(&mut shut));
            (states.iter().map(|(id, _, _)| *id).collect(), shut)
        }

        /// ENG-1026: where production's row says too little of the records a caller hands over, by a
        /// walk of its own from every table fact: a parameter it does not name, or a table it calls
        /// touched only through parameters though a route reaches it another way. A row may say
        /// more: inside a cycle the fold drops the guards. `said` is the row's reads, then its
        /// writes: the parameters, and the tables touched only through them (an empty name: the
        /// writes that name none). With `only`, a parameter counts just for those tables. Returns
        /// those rows, and how many routines the walk found a parameter for.
        fn too_little_through(
            &self,
            said: impl Fn(&str) -> [ThroughSaid; 2],
            only: bool,
        ) -> (Vec<String>, usize) {
            use crate::engine::l4::cone_derived::RECORD_LINK;
            use crate::engine::l4::summary::TempState;
            use rayon::prelude::*;
            let is_write = |op: &str| write_op_bit(op).is_some();
            let named = |f: &CapabilityFact| f.resource_id.clone().unwrap_or_default();
            // Of a class (write or read) and table some fact reaches through a parameter: every op.
            let facts = || {
                (self.i.direct_full.values().flatten()).filter(|f| {
                    let link = f.resource_id.as_deref() == Some(&*RECORD_LINK);
                    f.resource_kind == "table"
                        && ((is_write(f.op) && !link)
                            || (f.op == "read" && f.resource_id.is_some()))
                })
            };
            let through: HashSet<(bool, String)> = facts()
                .filter(|f| fact_pd_index(f).is_some())
                .map(|f| (is_write(f.op), named(f)))
                .collect();
            let items: BTreeSet<Item> = facts()
                .map(|f| (f.op, named(f)))
                .filter(|(op, table)| through.contains(&(is_write(op), table.clone())))
                .collect();
            type Ways<'w> = HashMap<&'w str, BTreeSet<Option<u32>>>;
            let walk = |item| {
                let mut of: Ways<'_> = HashMap::new();
                for (id, t, _) in self.states(item, None) {
                    of.entry(id).or_default().insert(match t {
                        TempState::ParameterDependent(i) => Some(i),
                        _ => None,
                    });
                }
                (item, of)
            };
            let mut wrong = Vec::new();
            let mut with_one: HashSet<&str> = HashSet::new();
            let mut rows: HashMap<&str, [ThroughSaid; 2]> = HashMap::new();
            // 64 items at a time, so what the walks found is never all in memory at once.
            for some in Vec::from_iter(&items).chunks(64) {
                let found: Vec<(&Item, Ways<'_>)> = some.par_iter().copied().map(walk).collect();
                for ((op, table), of) in &found {
                    for (id, ways) in of {
                        let row = rows.entry(id).or_insert_with(|| said(id));
                        let (params, tables) = &row[usize::from(is_write(op))];
                        let listed = tables.contains(table);
                        for way in ways {
                            let missing = match way {
                                Some(i) => {
                                    with_one.insert(id);
                                    !params.contains(i) && (listed || !only)
                                }
                                None => listed,
                            };
                            if missing {
                                wrong
                                    .push(format!("{id}: {op} {table}: {way:?} is not in its row"));
                            }
                        }
                    }
                }
            }
            wrong.sort();
            (wrong, with_one.len())
        }

        /// Every state in which a routine reaches `item`; into `shut`, the edges that closed one.
        /// An item with an empty name is the facts that name nothing.
        fn states<'s>(
            &'s self,
            item: &Item,
            mut shut: Option<&mut BTreeSet<(&'s str, String)>>,
        ) -> HashSet<RouteState<'s>> {
            use crate::engine::l4::pd_solve::cross_edge;
            use crate::engine::l4::summary::TempState;
            let mut queue: Vec<RouteState<'s>> = Vec::new();
            for (id, facts) in &self.i.direct_full {
                for f in facts {
                    let kind = if item.0 == "publish" {
                        "event"
                    } else {
                        "table"
                    };
                    let name = f.resource_id.as_deref().unwrap_or("");
                    if (f.op, f.resource_kind, name) != (item.0, kind, item.1.as_str())
                        || fact_is_known_temp(f)
                    {
                        continue;
                    }
                    let t =
                        fact_pd_index(f).map_or(TempState::Unknown, TempState::ParameterDependent);
                    let reqs = self.frames.get(id).and_then(|g| site_reqs(g, f)).cloned();
                    queue.push((id, t, reqs.unwrap_or_default()));
                }
            }
            let mut seen: HashSet<_> = queue.iter().cloned().collect();
            while let Some((to, t, reqs)) = queue.pop() {
                for (from, e) in self.callers.get(to).map_or(&[][..], Vec::as_slice) {
                    let from = self
                        .rows
                        .get_key_value(from.as_str())
                        .map_or("", |(k, _)| *k);
                    let frame = self.frames.get(from);
                    let own = frame.zip(e.site()).and_then(|(f, s)| f.by_site.get(s));
                    let own = own.map_or(&[][..], Vec::as_slice);
                    let row = |id| self.rows.get(id).copied();
                    let (caller, callee) = (row(from), row(to));
                    match cross_edge(&t, &reqs, e, caller, callee, frame, own) {
                        next @ (Some((TempState::Known(true), _)) | None) => {
                            let Some(shut) = &mut shut else { continue };
                            let name = |r: Option<&ModelRoutine>| {
                                r.map_or(String::new(), |r| format!("{}::{}", r.object_id, r.name))
                            };
                            let call = caller.zip(e.callsite.as_ref()).and_then(|(r, s)| {
                                let c = r.call_sites.iter().find(|c| &c.id == s)?;
                                let (at, args) = (&c.source_anchor, c.argument_texts.join(", "));
                                let line = at.start_line + 1;
                                Some(format!("{}:{line} ({args})", at.source_unit_id))
                            });
                            let why = next
                                .map_or(format!("not {reqs:?}"), |_| format!("temporary, {t:?}"));
                            let (caller, callee) = (name(caller), name(callee));
                            shut.insert((
                                from,
                                format!("{caller} -> {callee}, {} {call:?}: {why}", e.kind),
                            ));
                        }
                        Some((t, reqs)) => {
                            let state = (from, t, reqs);
                            if seen.insert(state.clone()) {
                                queue.push(state);
                            }
                        }
                    }
                }
            }
            seen
        }
    }

    /// One graph: production's derived rows against the raw fold, per routine. Returns
    /// production's stats and the fold.
    fn check_graph(
        m: &Model,
        rel: &ExecRelation,
        i: &crate::engine::l5::detector_context::DetConeInputs,
        typed: &[TypedEdge],
        where_: &str,
        failures: &mut Vec<String>,
    ) -> (ComposeStats, ConeDerivedStore) {
        let new = compose_cone_over_graph(
            typed,
            &rel.unknown_facts().platform,
            &i.nodes,
            &i.direct_full,
            &i.coverage_in,
            &m.workspace.routines,
            scope_of::derived_only(),
        );
        if (new.stats.member_walks, new.stats.singleton_scans) != (0, 0) {
            failures.push(format!(
                "{where_}: DerivedOnly ran an old path (member_walks {}, singleton_scans {})",
                new.stats.member_walks, new.stats.singleton_scans
            ));
        }
        drop((new.coverage, new.pd_solution));
        let (raw, oracle) = raw_fold_hook::fold(|| {
            compose_cone_over_graph(
                typed,
                &rel.unknown_facts().platform,
                &i.nodes,
                &i.direct_full,
                &i.coverage_in,
                &m.workspace.routines,
                scope_of::raw_only(),
            )
        });
        drop(raw);
        let reach = oracle_mark_reach(typed, &m.workspace.routines);
        if let Some(d) = rows_diff_reach(&new.derived, &oracle, Some(&reach)) {
            failures.push(format!("{where_}: {d}"));
        }
        let start = std::time::Instant::now();
        // The row leaves the configured arms out, so the walk does.
        let edges: Vec<TypedEdge> = typed.iter().filter(|e| !e.configured).cloned().collect();
        let unions = crate::program::model::projection::merged_site_rows(&m.workspace.routines);
        let routes = OpenRoutes::over(m, &unions, rel, i, &edges);
        drop(edges);
        let code = new.derived.code_only();
        let said = |id: &str| {
            let (writes, reads, read_only) = code.through_of(id);
            [
                (reads, read_only),
                (writes, code.written_only_through_of(id)),
            ]
        };
        let (wrong, with_one) = routes.too_little_through(said, false);
        println!(
            "{where_}: {with_one} routines touch a table through a parameter; the walk took {:.1?}",
            start.elapsed()
        );
        failures.extend(wrong.into_iter().map(|w| format!("{where_}: {w}")));
        (new.stats, oracle)
    }

    fn check_cross_app(
        dir: &Path,
        where_: &str,
        classes: &mut Classes,
        failures: &mut Vec<String>,
    ) -> Option<ComposeStats> {
        let inputs = crate::program::inputs::WorkspaceInputs::read(dir, &Default::default());
        match build_cross_app_base(&inputs) {
            Ok(base) => Some(check_model(
                &base.resolved,
                base.rel(),
                &format!("{where_} (cross-app)"),
                classes,
                failures,
            )),
            Err(_) => {
                failures.push(format!("{where_}: no cross-app base built"));
                None
            }
        }
    }

    /// ENG-1026: `SaveSame` and `SaveOther` write a table only through their parameter, and an arm
    /// writes it another way (for `SaveOther` through a parameter of the arm's own routine): a
    /// conditional row has to name it, or the comparison finds a route that nothing tells of.
    /// `SaveSame` and the arm read its table so too.
    #[test]
    fn a_table_an_arm_writes_too_is_not_only_through_a_parameter() {
        let buffers = super::configured_answer_tests::BUFFERS;
        let write = "        TempLog.Insert();\n";
        assert!(buffers.contains(write));
        let read = format!("        if TempLog.FindFirst() then;\n{write}");
        let buffers = &buffers.replace(write, &read);
        let workflow = "dep/src/Workflow.al";
        let post = "                PostIt(Variant);\n";
        let store = "                begin\n                    PostIt(Variant);\n                    Store(WorkflowResponse);\n                end;\n";
        let nothing = "    local procedure DoNothing()\n";
        let stores = "    local procedure Store(var Response: Record \"Workflow Response\")\n    begin\n        Response.Insert();\n    end;\n\n    local procedure DoNothing()\n";
        let target = "        Log.Insert();\n";
        let reads = "        if Log.FindFirst() then;\n        Log.Insert();\n";
        let t = super::configured_fold_tests::edited(&[
            ("ws/src/Callers.al", target, reads),
            ("ws/src/Callers.al", "codeunit 52808 \"CF Outer\"", buffers),
            (workflow, post, store),
            (workflow, nothing, stores),
        ]);
        let (mut classes, mut failures) = (Classes::default(), Vec::new());
        check_cross_app(&t.path().join("ws"), "buffers", &mut classes, &mut failures);
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
        assert!(classes.conditional_routines > 0, "no arm was compared");
    }

    /// ENG-762: what only the graph with its arms has must be closed on every route
    /// ([`check_arms`]). `DupRoot` passes `true`, the arm closes a cycle through `Dup`, and that
    /// graph loses the argument: with the arm passing `true` too, `OnNotPosting` has no open
    /// route; with `false` it has one, and the conditional list names it.
    ///
    /// Breaks: `conditional_events_of` empty -> open routes to the arms' events; a contradicted
    /// edge let through -> an open route to `OnNotPosting` in the `true` case.
    #[test]
    fn what_only_the_graph_with_arms_has_is_closed_on_every_route() {
        for (arg, closed) in [("true", true), ("false", false)] {
            let t = super::configured_tree_tests::all_families(
                "Boolean",
                "false",
                "true",
                &format!("Dup({arg})"),
            );
            let (mut classes, mut failures) = (Classes::default(), Vec::new());
            check_cross_app(&t.path().join("ws"), arg, &mut classes, &mut failures);
            assert!(failures.is_empty(), "\n{}", failures.join("\n"));
            let of_event = |i: &Item| i.1.ends_with("/event/onnotposting");
            assert_eq!(classes.closed.iter().any(of_event), closed, "{arg}");
        }
    }

    /// ENG-762: the walk to the dispatcher (`apply_configured_overlay`) leaves out only callers
    /// with no open route to it: a caller whose value is not known keeps its conditional rows.
    ///
    /// Break: that walk also closed on a value not known -> open routes from `Asked`.
    #[test]
    fn a_caller_with_an_open_route_to_the_workflow_keeps_its_conditional_rows() {
        let t = super::configured_answer_tests::buttons_ws();
        let (mut classes, mut failures) = (Classes::default(), Vec::new());
        check_cross_app(&t.path().join("ws"), "buttons", &mut classes, &mut failures);
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    /// ENG-762 (sol): the walk to a dispatcher keeps few lists of guard values per routine, however
    /// many ways a routine calls itself. `Same` calls itself under each of 20 flags and hands them
    /// on unchanged: it needs none of them. `Turn` hands them on one place further and calls the
    /// dispatcher only under the first, so each flag alone opens a way: past the bound it counts as
    /// needing nothing. `Shut` passes `Same` literals that close every guarded call, not the open one.
    ///
    /// Breaks: keep a list beside a shorter one it holds, up to the bound -> `Same` has more than
    /// one (without that bound the walk never ends); no bound -> `Turn` has more than 17.
    #[test]
    fn the_walk_to_a_dispatcher_keeps_few_lists_per_routine() {
        const N: usize = 20;
        let flags =
            |at: usize| -> Vec<String> { (0..N).map(|i| format!("P{}", (i + at) % N)).collect() };
        let params: Vec<String> = flags(0).iter().map(|p| format!("{p}: Boolean")).collect();
        let odd = |name: &str, open: &str, on: usize| {
            let calls: String = (flags(0).iter())
                .map(|p| format!("if {p} then {name}({});\n", flags(on).join(", ")))
                .collect();
            format!(
                "procedure {name}({})\nbegin\n{open}Dispatch();\n{calls}end;\n",
                params.join("; ")
            )
        };
        let m = model(&format!(
            "codeunit 50190 \"Odd\"\n{{\nprocedure Dispatch()\nbegin\nend;\n{}{}procedure Shut()\nbegin\nSame({});\nend;\n}}\n",
            odd("Same", "", 0),
            odd("Turn", "if P0 then ", 1),
            vec!["false"; N].join(", ")
        ));
        let rel = ExecRelation::single_app(&m);
        let i = det_cone_inputs(&m, &rel);
        let routines = &m.workspace.routines;
        let g = build_typed_edge_graph(rel.cone(), &i.nodes, &DeadSites::of(routines));
        let by_id: HashMap<&str, &ModelRoutine> =
            routines.iter().map(|r| (r.id.as_str(), r)).collect();
        let frames = guard_frames(&g, routines, &by_id, &rel.unknown_facts().platform);
        let callers = callers_of(&g);
        let id = |name: &str| {
            routines
                .iter()
                .find(|r| r.name == name)
                .unwrap()
                .id
                .as_str()
        };
        assert_eq!(
            frames[id("Same")].usable.len(),
            N,
            "precondition: every flag guards"
        );
        let held = needs_to_reach(id("Dispatch"), &callers, &by_id, &frames);
        assert_eq!(held[id("Same")], [Vec::new()]);
        assert_eq!(held[id("Shut")], [Vec::new()]);
        let turn = &held[id("Turn")];
        assert!(turn.len() <= 17, "{}", turn.len());
        assert!(turn.contains(&Vec::new()), "{turn:?}");
    }

    /// ENG-762 (Opus): the order of the callers (a hash map's) decides nothing. `T` reaches the
    /// dispatcher through `W1` under `P0` and through `W2` under all four flags; `U` calls `T` under
    /// a fifth, `Q`, which `Root` shuts. A walk that takes one list at a time, `W2`'s first, needs
    /// five values in `U`, clears them, and says that `Root` reaches it.
    ///
    /// Break: the walk one list at a time (last in, first out) -> two lists in `T`, `W1` first.
    #[test]
    fn the_walk_to_a_dispatcher_does_not_depend_on_the_callers_order() {
        let flags = "P0: Boolean; P1: Boolean; P2: Boolean; P3: Boolean";
        let m = model(&format!(
            "codeunit 50190 \"Order\"\n{{\nprocedure Dispatch()\nbegin\nend;\nprocedure W1()\nbegin\nDispatch();\nend;\nprocedure W2()\nbegin\nDispatch();\nend;\nprocedure T({flags})\nbegin\nif P0 then begin\nW1();\nif P1 then if P2 then if P3 then W2();\nend;\nend;\nprocedure U({flags}; Q: Boolean)\nbegin\nif Q then T(P0, P1, P2, P3);\nend;\nprocedure Root()\nbegin\nU(true, true, true, true, false);\nend;\n}}\n"
        ));
        let rel = ExecRelation::single_app(&m);
        let i = det_cone_inputs(&m, &rel);
        let routines = &m.workspace.routines;
        let by_id: HashMap<&str, &ModelRoutine> =
            routines.iter().map(|r| (r.id.as_str(), r)).collect();
        let id = |name: &str| (routines.iter().find(|r| r.name == name).unwrap().id).as_str();
        let g = build_typed_edge_graph(rel.cone(), &i.nodes, &DeadSites::of(routines));
        let frames = guard_frames(&g, routines, &by_id, &rel.unknown_facts().platform);
        let mut callers = callers_of(&g);
        assert_eq!(callers[id("Dispatch")].len(), 2, "precondition: W1 and W2");
        for first in ["W1", "W2"] {
            let list = callers.get_mut(id("Dispatch")).unwrap();
            list.sort_by_key(|(from, _)| *from != id(first));
            assert_eq!(list[0].0, id(first));
            let held = needs_to_reach(id("Dispatch"), &callers, &by_id, &frames);
            assert_eq!(held[id("T")], [vec![(0, true)]], "{first} first");
            assert_eq!(held[id("U")], [vec![(0, true), (4, true)]], "{first} first");
            assert!(!held.contains_key(id("Root")), "{first} first");
        }
    }

    /// ENG-480 (land failure on CDO's `lib_cdo`): the mark's reach bit through a cycle, hand
    /// stated. `Seed` returns with `Cust` marked; `A` <-> `B` is a cycle and `B` calls `Seed`;
    /// `Runner`'s `OnRun` calls `A`; `Unchecked` runs `Runner` in statement position (an unchecked
    /// run: the mark reaches it), `Checked` with its result used (a checked run: its transaction
    /// ends the mark). Production's bit and the oracle's own BFS ([`check_model`]) agree, and the
    /// bit is where it is stated.
    /// Proofs (2026-12-10, `cargo test -p al-sem --lib mark_reach_through_a_cycle`), each red,
    /// then reverted and green: production's reach skipping `object-run-resolved` edges;
    /// production's reach following checked runs; the oracle's BFS not following callers.
    #[test]
    fn mark_reach_through_a_cycle_hand_stated() {
        let m = model(
            r#"codeunit 50190 "Hand Mark"
{
    procedure Seed()
    var
        C: Record Cust;
    begin
        C.Consistent(false);
    end;

    procedure A()
    begin
        B();
    end;

    procedure B()
    begin
        A();
        Seed();
    end;
}
codeunit 50191 "Hand Runner"
{
    trigger OnRun()
    var
        H: Codeunit "Hand Mark";
    begin
        H.A();
    end;
}
codeunit 50192 "Hand Callers"
{
    procedure Unchecked()
    begin
        Codeunit.Run(Codeunit::"Hand Runner");
    end;

    procedure Checked()
    begin
        if Codeunit.Run(Codeunit::"Hand Runner") then;
    end;
}
"#,
        );
        let rel = ExecRelation::single_app(&m);
        let mut failures = Vec::new();
        let new = {
            let i = det_cone_inputs(&m, &rel);
            compose_cone_over_graph(
                rel.cone(),
                &rel.unknown_facts().platform,
                &i.nodes,
                &i.direct_full,
                &i.coverage_in,
                &m.workspace.routines,
                scope_of::derived_only(),
            )
        };
        check_model(&m, &rel, "hand", &mut Classes::default(), &mut failures);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        let id = |name: &str| {
            m.workspace
                .routines
                .iter()
                .find(|r| r.name == name)
                .unwrap_or_else(|| panic!("precondition: routine {name}"))
                .id
                .clone()
        };
        let bit = |name: &str| {
            new.derived.code_only().flags_of(&id(name)) & MAY_PENDING_INCONSISTENT != 0
        };
        let oracle = oracle_mark_reach(rel.cone(), &m.workspace.routines);
        for name in ["Seed", "A", "B", "OnRun", "Unchecked"] {
            assert!(bit(name), "{name}: the mark reaches it (production)");
            assert!(
                oracle.contains(&id(name)),
                "{name}: the mark reaches it (oracle)"
            );
        }
        assert!(
            !bit("Checked"),
            "Checked: a checked run ends the mark (production)"
        );
        assert!(
            !oracle.contains(&id("Checked")),
            "Checked: a checked run ends the mark (oracle)"
        );
    }

    /// 7b §4.7 T7' (was 7a §5.8 T7): the derived-row oracle
    /// ([`check_model`]) on every app dir under step 3's five roots,
    /// single-app and cross-app, over the det cone's exact inputs. Prints the
    /// class table; the classes non-zero on the first run are minimums.
    #[test]
    fn derived_only_matches_raw_fold_on_fixtures() {
        let label = "raw-fold oracle";
        let start = std::time::Instant::now();
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut single = Classes::default();
        let mut cross = Classes::default();
        let mut failures = Vec::new();
        for (root, want) in FIXTURE_ROOTS {
            let dirs = app_dirs(&tests.join(root), usize::MAX);
            assert_eq!(dirs.len(), want, "{root}: app dirs");
            for dir in &dirs {
                let where_ = dir.display().to_string();
                match workspace_model(dir) {
                    Some(m) => {
                        let rel = ExecRelation::single_app(&m);
                        check_model(&m, &rel, &where_, &mut single, &mut failures);
                    }
                    None => failures.push(format!("{where_}: no single-app model built")),
                }
                check_cross_app(dir, &where_, &mut cross, &mut failures);
            }
        }
        println!(
            "{label} on fixtures, {:.1?}\nsingle-app: {} compositions, {} routines, {}\ncross-app: {} compositions, {} routines, {}",
            start.elapsed(),
            single.compositions,
            single.routines,
            single.line(),
            cross.compositions,
            cross.routines,
            cross.line()
        );
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
        let dirs: usize = FIXTURE_ROOTS.iter().map(|(_, n)| n).sum();
        assert_eq!(single.compositions, dirs, "single-app compositions");
        assert_eq!(cross.compositions, dirs, "cross-app compositions");
        // The first run's non-zero classes (2026-10-20: 4 multi-member roots in
        // each mode). Every other class is 0 over the fixtures, a stated LIMIT:
        // self-loops, non-roots, successors, guarded successors and own
        // entries are covered only by T2, T3/T3b, T4 and T8'.
        for (mode, c) in [("single-app", &single), ("cross-app", &cross)] {
            assert!(c.multi_member >= 1, "{mode}: no multi-member SCC");
            assert!(c.roots >= 1, "{mode}: no recursive root");
        }
        // #160 step 7b §4.7: summed, not per composition (`ws-d7-event-cycle`
        // holds only recursive participants and builds no memo row).
        assert!(
            single.closed_memo_builds + cross.closed_memo_builds > 0,
            "{label}: no memo row built over the whole corpus"
        );
        // ENG-762: the fixtures with a catalogued dispatcher reach [`check_arms`].
        assert!(
            single.conditional_routines > 0 && cross.conditional_routines > 0,
            "{label}: no routine with a conditional row"
        );
    }

    /// ENG-1026: one table written, and read, through two parameters, and through a parameter
    /// beside a record of the routine's own. The row says both; a raw fold holds one fact per
    /// [`inherited_fact_key`], so it says one, and is no oracle for the parameters.
    #[test]
    fn a_table_touched_through_two_records_keeps_both_eng1026() {
        let m = model(
            r#"
codeunit 50100 C
{
    procedure Both(var A: Record Cust; var B: Record Cust)
    begin
        A.Modify();
        B.Modify();
        A.FindFirst();
        B.FindFirst();
    end;

    procedure HandsOnBoth(var X: Record Cust; var Y: Record Cust)
    begin
        Both(X, Y);
    end;

    procedure HandsOnOne(var X: Record Cust)
    var
        Own: Record Cust;
    begin
        Both(X, Own);
    end;
}
"#,
        );
        let rel = ExecRelation::single_app(&m);
        let i = det_cone_inputs(&m, &rel);
        let mut failures = Vec::new();
        let (_, raw) = check_graph(&m, &rel, &i, rel.cone(), "two records", &mut failures);
        assert_eq!(failures, Vec::<String>::new());
        let new = compose_cone_over_graph(
            rel.cone(),
            &rel.unknown_facts().platform,
            &i.nodes,
            &i.direct_full,
            &i.coverage_in,
            &m.workspace.routines,
            scope_of::derived_only(),
        );
        let (both, one) = (routine_id(&m, "HandsOnBoth"), routine_id(&m, "HandsOnOne"));
        let (code, table) = (new.derived.code_only(), table_id(&m, "Cust"));
        let only = |id: &str| (code.through_of(id), code.written_only_through_of(id));
        let t = vec![table];
        assert_eq!(only(&both), ((vec![0, 1], vec![0, 1], t.clone()), t));
        assert_eq!(only(&one), ((vec![0], vec![0], vec![]), vec![]));
        let known = raw.code_only().through_of(&both);
        assert_eq!(
            (known.0.len(), known.1.len()),
            (1, 1),
            "the raw fold keeps one"
        );
        // The sides changed over: a stored row that lacks a parameter the raw fold has.
        let less = rows_diff_reach(&raw, &new.derived, Some(&HashSet::new()));
        assert!(
            less.is_some_and(|d| d.ends_with(": through_of differs")),
            "a missing parameter is seen"
        );
    }

    /// 7b §4.7 T8' (was 7a §5.8 T8): the oracle ([`check_model`]) on CDO
    /// (skips without `CDO_WS`, panics under `ENFORCE_CDO_WS=1`), cross-app
    /// and single-app, one after the other.
    #[test]
    fn derived_only_matches_raw_fold_on_cdo() {
        let label = "raw-fold oracle";
        let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
            return;
        };
        let mut failures = Vec::new();
        let mut cross_memo_builds = 0;
        let mut members = (0, 0);
        for mode in ["cross-app", "single-app"] {
            let start = std::time::Instant::now();
            let mut classes = Classes::default();
            let stats = if mode == "cross-app" {
                check_cross_app(&ws, "CDO", &mut classes, &mut failures)
            } else {
                let m = workspace_model(&ws).expect("the CDO workspace builds a single-app model");
                let rel = ExecRelation::single_app(&m);
                Some(check_model(&m, &rel, "CDO", &mut classes, &mut failures))
            };
            let stats = stats.unwrap_or_else(|| {
                panic!(
                    "CDO {mode}: no composition to check (no model built)\n{}",
                    failures.join("\n")
                )
            });
            println!(
                "{label} ({mode}): {} routines, {} routines with a conditional row, {} recursive SCCs, max {}, {}, singleton_scans {}, {:.1?}",
                classes.routines,
                classes.conditional_routines,
                stats.recursive_sccs,
                stats.max_recursive_members,
                classes.line(),
                stats.singleton_scans,
                start.elapsed()
            );
            if mode == "cross-app" {
                // Pinned below, in the private store. What has moved them: more
                // publishers (`[InternalEvent]`), the run lifecycle and lookup pages,
                // table events (a subscriber that writes its own table re-raises the
                // event, unless its leading guard exits on `Rec.IsTemporary()` / `not
                // RunTrigger`), and report and query methods that run triggers. The
                // cone cuts the configured workflow's arms (ENG-762), which close the
                // largest cycle: when the count with the arms moves, the input did;
                // when only the one without them does, the cut did.
                members = (classes.members_with_arms, stats.recursive_members_emitted);
                // T8' is the only real-code oracle for these classes (T7''s
                // fixtures reach none of them), so a moved baseline must not drop them
                // silently. Roots are 0 on CDO, so the root-set build is carried
                // by the hand graphs (T1-T6, T10, T11 all have a recursive root;
                // T2's break targets it) and the census CLI test.
                for (class, n) in [
                    ("multi-member", classes.multi_member),
                    ("with-successor", classes.with_successor),
                    ("with-guarded-successor", classes.with_guarded_successor),
                    ("members-with-own-entry", classes.members_with_own_entry),
                ] {
                    if n == 0 {
                        failures.push(format!("CDO cross-app: no {class} class"));
                    }
                }
                cross_memo_builds = stats.closed_memo_builds;
            }
        }
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
        // After the comparisons, never before them: a pin once hid one.
        crate::cdo_goldens::check_counts(
            &ws,
            &[
                (
                    "cone: recursive members with configured arms",
                    members.0 as usize,
                ),
                ("cone: recursive members", members.1 as usize),
            ],
        );
        // #160 step 7b §4.7. Single-app is not asserted: its count was not measured.
        assert!(
            cross_memo_builds > 0,
            "{label}: CDO cross-app built no memo row"
        );
    }

    /// The members of T5's cycle.
    const T5_CYCLE: usize = 600;

    /// T5's graph: a cycle M000 -> M001 -> ... -> M000 of [`T5_CYCLE`] members, each
    /// one distinct write `t/Mi`, plus the chain M000 -> C1 -> C2 -> C3, each
    /// writing `t/Ck`: three tables more than members.
    fn t5_graph() -> (Vec<TypedEdge>, Vec<String>, Direct) {
        let m = |i: usize| format!("M{i:03}");
        let mut typed: Vec<TypedEdge> = (0..T5_CYCLE)
            .map(|i| call_edge(&m(i), &m((i + 1) % T5_CYCLE), &format!("cs/{}", m(i))))
            .collect();
        typed.push(call_edge("M000", "C1", "cs/M000-C1"));
        typed.push(call_edge("C1", "C2", "cs/C1"));
        typed.push(call_edge("C2", "C3", "cs/C2"));
        let mut nodes: Vec<String> = (0..T5_CYCLE).map(m).collect();
        nodes.extend(strs(&["C1", "C2", "C3"]));
        let direct: Direct = nodes
            .iter()
            .map(|n| (n.clone(), vec![insert(n, &format!("t/{n}"))]))
            .collect();
        (typed, nodes, direct)
    }

    /// T3b's source: M1 -> ... -> M8 -> M1; Mi calls `Wi(R)` on a local
    /// physical `Record Ti` and `Commit()`; `Wi` inserts into its parameter.
    // `if R.Insert() then;`: the Boolean is consumed, so the write raises no
    // implicit error (G20) and the set's one non-producer entry stays the
    // commit.
    fn t3b_src() -> String {
        let mut s = String::from("codeunit 50100 C\n{\n");
        for i in 1..=8 {
            let next = i % 8 + 1;
            s += &format!(
                "    procedure M{i}()\n    var\n        R: Record T{i};\n    begin\n        W{i}(R);\n        Commit();\n        M{next}();\n    end;\n\n    procedure W{i}(var R: Record T{i})\n    begin\n        if R.Insert() then;\n    end;\n\n"
            );
        }
        s + "}\n"
    }

    /// One raw fact as `(op, kind, resource id, via, witness call site)`.
    type RawRow<'a> = (&'a str, &'a str, Option<&'a str>, &'a str, Option<&'a str>);

    fn raw_row(f: crate::engine::l4::inherited_facts::InheritedFactRef<'_>) -> RawRow<'_> {
        (
            f.op(),
            f.resource_kind(),
            f.resource_id(),
            f.via(),
            f.witness_callsite_id(),
        )
    }

    /// `id`'s raw rows ([`raw_row`]); panics when `id` has no entry.
    fn raw_rows<'a>(raw: &'a InheritedFacts, id: &str) -> Vec<RawRow<'a>> {
        raw.code_only()
            .get(id)
            .unwrap_or_else(|| panic!("no raw entry for {id}"))
            .iter()
            .map(raw_row)
            .collect()
    }

    // -- T2 -------------------------------------------------------------------

    /// §5.3 T2: a root two-member SCC {X, Y} (X -> S) and a non-root
    /// self-loop R (R -> R, R -> S2) called by the singleton U.
    #[test]
    fn scc_set_root_and_self_loop() {
        let typed = vec![
            call_edge("X", "Y", "cs/XY"),
            call_edge("Y", "X", "cs/YX"),
            call_edge("X", "S", "cs/XS"),
            call_edge("R", "R", "cs/RR"),
            call_edge("R", "S2", "cs/RS2"),
            call_edge("U", "R", "cs/UR"),
        ];
        let nodes = strs(&["X", "Y", "S", "R", "S2", "U"]);
        let direct: Direct = [
            ("S".to_string(), vec![insert("S", "t/S")]),
            ("S2".to_string(), vec![insert("S2", "t/S2")]),
        ]
        .into();
        let (new, _raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        assert_eq!(
            new.stats.recursive_roots, 1,
            "precondition: one root ({{X, Y}})"
        );
        assert_eq!(new.stats.self_loops, 1, "precondition: one self-loop (R)");
        let d = new.derived.code_only();
        for m in ["X", "Y", "S"] {
            assert_eq!(d.writes_tables_of(m), ["t/S"], "{m}: writes");
        }
        for m in ["R", "U", "S2"] {
            assert_eq!(d.writes_tables_of(m), ["t/S2"], "{m}: writes");
        }
        assert_rows_equal("T2", &new.derived, &oracle);
        assert_eq!(new.stats.scc_sets_built, 1, "the root's set is built once");
        assert_eq!(
            new.stats.scc_sets_borrowed, 1,
            "the self-loop's set is its fact cone"
        );
    }

    /// §5.4 T3b: the producer blow-up, callers inside the cycle.
    #[test]
    fn scc_set_own_entries_scale() {
        let names: Vec<String> = (1..=8).map(|i| format!("T{i}")).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let m = model_with_tables(&name_refs, &t3b_src());
        let rel = ExecRelation::single_app(&m);
        let mut tables: Vec<String> = names.iter().map(|n| table_id(&m, n)).collect();
        tables.sort();
        let members: Vec<String> = (1..=8).map(|i| routine_id(&m, &format!("M{i}"))).collect();
        let (new, _raw, oracle) = derived_and_raw_fold_model(&m, &rel);
        for (i, mi) in members.iter().enumerate() {
            assert_eq!(
                non_seed_states(&new.pd_solution, mi),
                8,
                "precondition: M{} holds one state per producer",
                i + 1
            );
        }
        assert_eq!(
            new.stats.own_entries_recursive, 64,
            "precondition: 8 members x 8 own entries"
        );
        assert_eq!(
            new.stats.scc_set_entries_folded, 8,
            "precondition: the set holds one entry (the commit), folded by 8 members"
        );
        for (i, mi) in members.iter().enumerate() {
            assert!(
                new.derived.code_only().flags_of(mi) & MAY_COMMIT != 0,
                "precondition: M{} may commit",
                i + 1
            );
        }
        for (i, mi) in members.iter().enumerate() {
            assert_eq!(
                new.derived.code_only().writes_physical_tables_of(mi),
                tables,
                "M{}'s row",
                i + 1
            );
        }
        assert_rows_equal("T3b", &new.derived, &oracle);
    }

    // -- T5, T6 ---------------------------------------------------------------

    /// §5.6 T5: a large cycle with a successor chain of 3.
    #[test]
    fn scc_set_large_cycle_scales() {
        let (typed, nodes, direct) = t5_graph();
        let (new, raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        let mut all: Vec<String> = nodes.iter().map(|n| format!("t/{n}")).collect();
        all.sort();
        assert_eq!(all.len(), T5_CYCLE + 3);
        for n in nodes.iter().filter(|n| n.starts_with('M')) {
            assert_eq!(
                new.derived.code_only().writes_tables_of(n),
                all,
                "{n}: all tables"
            );
        }
        assert_rows_equal("T5", &new.derived, &oracle);
        assert_eq!(
            raw.stats.member_walks, T5_CYCLE as u64,
            "the oracle's RawOnly composition walks every member"
        );
        assert_eq!(
            new.stats.member_walks, 0,
            "no per-member walk under DerivedOnly"
        );
        assert_eq!(
            new.stats.scc_sets_borrowed + new.stats.scc_sets_built,
            1,
            "one set for the one SCC"
        );
        assert_eq!(
            new.stats.scc_set_entries_folded,
            (T5_CYCLE * (T5_CYCLE + 3)) as u64,
            "one pass per member over one set"
        );
    }

    /// §5.6 T6: (a) a chain of 20 two-member SCCs, (b) a three-member SCC with
    /// 200 successor singletons; one set per SCC in each.
    #[test]
    fn scc_set_chain_and_fan_out() {
        // (a) P_k <-> Q_k, Q_k -> P_{k+1}; P_k writes t/k.
        let mut typed = Vec::new();
        let mut nodes = Vec::new();
        let mut direct: Direct = HashMap::new();
        for k in 0..20 {
            let (p, q) = (format!("P{k:02}"), format!("Q{k:02}"));
            typed.push(call_edge(&p, &q, &format!("cs/{p}")));
            typed.push(call_edge(&q, &p, &format!("cs/{q}")));
            if k < 19 {
                typed.push(call_edge(
                    &q,
                    &format!("P{:02}", k + 1),
                    &format!("cs/{q}-next"),
                ));
            }
            direct.insert(p.clone(), vec![insert(&p, &format!("t/{k}"))]);
            nodes.push(p);
            nodes.push(q);
        }
        let (new, _raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        assert_rows_equal("T6 chain", &new.derived, &oracle);
        assert_eq!(
            new.stats.scc_sets_borrowed + new.stats.scc_sets_built,
            20,
            "chain: one set per SCC"
        );

        // (b) A -> B -> C -> A, A -> S_j for 200 singletons, each writing t/S_j.
        let mut typed = vec![
            call_edge("A", "B", "cs/AB"),
            call_edge("B", "C", "cs/BC"),
            call_edge("C", "A", "cs/CA"),
        ];
        let mut nodes = strs(&["A", "B", "C"]);
        let mut direct: Direct = HashMap::new();
        for j in 0..200 {
            let s = format!("S{j:03}");
            typed.push(call_edge("A", &s, &format!("cs/A-{s}")));
            direct.insert(s.clone(), vec![insert(&s, &format!("t/{s}"))]);
            nodes.push(s);
        }
        let (new, _raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        assert_rows_equal("T6 fan-out", &new.derived, &oracle);
        assert_eq!(
            new.stats.scc_sets_borrowed + new.stats.scc_sets_built,
            1,
            "fan-out: one set for the one SCC"
        );
    }

    // -- T9 -------------------------------------------------------------------

    /// §5.7 T9: the production entry `compose_cone_over_graph` uses the new
    /// path (derived), and the raw half is unchanged (raw, recursive members).
    #[test]
    fn derived_only_runs_no_member_walk() {
        let run = |g: &(Vec<TypedEdge>, Vec<String>, Direct), mode| {
            compose_cone_over_graph(
                &g.0,
                &PlatformSites::default(),
                &g.1,
                &g.2,
                &HashMap::new(),
                &[],
                mode,
            )
        };
        let t1 = t1_graph();
        let t5 = t5_graph();

        // Raw: A's raw inherited Vec on T1, literal, under Both and RawOnly.
        let want = vec![
            ("insert", "table", Some("t/C"), "call", Some("cs/AB")),
            ("publish", "event", Some("e/B"), "call", Some("cs/AB")),
        ];
        for (label, g, walks) in [("T1", &t1, 2), ("T5", &t5, T5_CYCLE as u64)] {
            let both = run(g, scope_of::both());
            let raw = run(g, scope_of::raw_only());
            if label == "T1" {
                for (mode, out) in [("Both", &both), ("RawOnly", &raw)] {
                    let got = raw_rows(&out.raw, "A");
                    assert_eq!(got, want, "T1 {mode}: A's raw inherited Vec");
                }
            }
            for n in &g.1 {
                assert_eq!(
                    both.raw.code_only().materialized(n),
                    raw.raw.code_only().materialized(n),
                    "{label} {n}: Both's raw Vec equals RawOnly's"
                );
            }
            assert_eq!(both.stats.member_walks, walks, "{label}: Both walks");
            assert_eq!(raw.stats.member_walks, walks, "{label}: RawOnly walks");
            let derived = run(g, scope_of::derived_only());
            assert_rows_equal(label, &both.derived, &derived.derived);
        }

        // Derived: on T5 under DerivedOnly, no member walk runs.
        let out = run(&t5, scope_of::derived_only());
        assert_eq!(
            out.stats.member_walks, 0,
            "compose_cone_over_graph runs a per-member walk under DerivedOnly"
        );
        assert_eq!(out.stats.recursive_members_emitted, T5_CYCLE as u64);
    }

    /// Plan Review Focus 2: no set for a recursive SCC with no member in
    /// `nodes`. `nodes = [A, C]`, edges A -> X, X -> Y, Y -> X, X -> C. Tarjan
    /// starts only from `nodes`, so such an SCC is always reached from a
    /// node outside it and is never a root: the case is a non-root one.
    #[test]
    fn scc_set_none_for_an_scc_with_no_emitted_member() {
        let typed = vec![
            call_edge("A", "X", "cs/AX"),
            call_edge("X", "Y", "cs/XY"),
            call_edge("Y", "X", "cs/YX"),
            call_edge("X", "C", "cs/XC"),
        ];
        let nodes = strs(&["A", "C"]);
        let direct: Direct = [("C".to_string(), vec![insert("C", "t/C")])].into();
        let (new, _raw, oracle) = derived_and_raw_fold(&typed, &nodes, &direct);
        assert_eq!(
            (
                new.stats.recursive_sccs,
                new.stats.recursive_members_emitted
            ),
            (1, 0),
            "precondition: one recursive SCC, {{X, Y}}, with no member in nodes"
        );
        assert_eq!(
            new.stats.scc_sets_borrowed + new.stats.scc_sets_built,
            0,
            "no set for an SCC with no emitted member"
        );
        assert_eq!(
            new.derived.row_ids(),
            ["A", "C"].into_iter().collect::<BTreeSet<&str>>()
        );
        assert_eq!(
            new.derived.code_only().writes_tables_of("A"),
            ["t/C"],
            "A reaches t/C"
        );
        assert_rows_equal("no emitted member", &new.derived, &oracle);
    }

    // -- #160 step 7b: closed-class sets, fold memo (spec §5) ------------------

    /// The production entry over a hand graph (no coverage, no routines).
    fn production(
        typed: &[TypedEdge],
        nodes: &[String],
        direct: &Direct,
        mode: ConeScope,
    ) -> ConeOutcome {
        compose_cone_over_graph(
            typed,
            &PlatformSites::default(),
            nodes,
            direct,
            &HashMap::new(),
            &[],
            mode,
        )
    }

    /// #160 step 6 T2 (spec §5, D1): R calls M calls writer W; with subjects
    /// `{R}` only R's raw half runs, equal to the unscoped run's, while every
    /// routine keeps its coverage record and its derived row.
    #[test]
    fn t2_witness_scope_gates_raw_per_member() {
        let typed = vec![call_edge("R", "M", "cs/RM"), call_edge("M", "W", "cs/MW")];
        let nodes = strs(&["R", "M", "W"]);
        let direct: Direct = [("W".to_string(), vec![insert("W", "t/W")])].into();
        let all = production(&typed, &nodes, &direct, scope_of::both());
        assert!(
            !all.raw.code_only().materialized("R").is_empty(),
            "precondition: R inherits W's write"
        );
        // `derived: false` is `o`'s shape: M and W skip their walk entirely.
        for derived in [true, false] {
            let scoped = production(
                &typed,
                &nodes,
                &direct,
                ConeScope {
                    derived,
                    raw: WitnessScope::Subjects(["R".to_string()].into()),
                },
            );
            assert_eq!(
                scoped.raw.code_only().get("R").map(|s| s.materialize()),
                all.raw.code_only().get("R").map(|s| s.materialize()),
                "derived={derived}: R's raw = the All run's"
            );
            assert!(
                !scoped.raw.contains_key("M"),
                "derived={derived}: no key M in raw"
            );
            assert!(
                !scoped.raw.contains_key("W"),
                "derived={derived}: no key W in raw"
            );
            for id in ["R", "M", "W"] {
                assert_eq!(
                    scoped.coverage.get(id),
                    all.coverage.get(id),
                    "derived={derived}: coverage has {id}"
                );
                let want: &[&str] = if derived { &["t/W"] } else { &[] };
                assert_eq!(
                    scoped.derived.code_only().writes_tables_of(id),
                    want,
                    "derived={derived}: {id}'s derived row"
                );
            }
        }
    }

    /// 7b §5 T1: singletons A -> C, B -> C, C -> D; C writes `t/C`, D writes
    /// `t/D`. C's cone is read by A and B, D's by C: two memo rows, three reads.
    #[test]
    fn closed_memo_folds_a_shared_callee_once() {
        let typed = vec![
            call_edge("A", "C", "cs/AC"),
            call_edge("B", "C", "cs/BC"),
            call_edge("C", "D", "cs/CD"),
        ];
        let nodes = strs(&["A", "B", "C", "D"]);
        let direct: Direct = [
            ("C".to_string(), vec![insert("C", "t/C")]),
            ("D".to_string(), vec![insert("D", "t/D")]),
        ]
        .into();
        let out = production(&typed, &nodes, &direct, scope_of::derived_only());
        assert_eq!(
            out.stats.recursive_sccs, 0,
            "precondition: every routine is a singleton"
        );
        let d = out.derived.code_only();
        for m in ["A", "B", "C"] {
            assert_eq!(d.writes_tables_of(m), ["t/C", "t/D"], "{m}: writes");
            assert_eq!(d.flags_of(m), TABLE_FLAGS, "{m}: flags");
        }
        assert_eq!(d.writes_tables_of("D"), ["t/D"], "D: writes");
        assert_eq!(
            out.stats.closed_memo_builds, 2,
            "one memo row per callee cone read (C's once for A and B, D's for C)"
        );
        assert_eq!(
            out.stats.closed_memo_reads, 3,
            "one fold_row per (subject, callee SCC)"
        );
        assert_eq!(
            out.stats.closed_memo_entries, 3,
            "C's cone holds t/C and t/D, D's holds t/D"
        );
    }

    /// 7b §5 T2's source: G writes `Cust` under `[G.Flag = true]`; N calls
    /// `G(false)`, which contradicts the guard, M calls `G(true)`.
    const T2_7B_SRC: &str = r#"
codeunit 50100 C
{
    var
        Rec2: Record Cust;

    procedure G(Flag: Boolean)
    begin
        if Flag then
            Rec2.Modify();
    end;

    procedure N()
    begin
        G(false);
    end;

    procedure M()
    begin
        G(true);
    end;
}
"#;

    /// 7b §5 T2: G's only entry is frame-bound, so it must stay out of G's
    /// memo row and reach N and M through `substitute_entry` alone.
    #[test]
    fn closed_memo_excludes_frame_bound_entries() {
        let m = model(T2_7B_SRC);
        let rel = ExecRelation::single_app(&m);
        let cust = table_id(&m, "Cust");
        let [n, mm] = ["N", "M"].map(|r| routine_id(&m, r));
        let out = compose_model(&m, &rel, scope_of::derived_only());
        assert_eq!(
            out.derived.code_only().writes_tables_of(&n),
            Vec::<String>::new(),
            "N: G(false) contradicts the guard"
        );
        assert_eq!(
            out.derived.code_only().writes_tables_of(&mm),
            std::slice::from_ref(&cust),
            "M: G(true) satisfies it"
        );
        // Pins the USE: N and M read G's cone through ONE memo row, so a memo
        // row that took the frame-bound entry would reach N.
        assert_eq!(
            out.stats.closed_memo_builds, 1,
            "G's cone: one memo row, shared by N and M"
        );
        assert_eq!(out.stats.closed_memo_reads, 2, "N and M each read G's row");
        assert_eq!(
            out.stats.closed_memo_entries, 0,
            "G's only entry is guarded, so its memo row folds no entry"
        );
    }

    /// 7b §5 T3: A calls C at two call sites; C's memo row is folded into A
    /// once.
    #[test]
    fn duplicate_edges_fold_one_row() {
        let typed = vec![call_edge("A", "C", "cs/AC1"), call_edge("A", "C", "cs/AC2")];
        let nodes = strs(&["A", "C"]);
        let direct: Direct = [("C".to_string(), vec![insert("C", "t/C")])].into();
        assert_eq!(
            build_typed_edge_graph(&typed, &nodes, &DeadSites::default()).outgoing["A"]
                .iter()
                .filter(|e| e.to == "C")
                .count(),
            2,
            "precondition: the cone's graph keeps both A -> C edges"
        );
        let out = production(&typed, &nodes, &direct, scope_of::derived_only());
        assert_eq!(
            out.derived.code_only().writes_tables_of("A"),
            ["t/C"],
            "A: writes"
        );
        assert_eq!(out.stats.closed_memo_builds, 1, "C's cone, built once");
        assert_eq!(
            out.stats.closed_memo_reads, 1,
            "A reads C's row once, not once per edge (the J(m) dedup)"
        );
    }

    /// 7b §5 T4 on 7a T3's source: P and Q form one recursive SCC; Q owns a
    /// state of W's producer, P does not. The SCC's set is folded once, and
    /// each member's own entries stay its own.
    #[test]
    fn scc_set_folds_once_per_scc() {
        let m = model(T3_SRC);
        let rel = ExecRelation::single_app(&m);
        let (q, p, cust) = (
            routine_id(&m, "Q"),
            routine_id(&m, "P"),
            table_id(&m, "Cust"),
        );
        let out = compose_model(&m, &rel, scope_of::derived_only());
        assert!(
            non_seed_states(&out.pd_solution, &q) >= 1,
            "precondition: Q holds a state of W's producer"
        );
        assert_eq!(
            non_seed_states(&out.pd_solution, &p),
            0,
            "precondition: P's Q(false) contradicts W's guard"
        );
        assert_eq!(
            out.derived.code_only().writes_physical_tables_of(&q),
            [cust],
            "Q's row"
        );
        assert_eq!(
            out.derived.code_only().writes_physical_tables_of(&p),
            Vec::<String>::new(),
            "P's row"
        );
        assert_eq!(
            out.stats.scc_set_folds, 1,
            "the SCC's set is folded once, not once per member"
        );
    }

    /// 7b §5 T5 (pins the USE): the production entry builds no `best` under
    /// `DerivedOnly`; under `Both` every singleton scans and the raw Vecs are
    /// today's. Graph A -> C -> D; C writes `t/C`, D writes `t/D`.
    #[test]
    fn derived_only_builds_no_best() {
        let typed = vec![call_edge("A", "C", "cs/AC"), call_edge("C", "D", "cs/CD")];
        let nodes = strs(&["A", "C", "D"]);
        let direct: Direct = [
            ("C".to_string(), vec![insert("C", "t/C")]),
            ("D".to_string(), vec![insert("D", "t/D")]),
        ]
        .into();
        let both = production(&typed, &nodes, &direct, scope_of::both());
        let raw = |id: &str| raw_rows(&both.raw, id);
        assert_eq!(
            raw("A"),
            vec![
                ("insert", "table", Some("t/C"), "call", Some("cs/AC")),
                ("insert", "table", Some("t/D"), "call", Some("cs/AC")),
            ],
            "Both: A's raw Vec"
        );
        assert_eq!(
            raw("C"),
            vec![("insert", "table", Some("t/D"), "call", Some("cs/CD"))],
            "Both: C's raw Vec"
        );
        assert!(raw("D").is_empty(), "Both: D's raw Vec");
        assert_eq!(both.stats.singleton_scans, 3, "Both: every singleton scans");
        let derived = production(&typed, &nodes, &direct, scope_of::derived_only());
        assert_eq!(
            derived.stats.singleton_scans, 0,
            "DerivedOnly built `best` for a singleton"
        );
    }
}

/// Cone-memory design step 1 (`docs/superpowers/specs/2026-10-31-cone-memory-design.md`
/// §9): T0 (index sentinel), T1 (`materialize` = the old `retag`, accessors =
/// `materialize`), T3b (the recursive walk's picks — first-seen until ENG-115, the
/// nearest since — and in-place
/// producer replacement) and T7 (interning and subjects). Each states its
/// precondition literally. (T3(b), the frozen pre-step-1 emission compared
/// over every fixture app, ran through steps 1 and 2 and was deleted in step
/// 3.)
#[cfg(test)]
mod cone_memory_step1_tests {
    use super::callsite_local_scan_tests::model;
    use super::*;
    use crate::engine::l4::cone_derived::scope_of;
    use crate::engine::l4::cone_derived::test_facts::{call_edge, fact};
    use crate::engine::l4::inherited_facts::{
        InheritedFactRef, NO_HOP, table_ix, views as views_of,
    };
    use crate::engine::l4::pd_solve::ResolvedEntry;

    type Direct = HashMap<String, Vec<CapabilityFact>>;

    fn strs(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    fn compose(typed: &[TypedEdge], nodes: &[&str], direct: &Direct) -> ConeOutcome {
        compose_cone_over_graph(
            typed,
            &PlatformSites::default(),
            &strs(nodes),
            direct,
            &HashMap::new(),
            &[],
            scope_of::raw_only(),
        )
    }

    fn insert(subject: &str, t: &str) -> CapabilityFact {
        fact(subject, "insert", "table", Some(t))
    }

    // -- T0 ---------------------------------------------------------------------

    /// T0: a ref is 8 bytes (also a `const` assert in `inherited_facts`), and
    /// an index is a checked `u32` that is never `NO_HOP` (`u32::MAX`).
    /// DISCRIMINATION: drop `table_ix`'s `NO_HOP` assert → the `u32::MAX`
    /// case does not panic → fails.
    #[test]
    fn t0_ref_size_and_reserved_index() {
        assert_eq!(std::mem::size_of::<InheritedRef>(), 8);
        assert_eq!(NO_HOP, u32::MAX);
        assert_eq!(table_ix(0, "t"), 0);
        assert_eq!(table_ix(u32::MAX as usize - 1, "t"), u32::MAX - 1);
        for len in [u32::MAX as usize, u32::MAX as usize + 1] {
            assert!(
                std::panic::catch_unwind(|| table_ix(len, "t")).is_err(),
                "table_ix({len}) must panic"
            );
        }
    }

    // -- T1 ---------------------------------------------------------------------

    /// A rep carrying a STALE first-hop op id and event id and its OWN call-site
    /// witness, plus an argument source and an extra: every rule of `retag`
    /// has something to overwrite or keep.
    fn t1_rep() -> CapabilityFact {
        let mut f = fact("H", "insert", "table", Some("app/Table/1"));
        f.resource_arg_source = Some(ValueSource::Literal {
            value: "x".to_string(),
        });
        f.witness_operation_id = Some("H/op1".to_string());
        f.witness_callsite_id = Some("H/cs9".to_string());
        f.witness_first_hop_operation_id = Some("stale/op7".to_string());
        f.witness_first_hop_event_id = Some("stale/event/e".to_string());
        f.extra = Some(CapabilityExtra::Table {
            record_variable_id: Some("v".to_string()),
            temp_state: None,
            op_subtype: Some("Insert".to_string()),
        });
        f
    }

    /// Every accessor of a view, as the owned fact's fields.
    fn read(v: InheritedFactRef<'_>) -> CapabilityFact {
        CapabilityFact {
            subject: v.subject().to_string(),
            op: v.op(),
            resource_kind: v.resource_kind(),
            resource_id: v.resource_id().map(str::to_string),
            resource_arg_source: v.resource_arg_source().cloned(),
            confidence: v.confidence(),
            provenance: v.provenance(),
            via: v.via(),
            witness_operation_id: v.witness_operation_id().map(str::to_string),
            witness_callsite_id: v.witness_callsite_id().map(str::to_string),
            witness_first_hop_operation_id: v.witness_first_hop_operation_id().map(str::to_string),
            witness_first_hop_event_id: v.witness_first_hop_event_id().map(str::to_string),
            extra: v.extra().cloned(),
        }
    }

    /// T1: over a call hop with a call site, an `implicit-trigger` hop with an
    /// op id and an `event-dispatch` hop with an event id, `materialize` equals
    /// the frozen pre-step-1 `retag`, and every accessor equals `materialize`.
    /// DISCRIMINATION: `materialize` keeps the rep's first-hop op id → the
    /// call and event hops fail; `witness_callsite_id()` returns the rep's call
    /// site → the accessor comparison fails.
    #[test]
    fn t1_materialize_is_retag_and_accessors_agree() {
        let rep = Arc::new(t1_rep());
        let edges = [
            TypedOutEdge::new(
                "H".into(),
                "direct-call".into(),
                Some("C/cs1".into()),
                None,
                None,
            ),
            TypedOutEdge::new(
                "H".into(),
                "implicit-trigger".into(),
                None,
                None,
                Some("C/op2".into()),
            ),
            TypedOutEdge::new(
                "H".into(),
                "event-dispatch".into(),
                None,
                Some("app/Codeunit/1/event/onx".into()),
                None,
            ),
        ];
        let mut b = InheritedBuilder::default();
        let s = b.subject("C");
        let refs: Vec<InheritedRef> = edges.iter().map(|e| b.fact(s, &rep, e)).collect();
        let tables = b.tables();
        for (edge, view) in edges.iter().zip(views_of(tables, &refs).iter()) {
            let want = legacy_raw_oracle::frozen::retag(&rep, "C", edge);
            assert_eq!(
                view.materialize(),
                want,
                "{}: materialize = retag",
                edge.kind
            );
            assert_eq!(read(view), want, "{}: accessors = materialize", edge.kind);
        }
        // Preconditions: the rules had something to change.
        let call = legacy_raw_oracle::frozen::retag(&rep, "C", &edges[0]);
        assert_eq!(call.witness_first_hop_operation_id, None);
        assert_eq!(call.witness_callsite_id.as_deref(), Some("C/cs1"));
        let trig = legacy_raw_oracle::frozen::retag(&rep, "C", &edges[1]);
        assert_eq!(
            trig.witness_callsite_id, None,
            "a trigger hop clears the call site"
        );
        assert_eq!(trig.witness_operation_id.as_deref(), Some("H/op1"));
    }

    // (T3(b), the frozen-emission comparison over every fixture app, and its
    // audit were deleted with `legacy_raw_oracle`'s emission copy in step 3,
    // once the CDO comparisons of steps 1 and 2 were recorded. Raw equality
    // stays pinned by the byte-compared r3a3/r3a5 goldens, the snapshot
    // corpus test `snapshot::step0_sort_tests::t6_every_corpus_app_*` and
    // T3b below.)

    // -- T3b ----------------------------------------------------------------------

    /// T3b (1): the recursive SCC {S, T}. S's first out-edge (cs/S1) reaches
    /// D1, whose cone holds key K at dist 2 (D1 -> E1 -> F): hops + dist = 3,
    /// encountered FIRST. A later candidate, through S -> T (cs/S2) -> D2,
    /// holds K directly: 2 + 0 = 2. Since ENG-115 the walk keeps the NEAREST
    /// ([`candidate_wins`], the singleton's rule); it used to keep the first
    /// encounter, which the cone-memory design preserved through its refactor
    /// (§4, "this design preserves that algorithm exactly") but no design chose.
    /// DISCRIMINATION: the first-seen pick (no distance compare in the
    /// downstream branch) keeps cs/S1 → fails.
    #[test]
    fn t3b_recursive_walk_keeps_the_nearest_pick() {
        let typed = vec![
            call_edge("S", "D1", "cs/S1"),
            call_edge("S", "T", "cs/S2"),
            call_edge("T", "S", "cs/T1"),
            call_edge("T", "D2", "cs/T2"),
            call_edge("D1", "E1", "cs/D1"),
            call_edge("E1", "F", "cs/E1"),
        ];
        let direct: Direct = [
            ("F".to_string(), vec![insert("F", "t/K")]),
            ("D2".to_string(), vec![insert("D2", "t/K")]),
        ]
        .into();
        let out = compose(&typed, &["S", "T", "D1", "D2", "E1", "F"], &direct);
        assert_eq!(
            out.stats.recursive_sccs, 1,
            "precondition: {{S, T}} is recursive"
        );
        // Precondition: D1 has K at distance 2 (its own singleton witness is
        // its edge to E1), so S's first encounter is at 1 + 2 = 3.
        let d1 = out.raw.code_only().materialized("D1");
        assert_eq!(
            d1.iter()
                .map(|f| f.witness_callsite_id.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("cs/D1")]
        );
        let s = out.raw.code_only().materialized("S");
        assert_eq!(
            s.iter()
                .map(|f| (f.resource_id.as_deref(), f.witness_callsite_id.as_deref()))
                .collect::<Vec<_>>(),
            vec![(Some("t/K"), Some("cs/S2"))],
            "S keeps the nearer pick through cs/S2 (dist 2), not the first-seen cs/S1 (dist 3)"
        );
    }

    /// T3b (2): a recursive member's producer entry replaces its walk pick IN
    /// PLACE: the picks keep their positions. Called on the production walk
    /// with literal inputs: sibling X's direct facts give picks [K1, K2] in
    /// key order; an own entry under K1's key at the same distance with a
    /// smaller first-hop sort key wins K1's slot.
    /// DISCRIMINATION: push instead of replace → three picks → fails.
    #[test]
    fn t3b_producer_replacement_keeps_the_pick_position() {
        let edge_cx = TypedOutEdge::new(
            "X".into(),
            "direct-call".into(),
            Some("cs/CX".into()),
            None,
            None,
        );
        let edge_own = TypedOutEdge::new(
            "P".into(),
            "direct-call".into(),
            Some("cs/A0".into()),
            None,
            None,
        );
        let g = TypedEdgeGraph {
            nodes: strs(&["C", "X"]),
            outgoing: [("C".to_string(), vec![edge_cx.clone()])].into(),
            unresolved_sources: BTreeSet::new(),
        };
        let scc: HashMap<String, usize> = [("C".to_string(), 0), ("X".to_string(), 0)].into();
        let k1 = insert("X", "t/1");
        let k2 = insert("X", "t/2");
        let direct: RoutineDirectFacts =
            [("X".to_string(), dedup_direct(&[k1.clone(), k2.clone()]))].into();
        let mut own_fact = k1.clone();
        own_fact.subject = "P".into();
        own_fact.witness_operation_id = Some("P/op1".into());
        let own = [ResolvedEntry {
            state: 0,
            rep: Arc::new(own_fact),
            dist: 1,
            first_hop: &edge_own,
        }];
        let cones: ConeMap = HashMap::new();
        // Precondition: the own entry wins K1 (same distance, smaller sort key).
        assert!(edge_own.sort_key < edge_cx.sort_key);
        let picks = inherited_facts_by_bfs("C", &g, &direct, &scc, &cones, &own);
        let got: Vec<(Option<&str>, Option<&str>, &str)> = picks
            .iter()
            .map(|(rep, hop)| {
                (
                    rep.resource_id.as_deref(),
                    rep.witness_operation_id.as_deref(),
                    hop.callsite.as_deref().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (Some("t/1"), Some("P/op1"), "cs/A0"),
                (Some("t/2"), None, "cs/CX")
            ],
            "the producer took K1's slot; K2 kept its position"
        );
    }

    /// ENG-130: `cone_of_candidates` keeps, per key, the winner a merge of the candidates in
    /// turn keeps (min dist; equal dist, the smaller rep key; a full tie, the EARLIER one),
    /// emits the keys in order whatever order they came in, and a successor's entry carries
    /// one more hop and no guard. The rep keys are stated by assignment.
    #[test]
    fn a_cone_keeps_each_keys_merge_winner_in_key_order() {
        let entry = |witness: &str, rep_key: &str, dist: usize, guarded: bool| {
            let mut f = insert("M", "t/K");
            f.witness_operation_id = Some(witness.into());
            ConeFactEntry {
                rep: Arc::new(f),
                rep_key: Arc::from(rep_key),
                dist,
                guard: guarded.then(|| {
                    Arc::new(EntryGuard {
                        reqs: vec![(0, true)],
                        base_key: Arc::from("s"),
                    })
                }),
            }
        };
        let (k, s): (Arc<str>, Arc<str>) = (Arc::from("k"), Arc::from("s"));
        let succ_k = entry("succ-k", "z", 0, false);
        let succ_s = entry("succ-s", "a", 4, true);
        let cands = vec![
            Cand::owned(Arc::clone(&k), entry("far", "a", 2, false)),
            Cand::succ(&k, &succ_k), // dist 1: nearer than "far"
            Cand::owned(Arc::clone(&k), entry("smaller-rep", "b", 1, false)), // ties dist, "b" < "z"
            Cand::owned(Arc::clone(&k), entry("full-tie-later", "b", 1, false)),
            Cand::succ(&s, &succ_s),
            Cand::owned(Arc::from("j"), entry("only-j", "a", 3, false)),
        ];
        let mut b = ConeBuilder::new();
        cands.into_iter().for_each(|c| b.push(c));
        let cone = b.finish();
        let got: Vec<(&str, &str, usize, bool)> = cone
            .iter()
            .map(|(key, e)| {
                (
                    &**key,
                    e.rep.witness_operation_id.as_deref().unwrap(),
                    e.dist,
                    e.guard.is_some(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("j", "only-j", 3, false),
                ("k", "smaller-rep", 1, false),
                ("s", "succ-s", 5, false),
            ]
        );
    }

    /// ENG-130 (Fable): `fact_cone_for_scc` with no anchor (a recursive or multi-member SCC)
    /// reads a successor's guarded entry under its BASE key, one hop further and unguarded, so
    /// it collapses with the plain copy of the same fact. Hand-stated successor cone: `K` at
    /// dist 3 and its guarded copy `K|..` at dist 1; the cone keeps one `K`, the guarded
    /// copy's rep at dist 2.
    #[test]
    fn a_successors_guarded_entry_enters_under_its_base_key() {
        let entry = |witness: &str, dist: usize, guard: Option<Arc<EntryGuard>>| {
            let mut f = insert("M", "t/K");
            f.witness_operation_id = Some(witness.into());
            ConeFactEntry {
                rep_key: Arc::from(rep_key(&f)),
                rep: Arc::new(f),
                dist,
                guard,
            }
        };
        let base: Arc<str> = Arc::from("K");
        let gkey = guarded_key(&base, &[(0, true)]);
        let mut succ: ConeFacts = BTreeMap::new();
        succ.insert(Arc::clone(&base), entry("plain", 3, None));
        succ.insert(
            Arc::clone(&gkey),
            entry(
                "guarded",
                1,
                Some(Arc::new(EntryGuard {
                    reqs: vec![(0, true)],
                    base_key: Arc::clone(&base),
                })),
            ),
        );
        let cones: ConeMap = [(1usize, Arc::new(FrozenCone::freeze(succ)))].into();
        let cone = fact_cone_for_scc(
            &strs(&["C"]),
            &[1usize].into(),
            &cones,
            &HashMap::new(),
            None,
        );
        let got: Vec<(&str, &str, usize, bool)> = cone
            .iter()
            .map(|(k, e)| {
                (
                    &**k,
                    e.rep.witness_operation_id.as_deref().unwrap(),
                    e.dist,
                    e.guard.is_some(),
                )
            })
            .collect();
        assert_eq!(got, [("K", "guarded", 2, false)]);
    }

    /// ENG-130 (sol): a key keeps the FIRST candidate's key allocation, as the old map's
    /// insert did, even when a later candidate with its own (equal) key text wins the entry.
    /// Hand-stated: two separately allocated `k` keys; the second wins on distance.
    #[test]
    fn a_cone_keeps_the_first_candidates_key_allocation() {
        let entry = |witness: &str, dist: usize| {
            let mut f = insert("M", "t/K");
            f.witness_operation_id = Some(witness.into());
            ConeFactEntry {
                rep: Arc::new(f),
                rep_key: Arc::from("r"),
                dist,
                guard: None,
            }
        };
        let (first, later): (Arc<str>, Arc<str>) = (Arc::from("k"), Arc::from("k"));
        assert!(
            !Arc::ptr_eq(&first, &later),
            "precondition: two allocations of one text"
        );
        let mut b = ConeBuilder::new();
        b.push(Cand::owned(Arc::clone(&first), entry("far", 2)));
        b.push(Cand::owned(Arc::clone(&later), entry("near", 1)));
        let cone = b.finish();
        let (key, e) = cone.iter().next().expect("one entry");
        assert_eq!(e.rep.witness_operation_id.as_deref(), Some("near"));
        assert!(Arc::ptr_eq(key, &first), "the first candidate's key");
    }

    /// ENG-130 (sol): the builder's early reduces (which bound its memory under a
    /// high-overlap fan-in) give the cone a single reduce gives: the same entries, winners and
    /// keys. 20,000 candidates over 3,000 keys, fed in chunks of 2,000 with a reduce allowed
    /// after each. Hand-stated (sol): an even key's candidates get strictly nearer with each
    /// round (a strict winner arrives AFTER an early reduce), an odd key's all tie (the
    /// earliest must survive every reduce).
    #[test]
    fn early_reduces_give_the_one_reduce_cone() {
        let cand = |i: usize| {
            let (k, round) = (i % 3000, i / 3000);
            let mut f = insert("M", "t/K");
            f.witness_operation_id = Some(format!("w{i}"));
            Cand::owned(
                Arc::from(format!("k{k}").as_str()),
                ConeFactEntry {
                    rep: Arc::new(f),
                    rep_key: Arc::from(format!("r{}", k % 4).as_str()),
                    dist: if k % 2 == 0 { 10 - round } else { 3 },
                    guard: None,
                },
            )
        };
        let shape = |cone: &FrozenCone| -> Vec<(String, String, usize)> {
            cone.iter()
                .map(|(k, e)| {
                    (
                        k.to_string(),
                        e.rep.witness_operation_id.clone().unwrap(),
                        e.dist,
                    )
                })
                .collect()
        };
        let mut once = ConeBuilder::new();
        (0..20_000).for_each(|i| once.push(cand(i)));
        let mut chunked = ConeBuilder::new();
        for i in 0..20_000 {
            chunked.push(cand(i));
            if i % 2000 == 1999 {
                chunked.bound();
            }
        }
        assert!(chunked.reduced > 0, "precondition: an early reduce ran");
        let got = shape(&chunked.finish());
        assert_eq!(got, shape(&once.finish()));
        // Precondition on the expected cone: k0's winner is its last (nearest) candidate,
        // k1's its first.
        let of = |k: &str| got.iter().find(|(x, ..)| x == k).unwrap().1.clone();
        assert_eq!(
            (of("k0"), of("k1")),
            ("w18000".to_string(), "w1".to_string())
        );
    }

    /// ENG-130: a full tie keeps the EARLIER candidate at any size, which needs the sort to
    /// keep equal keys in merge order (a small input passes with an unstable sort too: below
    /// ~20 elements it is an insertion sort). Two keys interleaved, 200 full ties each.
    #[test]
    fn a_full_tie_keeps_the_earliest_candidate_in_a_large_cone() {
        let entries: Vec<(Arc<str>, ConeFactEntry)> = (0..400)
            .map(|i| {
                let mut f = insert("M", "t/K");
                f.witness_operation_id = Some(format!("w{i}"));
                let key: Arc<str> = Arc::from(if i % 2 == 0 { "b" } else { "a" });
                let e = ConeFactEntry {
                    rep: Arc::new(f),
                    rep_key: Arc::from("r"),
                    dist: 1,
                    guard: None,
                };
                (key, e)
            })
            .collect();
        let mut b = ConeBuilder::new();
        entries
            .into_iter()
            .for_each(|(k, e)| b.push(Cand::owned(k, e)));
        let cone = b.finish();
        let got: Vec<(&str, &str)> = cone
            .iter()
            .map(|(k, e)| (&**k, e.rep.witness_operation_id.as_deref().unwrap()))
            .collect();
        assert_eq!(got, [("a", "w1"), ("b", "w0")]);
    }

    /// ENG-109: a reader sees a cone in KEY ORDER. A downstream cone holds `K` and its
    /// guarded copy (one base key, two reps) at the SAME distance; at equal distance and first
    /// hop the BFS walk keeps the first entry it meets per base key (since ENG-115 a nearer one
    /// would replace it), and in key order the plain `K` comes first, so its rep is picked.
    /// Hand-stated: the cone is built literally (a test-only freeze of a `BTreeMap`). It pins
    /// the reader's first-in-key-order pick; production's key order is pinned by
    /// `a_cone_keeps_each_keys_merge_winner_in_key_order` (ENG-130). DISCRIMINATION: a freeze
    /// that reverses the order picks the guarded copy's rep (sol and Fable, ENG-109 review).
    #[test]
    fn a_frozen_cone_keeps_key_order_for_an_equal_distance_bfs_pick() {
        let edge_cm = TypedOutEdge::new(
            "M".into(),
            "direct-call".into(),
            Some("cs/CM".into()),
            None,
            None,
        );
        let g = TypedEdgeGraph {
            nodes: strs(&["C", "M"]),
            outgoing: [("C".to_string(), vec![edge_cm])].into(),
            unresolved_sources: BTreeSet::new(),
        };
        let scc: HashMap<String, usize> = [("C".to_string(), 0), ("M".to_string(), 1)].into();
        let mut plain = insert("M", "t/K");
        plain.witness_operation_id = Some("M/plain".into());
        let mut guarded = plain.clone();
        guarded.witness_operation_id = Some("M/guarded".into());
        let base: Arc<str> = Arc::from(inherited_fact_key(&plain).as_str());
        let gkey = guarded_key(&base, &[(0, true)]);
        assert!(base < gkey, "precondition: the plain key sorts first");
        let entry = |f: CapabilityFact, guard: Option<Arc<EntryGuard>>| ConeFactEntry {
            rep_key: Arc::from(rep_key(&f)),
            rep: Arc::new(f),
            dist: 0,
            guard,
        };
        let mut cone: ConeFacts = BTreeMap::new();
        cone.insert(Arc::clone(&base), entry(plain, None));
        cone.insert(
            Arc::clone(&gkey),
            entry(
                guarded,
                Some(Arc::new(EntryGuard {
                    reqs: vec![(0, true)],
                    base_key: Arc::clone(&base),
                })),
            ),
        );
        let cones: ConeMap = [(1usize, Arc::new(FrozenCone::freeze(cone)))].into();
        let direct: RoutineDirectFacts = HashMap::new();
        let picks = inherited_facts_by_bfs("C", &g, &direct, &scc, &cones, &[]);
        assert_eq!(
            picks
                .iter()
                .map(|(rep, _)| rep.witness_operation_id.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("M/plain")],
            "one base key, one pick: at equal distance, the first in key order"
        );
    }

    /// ENG-115: the recursive member's BFS pick follows [`candidate_wins`] (the singleton's
    /// rule): the NEAREST entry of a base key wins, whatever its key order. `M`'s cone holds
    /// fact `K` twice under one base key: the plain copy (first in key order) at distance 2,
    /// the guarded copy at 0. The guarded copy's witness is the nearer one.
    /// DISCRIMINATION: the first-seen pick (pre-ENG-115) reports `M/plain`.
    #[test]
    fn the_bfs_pick_takes_the_nearest_entry_of_a_base_key() {
        let edge_cm = TypedOutEdge::new(
            "M".into(),
            "direct-call".into(),
            Some("cs/CM".into()),
            None,
            None,
        );
        let g = TypedEdgeGraph {
            nodes: strs(&["C", "M"]),
            outgoing: [("C".to_string(), vec![edge_cm])].into(),
            unresolved_sources: BTreeSet::new(),
        };
        let scc: HashMap<String, usize> = [("C".to_string(), 0), ("M".to_string(), 1)].into();
        let mut plain = insert("M", "t/K");
        plain.witness_operation_id = Some("M/plain".into());
        let mut guarded = plain.clone();
        guarded.witness_operation_id = Some("M/guarded".into());
        let base: Arc<str> = Arc::from(inherited_fact_key(&plain).as_str());
        let gkey = guarded_key(&base, &[(0, true)]);
        assert!(
            base < gkey,
            "precondition: the farther plain key sorts first"
        );
        let entry =
            |f: CapabilityFact, dist: usize, guard: Option<Arc<EntryGuard>>| ConeFactEntry {
                rep_key: Arc::from(rep_key(&f)),
                rep: Arc::new(f),
                dist,
                guard,
            };
        let mut cone: ConeFacts = BTreeMap::new();
        cone.insert(Arc::clone(&base), entry(plain, 2, None));
        cone.insert(
            Arc::clone(&gkey),
            entry(
                guarded,
                0,
                Some(Arc::new(EntryGuard {
                    reqs: vec![(0, true)],
                    base_key: Arc::clone(&base),
                })),
            ),
        );
        let cones: ConeMap = [(1usize, Arc::new(FrozenCone::freeze(cone)))].into();
        let direct: RoutineDirectFacts = HashMap::new();
        let picks = inherited_facts_by_bfs("C", &g, &direct, &scc, &cones, &[]);
        assert_eq!(
            picks
                .iter()
                .map(|(rep, _)| rep.witness_operation_id.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("M/guarded")],
            "one base key, one pick: the nearest"
        );
    }

    /// ENG-115: the nearest entry wins across the walk's items too. `C` calls `M1` (edge first)
    /// and `M2`; `M1`'s cone holds `K` at distance 3, `M2`'s at 0. The BFS meets `M1` first;
    /// `M2`'s copy (1 hop + 0) is nearer than `M1`'s (1 + 3) and is the pick, with `M2`'s first
    /// hop.
    /// DISCRIMINATION: the first-seen pick (pre-ENG-115) reports `M1/far`.
    #[test]
    fn the_bfs_pick_takes_the_nearest_entry_across_callees() {
        let edge = |to: &str, cs: &str| {
            TypedOutEdge::new(to.into(), "direct-call".into(), Some(cs.into()), None, None)
        };
        let (e1, e2) = (edge("M1", "cs/C1"), edge("M2", "cs/C2"));
        let g = TypedEdgeGraph {
            nodes: strs(&["C", "M1", "M2"]),
            outgoing: [("C".to_string(), vec![e1, e2])].into(),
            unresolved_sources: BTreeSet::new(),
        };
        let scc: HashMap<String, usize> = [
            ("C".to_string(), 0),
            ("M1".to_string(), 1),
            ("M2".to_string(), 2),
        ]
        .into();
        let mut far = insert("M1", "t/K");
        far.witness_operation_id = Some("M1/far".into());
        let mut near = far.clone();
        near.witness_operation_id = Some("M2/near".into());
        let key: Arc<str> = Arc::from(inherited_fact_key(&far).as_str());
        assert_eq!(
            &*key,
            inherited_fact_key(&near).as_str(),
            "precondition: both copies share one key"
        );
        let cone_of = |f: CapabilityFact, dist: usize| {
            let mut c: ConeFacts = BTreeMap::new();
            c.insert(
                Arc::clone(&key),
                ConeFactEntry {
                    rep_key: Arc::from(rep_key(&f)),
                    rep: Arc::new(f),
                    dist,
                    guard: None,
                },
            );
            Arc::new(FrozenCone::freeze(c))
        };
        let cones: ConeMap = [(1usize, cone_of(far, 3)), (2usize, cone_of(near, 0))].into();
        let direct: RoutineDirectFacts = HashMap::new();
        let picks = inherited_facts_by_bfs("C", &g, &direct, &scc, &cones, &[]);
        assert_eq!(
            picks
                .iter()
                .map(|(rep, hop)| (rep.witness_operation_id.as_deref(), hop.to.as_str()))
                .collect::<Vec<_>>(),
            vec![(Some("M2/near"), "M2")],
            "one key, one pick: the nearer callee's copy, through its own first hop"
        );
    }

    /// ENG-115: a SIBLING member's direct fact competes too (the walk's first pick site).
    /// {C, T} is recursive; `C` calls `D` first (its cone holds `K` at distance 2, so 1 + 2)
    /// and then its sibling `T`, which holds `K` directly (1 hop). The sibling's copy is
    /// nearer and is the pick, through `C`'s edge to `T`.
    /// DISCRIMINATION: the first-seen pick at the sibling site alone (the downstream and own
    /// sites unchanged) keeps `D/far`.
    #[test]
    fn the_bfs_pick_takes_a_nearer_siblings_direct_fact() {
        let edge = |to: &str, cs: &str| {
            TypedOutEdge::new(to.into(), "direct-call".into(), Some(cs.into()), None, None)
        };
        let (cd, ct) = (edge("D", "cs/CD"), edge("T", "cs/CT"));
        let g = TypedEdgeGraph {
            nodes: strs(&["C", "T", "D"]),
            outgoing: [("C".to_string(), vec![cd, ct])].into(),
            unresolved_sources: BTreeSet::new(),
        };
        let scc: HashMap<String, usize> = [
            ("C".to_string(), 0),
            ("T".to_string(), 0),
            ("D".to_string(), 1),
        ]
        .into();
        let mut far = insert("D", "t/K");
        far.witness_operation_id = Some("D/far".into());
        let mut near = insert("T", "t/K");
        near.witness_operation_id = Some("T/near".into());
        let key: Arc<str> = Arc::from(inherited_fact_key(&far).as_str());
        assert_eq!(
            &*key,
            inherited_fact_key(&near).as_str(),
            "precondition: both copies share one key"
        );
        let mut cone: ConeFacts = BTreeMap::new();
        cone.insert(
            Arc::clone(&key),
            ConeFactEntry {
                rep_key: Arc::from(rep_key(&far)),
                rep: Arc::new(far),
                dist: 2,
                guard: None,
            },
        );
        let cones: ConeMap = [(1usize, Arc::new(FrozenCone::freeze(cone)))].into();
        let direct: RoutineDirectFacts = [("T".to_string(), dedup_direct(&[near]))].into();
        let picks = inherited_facts_by_bfs("C", &g, &direct, &scc, &cones, &[]);
        assert_eq!(
            picks
                .iter()
                .map(|(rep, hop)| (rep.witness_operation_id.as_deref(), hop.to.as_str()))
                .collect::<Vec<_>>(),
            vec![(Some("T/near"), "T")],
            "one key, one pick: the sibling's nearer direct fact"
        );
    }

    // -- T7 -----------------------------------------------------------------------

    /// The `scc_set_tests` T4 source: G's write is guarded by `Flag`; M (a
    /// singleton) takes it through G's frame-bound entry (`substitute_entry`),
    /// the recursive {A, B} through G's cone with the guard dropped. The
    /// `Modify`'s Boolean is consumed, so it raises no implicit error (G20)
    /// and G has the one fact the tests below count.
    const GUARD_SRC: &str = r#"
codeunit 50100 C
{
    var
        Rec2: Record Cust;

    procedure A()
    begin
        B();
    end;

    procedure B()
    begin
        G(true);
        A();
    end;

    procedure G(Flag: Boolean)
    begin
        if Flag then
            if Rec2.Modify() then;
    end;

    procedure N()
    begin
        G(false);
    end;

    procedure M()
    begin
        G(true);
    end;
}
"#;

    fn id_of(m: &Model, name: &str) -> String {
        let ids: Vec<&str> = m
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == name)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(ids.len(), 1, "precondition: one routine {name}");
        ids[0].to_string()
    }

    /// The one ref of `id` (asserted).
    fn only_ref(raw: &InheritedFacts, id: &str) -> InheritedRef {
        let s = raw
            .code_only()
            .get(id)
            .unwrap_or_else(|| panic!("{id} has raw"));
        assert_eq!(s.len(), 1, "precondition: {id} inherits one fact: {s:?}");
        s.refs()[0]
    }

    /// T7 (i): one callee fact reached by several subjects through different
    /// hops is ONE rep: M through G's GUARDED entry (carried per edge), A and
    /// B through the same entry with the guard dropped. Their hops differ.
    #[test]
    fn t7_one_rep_across_subjects_and_guards() {
        let m = model(GUARD_SRC);
        let base = build_r3a3_source_only_base(&m);
        let [a, b, mm, n] = ["A", "B", "M", "N"].map(|r| id_of(&m, r));
        // Precondition: G's write reaches its singleton callers through a
        // GUARDED (frame-bound) entry: the same call with `false` gets
        // nothing, so M's `true` took the substituted entry.
        assert!(
            base.raw.code_only().get(&n).is_some_and(|s| s.is_empty()),
            "precondition: N's G(false) contradicts the guard"
        );
        let (ra, rb, rm) = (
            only_ref(&base.raw, &a),
            only_ref(&base.raw, &b),
            only_ref(&base.raw, &mm),
        );
        assert_eq!(
            ra.rep, rm.rep,
            "A (guard dropped) and M (guarded) share the rep"
        );
        assert_eq!(rb.rep, rm.rep, "B and M share the rep");
        assert!(
            ra.hop != rm.hop && rb.hop != rm.hop && ra.hop != rb.hop,
            "three hops"
        );
    }

    /// T7 (ii): A and B make hops with IDENTICAL (via, call site, op, event)
    /// (a literal shared call-site id) to C. They get different hops, and
    /// every view reports its own subject.
    /// DISCRIMINATION: intern hops without the subject → one hop, and B's
    /// view reports subject A → fails.
    #[test]
    fn t7_identical_hop_content_of_two_subjects_stays_apart() {
        let typed = vec![
            call_edge("A", "C", "cs/shared"),
            call_edge("B", "C", "cs/shared"),
        ];
        let direct: Direct = [("C".to_string(), vec![insert("C", "t/C")])].into();
        let out = compose(&typed, &["A", "B", "C"], &direct);
        let (ra, rb) = (only_ref(&out.raw, "A"), only_ref(&out.raw, "B"));
        assert_eq!(ra.rep, rb.rep, "precondition: one rep");
        assert_ne!(ra.hop, rb.hop, "a hop belongs to its subject");
        for id in ["A", "B"] {
            let s = out.raw.code_only().get(id).unwrap();
            assert!(
                s.iter().all(|v| v.subject() == id),
                "{id}'s views report {id}"
            );
            assert!(
                out.raw
                    .code_only()
                    .materialized(id)
                    .iter()
                    .all(|f| f.subject == id)
            );
        }
    }

    /// T7 (iii): one subject, two edges from ONE call site to two targets (an
    /// interface dispatch shape) → ONE hop: content, not the edge, is the key.
    /// DISCRIMINATION: intern hops by edge address → two hops → fails.
    #[test]
    fn t7_one_call_site_two_targets_is_one_hop() {
        let typed = vec![call_edge("A", "C", "cs/1"), call_edge("A", "D", "cs/1")];
        let direct: Direct = [
            ("C".to_string(), vec![insert("C", "t/C")]),
            ("D".to_string(), vec![insert("D", "t/D")]),
        ]
        .into();
        let out = compose(&typed, &["A", "C", "D"], &direct);
        let s = out.raw.code_only().get("A").unwrap();
        assert_eq!(s.len(), 2, "precondition: A inherits two facts");
        assert_ne!(s.refs()[0].rep, s.refs()[1].rep, "precondition: two reps");
        assert_eq!(s.refs()[0].hop, s.refs()[1].hop, "one hop");
        assert_eq!(out.raw.tables().hops.len(), 1, "one hop row in the table");
    }

    /// T7 (iv): call sites `None` and `Some("")` are different hops.
    /// DISCRIMINATION: intern `None` as `Some("")` → one hop → fails.
    #[test]
    fn t7_none_and_empty_call_sites_differ() {
        let mut none = call_edge("A", "C", "");
        none.callsite_id = None;
        let empty = call_edge("A", "D", "");
        let direct: Direct = [
            ("C".to_string(), vec![insert("C", "t/C")]),
            ("D".to_string(), vec![insert("D", "t/D")]),
        ]
        .into();
        let out = compose(&[none, empty], &["A", "C", "D"], &direct);
        let s = out.raw.code_only().get("A").unwrap();
        assert_eq!(s.len(), 2, "precondition: A inherits two facts");
        assert_ne!(
            s.refs()[0].hop,
            s.refs()[1].hop,
            "None and Some(\"\") are two hops"
        );
        let sites: BTreeSet<Option<String>> = out
            .raw
            .code_only()
            .materialized("A")
            .into_iter()
            .map(|f| f.witness_callsite_id)
            .collect();
        assert_eq!(sites, [None, Some(String::new())].into());
    }
}

/// Engine limits B5: the table family's FlowField read facts.
#[cfg(test)]
mod flow_field_fact_tests {
    use super::*;
    use crate::program::body::features::PTempState;
    use crate::program::model::flow_fields::{FlowFieldRead, FlowFieldSource};

    fn table_read(table_id: &str) -> FlowFieldRead {
        FlowFieldRead {
            field: "F".to_string(),
            source: FlowFieldSource::Table {
                table_id: table_id.to_string(),
                temporary: false,
            },
        }
    }

    /// Hand-stated: a persistent `CalcFields` on table 1 whose FlowFields
    /// count table 1 itself and table 2. Table 1's read is the host fact,
    /// once; table 2's is one derived fact.
    #[test]
    fn a_flowfield_over_its_own_table_is_one_read_fact() {
        let mut r = crate::engine::l5::test_support::routine("R", "procedure");
        let mut op = crate::engine::l5::test_support::record_op(
            "R/op0",
            "CalcFields",
            "Rec",
            Some("app/table/1"),
            Vec::new(),
            false,
        );
        op.temp_state.set(Some(PTempState {
            kind: "known".into(),
            value: Some(false),
            parameter_index: None,
        }));
        op.flow_field_reads = vec![table_read("app/table/1"), table_read("app/table/2")];
        r.record_operations = vec![op];
        let (facts, _, _) = direct_facts_for_routine(&r, &[]);
        let reads = |t: &str| {
            facts
                .iter()
                .filter(|f| f.op == "read" && f.resource_id.as_deref() == Some(t))
                .count()
        };
        assert_eq!(reads("app/table/1"), 1, "{facts:?}");
        assert_eq!(reads("app/table/2"), 1, "{facts:?}");
    }
}

#[cfg(test)]
mod eng266_coverage_tests {
    use super::*;

    /// ENG-382 (design §3.2): an undecided platform spelling makes no direct fact (it is
    /// unknown code): `Page.RunModal`, `Session.LogMessage`, `IsolatedStorage.Set`,
    /// `Hyperlink`, `Confirm` / `Message` / `Error`, `StrMenu`. Hand-stated: each site alone at
    /// `Platform` gives a fact (review L: per site, so no site is empty by default).
    #[test]
    fn an_undecided_site_makes_no_direct_fact() {
        use crate::program::body::features::PlatformBinding;
        let member = |i: usize, recv: &str, method: &str| {
            let mut cs =
                crate::engine::l5::test_support::call_site(&format!("R/cs{i}"), method, Vec::new());
            cs.callee = PCallee::Member {
                receiver: recv.into(),
                method: method.into(),
            };
            cs
        };
        let bare = |i: usize, name: &str| {
            crate::engine::l5::test_support::call_site(&format!("R/cs{i}"), name, Vec::new())
        };
        let sites = [
            member(0, "Page", "RunModal"),
            member(1, "Session", "LogMessage"),
            member(2, "IsolatedStorage", "Set"),
            bare(3, "Hyperlink"),
            bare(4, "Confirm"),
            bare(5, "Message"),
            bare(6, "Error"),
            bare(7, "StrMenu"),
        ];
        for site in sites {
            let ops = |p: PlatformBinding| -> std::collections::BTreeSet<&'static str> {
                let mut r = crate::engine::l5::test_support::routine("R", "procedure");
                let mut cs = site.clone();
                cs.platform = p;
                r.call_sites = vec![cs];
                direct_facts_for_routine(&r, &[])
                    .0
                    .iter()
                    .map(|f| f.op)
                    .collect()
            };
            let platform = ops(PlatformBinding::Platform);
            assert!(
                !platform.is_empty(),
                "precondition: {} gives a fact at Platform",
                site.callee_text
            );
            assert_eq!(
                ops(PlatformBinding::Undecided),
                std::collections::BTreeSet::new(),
                "{}",
                site.callee_text
            );
        }
    }
}

/// ENG-482: the errors BC raises at a `Truncate` (measured on BC 28.4, ENG-479
/// probe r1), on a real model: the subscriber mark comes from attach
/// (`program_calls::mark_delete_events_subscribed`), the temp state from the
/// record types.
#[cfg(test)]
mod eng482_truncate_tests {
    use super::*;

    const SRC: &str = r#"
table 50480 "T482 Sub"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50481 "T482 Plain"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50482 "T482 Before"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50483 "T482 Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"T482 Sub", 'OnAfterDeleteEvent', '', false, false)]
    local procedure SubAfterDelete(var Rec: Record "T482 Sub"; RunTrigger: Boolean)
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"T482 Plain", 'OnAfterInsertEvent', '', false, false)]
    local procedure PlainAfterInsert(var Rec: Record "T482 Plain"; RunTrigger: Boolean)
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"T482 Before", 'OnBeforeDeleteEvent', '', false, false)]
    local procedure BeforeBeforeDelete(var Rec: Record "T482 Before"; RunTrigger: Boolean)
    begin
    end;
}
codeunit 50484 "T482 Ops"
{
    procedure SubscribedTruncate()
    var
        R: Record "T482 Sub";
    begin
        R.Truncate();
    end;

    procedure BeforeTruncate()
    var
        R: Record "T482 Before";
    begin
        R.Truncate();
    end;

    procedure PlainTruncate()
    var
        R: Record "T482 Plain";
    begin
        R.Truncate();
    end;

    procedure TempTruncate()
    var
        T: Record "T482 Plain" temporary;
    begin
        T.Truncate();
    end;

    procedure TempSubscribedTruncate()
    var
        T: Record "T482 Sub" temporary;
    begin
        T.Truncate();
    end;

    procedure ParamTruncate(var R: Record "T482 Plain")
    begin
        R.Truncate();
    end;

    procedure CallResultTruncate()
    begin
        GetSub().Truncate();
    end;

    local procedure GetSub() R: Record "T482 Sub"
    begin
    end;
}
table 50485 "T482 Guard"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    trigger OnInsert()
    begin
        if not Rec.IsTemporary() then
            Error('temporary only');
    end;
}
table 50486 "Temporary Orders"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50487 "T482 TT"
{
    TableType = Temporary;
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
#if ALT
table 50490 "T482 Alt"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
#else
table 50490 "T482 Alt"
{
    TableType = Temporary;
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
#endif
page 50488 "T482 Page"
{
    SourceTable = "T482 Plain";
    SourceTableTemporary = true;
    trigger OnOpenPage()
    begin
        Rec.Truncate();
    end;
}
codeunit 50489 "T482 Decl"
{
    procedure GuardTruncate()
    var
        R: Record "T482 Guard";
    begin
        R.Truncate();
    end;

    procedure GuardParamTruncate(var R: Record "T482 Guard")
    begin
        R.Truncate();
    end;

    procedure NameTruncate(R: Record "Temporary Orders")
    begin
        R.Truncate();
    end;

    procedure NameTokenTruncate(R: Record "Temporary Orders" temporary)
    begin
        R.Truncate();
    end;

    procedure TableTypeTruncate()
    var
        R: Record "T482 TT";
    begin
        R.Truncate();
    end;

    procedure AltTruncate()
    var
        R: Record "T482 Alt";
    begin
        R.Truncate();
    end;

    procedure EntryGuardTruncate()
    var
        R: Record "T482 Plain";
    begin
        if not R.IsTemporary() then
            Error('temporary only');
        R.Truncate();
    end;

    procedure WithTruncate()
    var
        R: Record "T482 Plain";
        S: Record "T482 Plain";
    begin
        with S do begin
            K := 1;
        end;
        R.Truncate();
    end;

    procedure WithQuotedTruncate()
    var
        "My R": Record "T482 Plain";
        S: Record "T482 Plain";
    begin
        with S do begin
            K := 1;
        end;
        "My R".Truncate();
    end;
}
codeunit 50492 "T482 IfQuoted"
{
    var
#if TEMP
        "G X": Record "T482 Plain" temporary;
#else
        "G X": Record "T482 Plain";
#endif

#if not TEMP
    procedure WipeQuoted()
    begin
        "G X".Truncate();
    end;
#endif
}
codeunit 50493 "T482 TempGlobal"
{
    var
        G: Record "T482 Plain" temporary;

    procedure WipeTemp()
    begin
        G.Truncate();
    end;
}
codeunit 50491 "T482 IfGlobal"
{
    var
#if TEMP
        G: Record "T482 Plain" temporary;
#else
        G: Record "T482 Plain";
#endif

#if not TEMP
    procedure Wipe()
    begin
        G.Truncate();
    end;
#endif
}
"#;

    /// Routine name -> its `error-implicit` facts: (resource, witness operation).
    type Errors = BTreeMap<String, Vec<(Option<String>, Option<String>)>>;

    fn errors() -> Errors {
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("src/a.al".to_string(), SRC.to_string())],
            "48200000-0000-4000-8000-000000000482",
        );
        m.workspace
            .routines
            .iter()
            .map(|r| {
                let (facts, _, _) = direct_facts_for_routine(r, &[]);
                let errs = facts
                    .iter()
                    .filter(|f| f.op == "error-implicit")
                    .map(|f| (f.resource_id.clone(), f.witness_operation_id.clone()))
                    .collect();
                (r.name.clone(), errs)
            })
            .collect()
    }

    fn routine(name: &str) -> ModelRoutine {
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("src/a.al".to_string(), SRC.to_string())],
            "48200000-0000-4000-8000-000000000482",
        );
        m.workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .expect(name)
            .clone()
    }

    fn one(errs: &Errors, r: &str) -> String {
        match errs[r].as_slice() {
            [(Some(rid), Some(_))] => rid.clone(),
            other => panic!("{r}: {other:?}"),
        }
    }

    /// Hand-stated rows: a loaded delete-event subscriber on the record's own
    /// table (after or before) -> subscribed; a temporary var -> temporary,
    /// even on a subscribed table (BC checks it first); a `var` parameter ->
    /// may be temporary; a call's result on a subscribed table -> subscribed;
    /// a physical local of a table with only another table's delete
    /// subscriber and its own insert subscriber -> no error at all.
    #[test]
    fn truncate_errors_eng482() {
        let e = errors();
        assert_eq!(one(&e, "SubscribedTruncate"), TRUNCATE_SUBSCRIBED);
        assert_eq!(one(&e, "BeforeTruncate"), TRUNCATE_SUBSCRIBED);
        assert_eq!(one(&e, "TempTruncate"), TRUNCATE_TEMPORARY);
        assert_eq!(one(&e, "TempSubscribedTruncate"), TRUNCATE_TEMPORARY);
        assert_eq!(one(&e, "ParamTruncate"), TRUNCATE_MAY_BE_TEMPORARY);
        assert_eq!(one(&e, "CallResultTruncate"), TRUNCATE_SUBSCRIBED);
        assert!(e["PlainTruncate"].is_empty(), "{:?}", e["PlainTruncate"]);
    }

    /// sol r1 P2 1+2: "temporary" for the error only by declaration. Hand-stated
    /// rows (no subscriber on any of these tables): a physical local of a table
    /// whose `OnInsert` guards `IsTemporary` -> nothing (the guard proves no
    /// record temporary; the temp state says Known(true)); a `var` parameter of
    /// it -> may; a by-value parameter of a table NAMED "Temporary Orders" ->
    /// nothing, with the modifier token -> temporary; a `TableType = Temporary`
    /// table's physical-looking local -> temporary; a `SourceTableTemporary`
    /// page's `Rec` -> temporary; a physical local behind an entry guard ->
    /// nothing (the guard raises first); a table `TableType = Temporary` in
    /// one `#if` build only -> nothing (as its temp state).
    #[test]
    fn declared_temporariness_eng482() {
        let e = errors();
        assert!(e["GuardTruncate"].is_empty(), "{:?}", e["GuardTruncate"]);
        assert_eq!(one(&e, "GuardParamTruncate"), TRUNCATE_MAY_BE_TEMPORARY);
        assert!(e["NameTruncate"].is_empty(), "{:?}", e["NameTruncate"]);
        assert_eq!(one(&e, "NameTokenTruncate"), TRUNCATE_TEMPORARY);
        assert_eq!(one(&e, "TableTypeTruncate"), TRUNCATE_TEMPORARY);
        assert_eq!(one(&e, "OnOpenPage"), TRUNCATE_TEMPORARY);
        // `TableType = Temporary` in one `#if` build only: not a proof.
        assert!(e["AltTruncate"].is_empty(), "{:?}", e["AltTruncate"]);
        assert!(
            e["EntryGuardTruncate"].is_empty(),
            "{:?}",
            e["EntryGuardTruncate"]
        );
    }

    /// sol r2 P2 W1: an unrelated `with` (the routine is opaque to names) cannot
    /// shadow a Record variable, so `R`'s physical declaration holds -> nothing.
    #[test]
    fn a_with_keeps_a_physical_declaration_eng482() {
        assert!(routine("WithTruncate").names_opaque, "precondition");
        let e = errors();
        assert!(e["WithTruncate"].is_empty(), "{:?}", e["WithTruncate"]);
    }

    /// sol r2 P2 W2: a global declared `temporary` in one `#if` arm and physical in
    /// the other is no proof of temporary -> nothing on an unsubscribed table.
    #[test]
    fn an_if_arm_declaration_disagreement_is_no_proof_eng482() {
        // Precondition: the record's state is not known (ENG-800), so its declarations decide.
        let r = routine("Wipe");
        let op = r
            .record_operations
            .iter()
            .find(|o| o.op == "Truncate")
            .expect("the Truncate");
        assert!(!op.delete_events_subscribed, "precondition");
        assert_eq!(
            op.temp_state
                .get(&r)
                .and_then(crate::program::body::features::PTempState::known_value),
            None,
            "precondition"
        );
        let e = errors();
        assert!(e["Wipe"].is_empty(), "{:?}", e["Wipe"]);
    }

    /// Fable r2fix P2-1: W1 and W2 with QUOTED receivers (`"My R"`, `"G X"`): the
    /// op keeps the raw text, quotes included; the declaration is still found.
    #[test]
    fn quoted_receivers_keep_their_declaration_eng482() {
        assert!(routine("WithQuotedTruncate").names_opaque, "precondition");
        let r = routine("WipeQuoted");
        let op = r
            .record_operations
            .iter()
            .find(|o| o.op == "Truncate")
            .expect("the Truncate");
        assert_eq!(op.record_variable_name, "\"G X\"", "precondition");
        assert!(!op.delete_events_subscribed, "precondition");
        let e = errors();
        assert!(
            e["WithQuotedTruncate"].is_empty(),
            "{:?}",
            e["WithQuotedTruncate"]
        );
        assert!(e["WipeQuoted"].is_empty(), "{:?}", e["WipeQuoted"]);
    }

    /// Fable r2fix P3-1: a plain global declared `temporary` (no `#if`) on an
    /// unsubscribed table -> temporary.
    #[test]
    fn a_temporary_global_is_temporary_eng482() {
        assert_eq!(one(&errors(), "WipeTemp"), TRUNCATE_TEMPORARY);
    }

    /// A routine opaque to names (a `with` record may own a name) knows no
    /// temporary declaration: `TempTruncate`'s temporary local becomes a may
    /// (sol r2 W1: a physical one still holds, `a_with_keeps_...`). Hand-stated:
    /// the row cloned with `names_opaque` set.
    #[test]
    fn an_opaque_routine_knows_no_temporary_declaration_eng482() {
        let mut r = routine("TempTruncate");
        let op = r
            .record_operations
            .iter()
            .find(|o| o.op == "Truncate")
            .expect("the Truncate");
        assert_eq!(op.declared_temporary, Some(true), "precondition");
        assert!(!op.delete_events_subscribed, "precondition");
        r.names_opaque = true;
        let (facts, _, _) = direct_facts_for_routine(&r, &[]);
        let errs: Vec<Option<&str>> = facts
            .iter()
            .filter(|f| f.op == "error-implicit")
            .map(|f| f.resource_id.as_deref())
            .collect();
        assert_eq!(errs, vec![Some(TRUNCATE_MAY_BE_TEMPORARY)]);
    }

    /// Fable r1 P3-1: an ABSENT temp state is not known, so a `Truncate` on a
    /// table with no delete-event subscriber may raise (no production path
    /// makes one today; the row states it by hand: `OpTemp::new(None)` on
    /// `PlainTruncate`, whose table nobody subscribes the delete events of).
    #[test]
    fn an_absent_temp_state_is_a_may_eng482() {
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &[("src/a.al".to_string(), SRC.to_string())],
            "48200000-0000-4000-8000-000000000482",
        );
        let mut r = m
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "PlainTruncate")
            .expect("PlainTruncate")
            .clone();
        assert!(!r.names_opaque);
        let op = r
            .record_operations
            .iter_mut()
            .find(|o| o.op == "Truncate")
            .expect("the Truncate");
        assert!(!op.delete_events_subscribed);
        op.temp_state = crate::program::model::workspace::OpTemp::new(None);
        // sol r1: and no declaration (as a call result's operation).
        op.declared_temporary = None;
        let (facts, _, _) = direct_facts_for_routine(&r, &[]);
        let errs: Vec<Option<&str>> = facts
            .iter()
            .filter(|f| f.op == "error-implicit")
            .map(|f| f.resource_id.as_deref())
            .collect();
        assert_eq!(errs, vec![Some(TRUNCATE_MAY_BE_TEMPORARY)]);
    }
}
