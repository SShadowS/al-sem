//! Policy types — port of al-sem `src/policy/policy-types.ts`.
//!
//! The compiled `Predicate` AST + `Rule` / `PolicyDoc` + the per-rule run
//! summary. The AST is serialized (insertion-order) by `policy explain`'s
//! "Normalized AST" block via [`predicate_to_json`].

/// Predicate operator. al-sem `PredicateOperator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PredicateOperator {
    Eq,
    In,
    Glob,
    GlobIn,
}

impl PredicateOperator {
    pub fn as_str(&self) -> &'static str {
        match self {
            PredicateOperator::Eq => "==",
            PredicateOperator::In => "in",
            PredicateOperator::Glob => "glob",
            PredicateOperator::GlobIn => "glob-in",
        }
    }
}

/// A predicate value: either a single string (`==`/`glob`) or a list (`in`/`glob-in`).
/// Mirrors al-sem's `value: unknown` which is always a `string` or `string[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PredicateValue {
    Str(String),
    List(Vec<String>),
}

/// The compiled predicate AST. al-sem `Predicate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Predicate {
    Field {
        field: String,
        operator: PredicateOperator,
        value: PredicateValue,
    },
    All {
        children: Vec<Predicate>,
    },
    Any {
        children: Vec<Predicate>,
    },
    Not {
        child: Box<Predicate>,
    },
}

/// Policy severity (5-level). al-sem `PolicySeverity`.
pub const ALLOWED_SEVERITIES: &[&str] = &["critical", "high", "medium", "low", "info"];
/// al-sem `UnknownPolicy`.
pub const ALLOWED_UNKNOWN: &[&str] = &["fail-open", "fail-closed"];
/// al-sem `CoveragePolicy`.
pub const ALLOWED_COVERAGE: &[&str] = &["complete", "partial", "any"];
/// al-sem `FactOriginFilter`.
pub const ALLOWED_FACTS: &[&str] = &["direct", "inherited", "any"];

/// A compiled rule. al-sem `Rule`.
#[derive(Debug, Clone)]
pub struct Rule {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub message: Option<String>,
    pub severity: String,
    pub when: Predicate,
    pub except: Option<Predicate>,
    pub require_coverage: Option<String>,
    pub on_unknown: Option<String>,
    pub facts: Option<String>,
    /// A pin's `requires` (policy version 2; rules-to-policy spec §2.2): a
    /// predicate over one rule key a writer applies. `Some` makes the rule a
    /// pin: its `when` selects write facts, and a selected writer violates it
    /// when no key it applies satisfies `requires`.
    pub requires: Option<Predicate>,
}

impl Rule {
    /// Whether the rule's `when` or `except` names `field`.
    #[must_use]
    pub fn names(&self, field: &str) -> bool {
        fn has(p: &Predicate, name: &str) -> bool {
            match p {
                Predicate::Field { field, .. } => field == name,
                Predicate::All { children } | Predicate::Any { children } => {
                    children.iter().any(|c| has(c, name))
                }
                Predicate::Not { child } => has(child, name),
            }
        }
        has(&self.when, field) || self.except.as_ref().is_some_and(|e| has(e, field))
    }

    /// ENG-1370: whether the rule asks by which first step a procedure reaches an effect. Then it is asked
    /// about every such step, not only the one that a report shows.
    #[must_use]
    pub fn asks_the_way(&self) -> bool {
        self.requires.is_none()
            && self.facts.as_deref() != Some("direct")
            && self.names("capability.via")
    }
}

/// The newest policy format version this engine reads. Version 2 added pins
/// (`requires` and the `write.*` / `rule.*` fields); version 1 is the format
/// without them and is still read.
pub const POLICY_FORMAT_VERSION: i64 = 2;

/// Policy defaults block. al-sem `PolicyDoc.defaults`.
#[derive(Debug, Clone, Default)]
pub struct PolicyDefaults {
    pub on_unknown: Option<String>,
    pub require_coverage: Option<String>,
}

/// A fully validated policy document. al-sem `PolicyDoc`.
#[derive(Debug, Clone)]
pub struct PolicyDoc {
    pub version: i64,
    pub description: Option<String>,
    pub defaults: Option<PolicyDefaults>,
    pub rules: Vec<Rule>,
}

