//! D65 — guard bypass (OPT-IN; intent-evidence spec
//! `docs/superpowers/specs/2026-10-29-intent-evidence-design.md` §4.5). A rule
//! that most writers of a table field apply, and one writer does not, is a
//! bug or a deliberate exception; the agent editing the code needs to know
//! either one. (The "deviant behaviour" method of Engler et al., SOSP 2001.)
//!
//! Reads the per-field writer index (`substrate::RULES`,
//! `l5::rules_index`): for each table field `T.F` the primary app writes,
//! each writer with the rules in force at each write (its own rules on the
//! path to the write, the rules of the calls that run before it, the table
//! triggers the write runs, and the caller rules every known caller applies).
//! A `MayNotStop` rule never counts (the index keeps none).
//!
//! **Rule key.** The rule's kind plus its condition atoms on `T`
//! (`FieldCompare` / `FieldEmpty` whose record variable's table is `T`) that
//! come from the check's own condition, an enclosing branch or an early
//! `exit` — not the `not C` an earlier check adds (`PRule::when_earlier`:
//! that check is a rule of its own, counted as one) — with
//! the record variable's name dropped and the table and field kept; an option
//! or enum value is compared by its member name (`Order.Status::Released` and
//! `"Sales Header".Status::Released` both read `::released`). An atom on
//! another table, a parameter, a call result or an `Other` atom (a condition
//! the rules pass did not understand) never forms a key, so a rule whose
//! condition has no atom on `T` has no key and is not counted. That makes the
//! detector quieter, not wrong: a rule written in an unusual shape is not
//! counted as followed or skipped.
//!
//! **Applied.** A writer applies a key when EVERY write of the field it makes
//! has a rule with that key in force, or every known caller applies one (by
//! key: two callers each with their own copy of the check both apply it).
//!
//! **Majority.** A key that at least [`MIN_FOLLOWERS`] writers apply, and at
//! least [`MIN_SHARE`] of all writers of the field, is a majority rule. Each
//! writer that does not apply it is a finding, at its first write of the
//! field, confidence `possible`; but not where a call that may mean one of several overloads, or a
//! caller that alsem doesn't see, leaves open whether it applies it ([`surely_without`]).
//!
//! **Blind spot** (spec §4.5): writers are counted in the primary app only.
//! Where workspace code writes a dependency's field (a Base Application
//! table), the dependency's own writers are not counted, so a workspace writer
//! that skips the dependency's rule is not found.
//!
//! **Suppression.** `// al-sem-ignore d65-guard-bypass: <reason>` on the line
//! above the write (or at its end) marks the exception (the gate's inline
//! suppression matches the finding's line, the write's).
//!
//! **Triage** (`docs/detector-audit.md`, 2026-10-30): 0 findings on the
//! Continia DO workspace at both scopes; the CDO triage is still owed, so d65
//! stays opt-in.

use std::collections::{BTreeMap, BTreeSet};

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::cross_rules::Inh;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::engine::l5::rules_index::{FieldWriters, ShownWriter, WriteSite, Writer};
use crate::program::body::rules::{CmpOp, ConditionAtom, PRule, RuleKind};
use crate::program::model::workspace::Model;

pub(crate) const DETECTOR: &str = "d65-guard-bypass";

/// The fewest writers that must apply a key for it to be a majority rule.
pub const MIN_FOLLOWERS: usize = 3;
/// The smallest share of a field's writers that must apply a key.
pub const MIN_SHARE: f64 = 0.75;

/// The fix text (spec §4.5).
pub const FIX: &str =
    "Add the check, or mark the exception with `// al-sem-ignore d65-guard-bypass` and a reason.";

/// An identifier as compared: quotes dropped, `""` read as `"`, folded.
fn ident(s: &str) -> String {
    let t = s.trim();
    let inner = t
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(t);
    inner.replace("\"\"", "\"").fold_identifier()
}

