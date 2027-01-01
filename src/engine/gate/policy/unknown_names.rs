//! ENG-1368: the tables and fields that a rule names and alsem doesn't find. Such a name matches nothing, so
//! the rule would look like one that was checked and kept.

use crate::engine::gate::policy::policy_types::{Predicate, PredicateValue, Rule};
use crate::engine::gate::policy::predicate_evaluator::{name_match, without_al_quotes};
use crate::engine::ids::encode_table_id;
use crate::engine::l4::field_touches::field_key;
use crate::program::model::workspace::{FieldOf, Model, ModelObject, ModelTable, SYSTEM_FIELDS};

/// The names of a rule that alsem doesn't find, without AL's quotes, and what to say of them.
#[derive(Debug, Clone, Default)]
pub struct UnknownNames {
    pub tables: Vec<String>,
    pub fields: Vec<String>,
    /// Without these names the rule can match nothing on a table that alsem knows.
    pub nothing_left: bool,
    /// One line for each name: where the rule has it, and why it matches nothing. Never what that does to the
    /// rule: a record of a table that isn't loaded, or a commit, can still be in it.
    pub notes: Vec<String>,
}

impl UnknownNames {
    pub fn of(rule: &Rule, model: &Model) -> Self {
        let lookup = Lookup::new(model);
        let scope = lookup.scope(&rule.when, &None);
        let all_out = (rule.requires.is_some() || tables_only(&rule.when))
            && (rule.except.as_ref()).is_some_and(|e| lookup.holds(e, &scope) == Some(true));
        let mut found = Self {
            nothing_left: all_out || lookup.holds(&rule.when, &None) == Some(false),
            ..Self::default()
        };
        let mut add = |part: &str, missed: Vec<Missed>| {
            for m in missed {
                let under_not = if m.under_not { ", under a not" } else { "" };
                let names = match m.asked {
                    Asked::Table => &mut found.tables,
                    Asked::Field => &mut found.fields,
                };
                if !names.iter().any(|n| n == m.name) {
                    names.push(m.name.to_string());
                }
                (found.notes).push(format!("{part}{under_not}: {}", lookup.why(&m)));
            }
        };
        add("when", lookup.missed(&rule.when, &None));
        if let Some(except) = &rule.except {
            add("except", lookup.missed(except, &scope));
        }
        if found.nothing_left && found.notes.is_empty() {
            found.notes.push("its list of names is empty.".to_string());
        }
        found
    }
}

/// What a rule compares with a name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Table,
    Field,
}

/// The names of the tables that a part of a rule is about; `None`: any table.
type Scope<'a> = Option<Vec<&'a str>>;

/// A name that isn't found.
#[derive(PartialEq, Eq)]
struct Missed<'a> {
    asked: Asked,
    name: &'a str,
    scope: Scope<'a>,
    under_not: bool,
}

struct Lookup<'m> {
    model: &'m Model,
    tables: Vec<&'m ModelTable>,
    /// The table extensions whose fields no table row has.
    unplaced: Vec<&'m ModelObject>,
}

impl<'m> Lookup<'m> {
    fn new(model: &'m Model) -> Self {
        let rows = &model.workspace.tables;
        let objects = &model.workspace.objects;
        // A package without source gives its table extensions as plain table rows.
        let is = |t: &ModelTable, kind: &str| {
            (objects.iter()).any(|o| {
                o.object_type == kind
                    && o.object_number == t.table_number
                    && o.app_guid == t.app_guid
                    && o.name == t.name
            })
        };
        let extensions: Vec<_> = (objects.iter())
            .filter(|o| o.object_type == "TableExtension")
            .collect();
        let numbers: std::collections::HashSet<(i64, &str)> = (extensions.iter())
            .map(|o| (o.object_number, o.app_guid.as_str()))
            .collect();
        let of_an_extension = |t: &ModelTable| {
            numbers.contains(&(t.table_number, t.app_guid.as_str()))
                && is(t, "TableExtension")
                && !is(t, "Table")
        };
        let mut placed: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
        for t in rows.iter().filter(|t| t.is_extension_stub) {
            *placed.entry(&t.id).or_insert(true) &= t.extends_table_id.is_some();
        }
        Self {
            model,
            tables: (rows.iter())
                .filter(|t| !t.is_extension_stub && !of_an_extension(t))
                .collect(),
            unplaced: (extensions.into_iter())
                .filter(|o| {
                    let id = encode_table_id(&o.app_guid, o.object_number);
                    placed.get(id.as_str()) != Some(&true)
                })
                .collect(),
        }
    }