impl PolicyDoc {
    /// Whether some rule is a pin. Only then does `policy check` build the
    /// routines' rules and the writer index (the loader keeps every write and
    /// rule field inside a pin, so this is the one test).
    #[must_use]
    pub fn has_pins(&self) -> bool {
        self.rules.iter().any(|r| r.requires.is_some())
    }
}

/// Per-rule run counters. al-sem `RuleRunSummary` (the subset the engine emits —
/// no `traces`; `errors` is skip-if-none).
#[derive(Debug, Clone)]
pub struct RuleRunSummary {
    pub rule_id: String,
    pub routines_evaluated: usize,
    pub routines_matched: usize,
    /// ENG-809: how many of `routines_matched` only MAY break the rule.
    pub routines_matched_possible: usize,
    pub routines_skipped_coverage: usize,
    pub routines_skipped_unknown: usize,
    pub routines_passed: usize,
    pub findings_emitted: usize,
    pub errors: Option<Vec<String>>,
    /// What the rule could say neither yes nor no to, and no finding tells of.
    pub not_judged: Vec<NotJudged>,
    /// The tables and fields it names and alsem doesn't find; the caller that holds the model fills it in.
    pub unknown: crate::engine::gate::policy::unknown_names::UnknownNames,
    /// The part of `routines_passed` that runs something alsem didn't see.
    pub passed_not_fully_seen: crate::engine::gate::policy::not_fully_seen::NotFullySeen,
}

impl RuleRunSummary {
    /// ENG-1368: a name that isn't found left nothing to check. Not where the rule found or left open
    /// something all the same, as with a record of a table that isn't loaded: each routine that didn't pass
    /// has a finding or an entry in `not_judged`.
    #[must_use]
    pub fn not_checked(&self) -> bool {
        self.unknown.nothing_left && self.findings_emitted == 0 && self.not_judged.is_empty()
    }
}

/// What a rule could not judge: neither kept nor broken.
#[derive(Debug, Clone)]
pub struct NotJudged {
    /// The routine (`Codeunit "Name"::Routine`) and where it stands; `None`: the rule as a whole.
    pub at: Option<(String, crate::engine::l5::finding::SourceAnchor)>,
    pub reason: String,
    /// The routine breaks the rule with another write, so a finding counts it already.
    pub also_violated: bool,
}

// ---------------------------------------------------------------------------
// Predicate AST → JSON (insertion-order) for `policy explain`.
//
// al-sem renders `JSON.stringify(rule.when, undefined, 2)`. The compiled AST node
// key order is the construction order:
//   field: { kind, field, operator, value }
//   all:   { kind, children }
//   any:   { kind, children }
//   not:   { kind, child }
// Built on the shared `gate::ordered_json` insertion-order serializer.
// ---------------------------------------------------------------------------

use crate::engine::gate::ordered_json::{Jv, serialize_jv};

fn predicate_to_jv(p: &Predicate) -> Jv {
    match p {
        Predicate::Field {
            field,
            operator,
            value,
        } => {
            let value_jv = match value {
                PredicateValue::Str(s) => Jv::s(s),
                PredicateValue::List(xs) => Jv::Arr(xs.iter().map(|x| Jv::s(x)).collect()),
            };
            Jv::Obj(vec![
                ("kind".to_string(), Jv::s("field")),
                ("field".to_string(), Jv::s(field)),
                ("operator".to_string(), Jv::s(operator.as_str())),
                ("value".to_string(), value_jv),
            ])
        }
        Predicate::All { children } => Jv::Obj(vec![
            ("kind".to_string(), Jv::s("all")),
            (
                "children".to_string(),
                Jv::Arr(children.iter().map(predicate_to_jv).collect()),
            ),
        ]),
        Predicate::Any { children } => Jv::Obj(vec![
            ("kind".to_string(), Jv::s("any")),
            (
                "children".to_string(),
                Jv::Arr(children.iter().map(predicate_to_jv).collect()),
            ),
        ]),
        Predicate::Not { child } => Jv::Obj(vec![
            ("kind".to_string(), Jv::s("not")),
            ("child".to_string(), predicate_to_jv(child)),
        ]),
    }
}

/// Serialize the predicate AST to `JSON.stringify(p, undefined, 2)` form (no
/// trailing newline). Used by `policy explain`'s "Normalized AST" block.
pub fn predicate_to_json(p: &Predicate) -> String {
    serialize_jv(&predicate_to_jv(p))
}