/// A compared value: an option or enum value by its member name, anything
/// else folded as written.
fn value(v: &str) -> String {
    let v = v.trim();
    match v.rfind("::") {
        Some(i) => format!("::{}", ident(&v[i + 2..])),
        None => v.to_lowercase(),
    }
}

fn op_text(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "=",
        CmpOp::Ne => "<>",
        CmpOp::Lt => "<",
        CmpOp::Le => "<=",
        CmpOp::Gt => ">",
        CmpOp::Ge => ">=",
    }
}

fn kind_text(k: RuleKind) -> &'static str {
    match k {
        RuleKind::Error => "Error",
        RuleKind::TestField => "TestField",
        RuleKind::FieldError => "FieldError",
        RuleKind::ConfirmError => "ConfirmError",
        RuleKind::ConfirmExit => "ConfirmExit",
    }
}

/// The atom's key part when it is on table `t` (folded name).
fn atom_key(a: &ConditionAtom, t: &TableKey) -> Option<String> {
    match a {
        ConditionAtom::FieldCompare {
            table,
            field,
            op,
            value: v,
            ..
        } if t.is(table) => Some(format!("{} {} {}", ident(field), op_text(*op), value(v))),
        ConditionAtom::FieldEmpty {
            table,
            field,
            negated,
            ..
        } if t.is(table) => Some(format!(
            "{} {}",
            ident(field),
            if *negated { "is not empty" } else { "is empty" }
        )),
        _ => None,
    }
}

/// A rule key (module doc): the rule's kind and its atoms on the written
/// table, sorted and joined with ` and `. It prints as `<kind>: <atoms>`, the
/// text in d65's finding ids. A policy pin (`requires: { rule.kind,
/// rule.atoms }`, `engine::gate::policy`) names the same two parts, so the
/// policy and d65 share one key (rules-to-policy spec §2.1).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RuleKey {
    pub kind: &'static str,
    pub atoms: String,
}

impl std::fmt::Display for RuleKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind, self.atoms)
    }
}

/// The table part of a key: a table name as atoms compare it (quotes
/// dropped, folded).
pub(crate) fn table_key(table: &str) -> String {
    ident(table)
}

/// The name after the last dot outside quotes: `Seal No.` of `this.Held."Seal No."`, `Cask` of `My.Room.Cask`.
fn last_part(text: &str) -> &str {
    let mut quoted = false;
    let mut last = 0;
    for (i, c) in text.char_indices() {
        quoted ^= c == '"';
        if c == '.' && !quoted {
            last = i + 1;
        }
    }
    &text[last..]
}

/// A field's table as an atom names it.
pub(crate) struct TableKey {
    name: String,
    /// ENG-1201: set only to ask whether a check MAY be on the table. An atom with its number
    /// (`Record 50107`) doesn't say so for certain: the digits may be another table's quoted name, and
    /// the record may be temporary.
    number: Option<String>,
    /// ENG-1283: an atom whose table isn't known, or is named with a namespace, may be on it too.
    or_unsure: bool,
}

impl TableKey {
    pub(crate) fn of(f: &FieldWriters) -> TableKey {
        TableKey {
            name: table_key(&f.table),
            number: None,
            or_unsure: false,
        }
    }

    fn or_by_number(f: &FieldWriters) -> TableKey {
        TableKey {
            number: f.table_number.map(|n| n.to_string()),
            ..TableKey::of(f)
        }
    }

    fn or_unsure(f: &FieldWriters) -> TableKey {
        TableKey {
            or_unsure: true,
            ..TableKey::or_by_number(f)
        }
    }

    fn is(&self, written: &Option<String>) -> bool {
        let Some(written) = written else {
            return self.or_unsure;
        };
        let name = ident(written);
        name == self.name
            || Some(name) == self.number
            || self.or_unsure && ident(last_part(written)) == self.name
    }
}

/// Whether a check on a record declared by the table's number may be the one that `is_it` accepts.
pub(crate) fn checked_by_number(
    w: &Writer,
    f: &FieldWriters,
    is_it: impl Fn(&RuleKey) -> bool,
) -> bool {
    applied_as_written(w, &TableKey::or_by_number(f))
        .keys()
        .any(is_it)
}

