//! ENG-163: the declared references to one field (spec
//! `docs/superpowers/specs/2026-11-24-eng163-declared-field-references-design.md`,
//! §4–§5): page and request-page columns (their source expressions included),
//! `CalcFormula` (target and `where`), `TableRelation` (every branch, its condition
//! and `where`) and `SubPageLink` / `RunPageLink`.
//!
//! The lowerer records every reference as written
//! (`al_syntax::ir::DeclaredFieldRef`), the model keeps them per object
//! (`ModelObject::declared_refs`), and this module turns each into "names field F
//! of table T", "may name it" (a **candidate**, with its reason) or "does not".
//! One resolver serves `query touches --field` and `explain --field`, and one
//! builder ([`section_json`]) gives both commands the same JSON object.
//!
//! A declared reference is metadata: it is never counted, mixed or merged with
//! the code sites ([`super::field_touches`]).
//!
//! ## Rules (spec §4.2)
//!
//! - The host table: a table's own; a table extension's target; a page's
//!   `SourceTable` (each `#if` arm); a page extension's base page's; a request
//!   page's `SourceTable` (none: no column names a field, probe P1f).
//! - A bare column name binds the host table's field whenever the table has one,
//!   over a same-named global, procedure or built-in (probes P1a, P1c) — unless
//!   the declaring app lists `NoImplicitWith`, where it never binds (P1e).
//! - `sum`/`average`/`min`/`max`/`lookup` targets end in the field. A
//!   `count`/`exist` target and a `TableRelation` target are read both ways: all
//!   segments a table (namespace-blind: its last segment), or all but the last a
//!   table and the last its field. One reading resolves → that one; both →
//!   `target-reading-ambiguous`.
//! - A relation to a table alone names its primary key: one field → that field
//!   (`implied: primary-key`); more → every key field, a candidate.
//! - `where` left sides are fields of the target table; `field(…)` values (every
//!   form) and conditional-relation conditions fields of the host table.
//! - A link's left side is a field of the linked page's (part target or
//!   `RunObject` page) source table; its value a field of the host page's.
//! - "Names no field of the table" is concluded only when the table's field list
//!   is complete: not a table-extension stub alone, and no dependency package
//!   the build could not load (else `field-list-incomplete`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{DeclRefKind, RefTarget, Via};
use serde_json::{Value, json};

use super::field_touches::field_key;
use crate::program::model::role::Role;
use crate::program::model::workspace::{
    Model, ModelDeclaredRef, ModelField, ModelObject, ModelTable, table_by_id_preferring_real,
};

/// Why a declared reference may name the field but is not a match (spec §4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclCandidate {
    TableNotResolved,
    SourceTableDiffersByArm,
    BasePageAmbiguous,
    TableAmbiguous,
    TargetReadingAmbiguous,
    VariableTypeNotResolved,
    LinkedPageNotResolved,
    LinkedPageAmbiguous,
    LinkedPageDiffersByArm,
    RelationKeyFieldNotDecided,
    FieldListIncomplete,
}

impl DeclCandidate {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            DeclCandidate::TableNotResolved => "table-not-resolved",
            DeclCandidate::SourceTableDiffersByArm => "source-table-differs-by-arm",
            DeclCandidate::BasePageAmbiguous => "base-page-ambiguous",
            DeclCandidate::TableAmbiguous => "table-ambiguous",
            DeclCandidate::TargetReadingAmbiguous => "target-reading-ambiguous",
            DeclCandidate::VariableTypeNotResolved => "variable-type-not-resolved",
            DeclCandidate::LinkedPageNotResolved => "linked-page-not-resolved",
            DeclCandidate::LinkedPageAmbiguous => "linked-page-ambiguous",
            DeclCandidate::LinkedPageDiffersByArm => "linked-page-differs-by-arm",
            DeclCandidate::RelationKeyFieldNotDecided => "relation-key-field-not-decided",
            DeclCandidate::FieldListIncomplete => "field-list-incomplete",
        }
    }
}

/// One declared reference that names the field, or may.
#[derive(Debug, Clone)]
pub struct DeclRow<'m> {
    pub object: &'m ModelObject,
    pub r: ModelDeclaredRef<'m>,
    pub role: Role,
    /// `None`: a match. `Some`: a candidate, with the tables it may mean.
    pub candidate: Option<(DeclCandidate, Vec<String>)>,
    /// A relation to a table alone, read as its one-field primary key.
    pub implied_primary_key: bool,
}

/// What the declared-reference search read.
#[derive(Debug, Clone, Default)]
pub struct DeclSearch {
    /// Source objects of the kinds searched, by object type, per role.
    pub workspace_objects: BTreeMap<String, usize>,
    pub dependency_objects: BTreeMap<String, usize>,
    /// Dependency apps whose source the model holds.
    pub dependency_source_apps: usize,
    /// Dependency apps the model knows by symbols only (declarations not parsed).
    pub symbol_only_apps: usize,
    /// Values the lowerer could not read (`RefTarget::Unread`), over every object.
    pub not_read: usize,
}

/// The declared references to one field.
#[derive(Debug, Clone)]
pub struct DeclAnswer<'m> {
    /// Sorted by object display, file, line, column, kind (spec §5.1).
    pub rows: Vec<DeclRow<'m>>,
    pub search: DeclSearch,
}

/// How a table name resolves.
#[derive(Debug, Clone)]
enum Lookup<'m> {
    One(&'m ModelTable),
    Ambiguous(Vec<&'m ModelTable>),
    /// Only a table extension's stub carries the name: no real table is loaded,
    /// so its field list is not known.
    StubOnly,
    None(String),
}

/// A verdict for one row.
#[derive(Debug, Clone, PartialEq)]
enum Verdict {
    Match { implied: bool },
    No,
    Candidate(DeclCandidate, Vec<String>),
}

struct Tables<'m> {
    by_name: HashMap<String, Vec<&'m ModelTable>>,
    by_number: HashMap<i64, Vec<&'m ModelTable>>,
    stub_names: BTreeSet<String>,
    /// By id, a real table before an extension's stub of it.
    by_id: HashMap<&'m str, &'m ModelTable>,
}

