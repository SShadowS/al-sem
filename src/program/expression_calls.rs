//! ENG-312: which routines an expression outside a routine (a page field's or report
//! column's source, a property value) may call. Such an expression belongs to no
//! routine, so it makes no call site and no edge; until it does, every reader that says
//! "nobody calls this" asks [`ExpressionCallers::may_call`].
//!
//! It marks EVERY routine a name may mean and picks no winner: one mark too many turns
//! a "no" into "can't tell", one too few leaves a silent wrong "nobody calls it". The
//! rules are alc 18.0.41's, probed 2026-12-20; a name without parentheses calls too, and
//! wins over a field of that name. It marks routines by name only: an expression that
//! runs an object (`Codeunit.Run(Codeunit::X)`) or a record trigger (`Rec.Modify(true)`)
//! marks nothing yet (ENG-813). An `#if`-split routine is marked in every declaration.
//! - **A bare name**: the object itself (its `local` routines too), the object it
//!   extends and that one's other extensions, and every record in scope: the source
//!   table, a dataitem's or table element's table, a request page's table. alc lets the
//!   table win over the object, so the object alone is not enough.
//! - **`this`**: the object. **`CurrPage`, `CurrReport`**: nothing (AL0161); a part's
//!   page (`CurrPage.Lines.Page.Total()`) is the last case.
//! - **A receiver whose declared type names an object**: that object and its extensions.
//! - **Any other receiver** (an interface, a call's result, a variable al-sem does not
//!   see, any variable inside a request page, which may declare its own): every routine
//!   of that name that is not `local`, and the object's own.
//!
//! ENG-581: an `#if` inside an expression of a routine's code is read from one arm at most, so a call
//! in another arm makes no edge either, nor does one in an array's second index: their names are marked
//! here too ([`DeclaredCall::in_code`]), each as in the last case unless its receiver is `this`. They are no expression that a run evaluates.
//! ENG-1186: so are all names in the code of an extension that extends another object in another build
//! ([`DeclaredCall::in_body`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{DeclaredCall, ObjectDecl, ObjectKind};

use crate::program::graph::ProgramGraph;
use crate::program::impact_graph::facts::property_object_ref;
use crate::program::node::{AppRef, ObjKey, ObjectNodeId, RoutineNodeId};
use crate::program::node_extract::{Access, ObjectNode, ObjectRef, PageControlKind, RoutineNode};
use crate::program::resolve::edge::record_trigger_op;
use crate::program::resolve::reads::GraphReads;
use crate::program::resolve::receiver::{
    ParsedType, classify_type_text, strip_namespace, unquote_identifier,
};
use crate::snapshot::ParsedUnit;

/// An object that is run: (folded kind, folded name).
type RunKey = (String, String);

/// What the expressions of some units may call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpressionCalls {
    called: HashSet<RoutineNodeId>,
    /// Folded names called on a receiver al-sem cannot type: any routine of that name
    /// that is not `local`. `true`: written with parentheses, so it may take arguments.
    anywhere: HashMap<String, bool>,
    /// The objects a run of which may evaluate an expression: (folded kind, folded name), an
    /// extension's under the object it extends. By name, as `LostCode` is.
    runs: HashSet<(String, String)>,
    /// ENG-1226: the objects with an expression that divides by a value that may be 0.
    divides: HashSet<ObjectNodeId>,
    /// ENG-1095, per report, page (ENG-1283), extension of one and XMLport: the routines its expressions
    /// may call, and whether one may write or run code that no routine here shows.
    rows: HashMap<ObjectNodeId, (BTreeSet<RoutineNodeId>, bool)>,
    /// ENG-1259, ENG-1283: the routines of a page or report that the source of one of its fields or
    /// columns, or its caption (`DataCaptionExpression`), surely calls, in every build and with no other
    /// call in the same expression, which could check first. Never of a dependency tier that is kept (`unseen`): it
    /// asks whether every app is loaded.
    sure: HashMap<RoutineNodeId, SureCall>,
}

