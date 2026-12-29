//! ENG-345: which platform calls raise an error by the VALUE they are given, decided once per
//! call site after resolution. A value written in code makes no error but by a coding mistake
//! (nothing is marked); any other may ([`CallRaises::NotFollowed`]), never "does": something else
//! may check or settle it (`/coord/tasks/ENG-345/plan.md`, 2026-12-24). Only a call no value in
//! the code decides, the network's, is [`CallRaises::OnData`].

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use super::calls::{CallEdge, CallTarget};
use super::workspace::{
    FieldOf, ModelEntities, ModelRoutine, ModelTable, table_by_id_preferring_real,
};
use crate::program::body::features::{
    CallRaises, NotChecked, PCFNNode, PCallSite, PCallee, PExpressionInfo, split_label_path,
};
use crate::program::resolve::edge::BuiltinId;
use crate::program::resolve::raise_class::{RaiseClass, builtin_gives_value, builtin_raise_class};

/// The class [`mark`] reads the arguments of `cs` by, when it calls builtin `b`; `None` when the
/// call raises nothing by itself, or its Boolean result says so instead.
pub(crate) fn class_to_mark(b: &BuiltinId, cs: &PCallSite) -> Option<RaiseClass> {
    let class = match builtin_raise_class(b)? {
        RaiseClass::XmlName => match xml_type(cs).as_deref() {
            // No name, and any text is taken (measured).
            Some("xmltext" | "xmlcomment" | "xmlcdata" | "xmldeclaration") => RaiseClass::Never,
            Some("xmldocument") if cs.argument_infos.is_empty() => RaiseClass::Never,
            Some("xmldocument" | "xmldocumenttype") => RaiseClass::NotMeasured,
            _ => RaiseClass::XmlName,
        },
        class => class,
    };
    let marked = !matches!(
        class,
        RaiseClass::Never | RaiseClass::Elsewhere | RaiseClass::Coding | RaiseClass::Language
    );
    let raises = cs.in_statement_position || builtin_gives_value(b, cs.argument_infos.len());
    // `JsonObject.GetText(Key, true)` gives a text whatever the key holds (measured); the other
    // types raise for a value of another type.
    let defaulted = &*b.0 == "JsonObject::gettext"
        && cs
            .argument_texts
            .get(1)
            .is_some_and(|a| a.trim().eq_fold_identifier("true"));
    let checked =
        b.0.starts_with("Dictionary::") && cs.rare.as_ref().is_some_and(|r| r.key_checked);
    (marked && raises && !defaulted && !checked).then_some(class)
}

/// The type a static XML call names: `XmlElement` of `XmlElement.Create(...)`, folded.
fn xml_type(cs: &PCallSite) -> Option<String> {
    match &cs.callee {
        PCallee::Member { receiver, .. } => Some(unquoted(receiver)),
        _ => None,
    }
}