/// The atoms of a rule's key on table `t` ([`atom_key`]), sorted.
fn key_atoms(r: &PRule, t: &TableKey) -> BTreeSet<String> {
    r.when
        .iter()
        .enumerate()
        .filter(|(k, _)| !r.when_earlier.get(*k).copied().unwrap_or(false))
        .filter_map(|(_, a)| atom_key(a, t))
        .collect()
}

/// Whether `r` may be a check that `is_it` accepts, made on some way only: a key holds the conditions
/// around a check too, so some of its atoms are enough (ENG-1283).
fn may_be(r: &PRule, t: &TableKey, is_it: impl Fn(&RuleKey) -> bool) -> bool {
    let atoms: Vec<String> = key_atoms(r, t).into_iter().collect();
    // So many conditions around one check: not tried one by one.
    atoms.len() > 6
        || (1..1usize << atoms.len()).any(|some| {
            let some = (atoms.iter().enumerate()).filter(|(k, _)| some >> k & 1 == 1);
            is_it(&RuleKey {
                kind: kind_text(r.kind),
                atoms: some.map(|(_, a)| &**a).collect::<Vec<_>>().join(" and "),
            })
        })
}

/// Whether `r`, which isn't the check asked for as written, may be the same check in another shape
/// (ENG-1283). Any stop may, whatever stands around it or before it (`if Seal = Whole then exit; Error('')`).
/// A `TestField` may where it asks for a field that the check `names`: its own condition is its last atom.
/// A question that leaves the procedure stops nothing after it.
fn may_mean_it(r: &PRule, t: &TableKey, names: &dyn Fn(&str) -> bool) -> bool {
    match (r.kind, r.when.last()) {
        (RuleKind::ConfirmExit, _) => false,
        (
            RuleKind::TestField,
            Some(
                ConditionAtom::FieldCompare { table, field, .. }
                | ConditionAtom::FieldEmpty { table, field, .. },
            ),
        ) => {
            // `Rec.TestField(Rec.Seal)` keeps its text.
            t.is(table) && (names(&ident(field)) || names(ident(last_part(field)).trim()))
        }
        _ => true,
    }
}

/// Whether the `atoms` of a [`RuleKey`] name `field`, as [`ident`] gives it.
pub(crate) fn names_field(atoms: &str, field: &str) -> bool {
    let atoms = format!(" and {}", atoms.fold_identifier());
    // An operator follows: `seal no. = 1` doesn't name `seal`. `C.TestField(C.Seal)` gives `c.seal is empty`.
    let names = |start: &str| {
        ["=", "<", ">", "is "]
            .iter()
            .any(|op| atoms.contains(&format!("{start} {op}")))
    };
    // Nothing stands after the last dot of `No.`.
    !field.is_empty()
        && (names(&format!(" and {field}"))
            || names(&format!(".{field}"))
            || names(&format!(".\"{field}\""))
            // `"My C"."Seal No."`: [`ident`] took the outer quotes.
            || names(&format!(".\"{field}")))
}

/// A rule's key on table `t` (module doc): `None` when no atom is on `t`.
pub(crate) fn rule_key(r: &PRule, t: &TableKey) -> Option<RuleKey> {
    let atoms = key_atoms(r, t);
    if atoms.is_empty() {
        return None;
    }
    Some(RuleKey {
        kind: kind_text(r.kind),
        atoms: atoms.into_iter().collect::<Vec<_>>().join(" and "),
    })
}

/// The keys (with one rule of each, as an example) of `rules` on `t`.
fn keys<'a>(rules: impl Iterator<Item = &'a Inh>, t: &TableKey) -> BTreeMap<RuleKey, &'a Inh> {
    let mut out = BTreeMap::new();
    for i in rules {
        if let Some(k) = rule_key(&i.rule, t) {
            out.entry(k).or_insert(i);
        }
    }
    out
}