    /// The tables that `p`, a part of something about `outer`, is about. Patterns that fit no table say nothing
    /// of which: then any table.
    fn scope<'a>(&self, p: &'a Predicate, outer: &Scope<'a>) -> Scope<'a> {
        let scope = conjunct_tables(p).or_else(|| outer.clone());
        let says_which = scope.iter().flatten().any(|n| !is_pattern(n))
            || self.tables_in(&scope).next().is_some();
        scope.filter(|_| says_which)
    }

    /// The tables that `scope` names.
    fn tables_in<'s>(&'s self, scope: &'s Scope) -> impl Iterator<Item = &'m ModelTable> + 's {
        (self.tables.iter().copied()).filter(move |t| {
            (scope.as_ref()).is_none_or(|names| names.iter().any(|n| name_match(n, &t.name)))
        })
    }

    fn misses(&self, asked: Asked, name: &str, scope: &Scope) -> bool {
        if is_pattern(name) {
            return false;
        }
        match asked {
            Asked::Table => !self.tables.iter().any(|t| name_match(name, &t.name)),
            // Of a table that isn't found, alsem doesn't know the fields: the table's own note is enough.
            Asked::Field => {
                self.tables_in(scope).next().is_some()
                    && !(SYSTEM_FIELDS.iter()).any(|(_, field, _)| name_match(name, field))
                    // Every table has this one too, though the list leaves it out.
                    && !name_match(name, "SystemRowVersion")
                    && !self.tables_in(scope).any(|t| has_field(t, name))
            }
        }
    }

    /// The names of `p` that aren't found, each once.
    fn missed<'a>(&self, p: &'a Predicate, scope: &Scope<'a>) -> Vec<Missed<'a>> {
        let mut out = Vec::new();
        self.add_missed(p, scope, false, &mut out);
        out
    }

    fn add_missed<'a>(
        &self,
        p: &'a Predicate,
        outer: &Scope<'a>,
        under_not: bool,
        out: &mut Vec<Missed<'a>>,
    ) {
        let scope = self.scope(p, outer);
        match p {
            Predicate::Field { .. } => {
                let Some((asked, names)) = names(p) else {
                    return;
                };
                for name in names.iter().filter(|n| self.misses(asked, n, &scope)) {
                    let missed = Missed {
                        asked,
                        name: bare(name),
                        scope: scope.clone().filter(|_| asked == Asked::Field),
                        under_not,
                    };
                    if !out.contains(&missed) {
                        out.push(missed);
                    }
                }
            }
            Predicate::All { children } | Predicate::Any { children } => {
                for c in children {
                    self.add_missed(c, &scope, under_not, out);
                }
            }
            Predicate::Not { child } => self.add_missed(child, &scope, true, out),
        }
    }

    /// Whether `p` holds wherever it is asked of a table that alsem knows, as far as names that aren't found
    /// decide it; `None`: they don't.
    fn holds(&self, p: &Predicate, outer: &Scope) -> Option<bool> {
        let scope = self.scope(p, outer);
        let of = |children: &[Predicate], decides: bool| {
            let each: Vec<_> = children.iter().map(|c| self.holds(c, &scope)).collect();
            if each.contains(&Some(decides)) {
                Some(decides)
            } else if each.contains(&None) {
                None
            } else {
                Some(!decides)
            }
        };
        match p {
            Predicate::Field { .. } => {
                let none = names(p)
                    .is_some_and(|(a, names)| names.iter().all(|n| self.misses(a, n, &scope)));
                none.then_some(false)
            }
            Predicate::All { children } => of(children, false),
            Predicate::Any { children } => of(children, true),
            Predicate::Not { child } => self.holds(child, &scope).map(|h| !h),
        }
    }

    fn lost_code(&self) -> bool {
        (self.model.events.graph.lost_code)
            .may_hold_the_name()
            .is_some()
    }

    fn why(&self, m: &Missed) -> String {
        match m.asked {
            Asked::Table => self.no_table(m.name),
            Asked::Field => self.no_field(m.name, &m.scope),
        }
    }

    /// Why a table that isn't found matches nothing. Flat only when all code of the loaded apps was read.
    fn no_table(&self, name: &str) -> String {
        let hint = if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
            " A table's number isn't understood here: write the table's name."
        } else {
            ""
        };
        if self.lost_code() {
            format!(
                "alsem could not check whether a loaded app has the table \"{name}\", since some code can't be \
                 read.{hint}"
            )
        } else {
            format!("no loaded app has the table \"{name}\".{hint}")
        }
    }

    /// Why a field that isn't found matches nothing. Flat only when everything that could add it was read:
    /// every app, all their code, and each extension that may be one of the table.
    fn no_field(&self, name: &str, scope: &Scope) -> String {
        let one = match scope.as_deref() {
            Some([t]) if !is_pattern(t) => Some(format!("the table \"{}\"", bare(t))),
            _ => None,
        };
        let unsure = if !self.model.has_every_app() {
            "an app isn't loaded, or only in an older version"
        } else if self.lost_code() {
            "some code can't be read"
        } else if self.an_extension_may_add(name, scope) {
            "alsem can't connect the fields of an extension with their table"
        } else {
            return match (one, scope) {
                (Some(table), _) => format!("{table} does not have the field \"{name}\"."),
                (None, Some(_)) => {
                    format!("no table that the rule names has the field \"{name}\".")
                }
                (None, None) => format!("no loaded table has the field \"{name}\"."),
            };
        };
        let table = one.unwrap_or_else(|| "a table".to_string());
        format!("alsem could not check whether {table} has the field \"{name}\", since {unsure}.")
    }

    /// Whether an extension whose fields no table row has may be one of `scope`, or one whose base is known
    /// declares the field all the same: a table's row leaves out a field whose number is taken.
    fn an_extension_may_add(&self, name: &str, scope: &Scope) -> bool {
        let stubs = (self.model.workspace.tables.iter()).filter(|t| t.is_extension_stub);
        let mut declare = stubs.filter(|s| has_field(s, name));
        (self.unplaced.iter()).any(|o| self.tables_in(scope).any(|t| may_extend(o, t)))
            || declare.any(|s| {
                let mut tables = self.tables_in(scope);
                tables.any(|t| s.extends_table_id.as_ref() == Some(&t.id))
            })
    }
}