/// Mark the calls of `sites` (row, call site, [`class_to_mark`]) that raise an error, or may.
/// `edges`: every call of the resolution. `expression_called`:
/// `ResolvedCalls::expression_called`, the routines a call without an edge may reach.
pub(crate) fn mark(
    ws: &mut ModelEntities,
    sites: &[(usize, usize, RaiseClass)],
    edges: &[CallEdge],
    expression_called: &HashSet<String>,
) {
    if sites.is_empty() {
        return;
    }
    let values = Values::new(ws, sites, edges, expression_called);
    let found: Vec<(usize, usize, CallRaises)> = sites
        .iter()
        .filter_map(|&(ri, ci, class)| {
            let r = &ws.routines[ri];
            let cs = &r.call_sites[ci];
            let raises = match class {
                RaiseClass::OnData => CallRaises::OnData,
                RaiseClass::ByArgument(which) => {
                    let open = which
                        .iter()
                        // Left out, it asks for nothing (`Open`'s company).
                        .filter(|&&i| i == 0 || (i as usize) < cs.argument_infos.len())
                        .find(|&&i| values.fixed(r, cs, i, &mut Vec::new()) == Fixed::No)?;
                    CallRaises::NotFollowed(values.origin(r, cs, *open))
                }
                RaiseClass::XmlName
                    if values.fixed(r, cs, 0, &mut Vec::new())
                        >= match xml_type(cs).as_deref() {
                            Some("xmlelement") => Fixed::XmlName,
                            // Of an attribute or a prefix, `xml` was not measured.
                            _ => Fixed::XmlTarget,
                        } =>
                {
                    let literal = |a: &PExpressionInfo| a.kind.as_str() == "string_literal";
                    let measured = match (&cs.callee, xml_type(cs).as_deref()) {
                        // Only with a namespace: an empty one was not measured.
                        (PCallee::Member { method, .. }, _)
                            if method.eq_fold_identifier("CreateNamespaceDeclaration") =>
                        {
                            let uri = cs.argument_infos.get(1);
                            uri.is_some_and(|a| literal(a) && a.text.trim() != "''")
                        }
                        // An element's content: a text is taken, a node was not measured.
                        (_, Some("xmlelement")) => cs.argument_infos.iter().skip(2).all(|a| {
                            literal(a)
                                || declared_type(r, a)
                                    .is_some_and(|t| t.starts_with("text") || t.starts_with("code"))
                        }),
                        _ => true,
                    };
                    if measured {
                        return None;
                    }
                    CallRaises::NotChecked(NotChecked::NotMeasured)
                }
                RaiseClass::ButFirst
                    if cs.argument_texts.first().is_some_and(|a| a.trim() == "1") =>
                {
                    return None;
                }
                RaiseClass::FilterText(i) => {
                    let written = || values.fixed(r, cs, i, &mut Vec::new()) != Fixed::No;
                    if !filter_text_is_data(r, &cs.argument_infos, i as usize, written) {
                        return None;
                    }
                    CallRaises::NotChecked(NotChecked::FilterText)
                }
                RaiseClass::RangeValue => CallRaises::NotChecked(NotChecked::RangeValue),
                RaiseClass::Sequence if values.fixed(r, cs, 0, &mut Vec::new()) != Fixed::No => {
                    if creates_sequence(ws, r, cs) {
                        return None;
                    }
                    CallRaises::NotChecked(NotChecked::Sequence)
                }
                RaiseClass::NotMeasured => CallRaises::NotChecked(NotChecked::NotMeasured),
                _ => CallRaises::NotFollowed(values.origin(r, cs, 0)),
            };
            Some((ri, ci, raises))
        })
        .collect();
    drop(values);
    for (ri, ci, raises) in found {
        ws.routines[ri].call_sites[ci]
            .rare
            .get_or_insert_with(Default::default)
            .raises = Some(raises);
    }
}

/// ENG-1226: mark the calls that run an object of `divides`
/// ([`crate::program::expression_calls::ExpressionCallers::divides`]).
pub(crate) fn mark_runs(
    ws: &mut ModelEntities,
    edges: &[CallEdge],
    divides: &std::collections::BTreeSet<(String, String)>,
) {
    let sites: HashSet<(&str, &str)> =
        crate::engine::l4::combined_graph::sites_running(ws, edges, divides)
            .into_iter()
            .map(|e| (e.from.as_str(), e.callsite_id.as_str()))
            .collect();
    if sites.is_empty() {
        return;
    }
    for r in &mut ws.routines {
        for cs in &mut r.call_sites {
            if sites.contains(&(r.id.as_str(), cs.id.as_str())) {
                let rare = cs.rare.get_or_insert_with(Default::default);
                // An error the platform raises on data says more.
                if rare.raises != Some(CallRaises::OnData) {
                    rare.raises = Some(CallRaises::Divides);
                }
            }
        }
    }
}

/// Whether argument `index`, a filter text, or a value behind it may bring text of the data into
/// the filter: a text not written in code (a `StrSubstNo` too: `%1` in it is replaced before the
/// filter is read), or a `Variant` value (measured: raises when it does not fit the field).
/// `written`: whether more is known to make the text one written in code.
pub(crate) fn filter_text_is_data(
    r: &ModelRoutine,
    args: &[PExpressionInfo],
    index: usize,
    written: impl Fn() -> bool,
) -> bool {
    let declared = |arg| declared_type(r, arg);
    let Some(text) = args.get(index) else {
        return false;
    };
    let constant = text.kind.as_str() == "string_literal"
        || declared(text).is_some_and(|t| t.starts_with("label") || t.starts_with("textconst"))
        || written();
    !constant
        || args[index + 1..]
            .iter()
            .any(|a| declared(a).is_some_and(|t| t == "variant"))
}

/// The folded type of the variable of `r` that `arg` names.
fn declared_type(r: &ModelRoutine, arg: &PExpressionInfo) -> Option<String> {
    let name = unquoted(&arg.text);
    let v = r.variables.find(|v| unquoted(&v.name) == name)?;
    Some(v.declared_type.trim_start().fold_identifier())
}