/// The keys `w` applies (module doc, "Applied"), each with an example rule.
/// `t` is the field's table.
pub(crate) fn applied<'a>(w: &'a Writer, t: &TableKey) -> BTreeMap<RuleKey, &'a Inh> {
    applied_in(w, t, |s| &s.linked)
}

/// [`applied`] without the keys that only a link gives (ENG-1296): `c.seal is empty`, not `seal is empty` too.
pub(crate) fn applied_as_written<'a>(w: &'a Writer, t: &TableKey) -> BTreeMap<RuleKey, &'a Inh> {
    applied_in(w, t, |_| &[])
}

fn applied_in<'a>(
    w: &'a Writer,
    t: &TableKey,
    linked: impl Fn(&'a WriteSite) -> &'a [Inh],
) -> BTreeMap<RuleKey, &'a Inh> {
    let at = |s: &'a WriteSite| keys(s.rules.iter().chain(linked(s)), t);
    // Every write: the intersection over the sites.
    let mut sites = w.sites.iter();
    let mut own = sites.next().map(at).unwrap_or_default();
    for s in sites {
        let here = at(s);
        own.retain(|k, _| here.contains_key(k));
    }
    // Every known caller: the intersection over the callers.
    let mut callers = w.callers.iter();
    if let Some((_, first)) = callers.next() {
        let mut via = keys(first.iter(), t);
        for (_, rules) in callers {
            let here = keys(rules.iter(), t);
            via.retain(|k, _| here.contains_key(k));
        }
        for (k, i) in via {
            own.entry(k).or_insert(i);
        }
    }
    own
}

/// Whether `w`, which [`applied`] gives no key that `is_it` accepts, surely writes without one. ENG-1243:
/// where an undecided call leaves its rules open, only a write and a caller without such a call show it.
/// So does ENG-1259's caller that alsem doesn't see: that one may lack the rule, but none is known to.
/// A caller that no other calls, or that some certain way leads to, is enough. A check by the table's
/// number leaves it open too ([`checked_by_number`]). So is an expression of the writer's own page or
/// report enough, where no check may run before it (ENG-1283). `names`: the fields that the check asks for.
pub(crate) fn surely_without(
    w: &Writer,
    f: &FieldWriters,
    is_it: impl Fn(&RuleKey) -> bool,
    names: &dyn Fn(&str) -> bool,
) -> bool {
    if checked_by_number(w, f, &is_it) {
        return false;
    }
    let Some(doubt) = &w.doubt else {
        return true;
    };
    let t = TableKey::or_by_number(f);
    let lacks = |rules: &[Inh]| !keys(rules.iter(), &t).keys().any(&is_it);
    let shown = (doubt.shown.as_ref()).is_some_and(|s| check_before(s, f, &is_it, names).is_none());
    let entered = if shown {
        true
    } else if doubt.callers.is_empty() {
        doubt.called.is_none()
    } else {
        (doubt.callers.iter()).any(|(rules, open)| !open && lacks(rules))
    };
    entered && (w.sites.iter()).any(|s| !s.doubt && lacks(&s.rules))
}

/// Why a check that `is_it` accepts may run before the page or report calls the writer; `None` when none
/// does (ENG-1283).
pub(crate) fn check_before(
    s: &ShownWriter,
    f: &FieldWriters,
    is_it: impl Fn(&RuleKey) -> bool,
    names: &dyn Fn(&str) -> bool,
) -> Option<&'static str> {
    let t = &TableKey::or_unsure(f);
    if s.before.iter().any(|i| may_be(&i.rule, t, &is_it)) {
        Some("code that may run before the page or report calls it makes the check")
    } else if s.missing_app {
        Some("an app that isn't loaded may extend the page or report and make the check before")
    } else if (s.before.iter()).any(|i| may_mean_it(&i.rule, t, names)) {
        Some("code that may run before the page or report calls it may make the check")
    } else {
        s.unread.then_some(
            "alsem can't read all the code that may run before the page or report calls it",
        )
    }
}