/// What a routine in [`ExpressionCalls::sure`] is called from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SureCall {
    /// The page or report, the one it extends and that one's other extensions: a trigger of theirs may run
    /// before the expression.
    pub objects: BTreeSet<ObjectNodeId>,
    /// An app that isn't loaded may have such an extension too.
    pub missing_app: bool,
}

/// Whether trigger `name_lc` of a page or report, or the page event of that name, may run before a field,
/// caption or column is evaluated for the first time (ENG-1283). A page is shown before its user can do
/// anything, so what a user starts comes later; a report's request page comes before its columns. Where
/// Business Central's order wasn't measured (`OnNewRecord`, say) the answer is yes.
#[must_use]
pub fn may_run_before(is_report: bool, name_lc: &str) -> bool {
    if is_report {
        return name_lc != "onpostreport";
    }
    !matches!(
        name_lc.strip_suffix("event").unwrap_or(name_lc),
        "onclosepage"
            | "onqueryclosepage"
            | "onaction"
            | "onbeforeaction"
            | "onafteraction"
            | "onvalidate"
            | "onbeforevalidate"
            | "onaftervalidate"
            | "onlookup"
            | "onafterlookup"
            | "ondrilldown"
            | "onassistedit"
            | "oninsertrecord"
            | "onmodifyrecord"
            | "ondeleterecord"
    )
}

impl ExpressionCalls {
    fn may_call(&self, r: &RoutineNode) -> bool {
        self.called.contains(&r.id)
            || (r.access != Access::Local
                && !r.is_trigger
                && self
                    .anywhere
                    .get(&*r.id.name_lc)
                    .is_some_and(|&args| args || r.id.params_count == 0))
    }
}

/// A program's marks
/// ([`crate::program::resolve::full::ProgramContext::expression_callers`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpressionCallers {
    /// The expressions of the workspace, and of the loaded apps that may refer to it
    /// ([`KeptExpressionCalls::others`]).
    pub(crate) workspace: ExpressionCalls,
    /// Those of the remaining apps.
    pub(crate) dependencies: Arc<ExpressionCalls>,
}

/// The marks the dependency tier keeps: those of the apps that cannot refer to the
/// workspace of the build that made them (ENG-915).
#[derive(Debug)]
pub struct KeptExpressionCalls {
    /// The loaded apps left out, for they may: those the workspace does not require, and
    /// one it requires whose package lists the workspace.
    pub(crate) others: BTreeSet<AppRef>,
    pub(crate) calls: Arc<ExpressionCalls>,
}

impl ExpressionCallers {
    /// Whether an expression outside a routine may call `r`.
    #[must_use]
    pub fn may_call(&self, r: &RoutineNode) -> bool {
        self.workspace.may_call(r) || self.dependencies.may_call(r)
    }

    /// The sure call of `r` by an expression of its own page or report ([`ExpressionCalls::sure`]).
    #[must_use]
    pub fn sure_call(&self, r: &RoutineNodeId) -> Option<&SureCall> {
        self.workspace.sure.get(r)
    }

    /// The objects whose run may evaluate an expression (ENG-312 4b), as
    /// [`ExpressionCalls::runs`] keys them.
    #[must_use]
    pub fn runs(&self) -> std::collections::BTreeSet<(String, String)> {
        let deps = self.dependencies.runs.iter();
        self.workspace.runs.iter().chain(deps).cloned().collect()
    }