impl<'m> Tables<'m> {
    fn new(model: &'m Model) -> Self {
        let mut by_name: HashMap<String, Vec<&ModelTable>> = HashMap::new();
        let mut by_number: HashMap<i64, Vec<&ModelTable>> = HashMap::new();
        let mut stub_names = BTreeSet::new();
        let by_id = table_by_id_preferring_real(&model.workspace.tables);
        let mut real: Vec<&ModelTable> = by_id.values().copied().collect();
        real.sort_by(|a, b| a.id.cmp(&b.id));
        for t in real {
            if t.is_extension_stub {
                stub_names.insert(field_key(&t.name));
                continue;
            }
            by_name.entry(field_key(&t.name)).or_default().push(t);
            by_number.entry(t.table_number).or_default().push(t);
        }
        Tables {
            by_name,
            by_number,
            stub_names,
            by_id,
        }
    }

    /// A table reference as written: a number or a name (quoted or not).
    fn lookup(&self, text: &str) -> Lookup<'m> {
        let t = text.trim();
        let hits = match t.parse::<i64>() {
            Ok(n) => self.by_number.get(&n),
            Err(_) => self.by_name.get(&field_key(t)),
        };
        match hits.map(Vec::as_slice) {
            Some([one]) => Lookup::One(one),
            Some(many) if many.len() > 1 => Lookup::Ambiguous(many.to_vec()),
            _ if self.stub_names.contains(&field_key(t)) => Lookup::StubOnly,
            _ => Lookup::None(t.to_string()),
        }
    }
}

fn has_field(t: &ModelTable, name: &str) -> bool {
    let k = field_key(name);
    t.fields.iter().any(|f| field_key(&f.name) == k)
}

/// Whether the table(s) a lookup resolves to hold a field.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Holds {
    /// One of them lists it.
    Yes,
    /// None lists it, and the list is complete.
    No,
    /// None lists it, but the list is not known in full: only an extension's
    /// stub carries the name, or a package the build could not load may add
    /// the field (spec §4.4 `field-list-incomplete`; review sol r3).
    Maybe,
}

/// The one answer to "does this table have field `name`" that every reading
/// decides on: an incomplete field list is never proof of absence.
fn holds(look: &Lookup<'_>, name: &str, incomplete: bool) -> Holds {
    let listed = match look {
        Lookup::One(t) => has_field(t, name),
        Lookup::Ambiguous(ts) => ts.iter().any(|t| has_field(t, name)),
        Lookup::StubOnly => return Holds::Maybe,
        Lookup::None(_) => return Holds::No,
    };
    match (listed, incomplete) {
        (true, _) => Holds::Yes,
        (false, true) => Holds::Maybe,
        (false, false) => Holds::No,
    }
}

/// The asked table and field; `None` (the census) asks "does this row name a
/// field of a table the engine can decide", whatever field it is.
struct Ask<'m> {
    target: Option<(&'m ModelTable, &'m ModelField)>,
    fkey: Option<String>,
    /// A dependency package was not loaded (`Model::dependency_package_not_loaded`):
    /// a table's field list may lack an extension's fields, so "names no field of
    /// the table" is not concluded (spec §4.4 `field-list-incomplete`).
    incomplete: bool,
}

impl Ask<'_> {
    fn names_f(&self, name: &str) -> bool {
        self.fkey.as_deref().is_none_or(|k| field_key(name) == k)
    }

    fn is_table(&self, t: &ModelTable) -> bool {
        self.target.is_none_or(|(tt, _)| tt.id == t.id)
    }

    /// Field `name` of the table `look` resolves to.
    fn judge(&self, look: &Lookup<'_>, name: &str) -> Verdict {
        if !self.names_f(name) {
            return Verdict::No;
        }
        match look {
            // The census: a row naming no field of its table is no reference,
            // unless the table's field list may be incomplete.
            Lookup::One(t) if self.target.is_none() => match holds(look, name, self.incomplete) {
                Holds::Yes => Verdict::Match { implied: false },
                Holds::Maybe => {
                    Verdict::Candidate(DeclCandidate::FieldListIncomplete, vec![t.name.clone()])
                }
                Holds::No => Verdict::No,
            },
            Lookup::One(t) if self.is_table(t) => Verdict::Match { implied: false },
            Lookup::One(_) => Verdict::No,
            Lookup::Ambiguous(ts) if ts.iter().any(|t| self.is_table(t)) => Verdict::Candidate(
                DeclCandidate::TableAmbiguous,
                ts.iter().map(|t| t.name.clone()).collect(),
            ),
            Lookup::Ambiguous(_) => Verdict::No,
            Lookup::StubOnly => Verdict::Candidate(DeclCandidate::FieldListIncomplete, vec![]),
            Lookup::None(text) => {
                Verdict::Candidate(DeclCandidate::TableNotResolved, vec![text.clone()])
            }
        }
    }

    /// A relation to the table `t` alone: its primary key (spec §4.2.5).
    fn primary_key(&self, t: &ModelTable) -> Verdict {
        if !self.is_table(t) {
            return Verdict::No;
        }
        let Some(key) = t.keys.first() else {
            return Verdict::No;
        };
        let is_f = |id: &String| self.target.is_none_or(|(_, f)| *id == f.id);
        match key.fields.as_slice() {
            [one] if is_f(one) => Verdict::Match { implied: true },
            [_] => Verdict::No,
            many if many.iter().any(is_f) => Verdict::Candidate(
                DeclCandidate::RelationKeyFieldNotDecided,
                vec![t.name.clone()],
            ),
            _ => Verdict::No,
        }
    }
}

/// The host table(s) a row's `Host` target is read against.
enum Host<'m> {
    /// One lookup per distinct `#if` arm value.
    Arms(Vec<Lookup<'m>>),
    /// No host table: no `Host` target names a field.
    None,
    Unresolved(DeclCandidate),
}

/// Whether the function names the field as its target's last segment.
fn ends_in_field(function: Option<&str>) -> bool {
    matches!(function, Some("sum" | "average" | "min" | "max" | "lookup"))
}