/// Whether the app of `r` creates the number sequence `site` names by the same literal.
fn creates_sequence(ws: &ModelEntities, r: &ModelRoutine, site: &PCallSite) -> bool {
    let named = |s: &PCallSite| {
        s.argument_infos
            .first()
            .filter(|a| a.kind.as_str() == "string_literal")
            .map(|a| a.text.fold_identifier())
    };
    let Some(name) = named(site) else {
        return false;
    };
    ws.routines
        .iter()
        .filter(|o| o.app_guid == r.app_guid)
        .flat_map(|o| &o.call_sites)
        .any(|s| {
            matches!(&s.callee, PCallee::Member { receiver, method }
                if unquoted(receiver) == "numbersequence" && unquoted(method) == "insert")
                && named(s).as_ref() == Some(&name)
        })
}

/// The call as written, without its arguments.
pub(crate) fn call_text(site: &PCallSite) -> String {
    match &site.callee {
        PCallee::Member { receiver, method } => format!("{receiver}.{method}"),
        PCallee::Bare { name } => name.clone(),
        _ => "this platform call".to_string(),
    }
}

/// What may go wrong at `site`, to name in an answer that is not known: the call, its place when
/// `placed`, and where the value comes from when that is known. `None` for a call not marked
/// [`CallRaises::NotFollowed`] or [`CallRaises::Divides`].
pub(crate) fn may_raise_text(site: &PCallSite, placed: bool) -> Option<String> {
    let raises = site.rare.as_ref()?.raises.as_ref()?;
    let at = if placed {
        let a = &site.source_anchor;
        format!(" at {}:{}", a.source_unit_id, a.start_line + 1)
    } else {
        String::new()
    };
    let value = match raises {
        CallRaises::NotFollowed(Some(origin)) => format!("the value from {origin} does not fit"),
        CallRaises::NotFollowed(None) => "a value it is given or reads does not fit".to_string(),
        CallRaises::Divides => {
            return Some(format!(
                "running this object{at} may raise an error: an expression outside its routines \
                 divides by a value that may be 0"
            ));
        }
        CallRaises::OnData | CallRaises::NotChecked(_) => return None,
    };
    let call = call_text(site);
    Some(format!("{call}{at} can raise an error if {value}"))
}

/// As [`may_raise_text`], for a division (ENG-1226), at `placed` when its place is to be named.
pub(crate) fn division_text(placed: Option<&crate::program::body::features::PAnchor>) -> String {
    let division = match placed {
        Some(a) => format!("the division at {}:{}", a.source_unit_id, a.start_line + 1),
        None => "this division".to_string(),
    };
    format!("{division} raises an error if its divisor is 0")
}

/// How much is known of a value: of several, the least holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fixed {
    No,
    /// Written in code.
    Value,
    /// And a name every type of XML node takes: a letter A-Z or `_`, then only these, digits, `.`
    /// and `-`. Other letters were not measured, so they stay out.
    XmlName,
    /// And none XML keeps for itself (`xml`, `xmlns`): `XmlProcessingInstruction` refuses `xml`.
    XmlTarget,
}

/// What the string literal `text` is good for.
fn grade(text: &str) -> Fixed {
    let name = al_syntax::ir::al_string_literal_text(text.trim()).unwrap_or_default();
    let letter = |c: char| c.is_ascii_alphabetic() || c == '_';
    let valid = name.starts_with(letter)
        && name
            .chars()
            .all(|c| letter(c) || c.is_ascii_digit() || matches!(c, '.' | '-'));
    match name.to_ascii_lowercase().as_str() {
        _ if !valid => Fixed::Value,
        "xml" | "xmlns" => Fixed::XmlName,
        _ => Fixed::XmlTarget,
    }
}

/// What the values are read from. Only the objects that ask are indexed: a parameter is followed
/// through `local` procedures, which no other object can call.
struct Values<'a> {
    tables: HashMap<&'a str, &'a ModelTable>,
    /// Object id -> its routines.
    objects: HashMap<&'a str, Vec<&'a ModelRoutine>>,
    /// Call site id -> the routines it may run.
    targets: HashMap<&'a str, Vec<&'a str>>,
    expression_called: &'a HashSet<String>,
    /// [`Self::parameter`] by (routine, index), once each.
    followed: RefCell<HashMap<(&'a str, u32), Fixed>>,
}