    /// ENG-1226: the objects a run of which may divide by 0 in an expression, keyed as [`Self::runs`]:
    /// an extension's under what it extends, and with a page each page that shows it as a part. By name
    /// alone, so rather too many than too few.
    pub(crate) fn divides(&self, graph: &ProgramGraph) -> BTreeSet<RunKey> {
        let mut out = BTreeSet::new();
        let deps = self.dependencies.divides.iter();
        let found: Vec<_> = (self.workspace.divides.iter().chain(deps))
            .filter_map(|id| graph.object_first(id))
            .collect();
        if found.is_empty() {
            return out;
        }
        let kind_text = |kind: ObjectKind| format!("{kind:?}").fold_identifier();
        // The model unescapes a quoted name's `""`; so must the key.
        let name_text = |name: &str| name.replace("\"\"", "\"").fold_identifier();
        let mut numbers: HashMap<(ObjectKind, i64), Vec<&str>> = HashMap::new();
        for o in graph.objects.iter() {
            if let Some(n) = o.declared_id {
                numbers.entry((o.id.kind, n)).or_default().push(&o.name);
            }
        }
        let keys = |kind: ObjectKind, r: &ObjectRef| -> Vec<RunKey> {
            let key = |name: &str| (kind_text(kind), name_text(name));
            match r {
                ObjectRef::Name { raw, .. } => vec![key(raw)],
                ObjectRef::Id(n) => (numbers.get(&(kind, *n)).into_iter().flatten())
                    .map(|name| key(name))
                    .collect(),
            }
        };
        let own_keys = |o: &ObjectNode| -> Vec<RunKey> {
            match base_kind(o.id.kind) {
                Some(base) => o.bases().flat_map(|b| keys(base, &named(b))).collect(),
                None => vec![(kind_text(o.id.kind), name_text(&o.name))],
            }
        };
        out.extend(found.into_iter().flat_map(own_keys));
        // Each page with its table and the pages it shows.
        let mut pages: Vec<(Vec<RunKey>, Vec<RunKey>)> = Vec::new();
        for o in graph.objects.iter() {
            if !matches!(o.id.kind, ObjectKind::Page | ObjectKind::PageExtension) {
                continue;
            }
            let parts = (o.page_controls.iter()).filter(|c| c.kind == PageControlKind::Part);
            let shown = (parts.flat_map(|c| keys(ObjectKind::Page, &c.target)))
                .chain((o.source_table.iter()).flat_map(|t| keys(ObjectKind::Table, t)))
                .collect();
            pages.push((own_keys(o), shown));
        }
        loop {
            let before = out.len();
            for (page, shown) in &pages {
                if shown.iter().any(|k| out.contains(k)) {
                    out.extend(page.iter().cloned());
                }
            }
            if out.len() == before {
                return out;
            }
        }
    }

    /// ENG-1095: what the expressions of report, report extension or XMLport `object` may call
    /// ([`ExpressionCalls::rows`]).
    pub(crate) fn rows_of(
        &self,
        object: &ObjectNodeId,
    ) -> impl Iterator<Item = &(BTreeSet<RoutineNodeId>, bool)> {
        [&self.workspace, &*self.dependencies]
            .into_iter()
            .filter_map(|c| c.rows.get(object))
    }
}

/// Every object of `units` that has an entry, with its app.
fn objects<'a>(
    graph: &'a ProgramGraph,
    units: impl IntoIterator<Item = &'a ParsedUnit>,
) -> impl Iterator<Item = (AppRef, &'a ObjectDecl)> {
    units.into_iter().flat_map(|u| {
        let app = graph.apps.find(&u.app);
        u.files
            .iter()
            .flat_map(|f| f.file.objects.iter())
            .filter(|o| !o.declared_calls.is_empty() || o.expression_divides)
            .filter_map(move |o| Some((app?, o)))
    })
}