/// The table a `CalcFormula` / `TableRelation` target names, for its `where`
/// rows: `Ok(lookup)`, or a candidate reason with tables when it cannot say.
fn target_table<'m>(
    tables: &Tables<'m>,
    segments: &[Box<str>],
    function: Option<&str>,
    incomplete: bool,
) -> Result<Lookup<'m>, (DeclCandidate, Vec<String>)> {
    let n = segments.len();
    if n == 0 {
        return Err((DeclCandidate::TableNotResolved, vec![]));
    }
    if ends_in_field(function) {
        return Ok(if n >= 2 {
            tables.lookup(&segments[n - 2])
        } else {
            Lookup::None(String::new())
        });
    }
    let Readings {
        a,
        b,
        a_ok,
        b_ok,
        b_maybe,
    } = readings(tables, segments, incomplete);
    match (a_ok, b_ok) {
        // The `T.F` reading fails only on T's field list: with a package not
        // loaded, that list may be incomplete (spec §4.4).
        (true, false) if b_maybe => Err((
            DeclCandidate::FieldListIncomplete,
            lookup_names(&[&a, b.as_ref().expect("one")]),
        )),
        (true, false) => Ok(a),
        (false, true) => Ok(b.expect("b_ok")),
        (true, true) => Err((
            DeclCandidate::TargetReadingAmbiguous,
            lookup_names(&[&a, b.as_ref().expect("b_ok")]),
        )),
        // Neither reading resolves: `T.F`'s table lookup (else the table
        // reading's) says why.
        (false, false) => Ok(b.unwrap_or(a)),
    }
}

/// The two readings of a dotted `count` / `exist` / `TableRelation` target (spec
/// §4.2.2), decided by this one function for the target's row and its `where`
/// rows alike: A, every segment names a table (its last); B, all but the last
/// name a table (its next-to-last) and the last is that table's field. A reading
/// is in play when its lookup is one table or a set two apps declare (for B, one
/// of them with the field): an ambiguous lookup is never a failed reading (review
/// sol r1, finding 1).
///
/// The B reading scans its table's field list once per target (no index), so
/// a wide table named by many relations is rescanned per relation.
struct Readings<'m> {
    a: Lookup<'m>,
    b: Option<Lookup<'m>>,
    a_ok: bool,
    b_ok: bool,
    /// B is out only because its table's field list is not known in full
    /// (`Holds::Maybe`: a stub's, or a package not loaded; review sol r2, r3).
    b_maybe: bool,
}

fn readings<'m>(tables: &Tables<'m>, segments: &[Box<str>], incomplete: bool) -> Readings<'m> {
    let n = segments.len();
    let last = &segments[n - 1];
    let a = tables.lookup(last);
    let b = (n >= 2).then(|| tables.lookup(&segments[n - 2]));
    let a_ok = matches!(a, Lookup::One(_) | Lookup::Ambiguous(_));
    let b_holds = b.as_ref().map(|b| holds(b, last, incomplete));
    let b_ok = b_holds == Some(Holds::Yes);
    let b_maybe = b_holds == Some(Holds::Maybe);
    Readings {
        a,
        b,
        a_ok,
        b_ok,
        b_maybe,
    }
}

/// Every table name the lookups hold.
fn lookup_names(looks: &[&Lookup<'_>]) -> Vec<String> {
    looks
        .iter()
        .flat_map(|l| match l {
            Lookup::One(t) => vec![t.name.clone()],
            Lookup::Ambiguous(ts) => ts.iter().map(|t| t.name.clone()).collect(),
            _ => Vec::new(),
        })
        .collect()
}

/// Every declared reference to `field` of `table` in `model`.
#[must_use]
pub fn declared_refs<'m>(
    model: &'m Model,
    table: &'m ModelTable,
    field: &'m ModelField,
) -> DeclAnswer<'m> {
    resolve(
        model,
        &Ask {
            target: Some((table, field)),
            fkey: Some(field_key(&field.name)),
            incomplete: model.dependency_package_not_loaded,
        },
    )
}

/// Spec §9.1: the declared-reference census for `aldump --field-census`, per
/// role: rows per kind, rows that name a field of a table the engine decides
/// (`resolved`), candidates by reason, rows naming no field (`noField`: a
/// bare name that is a variable, a `count` target, a field the table lacks),
/// and values not read. Counts only; a probe, not an answer.
#[must_use]
pub fn census(model: &Model) -> Value {
    #[derive(Default, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Side {
        rows: usize,
        rows_by_kind: BTreeMap<&'static str, usize>,
        conditional: usize,
        resolved: usize,
        resolved_by_kind: BTreeMap<&'static str, usize>,
        candidates_by_reason: BTreeMap<&'static str, usize>,
        no_field: usize,
        not_read: usize,
    }
    let all = resolve(
        model,
        &Ask {
            target: None,
            fkey: None,
            incomplete: model.dependency_package_not_loaded,
        },
    );
    let mut sides: BTreeMap<&'static str, Side> = BTreeMap::new();
    let mut decided: std::collections::HashSet<*const al_syntax::ir::DeclaredFieldRef> =
        std::collections::HashSet::new();
    for d in &all.rows {
        decided.insert(std::ptr::from_ref(d.r.row));
        let s = sides.entry(d.role.as_str()).or_default();
        match &d.candidate {
            None => {
                s.resolved += 1;
                *s.resolved_by_kind.entry(d.r.row.kind.as_str()).or_insert(0) += 1;
            }
            Some((c, _)) => *s.candidates_by_reason.entry(c.as_str()).or_insert(0) += 1,
        }
    }
    for o in &model.workspace.objects {
        let Some(d) = o.declared_refs.as_deref() else {
            continue;
        };
        let s = sides.entry(model.object_role(o).as_str()).or_default();
        for r in d.rows.refs.iter() {
            s.rows += 1;
            *s.rows_by_kind.entry(r.kind.as_str()).or_insert(0) += 1;
            s.conditional += usize::from(r.conditional);
            if matches!(r.target, RefTarget::Unread { .. }) {
                s.not_read += 1;
            } else if !decided.contains(&std::ptr::from_ref(r)) {
                s.no_field += 1;
            }
        }
    }
    serde_json::to_value(sides).expect("census serializes")
}

