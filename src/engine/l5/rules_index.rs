//! The per-field writer index (`substrate::RULES`, intent-evidence spec
//! `docs/superpowers/specs/2026-10-29-intent-evidence-design.md` §4.5 step 2):
//! for each table field the primary app writes, every writer with the rules in
//! force at each of its writes. `d65-guard-bypass` reads it from the detector
//! context; `alsem explain --table T --field F` builds the same index (it runs
//! no detector) and prints one field's entry, so both answer "which rules does
//! this writer apply" one way.
//!
//! Built once from the model, before the detector loop (the `declared-needs`
//! skill, rule 7), out of two existing parts:
//!
//! - the writers: [`field_writes`] (assignment, `Validate`, `ModifyAll`;
//!   primary-app routines only);
//! - the rules: [`CrossRules`] over the routines' own rules
//!   (`ModelRoutine::rules`, so the model must be built with
//!   `ViewNeeds::rules`: reading a model without them panics, "rules not
//!   built: declare ViewNeeds::rules").
//!
//! **Effective rules** at a write `W` of routine `R`:
//!
//! - `R`'s own rules on the path to `W` (`PRule::guards`);
//! - the rules of each `top-level` call that ends before `W`, with what those
//!   callees run in turn ([`CrossRules::effective_at`]);
//! - the table-trigger rules the write itself runs (a `Validate`'s
//!   `OnValidate`);
//! - the caller rules: the index keeps, per known caller of `R`, the rules it
//!   applies before every call it makes ([`CrossRules::caller_rules`]). A rule
//!   counts when EVERY known caller applies it: [`Writer::caller_rules`] by
//!   rule id, d65 by its rule key (two callers with their own copy of the same
//!   check both apply it). A routine with no known caller has none.
//!
//! Only rules that always stop count: a `MayNotStop` rule is never effective.