/// The marks of every object in `units`. `unseen`: the workspace's app, when no app of
/// `units` has it in its closure. None of them can call it, and their answer is kept with the
/// dependency tier, so it may not depend on the workspace (ENG-915). Every other app counts,
/// also one the expression's app does not depend on. Do not tighten that to the app's own
/// closure: a closure that is not complete would have to count as "any app", and the
/// workspace's manifest may decide whether it is (a "too old" package, `build.rs`'s
/// `wire_dependency_topology`).
#[must_use]
pub(crate) fn expression_calls<'a>(
    graph: &'a ProgramGraph,
    units: impl IntoIterator<Item = &'a ParsedUnit>,
    unseen: Option<AppRef>,
) -> ExpressionCalls {
    let mut out = ExpressionCalls::default();
    let names = Names::of(graph);
    let units: Vec<&'a ParsedUnit> = units.into_iter().collect();
    // Each table that every build has: its app, its folded name and its file's namespace.
    let mut tables: Option<HashSet<(AppRef, String, &str)>> = None;
    let read_tables = || {
        (units.iter())
            .filter_map(|u| Some((graph.apps.find(&u.app)?, u)))
            .flat_map(|(app, u)| u.files.iter().map(move |f| (app, f)))
            .flat_map(|(app, f)| f.file.objects.iter().map(move |o| (app, o)))
            .filter(|(_, o)| o.kind == ObjectKind::Table && !o.conditional)
            .filter_map(|(app, o)| Some((app, o.name.fold_identifier(), o.namespace.as_deref()?)))
            .collect()
    };
    let mut closures: HashMap<AppRef, HashSet<AppRef>> = HashMap::new();
    // Names of routines a bare name on a receiver al-sem cannot type may call; built once.
    let mut bare_routines: Option<HashSet<String>> = None;
    for (app, o) in objects(graph, units.iter().copied()) {
        let own = ObjectNodeId {
            app,
            kind: o.kind,
            key: ObjKey::from_source(o),
        };
        let visible = closures
            .entry(app)
            .or_insert_with(|| graph.topology.closure(app).into_iter().collect());
        let base = match o.kind {
            ObjectKind::PageExtension => Some((ObjectKind::Page, o.extends_target.as_deref())),
            ObjectKind::ReportExtension => Some((ObjectKind::Report, o.extends_target.as_deref())),
            _ => None,
        };
        let (kind, name) = base.unwrap_or((o.kind, Some(o.name.as_str())));
        // A run evaluates the object's expressions; it is a gap only when one may call code.
        let mut calls_code = false;
        let mut called: BTreeSet<RoutineNodeId> = BTreeSet::new();
        let mut unnamed = false;
        let mut writes = false;
        let mut scopes = Scopes::new(o, &own, &names, visible);
        let base_varies = graph.object_first(&own).is_some_and(|n| n.base_varies());
        // An app that is not loaded may give the page's table a procedure, which wins over the page's. Not
        // this app's own table; in a file with a namespace that name may mean the other app's, but for a
        // table of the file's own namespace, which wins over every `using` (alc 18.0.41, ENG-163).
        let mut all_its_own = || {
            let own_app = |scope: &HashSet<ObjectNodeId>| scope.iter().all(|id| id.app == app);
            let mut source = o.properties.iter().filter(|p| p.name == "sourcetable");
            scopes.bare.as_ref().is_some_and(own_app)
                && o.namespace.as_deref().is_some_and(|ns| {
                    let tables = tables.get_or_insert_with(read_tables);
                    ns.is_empty()
                        || o.kind == ObjectKind::Page
                            && source.all(|p| {
                                let table = unquote_identifier(&p.value).fold_identifier();
                                !p.conditional && tables.contains(&(app, table, ns))
                            })
                })
        };
        let may_be_sure = unseen.is_none()
            && matches!(
                o.kind,
                ObjectKind::Page | ObjectKind::PageExtension | ObjectKind::Report
            )
            && (all_its_own() || graph.topology.closure_complete(app));
        let is_report = o.kind == ObjectKind::Report;
        // Whether a run of the object evaluates it: a source, not a request page's, which may not be shown.
        let surely_evaluated = |c: &DeclaredCall| {
            let at = c.origin.byte().start;
            // Such a report makes no dataset: not measured, so its columns are not sure.
            let makes_none = || o.properties.iter().any(|p| p.name == "processingonly");
            match &*c.property {
                "" => {
                    !(is_report
                        && (makes_none() || o.request_pages.iter().any(|p| p.byte().contains(&at))))
                }
                "datacaptionexpression" => !is_report && c.holder.is_empty(),
                _ => false,
            }
        };
        // Per field, column or caption: the one routine it calls; `None` when that is not sure.
        let mut fields: HashMap<(&str, &str), Option<RoutineNodeId>> = HashMap::new();
        for c in &o.declared_calls {
            // ENG-1186: which base the code of such an object sees is not known, so a name in it may
            // mean any routine; in any other object its calls have their edges.
            if c.in_body() && !base_varies {
                continue;
            }
            let name = c.name.fold_identifier();
            // ENG-581: a call that a routine's body does not hold is no expression that a run evaluates.
            let in_code = c.in_code();
            let mut hits: Vec<RoutineNodeId> = Vec::new();
            let mut mark = |object: &ObjectNodeId| {
                for r in graph.routines_named(object, &name) {
                    // Without parentheses only a routine without parameters is meant.
                    if !r.is_trigger
                        && (c.args.is_some() || r.id.params_count == 0)
                        && (r.access != Access::Local || *object == own)
                    {
                        hits.push(r.id.clone());
                        // The lookup shows one declaration of an `#if`-split
                        // routine; any of them may be the one built.
                        hits.extend(graph.declarations_of(&r.id).iter().cloned());
                    }
                }
            };
            let scope = scopes.of(c);
            let known = scope.is_some();
            match scope {
                Some(scope) => {
                    scope.iter().for_each(mark);
                    // A built-in of the record or object, which marks nothing (ENG-813).
                    writes |= !in_code
                        && hits.is_empty()
                        && (record_trigger_op(&name).is_some()
                            || matches!(name.as_str(), "truncate" | "run" | "runmodal" | "import"));
                }
                None => {
                    mark(&own);
                    let bare_routines = bare_routines.get_or_insert_with(|| {
                        graph
                            .routines
                            .iter()
                            .filter(|r| {
                                !r.is_trigger
                                    && r.access != Access::Local
                                    && r.id.params_count == 0
                                    && Some(r.id.object.app) != unseen
                            })
                            .map(|r| r.id.name_lc.to_string())
                            .collect::<HashSet<String>>()
                    });
                    unnamed |= !in_code && (c.args.is_some() || bare_routines.contains(&name));
                    *out.anywhere.entry(name).or_default() |= c.args.is_some();
                }
            }
            if may_be_sure && !in_code && surely_evaluated(c) && !(known && hits.is_empty()) {
                let on_the_page = c
                    .receiver
                    .as_deref()
                    .is_none_or(|r| r.fold_identifier() == "this");
                let one = (hits.first())
                    .filter(|r| known && on_the_page && c.build.is_empty() && r.object == own)
                    .filter(|r| r.params_count == usize::from(c.args.unwrap_or(0)))
                    .filter(|r| hits.iter().all(|h| h == *r));
                (fields
                    .entry((&c.holder, &c.property))
                    .and_modify(|f| *f = None))
                .or_insert_with(|| one.cloned());
            }
            if in_code {
                out.called.extend(hits);
            } else {
                calls_code |= !hits.is_empty();
                called.extend(hits);
            }
        }
        let mut sure = fields.into_values().flatten().peekable();
        if sure.peek().is_some() {
            let mut objects: BTreeSet<ObjectNodeId> =
                scopes.this.iter().flatten().cloned().collect();
            let bases: Vec<&'a ObjectNode> = (objects.iter())
                .filter(|id| id.kind == kind)
                .filter_map(|id| graph.object(id))
                .collect();
            let missing_app =
                (bases.iter()).any(|b| graph.topology.unloaded_app_may_extend(b.id.app));
            // Of every loaded app, not only of those that this one can name.
            let extensions = bases.iter().flat_map(|b| names.extensions_of(b));
            objects.extend(extensions.map(|e| e.id.clone()));
            let call = SureCall {
                objects,
                missing_app,
            };
            out.sure.extend(sure.map(|r| (r, call.clone())));
        }
        calls_code |= unnamed;
        out.called.extend(called.iter().cloned());
        if (calls_code || writes)
            && matches!(
                o.kind,
                ObjectKind::Report
                    | ObjectKind::ReportExtension
                    | ObjectKind::Page
                    | ObjectKind::PageExtension
                    | ObjectKind::XmlPort
            )
        {
            let of = out.rows.entry(own.clone()).or_default();
            of.0.append(&mut called);
            of.1 |= unnamed || writes;
        }
        if o.expression_divides {
            out.divides.insert(own.clone());
        }
        if let Some(name) = name.filter(|_| calls_code) {
            // The model unescapes a quoted name's `""`; so must the key.
            out.runs.insert((
                format!("{kind:?}").fold_identifier(),
                name.replace("\"\"", "\"").fold_identifier(),
            ));
        }
    }
    out
}