fn resolve<'m>(model: &'m Model, ask: &Ask<'m>) -> DeclAnswer<'m> {
    let tables = Tables::new(model);
    let pages: HashMap<String, Vec<&ModelObject>> = {
        let mut m: HashMap<String, Vec<&ModelObject>> = HashMap::new();
        for o in model
            .workspace
            .objects
            .iter()
            .filter(|o| o.object_type == "Page")
        {
            m.entry(field_key(&o.name)).or_default().push(o);
            m.entry(o.object_number.to_string()).or_default().push(o);
        }
        m
    };
    // A page's source table(s), each `#if` arm's.
    let page_tables = |p: &ModelObject| -> Vec<String> {
        match p.declared_refs.as_deref() {
            Some(d) if !d.rows.host_tables.is_empty() => {
                d.rows.host_tables.iter().map(|t| t.to_string()).collect()
            }
            _ => p.source_table_name.iter().cloned().collect(),
        }
    };
    let find_page = |text: &str| -> Result<&ModelObject, DeclCandidate> {
        match pages.get(&field_key(text)).map(Vec::as_slice) {
            Some([one]) => Ok(one),
            Some(many) if many.len() > 1 => Err(DeclCandidate::LinkedPageAmbiguous),
            _ => Err(DeclCandidate::LinkedPageNotResolved),
        }
    };
    let arms = |texts: Vec<String>| -> Host<'m> {
        let mut seen = BTreeSet::new();
        let looks: Vec<Lookup<'m>> = texts
            .iter()
            .filter(|t| seen.insert(field_key(t)))
            .map(|t| tables.lookup(t))
            .collect();
        if looks.is_empty() {
            Host::None
        } else {
            Host::Arms(looks)
        }
    };

    let mut search = DeclSearch::default();
    let mut source_apps: BTreeSet<String> = BTreeSet::new();
    let mut symbol_apps: BTreeSet<String> = BTreeSet::new();
    let mut rows: Vec<DeclRow<'m>> = Vec::new();
    for o in &model.workspace.objects {
        let role = model.object_role(o);
        if role == Role::Dependency {
            let guid = o.app_guid.to_ascii_lowercase();
            if o.source_anchor.is_some() {
                source_apps.insert(guid);
            } else {
                symbol_apps.insert(guid);
            }
        }
        let searched_kind = matches!(
            o.object_type.as_str(),
            "Page" | "PageExtension" | "Table" | "TableExtension" | "Report" | "ReportExtension"
        );
        if searched_kind && o.source_anchor.is_some() {
            let m = match role {
                Role::Primary => &mut search.workspace_objects,
                Role::Dependency => &mut search.dependency_objects,
            };
            *m.entry(o.object_type.clone()).or_insert(0) += 1;
        }
        let Some(d) = o.declared_refs.as_deref() else {
            continue;
        };
        let host: Host<'m> = match o.object_type.as_str() {
            // The real table, never an extension's stub of it (one index lookup).
            "Table" => match tables.by_id.get(o.id.as_str()) {
                Some(t) => Host::Arms(vec![Lookup::One(t)]),
                None => arms(vec![o.name.clone()]),
            },
            "TableExtension" => arms(o.extends_target_name.iter().cloned().collect()),
            "Page" | "Report" | "ReportExtension" => {
                arms(d.rows.host_tables.iter().map(|t| t.to_string()).collect())
            }
            "PageExtension" => match o.extends_target_name.as_deref() {
                None => Host::Unresolved(DeclCandidate::TableNotResolved),
                Some(base) => match pages.get(&field_key(base)).map(Vec::as_slice) {
                    Some([p]) => arms(page_tables(p)),
                    Some(many) if many.len() > 1 => {
                        Host::Unresolved(DeclCandidate::BasePageAmbiguous)
                    }
                    _ => Host::Unresolved(DeclCandidate::TableNotResolved),
                },
            },
            _ => Host::None,
        };
        // Field `name` of the host table (spec §4.2.1, §4.2.4).
        let on_host = |name: &str, bare: bool| -> Verdict {
            if !ask.names_f(name) || (bare && d.no_implicit_with) {
                return Verdict::No;
            }
            match &host {
                Host::None => Verdict::No,
                Host::Unresolved(c) => Verdict::Candidate(*c, vec![]),
                Host::Arms(looks) if looks.len() == 1 => ask.judge(&looks[0], name),
                Host::Arms(looks) => {
                    let vs: Vec<Verdict> = looks.iter().map(|l| ask.judge(l, name)).collect();
                    if vs.iter().all(|v| matches!(v, Verdict::Match { .. })) {
                        Verdict::Match { implied: false }
                    } else if vs.iter().all(|v| matches!(v, Verdict::No)) {
                        Verdict::No
                    } else {
                        Verdict::Candidate(
                            DeclCandidate::SourceTableDiffersByArm,
                            looks
                                .iter()
                                .filter_map(|l| match l {
                                    Lookup::One(t) => Some(t.name.clone()),
                                    Lookup::None(s) => Some(s.clone()),
                                    _ => None,
                                })
                                .collect(),
                        )
                    }
                }
            }
        };
        for r in d.rows.iter() {
            let function = r
                .row
                .detail
                .function
                .map(al_syntax::ir::CalcFunction::as_str);
            let verdict = match &r.row.target {
                RefTarget::Unread { .. } => {
                    search.not_read += 1;
                    continue;
                }
                RefTarget::Host { field: name, bare } => on_host(name, *bare),
                // `V` binds a host field before a global of that name (probe P1a,
                // the bare-name rule; `Pic.HasValue` with a Blob field `Pic` and a
                // global `Pic`), or there is no global or dataitem `V` at all: `V`
                // itself names the host field and a method follows it (review r1,
                // finding 2 and confirmation 5b).
                // The precedence is decided per source-table arm, then the arms
                // combine as a host field's do (review sol r1, finding 2).
                RefTarget::Variable { var, field: name } => {
                    // Field `name` of the global's (or dataitem's) table.
                    let var_reading = || -> Verdict {
                        if !ask.names_f(name) {
                            return Verdict::No;
                        }
                        let distinct: BTreeSet<Option<String>> = r
                            .var_tables
                            .iter()
                            .map(|t| t.as_deref().map(field_key))
                            .collect();
                        match distinct.len() {
                            0 => Verdict::Candidate(DeclCandidate::VariableTypeNotResolved, vec![]),
                            1 => match r.var_tables[0].as_deref() {
                                Some(t) => ask.judge(&tables.lookup(t), name),
                                None => Verdict::No,
                            },
                            _ => Verdict::Candidate(DeclCandidate::VariableTypeNotResolved, vec![]),
                        }
                    };
                    // One arm (one source table): `V` binds that table's field
                    // before a global of that name; with no global `V` the bare
                    // name `V` is read on the table; else the global's table.
                    let arm = |look: &Lookup<'m>| -> Verdict {
                        if d.no_implicit_with {
                            return var_reading();
                        }
                        let host = if ask.names_f(var) {
                            ask.judge(look, var)
                        } else {
                            Verdict::No
                        };
                        // Why the global reading is only a candidate when the
                        // host may hold `V` too.
                        let shadow = match holds(look, var, ask.incomplete) {
                            // One table with the field `V`: it binds.
                            Holds::Yes if matches!(look, Lookup::One(_)) => return host,
                            // A source table two apps declare, one of them
                            // with `V` (review sol r2).
                            Holds::Yes => DeclCandidate::TableAmbiguous,
                            // `V` may be a field the build cannot see (review
                            // sol r3): never fall through to a confirmed global.
                            Holds::Maybe => DeclCandidate::FieldListIncomplete,
                            Holds::No if r.var_tables.is_empty() && host != Verdict::No => {
                                return host;
                            }
                            Holds::No => return var_reading(),
                        };
                        if host != Verdict::No {
                            return host;
                        }
                        if let Lookup::Ambiguous(ts) = look
                            && ts.iter().all(|t| has_field(t, var))
                        {
                            return Verdict::No;
                        }
                        match var_reading() {
                            Verdict::Match { .. } => {
                                Verdict::Candidate(shadow, lookup_names(&[look]))
                            }
                            v => v,
                        }
                    };
                    match &host {
                        Host::Arms(looks) if looks.len() == 1 => arm(&looks[0]),
                        Host::Arms(looks) => {
                            let vs: Vec<Verdict> = looks.iter().map(arm).collect();
                            if vs.iter().all(|v| matches!(v, Verdict::Match { .. })) {
                                Verdict::Match { implied: false }
                            } else if vs.iter().all(|v| *v == Verdict::No) {
                                Verdict::No
                            } else {
                                Verdict::Candidate(
                                    DeclCandidate::SourceTableDiffersByArm,
                                    lookup_names(&looks.iter().collect::<Vec<_>>()),
                                )
                            }
                        }
                        // No source table decided.
                        _ if r.var_tables.is_empty() && on_host(var, true) != Verdict::No => {
                            on_host(var, true)
                        }
                        _ => var_reading(),
                    }
                }
                RefTarget::Dotted { segments } => {
                    let n = segments.len();
                    if n == 0 {
                        Verdict::No
                    } else if ends_in_field(function) {
                        if n < 2 {
                            Verdict::No
                        } else {
                            ask.judge(&tables.lookup(&segments[n - 2]), &segments[n - 1])
                        }
                    } else {
                        let is_relation = r.row.kind == DeclRefKind::TableRelationTarget;
                        // The same decision as the `where` rows' (`target_table`).
                        let Readings {
                            a,
                            b,
                            a_ok,
                            b_ok,
                            b_maybe,
                        } = readings(&tables, segments, ask.incomplete);
                        // Reading A: the target is a table (a relation: its key).
                        let read_a = |a: &Lookup<'m>| match a {
                            Lookup::One(t) if is_relation => ask.primary_key(t),
                            // A table name two apps declare: a candidate when one of
                            // them is the asked table and its key holds the field.
                            Lookup::Ambiguous(ts)
                                if is_relation
                                    && ts.iter().any(|t| ask.primary_key(t) != Verdict::No) =>
                            {
                                Verdict::Candidate(
                                    DeclCandidate::TableAmbiguous,
                                    ts.iter().map(|t| t.name.clone()).collect(),
                                )
                            }
                            // Only a table extension's stub carries the name: its key
                            // is not known.
                            Lookup::StubOnly
                                if is_relation
                                    && ask.target.is_none_or(|(t, _)| {
                                        field_key(&t.name) == field_key(&segments[n - 1])
                                    }) =>
                            {
                                Verdict::Candidate(DeclCandidate::FieldListIncomplete, vec![])
                            }
                            _ => Verdict::No,
                        };
                        match (a_ok, b_ok) {
                            // `T.F` fails only on T's field list, which a package
                            // not loaded may extend (spec §4.4).
                            (true, false) if b_maybe => match read_a(&a) {
                                Verdict::No => Verdict::No,
                                _ => Verdict::Candidate(
                                    DeclCandidate::FieldListIncomplete,
                                    lookup_names(&[&a, b.as_ref().expect("one")]),
                                ),
                            },
                            (true, false) => read_a(&a),
                            (false, true) => ask.judge(b.as_ref().expect("b_ok"), &segments[n - 1]),
                            (true, true) => {
                                let va = read_a(&a);
                                let vb = ask.judge(b.as_ref().expect("b_ok"), &segments[n - 1]);
                                if matches!(va, Verdict::No) && matches!(vb, Verdict::No) {
                                    Verdict::No
                                } else {
                                    Verdict::Candidate(
                                        DeclCandidate::TargetReadingAmbiguous,
                                        lookup_names(&[&a, b.as_ref().expect("b_ok")]),
                                    )
                                }
                            }
                            // The table reading is ambiguous or a stub's: a candidate.
                            (false, false) if read_a(&a) != Verdict::No => read_a(&a),
                            (false, false) => match &b {
                                // Neither resolves: it may be field F of a table
                                // not loaded.
                                Some(b) if ask.names_f(&segments[n - 1]) => {
                                    match ask.judge(b, &segments[n - 1]) {
                                        Verdict::Match { .. } => Verdict::No,
                                        v => v,
                                    }
                                }
                                _ => Verdict::No,
                            },
                        }
                    }
                }
                RefTarget::InTarget {
                    segments,
                    field: name,
                } => {
                    if !ask.names_f(name) {
                        Verdict::No
                    } else {
                        match target_table(&tables, segments, function, ask.incomplete) {
                            Ok(look) => ask.judge(&look, name),
                            Err((c, names)) => {
                                let names_t = |t: &String| {
                                    ask.target
                                        .is_none_or(|(tt, _)| field_key(t) == field_key(&tt.name))
                                };
                                // Two readings: a candidate only when one of
                                // them is the asked table.
                                let two_readings = matches!(
                                    c,
                                    DeclCandidate::TargetReadingAmbiguous
                                        | DeclCandidate::FieldListIncomplete
                                );
                                if names.iter().any(names_t) || !two_readings {
                                    Verdict::Candidate(c, names)
                                } else {
                                    Verdict::No
                                }
                            }
                        }
                    }
                }
                RefTarget::LinkedPage {
                    pages: texts,
                    field: name,
                } => {
                    if !ask.names_f(name) {
                        Verdict::No
                    } else {
                        let run_object =
                            r.row.detail.link == Some(al_syntax::ir::LinkKind::RunPageLink);
                        linked_page(
                            ask,
                            &tables,
                            texts,
                            run_object,
                            name,
                            &find_page,
                            &page_tables,
                        )
                    }
                }
            };
            let (candidate, implied) = match verdict {
                Verdict::No => continue,
                Verdict::Match { implied } => (None, implied),
                Verdict::Candidate(c, t) => (Some((c, t)), false),
            };
            rows.push(DeclRow {
                object: o,
                r,
                role,
                candidate,
                implied_primary_key: implied,
            });
        }
    }
    search.dependency_source_apps = source_apps.len();
    search.symbol_only_apps = symbol_apps.difference(&source_apps).count();
    rows.sort_by(|a, b| {
        let key = |x: &DeclRow<'_>| {
            (
                super::effect_query_cli::object_display(&x.object.object_type, &x.object.name),
                x.r.anchor.source_unit_id.to_string(),
                x.r.anchor.start_line,
                x.r.anchor.start_column,
                x.r.row.kind,
            )
        };
        key(a).cmp(&key(b))
    });
    DeclAnswer { rows, search }
}