impl<'a> Values<'a> {
    fn new(
        ws: &'a ModelEntities,
        sites: &[(usize, usize, RaiseClass)],
        edges: &'a [CallEdge],
        expression_called: &'a HashSet<String>,
    ) -> Self {
        let mut objects: HashMap<&str, Vec<&ModelRoutine>> = sites
            .iter()
            .filter(|(.., c)| {
                matches!(
                    c,
                    RaiseClass::ByArgument(_)
                        | RaiseClass::FilterText(_)
                        | RaiseClass::Sequence
                        | RaiseClass::XmlName
                )
            })
            .map(|&(ri, ..)| (ws.routines[ri].object_id.as_str(), Vec::new()))
            .collect();
        let mut inside: HashSet<&str> = HashSet::new();
        for r in &ws.routines {
            if let Some(o) = objects.get_mut(r.object_id.as_str()) {
                o.push(r);
                inside.insert(r.id.as_str());
            }
        }
        let mut targets: HashMap<&str, Vec<&str>> = HashMap::new();
        for e in edges.iter().filter(|e| inside.contains(e.from.as_str())) {
            let of_site = targets.entry(e.callsite_id.as_str()).or_default();
            match &e.target {
                CallTarget::One(to) => of_site.push(to),
                CallTarget::OneOf { ids, .. } => of_site.extend(ids.iter().map(String::as_str)),
                CallTarget::NotKnown => {}
            }
        }
        Self {
            tables: table_by_id_preferring_real(&ws.tables),
            objects,
            targets,
            expression_called,
            followed: RefCell::default(),
        }
    }

    /// Whether argument `index` of `site` in `r` is written in code. `seen`: the parameters being
    /// followed, so a procedure that calls itself ends, claiming nothing.
    fn fixed(
        &self,
        r: &'a ModelRoutine,
        site: &PCallSite,
        index: u32,
        seen: &mut Vec<(&'a str, u32)>,
    ) -> Fixed {
        let Some(arg) = site.argument_infos.get(index as usize) else {
            return Fixed::No;
        };
        let Some(p) = kept_parameter(r, site, arg) else {
            return self.written(r, arg);
        };
        let key = (r.id.as_str(), p);
        let known = self.followed.borrow().get(&key).copied();
        known.unwrap_or_else(|| {
            // A result cut short by `seen` is right for every asker: a parameter on a cycle is
            // not followed from anywhere.
            let fixed = self.parameter(r, p, seen);
            self.followed.borrow_mut().insert(key, fixed);
            fixed
        })
    }

    /// Whether ALL calls of the `local` procedure `r` pass a value written in code for parameter
    /// `index`: only its own object can call it. Not so for a procedure no call of which is seen.
    fn parameter(&self, r: &'a ModelRoutine, index: u32, seen: &mut Vec<(&'a str, u32)>) -> Fixed {
        let local = r.widest_access() == Some("local");
        // An event gives its subscriber values no call shows, and a page field's source
        // expression is a call without an edge.
        if !local
            || r.kind != "procedure"
            || self.expression_called.contains(&r.id)
            || seen.contains(&(r.id.as_str(), index))
        {
            return Fixed::No;
        }
        seen.push((r.id.as_str(), index));
        let name = unquoted(&r.name);
        // `None`: no call seen yet.
        let mut least: Option<Fixed> = None;
        for c in self.objects.get(r.object_id.as_str()).into_iter().flatten() {
            for s in &c.call_sites {
                let to = self
                    .targets
                    .get(s.id.as_str())
                    .map_or(&[][..], Vec::as_slice);
                if to.contains(&r.id.as_str()) {
                    let here = if in_preproc(c.statement_tree.as_deref(), &s.id) {
                        Fixed::No
                    } else {
                        self.fixed(c, s, index, seen)
                    };
                    least = Some(least.map_or(here, |l| l.min(here)));
                } else if to.is_empty() && called_name(s).is_some_and(|n| n == name) {
                    // By its name it may be a call of `r` the resolver did not bind.
                    least = Some(Fixed::No);
                }
                if least == Some(Fixed::No) {
                    seen.pop();
                    return Fixed::No;
                }
            }
        }
        seen.pop();
        least.unwrap_or(Fixed::No)
    }