/// Entries whose name al-sem cannot place at all, by folded name: a call may hide there.
/// Measured, never judged on (`ALSEM_RETAINED_CENSUS=1 alsem graph` prints them).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unplaced {
    /// With parentheses: no routine and no built-in function has the name.
    pub calls: BTreeMap<String, usize>,
    /// Without: no field, variable or control has it either.
    pub names: BTreeMap<String, usize>,
}

#[must_use]
pub(crate) fn unplaced(graph: &ProgramGraph, units: &[&[ParsedUnit]]) -> Unplaced {
    let mut out = Unplaced::default();
    let routines: HashSet<&str> = graph.routines.iter().map(|r| &*r.id.name_lc).collect();
    let mut values: HashSet<&str> = HashSet::new();
    for o in graph.objects.iter() {
        values.extend(o.fields.iter().map(|f| &*f.name_lc));
        values.extend(o.page_controls.iter().map(|c| &*c.name_lc));
        values.extend(o.dataitems.iter().map(|d| &*d.name_lc));
    }
    values.extend(crate::program::model::workspace::SYSTEM_FIELDS.map(|f| f.0));
    values.extend(["rec", "xrec", "this", "currpage", "currreport"]);
    let protected: HashSet<String> = graph
        .objects
        .iter()
        .flat_map(|o| o.protected_vars.iter().map(|v| v.0.fold_identifier()))
        .collect();
    for (_, o) in units.iter().flat_map(|u| objects(graph, *u)) {
        let variables: HashSet<String> = o
            .globals
            .iter()
            .map(|v| v.name.fold_identifier())
            .chain(o.declared_calls.iter().map(|c| c.holder.fold_identifier()))
            .collect();
        // In code a name may be a local variable, which is not here.
        for c in o.declared_calls.iter().filter(|c| !c.in_code()) {
            let name = c.name.fold_identifier();
            if routines.contains(name.as_str())
                || crate::program::resolve::global_builtins::is_global_builtin(&name)
            {
                continue;
            }
            if c.args.is_some() {
                *out.calls.entry(name).or_default() += 1;
            } else if !(values.contains(name.as_str())
                || variables.contains(&name)
                || protected.contains(&name))
            {
                *out.names.entry(name).or_default() += 1;
            }
        }
    }
    out
}