/// A link's left side: field `name` of the linked page's source table.
fn linked_page<'m>(
    ask: &Ask<'_>,
    tables: &Tables<'m>,
    texts: &[Box<str>],
    run_object: bool,
    name: &str,
    find_page: &dyn Fn(&str) -> Result<&'m ModelObject, DeclCandidate>,
    page_tables: &dyn Fn(&ModelObject) -> Vec<String>,
) -> Verdict {
    // A `RunObject` (`run_object`) names its kind (`Page "X"`); a part target is a
    // page name only, which may hold spaces and start with a kind word (`"Report
    // Lines"` arrives unquoted): never split.
    const OTHER_KINDS: &[&str] = &["codeunit", "report", "xmlport", "query", "table"];
    let mut names: BTreeSet<String> = BTreeSet::new();
    for t in texts {
        let t = t.trim();
        let (head, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
        if !run_object {
            names.insert(t.to_string());
        } else if head.eq_fold_identifier("page") && !rest.is_empty() {
            names.insert(rest.trim().to_string());
        } else if !OTHER_KINDS.iter().any(|k| head.eq_fold_identifier(k)) || rest.is_empty() {
            names.insert(t.to_string());
        }
        // Another object kind: there is no page to link (spec §4.4).
    }
    let keys: BTreeSet<String> = names.iter().map(|n| field_key(n)).collect();
    match keys.len() {
        0 => Verdict::No,
        1 => {
            let page = match find_page(names.iter().next().expect("one")) {
                Ok(p) => p,
                Err(c) => return Verdict::Candidate(c, vec![]),
            };
            let srcs: BTreeSet<String> = page_tables(page).iter().map(|s| field_key(s)).collect();
            match srcs.len() {
                0 => Verdict::Candidate(DeclCandidate::LinkedPageNotResolved, vec![]),
                1 => ask.judge(&tables.lookup(&page_tables(page)[0]), name),
                _ => Verdict::Candidate(DeclCandidate::LinkedPageDiffersByArm, vec![]),
            }
        }
        _ => Verdict::Candidate(DeclCandidate::LinkedPageDiffersByArm, vec![]),
    }
}

/// The JSON `searched.kinds` of the declared section.
pub const DECLARED_KINDS: &[&str] = &[
    "column",
    "request-page-column",
    "calc-formula-source",
    "calc-formula-filter",
    "calc-formula-filter-value",
    "table-relation-target",
    "table-relation-filter",
    "table-relation-filter-value",
    "table-relation-condition",
    "link-filter",
    "link-value",
];

/// The declared kinds the first landing does not search (spec §3.2, card F1): the
/// JSON `kinds` arrays; [`kinds_not_searched`] is the same list as text.
pub const KINDS_NOT_SEARCHED_LIST: &[&str] = &[
    "report, query and XMLport columns and links",
    "table views",
    "field groups",
    "DataCaptionFields",
    "SumIndexFields",
    "CaptionClass",
];

/// [`KINDS_NOT_SEARCHED_LIST`] as one phrase (the human texts, the `what` words).
#[must_use]
pub fn kinds_not_searched() -> String {
    KINDS_NOT_SEARCHED_LIST.join(", ")
}

/// The `notSearched` entries of the declared section, also appended to
/// `payload.search.notSearched` (spec §5.1). `cross_app`: dependency source is
/// in the model.
#[must_use]
pub fn not_searched_entries(search: &DeclSearch, cross_app: bool) -> Vec<Value> {
    let mut v = vec![json!({
        "kind": "declared-kinds-not-searched",
        "what": kinds_not_searched(),
    })];
    if !cross_app {
        v.push(json!({
            "kind": "dependency-declarations",
            "what": "dependency objects (none in the model: single-app, or no dependency)",
        }));
    } else if search.symbol_only_apps > 0 {
        v.push(json!({
            "kind": "symbol-only-dependency-declarations",
            "apps": search.symbol_only_apps,
            "what": "their symbols carry these properties as text; not parsed yet",
        }));
    }
    if search.not_read > 0 {
        v.push(json!({"kind": "declarations-not-read", "values": search.not_read}));
    }
    v
}

/// The human words of [`DeclRow::r`]'s kind.
fn kind_words(k: DeclRefKind) -> &'static str {
    match k {
        DeclRefKind::Column => "column",
        DeclRefKind::RequestPageColumn => "request-page column",
        DeclRefKind::CalcFormulaSource => "CalcFormula source",
        DeclRefKind::CalcFormulaFilter => "CalcFormula filter",
        DeclRefKind::CalcFormulaFilterValue => "CalcFormula filter value",
        DeclRefKind::TableRelationTarget => "TableRelation target",
        DeclRefKind::TableRelationFilter => "TableRelation filter",
        DeclRefKind::TableRelationFilterValue => "TableRelation filter value",
        DeclRefKind::TableRelationCondition => "TableRelation condition",
        DeclRefKind::LinkFilter => "link filter",
        DeclRefKind::LinkValue => "link value",
    }
}