    /// What `arg`, in `r` and no parameter of it, is as a value written in code.
    fn written(&self, r: &ModelRoutine, arg: &PExpressionInfo) -> Fixed {
        match arg.kind.as_str() {
            "string_literal" => grade(&arg.text),
            "integer" | "boolean" | "qualified_enum_value" | "database_reference" => Fixed::Value,
            // The current company's name is no data that can be wrong.
            _ if unquoted(&arg.text) == "companyname()" && !self.declares(r, "companyname") => {
                Fixed::Value
            }
            _ => Fixed::No,
        }
    }

    /// Where argument `index` of `site` in `r` comes from, as an answer names it: a table field or
    /// a parameter; `None` for anything else.
    fn origin(&self, r: &ModelRoutine, site: &PCallSite, index: u32) -> Option<Box<str>> {
        let arg = site.argument_infos.get(index as usize)?;
        let path = split_label_path(&arg.text).unwrap_or_default();
        let (record, field) = match (arg.kind.as_str(), path.as_slice()) {
            ("member_expression", [record, field]) => (Some(record), field),
            ("identifier" | "quoted_identifier", [name]) => {
                if let Some(p) = r.parameters.iter().find(|p| unquoted(&p.name) == *name) {
                    let name = p.name.trim_matches('"');
                    return Some(format!("the parameter \"{name}\"").into());
                }
                // A bare name of the implicit record: `implicit_field_accesses` leaves out every
                // name a declaration of the scope takes.
                let mut own = r.implicit_field_accesses.iter();
                own.find(|a| unquoted(&a.field_name) == *name)?;
                (None, name)
            }
            _ => return None,
        };
        let v = r.record_variables.iter().find(|v| match record {
            Some(record) => unquoted(&v.name) == *record,
            None => v.is_implicit_rec,
        })?;
        let t = self.tables.get(v.table_id.as_deref()?)?;
        let f = match t.find_field(|f| unquoted(&f.name) == *field) {
            FieldOf::Own(f) => f,
            // ENG-1201: "the field" is said only of what can't be a call.
            FieldOf::Possible(p) if p.iter().any(|p| p.or_procedure) => return None,
            FieldOf::Possible(p) => &p[0].field,
            FieldOf::No => return None,
        };
        Some(format!("the field \"{}\"", f.name.trim_matches('"')).into())
    }

    /// Whether the object of `r` declares a routine named `name`.
    fn declares(&self, r: &ModelRoutine, name: &str) -> bool {
        self.objects
            .get(r.object_id.as_str())
            .into_iter()
            .flatten()
            .any(|o| unquoted(&o.name) == name)
    }
}

/// The by-value parameter `arg` of `site` names, if `r` never changes it: no assignment, no loop
/// variable, and no other call is given it.
fn kept_parameter(r: &ModelRoutine, site: &PCallSite, arg: &PExpressionInfo) -> Option<u32> {
    use crate::engine::l4::param_guard::{loop_vars, passes_param_unsafely};
    if !matches!(arg.kind.as_str(), "identifier" | "quoted_identifier") {
        return None;
    }
    let name = unquoted(&arg.text);
    let p = r.parameters.iter().find(|p| unquoted(&p.name) == name)?;
    let assigned = r
        .var_assignments
        .iter()
        .any(|a| unquoted(&a.lhs_name) == name);
    let mut loops = Vec::new();
    loop_vars(r.statement_tree.as_ref()?, &mut loops);
    let looped = loops.iter().any(|l| unquoted(l) == name);
    let passed = passes_param_unsafely(r, p, |s, _| s == site.id);
    (!p.is_var && !assigned && !looped && !passed).then_some(p.index)
}

/// The routine name `site` is written with.
fn called_name(site: &PCallSite) -> Option<String> {
    match &site.callee {
        PCallee::Bare { name } => Some(unquoted(name)),
        PCallee::Member { method, .. } => Some(unquoted(method)),
        _ => None,
    }
}

/// Whether call site `id` stands in an `#if` branch of `tree`: not every build has it. A site the
/// tree does not hold counts as one.
fn in_preproc(tree: Option<&PCFNNode>, id: &str) -> bool {
    fn find(n: &PCFNNode, id: &str, inside: bool) -> Option<bool> {
        let inside = inside || n.is_preproc();
        if n.callsite_id.as_deref() == Some(id) {
            return Some(inside);
        }
        n.condition_leaves
            .iter()
            .chain(&n.children)
            .chain(&n.else_children)
            .flatten()
            .find_map(|c| find(c, id, inside))
    }
    tree.and_then(|t| find(t, id, false)).unwrap_or(true)
}

fn unquoted(name: &str) -> String {
    name.trim().trim_matches('"').fold_identifier()
}