/// The program's objects by name and number, and its extensions by what they extend.
struct Names<'g> {
    by_name: HashMap<(ObjectKind, String), Vec<&'g ObjectNode>>,
    by_number: HashMap<(ObjectKind, i64), Vec<&'g ObjectNode>>,
    /// Keyed by the extension's kind.
    extensions: HashMap<(ObjectKind, String), Vec<&'g ObjectNode>>,
    /// ENG-1201: the extensions whose base the namespaces don't decide.
    open: HashSet<&'g ObjectNodeId>,
}

impl<'g> Names<'g> {
    fn of(graph: &'g ProgramGraph) -> Self {
        let mut n = Names {
            by_name: HashMap::new(),
            by_number: HashMap::new(),
            extensions: HashMap::new(),
            open: HashSet::new(),
        };
        for o in graph.objects.iter() {
            let kind = o.id.kind;
            if o.base_name_is_shared() {
                n.open.insert(&o.id);
            }
            for base in o.bases() {
                let base = base.fold_identifier();
                n.extensions.entry((kind, base)).or_default().push(o);
            }
            if o.bases().next().is_some() {
                continue;
            }
            let name = o.name.fold_identifier();
            n.by_name.entry((kind, name)).or_default().push(o);
            if let Some(id) = o.declared_id {
                n.by_number.entry((kind, id)).or_default().push(o);
            }
        }
        n
    }
}