fn via_words(v: Via, var: Option<&str>) -> String {
    match v {
        Via::Rec => "[Rec]".to_string(),
        Via::Bare => "[bare name]".to_string(),
        Via::Variable => format!("[variable {}]", var.unwrap_or("")),
        Via::InExpression => "[in an expression]".to_string(),
        Via::InCallArgument => "[in a call argument]".to_string(),
    }
}

/// Counts of the declared section.
struct Counts {
    references: usize,
    candidates: usize,
    by_kind: BTreeMap<DeclRefKind, usize>,
    by_reason: BTreeMap<DeclCandidate, usize>,
    objects: usize,
}

fn counts(a: &DeclAnswer<'_>) -> Counts {
    let mut by_kind = BTreeMap::new();
    let mut by_reason = BTreeMap::new();
    let mut objects = BTreeSet::new();
    let mut candidates = 0;
    for r in &a.rows {
        match &r.candidate {
            None => {
                objects.insert(&r.object.id);
                *by_kind.entry(r.r.row.kind).or_insert(0) += 1;
            }
            Some((c, _)) => {
                candidates += 1;
                *by_reason.entry(*c).or_insert(0) += 1;
            }
        }
    }
    Counts {
        references: a.rows.len() - candidates,
        candidates,
        by_kind,
        by_reason,
        objects: objects.len(),
    }
}