use std::collections::{BTreeMap, HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::cross_rules::{CallerRule, CrossRules, CrossRulesIndex, Inh, UnseenCaller};
use crate::engine::l5::field_writers::{WriteKind, field_key, field_writes};
use crate::program::body::features::PAnchor;
use crate::program::body::rules::{ConditionAtom, Stops};
use crate::program::model::role::Role;
use crate::program::model::workspace::{
    Model, ModelRoutine, ModelTable, SYSTEM_FIELDS, table_by_id_preferring_real,
};

/// The index: one entry per written field, sorted by table id, then field.
#[derive(Debug, Default)]
pub struct RulesIndex {
    pub fields: Vec<FieldWriters>,
    /// The cross-call walk stopped at its budget or depth limit
    /// (`CrossRules::truncated`): some effective rules may be missing.
    pub truncated: bool,
    /// ENG-835: the walk reached a routine whose calls the model does not keep (dependency
    /// code in a cut model, `CrossRules::reached_unread_calls`): rules applied beneath it are
    /// not seen.
    pub reached_unread: bool,
}

/// The writers of one table field.
#[derive(Debug)]
pub struct FieldWriters {
    /// The table's internal id.
    pub table_id: String,
    /// The table's name.
    pub table: String,
    /// Its number.
    pub table_number: Option<i64>,
    /// The field's name as the table declares it.
    pub field: String,
    /// One per routine (stable id), in the order of each one's first write.
    pub writers: Vec<Writer>,
}

/// One routine that writes the field.
#[derive(Debug)]
pub struct Writer {
    pub stable_id: String,
    /// The routine's first row (`model.workspace.routines`).
    pub row: usize,
    /// Its writes of the field, by anchor.
    pub sites: Vec<WriteSite>,
    /// Each known caller (its first row) with the rules it applies before
    /// every call it makes into the routine. Empty: no known caller.
    pub callers: Vec<(usize, Vec<Inh>)>,
    /// Set where it is open which rules apply here: a call may mean one of several overloads
    /// (ENG-1243), or there may be a caller that alsem doesn't see (ENG-1259).
    pub doubt: Option<WriterDoubt>,
}

/// What is known of a writer whose rules are not all known (ENG-1243).
#[derive(Debug, Clone)]
pub struct WriterDoubt {
    /// What may run the writer beside `callers`. ENG-1259: with no known caller, unread code counts
    /// only where the writer is no public procedure (that one anyone may call without the rule), and
    /// a dependency not at all. The two differ for a trigger since our own unread code could be the
    /// only way in, while nothing we see names a dependency as one.
    pub called: Option<UnseenCaller>,
    /// Per known caller: the rules it applies, and whether another may apply there.
    pub callers: Vec<(Vec<Inh>, bool)>,
    /// ENG-1283: an expression of its own page or report surely calls it.
    pub shown: Option<ShownWriter>,
}

/// What may run before an expression of a page or report that surely calls a writer (ENG-1283).
#[derive(Debug, Clone)]
pub struct ShownWriter {
    /// The rules of every routine that may run before, wherever they stand in it.
    pub before: Vec<Inh>,
    /// alsem doesn't see all of that code.
    pub unread: bool,
    /// An app that isn't loaded may bring more.
    pub missing_app: bool,
}

/// One write of the field.
#[derive(Debug)]
pub struct WriteSite {
    pub row: usize,
    pub kind: WriteKind,
    pub anchor: PAnchor,
    /// The rules in force at the write, before the caller rules.
    pub rules: Vec<Inh>,
    /// ENG-1296: of `rules`, the routine's own `C.TestField(C.F)` checks that surely are on the row this write
    /// changes, with `F` as the field's name ([`linked`]).
    pub linked: Vec<Inh>,
    /// ENG-1243: a check may run before it that is not in `rules`
    /// ([`CrossRules::undecided_check_before`]).
    pub doubt: bool,
}

impl Writer {
    /// The caller rules every known caller applies: the same rule (by id and
    /// rewritten condition) in each one's list. Empty with no known caller.
    #[must_use]
    pub fn caller_rules(&self) -> Vec<&Inh> {
        let Some(((_, first), rest)) = self.callers.split_first() else {
            return Vec::new();
        };
        first
            .iter()
            .filter(|i| {
                rest.iter().all(|(_, rules)| {
                    rules
                        .iter()
                        .any(|j| j.rule.id == i.rule.id && j.rule.when_texts == i.rule.when_texts)
                })
            })
            .collect()
    }
}

fn anchor_key(a: &PAnchor) -> (&str, u32, u32, u32, u32) {
    (
        &a.source_unit_id,
        a.start_line,
        a.start_column,
        a.end_line,
        a.end_column,
    )
}

/// `rule`, a check of routine `r` before its write of `record.written` at `site`, as a check on the plain field, where
/// it surely is on the row that is written ([`crate::program::body::rules::RuleLink`]). `None` where anything is open.
/// `table_procedures`: the name of every procedure of a table in the workspace's own app.
fn linked(
    rule: &Inh,
    r: &ModelRoutine,
    site: &PAnchor,
    (record, written): (&str, &str),
    tables: &HashMap<&str, &ModelTable>,
    table_procedures: &HashSet<String>,
) -> Option<Inh> {
    // Its write is on the checked record.
    let link = rule.rule.link.as_ref()?;
    // In another build it may be another record.
    if r.record_varies(Some(record)) {
        return None;
    }
    let table = |name: &str| -> Option<&ModelTable> {
        let rv = (r.record_variables.iter()).find(|rv| field_key(&rv.name) == field_key(name))?;
        tables.get(rv.table_id.as_deref()?).copied()
    };
    // Not one that the table only may have, or has in some builds: elsewhere the name could be a procedure.
    // The platform's own are in every table. Of one that isn't loaded, a procedure of the name isn't known here.
    let is_field = |(var, name): &(String, String)| {
        let name = field_key(name);
        table(var).is_some_and(|t| {
            (t.fields.iter()).any(|f| !f.conditional && field_key(&f.name) == name)
                || SYSTEM_FIELDS.iter().any(|(system, ..)| *system == name)
        })
    };
    // `C.F := 1` calls a procedure `F` (ENG-1346). Only of its own app's tables is every procedure known here.
    let sure =
        table(record)?.app_guid == r.app_guid && !table_procedures.contains(&field_key(written));
    if !sure || !link.write.holds(site) || !link.reads.iter().all(is_field) {
        return None;
    }
    // The check's own atom is the last: those before it are of earlier checks.
    let mut out = rule.clone();
    let Some(ConditionAtom::FieldEmpty { field, .. }) = out.rule.when.last_mut() else {
        return None;
    };
    field.clone_from(&link.field);
    Some(out)
}

impl RulesIndex {
    /// Build the index over `model` (see the module doc).
    #[must_use]
    pub fn build(model: &Model) -> RulesIndex {
        Self::build_where(model, |_, _| true)
    }

    /// [`RulesIndex::build`] for the fields `keep(table id, field)` accepts
    /// only (`explain --table/--field` asks for one): the same entries, the
    /// others left out.
    #[must_use]
    pub fn build_where(model: &Model, keep: impl Fn(&str, &str) -> bool) -> RulesIndex {
        Self::build_where_over(model, &CrossRulesIndex::new(model), keep)
    }

    /// [`RulesIndex::build_where`] over `cross`, the cross-call rules' index
    /// of `model` (a resident revision's explain indexes hold one), with a
    /// walk of its own.
    #[must_use]
    pub fn build_where_over(
        model: &Model,
        cross: &CrossRulesIndex,
        keep: impl Fn(&str, &str) -> bool,
    ) -> RulesIndex {
        let routines = &model.workspace.routines;
        let tables = table_by_id_preferring_real(&model.workspace.tables);
        let cross = CrossRules::over(model, cross);
        let mut rows_of: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, r) in routines.iter().enumerate() {
            rows_of
                .entry(r.stable_routine_id.as_str())
                .or_default()
                .push(i);
        }
        let table_procedures: HashSet<String> = (routines.iter())
            .filter(|r| {
                matches!(r.object_type.as_str(), "Table" | "TableExtension")
                    && model.routine_role(r) == Role::Primary
            })
            .map(|r| field_key(&r.name))
            .collect();
        // (table id, field) -> stable id -> its writes.
        type Writes<'m> = BTreeMap<&'m str, Vec<(usize, WriteKind, &'m PAnchor, &'m str)>>;
        let mut by_field: BTreeMap<(&str, &str), Writes<'_>> = BTreeMap::new();
        for w in field_writes(model) {
            if !keep(w.table_id, w.field) {
                continue;
            }
            let sid = routines[w.routine_ix].stable_routine_id.as_str();
            by_field
                .entry((w.table_id, w.field))
                .or_default()
                .entry(sid)
                .or_default()
                .push((w.routine_ix, w.kind, w.anchor, w.record));
        }
        let always = |v: Vec<Inh>| -> Vec<Inh> {
            v.into_iter()
                .filter(|i| i.rule.stops == Stops::Always)
                .collect()
        };
        // Per routine (stable id): each known caller with what it applies.
        type Callers = Vec<(usize, Vec<Inh>)>;
        let mut callers_of: HashMap<&str, (Callers, WriterDoubt)> = HashMap::new();
        let mut fields = Vec::with_capacity(by_field.len());
        for ((table_id, field), writes) in by_field {
            let mut writers: Vec<Writer> = Vec::with_capacity(writes.len());
            for (sid, mut sites) in writes {
                let rows = rows_of.get(sid).cloned().unwrap_or_default();
                let (callers, open) = callers_of
                    .entry(sid)
                    .or_insert_with(|| {
                        let applied = |rules: &[CallerRule]| -> Callers {
                            let known = cross.known_callers(&rows).into_iter();
                            known
                                .map(|c| {
                                    let by = rules.iter().filter(|r| r.applied_by.contains(&c));
                                    (c, always(by.map(|r| r.inh.clone()).collect()))
                                })
                                .collect()
                        };
                        let unseen = cross.unseen_caller(&rows);
                        let callers = applied(&if unseen.is_none() {
                            cross.known_caller_rules(&rows)
                        } else {
                            Vec::new()
                        });
                        let own_way_in = || {
                            rows.iter().any(|&row| {
                                let r = &routines[row];
                                if r.kind == "trigger" {
                                    cross.platform_runs(row)
                                } else {
                                    !matches!(r.widest_access(), Some("local" | "internal"))
                                }
                            })
                        };
                        let shown = (rows.iter())
                            .find_map(|&r| model.calls.surely_shown.get(&routines[r].id))
                            .map(|s| cross.shown_writer(s));
                        let called = unseen.filter(|c| match c {
                            UnseenCaller::Undecided => true,
                            // An expression that calls it is a way in that is known: it decides.
                            UnseenCaller::Unread => {
                                shown.is_some() || !callers.is_empty() || !own_way_in()
                            }
                            UnseenCaller::Dependency => !callers.is_empty(),
                        });
                        let known = if called.is_some() {
                            applied(&cross.known_caller_rules(&rows))
                        } else {
                            callers.clone()
                        };
                        let known = known
                            .into_iter()
                            .map(|(c, rules)| (rules, cross.caller_in_doubt(c, &rows)));
                        let open = WriterDoubt {
                            called,
                            callers: known.collect(),
                            shown,
                        };
                        (callers, open)
                    })
                    .clone();
                sites.sort_by(|a, b| anchor_key(a.2).cmp(&anchor_key(b.2)).then(a.1.cmp(&b.1)));
                sites.dedup_by(|a, b| a.1 == b.1 && anchor_key(a.2) == anchor_key(b.2));
                let sites: Vec<WriteSite> = sites
                    .into_iter()
                    .map(|(row, kind, anchor, record)| {
                        let rules = always(cross.effective_at(row, anchor));
                        let own = (rules.iter())
                            .filter(|i| i.owner == row && i.via.is_empty() && i.trigger.is_none());
                        let to = (record, field);
                        let on_it =
                            |i| linked(i, &routines[row], anchor, to, &tables, &table_procedures);
                        WriteSite {
                            row,
                            kind,
                            anchor: anchor.clone(),
                            linked: own.filter_map(on_it).collect(),
                            rules,
                            doubt: cross.undecided_check_before(row, anchor, true),
                        }
                    })
                    .collect();
                let in_doubt = open.called.is_some()
                    || open.callers.iter().any(|(_, doubt)| *doubt)
                    || sites.iter().any(|s| s.doubt);
                writers.push(Writer {
                    stable_id: sid.to_string(),
                    row: rows.first().copied().unwrap_or(sites[0].row),
                    sites,
                    callers,
                    doubt: in_doubt.then_some(open),
                });
            }
            writers.sort_by(|a, b| {
                (anchor_key(&a.sites[0].anchor), &a.stable_id)
                    .cmp(&(anchor_key(&b.sites[0].anchor), &b.stable_id))
            });
            fields.push(FieldWriters {
                table_id: table_id.to_string(),
                table: tables
                    .get(table_id)
                    .map_or_else(|| table_id.to_string(), |t| t.name.clone()),
                table_number: tables.get(table_id).map(|t| t.table_number),
                field: field.to_string(),
                writers,
            });
        }
        RulesIndex {
            fields,
            truncated: cross.truncated(),
            reached_unread: cross.reached_unread_calls(),
        }
    }

    /// The entry of one field, if the primary app writes it.
    #[must_use]
    pub fn field(&self, table_id: &str, field: &str) -> Option<&FieldWriters> {
        self.fields
            .iter()
            // Two extensions may spell one possible field differently (ENG-1201).
            .find(|f| f.table_id == table_id && f.field.eq_fold_identifier(field))
    }
}