/// One key some writer of a field applies: the first follower's rule (an
/// example), the writers that apply it and those that do not (indexes into
/// `FieldWriters::writers`).
pub(crate) struct KeyCount<'a> {
    pub key: RuleKey,
    pub example: &'a Inh,
    pub followers: Vec<usize>,
    pub missing: Vec<usize>,
}

impl KeyCount<'_> {
    /// d65's majority bar: at least [`MIN_FOLLOWERS`] writers and at least
    /// [`MIN_SHARE`] of all of them apply the key.
    #[must_use]
    pub fn is_majority(&self) -> bool {
        let n = self.followers.len() + self.missing.len();
        let share = self.followers.len() as f64 / n as f64;
        self.followers.len() >= MIN_FOLLOWERS && share >= MIN_SHARE
    }
}

/// Every key some writer of `f` applies, in key order. d65 reports the
/// majority keys a writer misses ([`majorities`]); `explain --emit-policy`
/// pins every majority key, a unanimous one included.
///
/// A check that counts only by its link (ENG-1296) makes its writer a follower of a key that has the majority
/// without it. It never brings one about: other writers with the same long spelling have no link, and they would
/// be reported for a check that they make.
pub(crate) fn key_counts(f: &FieldWriters) -> Vec<KeyCount<'_>> {
    let t = TableKey::of(f);
    let n = f.writers.len();
    let per: Vec<BTreeMap<RuleKey, &Inh>> = (f.writers.iter())
        .map(|w| applied_as_written(w, &t))
        .collect();
    let mut count: BTreeMap<&RuleKey, (Vec<usize>, &Inh)> = BTreeMap::new();
    for (wi, keys) in per.iter().enumerate() {
        for (k, i) in keys {
            count.entry(k).or_insert_with(|| (Vec::new(), i)).0.push(wi);
        }
    }
    count
        .into_iter()
        .map(|(k, (followers, example))| {
            let mut c = KeyCount {
                key: k.clone(),
                example,
                missing: (0..n).filter(|wi| !followers.contains(wi)).collect(),
                followers,
            };
            if c.is_majority() {
                let (linked, missing) = (c.missing.iter())
                    .partition(|&&wi| applied(&f.writers[wi], &t).contains_key(k));
                c.missing = missing;
                c.followers.extend::<Vec<usize>>(linked);
                c.followers.sort_unstable();
            }
            c
        })
        .collect()
}

/// d65 over one field: the majority keys some writer misses.
fn majorities(f: &FieldWriters) -> Vec<KeyCount<'_>> {
    key_counts(f)
        .into_iter()
        .filter(|c| c.is_majority() && !c.missing.is_empty())
        .collect()
}

/// The rule as a reader sees it: "rejects when <condition> (<kind>)", the
/// condition without the parts earlier checks add (as the key).
pub(crate) fn rule_text(r: &PRule) -> String {
    let own: Vec<&str> = r
        .when_texts
        .iter()
        .enumerate()
        .filter(|(k, _)| !r.when_earlier.get(*k).copied().unwrap_or(false))
        .map(|(_, t)| t.as_str())
        .collect();
    let when = if own.is_empty() {
        "always".to_string()
    } else {
        own.join(" and ")
    };
    let msg = r
        .message
        .as_ref()
        .and_then(|m| m.text.as_deref())
        .map(|t| format!(": \"{t}\""))
        .unwrap_or_default();
    match r.kind {
        RuleKind::ConfirmExit => format!("exits when {when} (a Confirm answered no){msg}"),
        k => format!("rejects when {when} ({}){msg}", kind_text(k)),
    }
}