/// `payload.declaredReferences` (query) and `field.declaredReferences`
/// (explain): one builder (spec §5.1, §5.3). `from_label`: `--from` was given.
#[must_use]
pub fn section_json(a: &DeclAnswer<'_>, cross_app: bool, from_scoped: bool) -> Value {
    let c = counts(a);
    let rows: Vec<Value> = a
        .rows
        .iter()
        .map(|d| {
            let r = &d.r.row;
            json!({
                "kind": r.kind.as_str(),
                "object": super::effect_query_cli::object_display(&d.object.object_type, &d.object.name),
                "objectId": d.object.id,
                "role": d.role.as_str(),
                "holder": r.holder,
                "via": r.via.map(Via::as_str),
                "site": {
                    "file": d.r.anchor.source_unit_id.to_string(),
                    "line": d.r.anchor.start_line + 1,
                    "column": d.r.anchor.start_column,
                    "role": "declaration",
                },
                "conditional": r.conditional,
                "candidate": d.candidate.as_ref().map(|(c, t)| json!({"reason": c.as_str(), "tables": t})),
                "detail": {
                    "function": r.detail.function.map(al_syntax::ir::CalcFunction::as_str),
                    "branch": r.detail.branch.map(|b| b.0),
                    "branches": r.detail.branch.map(|b| b.1),
                    "condition": r.detail.condition,
                    "implied": d.implied_primary_key.then_some("primary-key"),
                    "form": r.detail.form.map(al_syntax::ir::ValueForm::as_str),
                    "link": r.detail.link.map(al_syntax::ir::LinkKind::as_str),
                },
            })
        })
        .collect();
    let mut v = json!({
        "statement": "declared references are metadata (page columns, CalcFormula, TableRelation, page links): not runtime reads or writes",
        "searched": {
            "workspaceObjects": a.search.workspace_objects,
            "dependencyObjects": a.search.dependency_objects,
            "dependencySourceApps": a.search.dependency_source_apps,
            "kinds": DECLARED_KINDS,
        },
        "notSearched": not_searched_entries(&a.search, cross_app),
        "counts": {
            "references": c.references,
            "candidates": c.candidates,
            "byKind": c.by_kind.iter().map(|(k, n)| (k.as_str().to_string(), json!(n))).collect::<serde_json::Map<_, _>>(),
            "candidatesByReason": c.by_reason.iter().map(|(k, n)| (k.as_str().to_string(), json!(n))).collect::<serde_json::Map<_, _>>(),
            "objects": c.objects,
            "notRead": a.search.not_read,
        },
        "rows": rows,
    });
    if from_scoped {
        v["scope"] = json!("not scoped by --from: declarations are not code");
    }
    v
}