impl<'g> Names<'g> {
    /// The extensions of `o`, in any app.
    fn extensions_of(&self, o: &ObjectNode) -> impl Iterator<Item = &'g ObjectNode> {
        let extension = match o.id.kind {
            ObjectKind::Table => Some(ObjectKind::TableExtension),
            ObjectKind::Page => Some(ObjectKind::PageExtension),
            ObjectKind::Report => Some(ObjectKind::ReportExtension),
            _ => None,
        };
        // `extends` gives a name, or (allowed too) the number.
        let keys = [
            Some(o.name.fold_identifier()),
            o.declared_id.map(|n| n.to_string()),
        ];
        (keys.into_iter().flatten())
            .filter_map(move |key| self.extensions.get(&(extension?, key)))
            .flatten()
            .copied()
    }
}

/// Objects to look a name up in; `None` stands for "any".
type Scope = Option<HashSet<ObjectNodeId>>;

/// The scopes of one object's expressions.
struct Scopes<'a> {
    o: &'a ObjectDecl,
    own: &'a ObjectNodeId,
    names: &'a Names<'a>,
    /// The apps the object's app can see.
    visible: &'a HashSet<AppRef>,
    this: Scope,
    records: Scope,
    bare: Scope,
    by_receiver: HashMap<String, Scope>,
}

impl<'a> Scopes<'a> {
    fn new(
        o: &'a ObjectDecl,
        own: &'a ObjectNodeId,
        names: &'a Names<'a>,
        visible: &'a HashSet<AppRef>,
    ) -> Self {
        let mut s = Scopes {
            o,
            own,
            names,
            visible,
            this: None,
            records: None,
            bare: None,
            by_receiver: HashMap::new(),
        };
        s.this = s.own_scope();
        s.records = s.record_scope();
        s.bare = union([s.this.clone(), s.records.clone()]);
        s
    }

    fn of(&mut self, c: &DeclaredCall) -> Option<&HashSet<ObjectNodeId>> {
        let name = c
            .receiver
            .as_deref()
            .map(|r| unquote_identifier(r).fold_identifier());
        // In code a `with`, a codeunit's `TableNo` or a local variable of that name may decide.
        if c.in_code() && name.as_deref() != Some("this") {
            return None;
        }
        let Some(name) = name else {
            return self.bare.as_ref();
        };
        match name.as_str() {
            "rec" | "xrec" => return self.records.as_ref(),
            "this" => return self.this.as_ref(),
            _ => {}
        }
        // A request page may declare a variable that hides the object's.
        let at = c.origin.byte().start;
        if !matches!(name.as_str(), "currpage" | "currreport")
            && self.o.request_pages.iter().any(|p| p.byte().contains(&at))
        {
            return None;
        }
        if !self.by_receiver.contains_key(&name) {
            let scope = self.receiver_scope(&name);
            self.by_receiver.insert(name.clone(), scope);
        }
        self.by_receiver[&name].as_ref()
    }

    /// A global variable, or a dataitem or table element by its name.
    fn receiver_scope(&self, name: &str) -> Scope {
        if matches!(name, "currpage" | "currreport") {
            return Some(HashSet::new());
        }
        let variables = self
            .o
            .globals
            .iter()
            .filter(|v| v.name.fold_identifier() == name)
            .map(|v| self.type_scope(v.ty.as_deref()?));
        let items = self
            .o
            .dataitems
            .iter()
            .filter(|(n, _)| n.fold_identifier() == name)
            .map(|(_, table)| self.extended(ObjectKind::Table, &named(table)));
        let found: Vec<Scope> = variables.chain(items).collect();
        if found.is_empty() { None } else { union(found) }
    }

    fn type_scope(&self, ty: &str) -> Scope {
        match classify_type_text(ty) {
            ParsedType::Record { table_ref } => self.extended(ObjectKind::Table, &table_ref),
            ParsedType::Object { kind, object_ref } => self.extended(kind, &object_ref),
            _ => None,
        }
    }

    /// The object, the one it extends and that one's other extensions.
    fn own_scope(&self) -> Scope {
        if self.names.open.contains(self.own) {
            return None;
        }
        let mut s = match base_kind(self.own.kind) {
            Some(base) => self.extended(base, &named(self.o.extends_target.as_deref()?))?,
            None => self
                .extended(self.own.kind, &named(&self.o.name))
                .unwrap_or_default(),
        };
        s.insert(self.own.clone());
        Some(s)
    }