pub fn detect_d65(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let index = ctx.get_rules_index();
    let routines = &resolved.workspace.routines;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    let mut too_few = 0u64;
    let mut no_majority = 0u64;
    let mut undecided = 0u64;
    for f in &index.fields {
        candidates += f.writers.len();
        if f.writers.len() < MIN_FOLLOWERS {
            too_few += 1;
            continue;
        }
        let found = majorities(f);
        if found.is_empty() {
            no_majority += 1;
            continue;
        }
        let name = |wi: usize| {
            let r = &routines[f.writers[wi].row];
            let object = ctx.declaring.of(r).map_or("", |o| o.name.as_str());
            format!("{object}::{}", r.name)
        };
        for KeyCount {
            key,
            example,
            followers,
            missing,
        } in found
        {
            let examples: Vec<String> = followers.iter().take(2).map(|&wi| name(wi)).collect();
            for wi in missing {
                let w = &f.writers[wi];
                // Counted among the writers all the same, so no other one's share grows.
                let names = |x: &str| names_field(&key.atoms, x);
                if !surely_without(w, f, |k| *k == key, &names) {
                    undecided += 1;
                    continue;
                }
                let site = &w.sites[0];
                let routine = &routines[site.row];
                let id = format!("d65/{}/{}/{}/{}", routine.id, f.table_id, f.field, key);
                let n = f.writers.len();
                let root_cause = format!(
                    "{} writes {}.{} without the rule that {} of {} writers of this field \
                     apply: {} (for example {}).",
                    routine.name,
                    f.table,
                    f.field,
                    followers.len(),
                    n,
                    rule_text(&example.rule),
                    examples.join(" and "),
                );
                let anchor = anchor_of(&site.anchor, routine);
                let mut finding = Finding {
                    id: id.clone(),
                    root_cause_key: id,
                    detector: DETECTOR.to_string(),
                    title: "Write skips a rule the other writers apply".into(),
                    root_cause,
                    severity: "low".to_string(),
                    confidence: to_confidence(&[], "possible"),
                    primary_location: anchor.clone(),
                    evidence_path: vec![EvidenceStep {
                        routine_id: routine.id.clone(),
                        operation_id: None,
                        callsite_id: None,
                        loop_id: None,
                        source_anchor: anchor,
                        note: format!(
                            "writes {}.{} ({}) without: {key}",
                            f.table,
                            f.field,
                            site.kind.as_str()
                        ),
                    }],
                    additional_paths: None,
                    affected_objects: vec![routine.object_id.as_str().into()],
                    affected_tables: vec![f.table_id.as_str().into()],
                    fix_options: vec![FixOption {
                        description: FIX.into(),
                        safety: "medium".into(),
                    }],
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
                finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
                findings.push(finding);
            }
        }
    }
    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    stats.add_skip("tooFewWriters", too_few);
    stats.add_skip("noMajorityRule", no_majority);
    // An undecided call may run the rule before the write (ENG-1243), or a caller that alsem doesn't see may
    // leave it out (ENG-1259).
    stats.add_skip("ruleUndecided", undecided);
    stats.add_skip("crossCallTruncated", u64::from(index.truncated));
    // ENG-835: the walk reached dependency code whose calls are not read (a cut model).
    stats.add_skip(
        "crossCallDependencyCallsNotRead",
        u64::from(index.reached_unread),
    );
    Ok(DetectorOutput::no_diag(findings, stats))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_compare_by_member_name_and_identifiers_fold() {
        assert_eq!(value("Order.Status::Released"), "::released");
        assert_eq!(value("\"Sales Header\".Status::\"Released\""), "::released");
        assert_eq!(value("''"), "''");
        assert_eq!(ident("\"Calls Order\""), ident("calls order"));
    }

    #[test]
    fn a_key_names_the_fields_of_all_its_atoms() {
        let atoms = "Mark is empty and seal no. = ::broken and c.fill <> 0 and c.\"lid no.\" > 1 and my c\".\"room no. is empty";
        for (field, named) in [
            ("mark", true),
            ("seal no.", true),
            ("seal", false),
            ("fill", true),
            ("lid no.", true),
            ("room no.", true),
            ("", false),
        ] {
            assert_eq!(names_field(atoms, field), named, "{field}");
        }
    }
}