/// The words of the section's searched / not-searched sentence.
#[must_use]
pub fn search_words(a: &DeclAnswer<'_>, cross_app: bool) -> (String, String) {
    let sum = |m: &BTreeMap<String, usize>, kinds: &[&str]| -> usize {
        kinds.iter().map(|k| m.get(*k).copied().unwrap_or(0)).sum()
    };
    let n =
        |k: usize, one: &str, many: &str| crate::engine::l5::routine_rollup::plural(k, one, many);
    let s = &a.search;
    let mut searched = vec![
        n(
            sum(&s.workspace_objects, &["Page", "PageExtension"]),
            "workspace page or page extension",
            "workspace pages and page extensions",
        ),
        n(
            sum(&s.workspace_objects, &["Table", "TableExtension"]),
            "table or table extension",
            "tables and table extensions",
        ),
        n(
            sum(&s.workspace_objects, &["Report", "ReportExtension"]),
            "report request page",
            "report request pages",
        ),
    ];
    if cross_app && s.dependency_source_apps > 0 {
        searched.push(format!(
            "dependency source of {}",
            n(s.dependency_source_apps, "app", "apps")
        ));
    }
    let mut not = Vec::new();
    if !cross_app {
        not.push(
            "dependency objects (none in the model: single-app, or no dependency)".to_string(),
        );
    } else if s.symbol_only_apps > 0 {
        not.push(format!(
            "{} (its symbols carry these properties as text; not parsed yet)",
            n(
                s.symbol_only_apps,
                "symbol-only dependency",
                "symbol-only dependencies"
            )
        ));
    }
    not.push(kinds_not_searched());
    if s.not_read > 0 {
        not.push(format!("{} not read", n(s.not_read, "value", "values")));
    }
    (searched.join(", "), not.join("; "))
}

/// The one summary line (`query touches` and `explain`, spec §5.2, §5.3):
/// `<n> in <k> objects — column 3, …; candidates: 1 (…)`, or the empty
/// inventory's `no declared reference observed (searched: …; not searched: …)`.
#[must_use]
pub fn summary_words(a: &DeclAnswer<'_>, cross_app: bool) -> String {
    let c = counts(a);
    if a.rows.is_empty() {
        let (s, n) = search_words(a, cross_app);
        return format!("no declared reference observed (searched: {s}; not searched: {n})");
    }
    let kinds: Vec<String> = c
        .by_kind
        .iter()
        .map(|(k, n)| format!("{} {n}", kind_words(*k)))
        .collect();
    let mut s = format!(
        "{} in {}",
        c.references,
        crate::engine::l5::routine_rollup::plural(c.objects, "object", "objects")
    );
    if !kinds.is_empty() {
        s += &format!(" — {}", kinds.join(", "));
    }
    if c.candidates > 0 {
        let by: Vec<String> = c
            .by_reason
            .iter()
            .map(|(r, n)| format!("{} {n}", r.as_str()))
            .collect();
        s += &format!("; candidates: {} ({})", c.candidates, by.join(", "));
    }
    s
}

/// One human row: `Page "Y Card": column "Customer No." ws:src/YCard.al:23 [Rec]`.
#[must_use]
pub fn row_words(d: &DeclRow<'_>) -> String {
    let r = &d.r.row;
    let obj = super::effect_query_cli::object_display(&d.object.object_type, &d.object.name);
    let holder_word = match r.kind {
        DeclRefKind::Column | DeclRefKind::RequestPageColumn => "",
        DeclRefKind::LinkFilter | DeclRefKind::LinkValue => "",
        _ => "field ",
    };
    let mut s = match r.kind {
        DeclRefKind::Column | DeclRefKind::RequestPageColumn => {
            format!("{obj}: {} \"{}\"", kind_words(r.kind), r.holder)
        }
        DeclRefKind::LinkFilter | DeclRefKind::LinkValue => format!(
            "{obj}: {} \"{}\" {}",
            r.detail
                .link
                .map_or("link", al_syntax::ir::LinkKind::as_str),
            r.holder,
            kind_words(r.kind).trim_start_matches("link ")
        ),
        DeclRefKind::CalcFormulaSource
        | DeclRefKind::CalcFormulaFilter
        | DeclRefKind::CalcFormulaFilterValue => format!(
            "{obj}: {holder_word}\"{}\" CalcFormula {}{}",
            r.holder,
            r.detail
                .function
                .map(|f| format!("{} ", f.as_str()))
                .unwrap_or_default(),
            kind_words(r.kind).trim_start_matches("CalcFormula ")
        ),
        _ => format!(
            "{obj}: {holder_word}\"{}\" {}",
            r.holder,
            kind_words(r.kind)
        ),
    };
    if let Some((k, n)) = r.detail.branch {
        s += &format!(", branch {k} of {n}");
        if let Some(c) = &r.detail.condition {
            s += &format!(" (if {c})");
        }
    }
    if d.implied_primary_key {
        s += " (the table's primary key)";
    }
    if let Some(f) = r
        .detail
        .form
        .filter(|f| *f != al_syntax::ir::ValueForm::Field)
    {
        s += &format!(" [field({})]", f.as_str());
    }
    s += &format!(
        " {}:{}",
        d.r.anchor.source_unit_id,
        d.r.anchor.start_line + 1
    );
    if let Some(v) = r.via {
        let var = match &r.target {
            RefTarget::Variable { var, .. } => Some(&**var),
            _ => None,
        };
        s += &format!(" {}", via_words(v, var));
    }
    if r.conditional {
        s += " (in an #if arm)";
    }
    if let Some((c, _)) = &d.candidate {
        s += &format!(" [candidate: {}]", c.as_str());
    }
    s
}

/// The folded human rows: at most 10 per object and 30 in all (text only; the
/// JSON lists every row), each fold said.
#[must_use]
pub fn folded_rows(a: &DeclAnswer<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut per: BTreeMap<&str, usize> = BTreeMap::new();
    let mut hidden = 0usize;
    for d in &a.rows {
        let n = per.entry(d.object.id.as_str()).or_insert(0);
        *n += 1;
        if *n > 10 || out.len() >= 30 {
            hidden += 1;
            continue;
        }
        out.push(row_words(d));
    }
    if hidden > 0 {
        out.push(format!(
            "… and {} (every row: --format json)",
            crate::engine::l5::routine_rollup::plural(hidden, "more row", "more rows")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_of_a_function_target() {
        assert!(ends_in_field(Some("sum")));
        assert!(ends_in_field(Some("lookup")));
        assert!(!ends_in_field(Some("count")));
        assert!(!ends_in_field(None));
    }
}