fn is_pattern(name: &str) -> bool {
    name.contains(['*', '?'])
}

fn bare(name: &str) -> &str {
    without_al_quotes(name).unwrap_or(name)
}

/// Whether the base that `ext` writes can be `t`: by its name, with or without a namespace, by its number, or
/// where no base can be read. A package writes the base's app before it (`#<app id>#Name`).
fn may_extend(ext: &ModelObject, t: &ModelTable) -> bool {
    let Some(base) = ext.extends_target_name.as_deref().map(str::trim) else {
        return true;
    };
    let base = match base.strip_prefix('#').and_then(|b| b.split_once('#')) {
        Some((_, name)) => name,
        None => base,
    };
    // Without quotes on both sides: a namespace may stand before a quoted name.
    let plain = |name: &str| field_key(name).replace('"', "");
    let (written, name) = (plain(base), plain(&t.name));
    written.is_empty()
        || written == name
        || written.ends_with(&format!(".{name}"))
        || base.parse::<i64>() == Ok(t.table_number)
}

fn has_field(t: &ModelTable, name: &str) -> bool {
    !matches!(t.find_field(|f| name_match(name, &f.name)), FieldOf::No)
}

/// The names that `p` itself compares a table or a field with.
fn names(p: &Predicate) -> Option<(Asked, &[String])> {
    let Predicate::Field { field, value, .. } = p else {
        return None;
    };
    let asked = match field.as_str() {
        "write.table" | "capability.resource.table.name" => Asked::Table,
        "write.field" => Asked::Field,
        _ => return None,
    };
    let names = match value {
        PredicateValue::Str(name) => std::slice::from_ref(name),
        PredicateValue::List(names) => names,
    };
    Some((asked, names))
}

/// The tables that `p` holds for, if it names some.
fn conjunct_tables(p: &Predicate) -> Scope<'_> {
    match p {
        Predicate::Field { .. } => match names(p) {
            Some((Asked::Table, names)) => Some(names.iter().map(String::as_str).collect()),
            _ => None,
        },
        Predicate::All { children } => children.iter().find_map(conjunct_tables),
        Predicate::Any { children } => {
            let each: Option<Vec<_>> = children.iter().map(conjunct_tables).collect();
            each.map(|tables| tables.concat())
        }
        Predicate::Not { .. } => None,
    }
}

/// Whether `p` can hold for nothing but an operation on a table: then an exception for every known table
/// leaves nothing. A commit or an HTTP call has no table name, so such an exception doesn't reach it.
fn tables_only(p: &Predicate) -> bool {
    match p {
        Predicate::Field { field, value, .. } => {
            let all = |of: &[&str]| match value {
                PredicateValue::Str(v) => of.contains(&v.as_str()),
                PredicateValue::List(vs) => vs.iter().all(|v| of.contains(&v.as_str())),
            };
            match field.as_str() {
                "capability.resource.table.name" => true,
                "capability.resourceKind" => all(&["table"]),
                "capability.op" => all(&["read", "insert", "modify", "delete", "rename", "lock"]),
                _ => false,
            }
        }
        Predicate::All { children } => children.iter().any(tables_only),
        Predicate::Any { children } => children.iter().all(tables_only),
        Predicate::Not { .. } => false,
    }
}