    /// The tables whose record a bare name or `Rec` may mean.
    fn record_scope(&self) -> Scope {
        let o = self.o;
        let mut found: Vec<Scope> = o
            .properties
            .iter()
            .filter(|p| p.name == "sourcetable" && !p.value.is_empty())
            .map(|p| p.value.as_str())
            .chain(o.request_page_tables.iter().map(String::as_str))
            // As written: a namespace goes before the quotes do.
            .map(|t| property_object_ref(strip_namespace(t)))
            .chain(o.dataitems.iter().map(|(_, table)| named(table)))
            .map(|t| self.extended(ObjectKind::Table, &t))
            .collect();
        match o.kind {
            ObjectKind::Table | ObjectKind::TableExtension => found.push(self.this.clone()),
            ObjectKind::PageExtension => found.push(self.base_page_records()),
            // Its columns may stand in the base's dataitems, and its own request page
            // table is not collected: any table.
            ObjectKind::ReportExtension => return None,
            _ => {}
        }
        union(found)
    }

    /// The source table of the extended page; any when al-sem does not know it.
    fn base_page_records(&self) -> Scope {
        if self.names.open.contains(self.own) {
            return None;
        }
        let base = named(self.o.extends_target.as_deref()?);
        let pages = self.objects(ObjectKind::Page, &base);
        if pages.is_empty() || pages.iter().any(|p| p.source_table_unknown) {
            return None;
        }
        union(pages.iter().map(|p| match &p.source_table {
            Some(t) => self.extended(ObjectKind::Table, t),
            None => Some(HashSet::new()),
        }))
    }

    /// Every object of `kind` the app sees that `r` may name.
    fn objects(&self, kind: ObjectKind, r: &ObjectRef) -> Vec<&'a ObjectNode> {
        let found = match r {
            ObjectRef::Id(n) => self.names.by_number.get(&(kind, *n)),
            ObjectRef::Name { normalized_lc, .. } => {
                self.names.by_name.get(&(kind, normalized_lc.clone()))
            }
        };
        found
            .into_iter()
            .flatten()
            .copied()
            .filter(|o| self.visible.contains(&o.id.app))
            .collect()
    }

    /// [`Self::objects`] and their extensions. `None` when al-sem sees no such object:
    /// what it declares is not known.
    fn extended(&self, kind: ObjectKind, r: &ObjectRef) -> Scope {
        let found = self.objects(kind, r);
        if found.is_empty() {
            return None;
        }
        let mut out: HashSet<ObjectNodeId> = found.iter().map(|o| o.id.clone()).collect();
        for o in &found {
            let extensions = self.names.extensions_of(o);
            out.extend(
                extensions
                    .filter(|e| self.visible.contains(&e.id.app))
                    .map(|e| e.id.clone()),
            );
        }
        Some(out)
    }
}

fn base_kind(extension: ObjectKind) -> Option<ObjectKind> {
    match extension {
        ObjectKind::TableExtension => Some(ObjectKind::Table),
        ObjectKind::PageExtension => Some(ObjectKind::Page),
        ObjectKind::ReportExtension => Some(ObjectKind::Report),
        _ => None,
    }
}

/// The reference an unquoted name makes; a number (`extends 50101`) names by number.
fn named(name: &str) -> ObjectRef {
    match name.parse::<i64>() {
        Ok(n) => ObjectRef::Id(n),
        Err(_) => ObjectRef::Name {
            raw: name.to_string(),
            normalized_lc: name.fold_identifier(),
            namespace: None,
        },
    }
}

/// Every object in any of `scopes`; any object when one of them is any.
fn union(scopes: impl IntoIterator<Item = Scope>) -> Scope {
    scopes.into_iter().try_fold(HashSet::new(), |mut all, s| {
        all.extend(s?);
        Some(all)
    })
}

#[cfg(test)]
#[path = "expression_calls_tests.rs"]
mod tests;
