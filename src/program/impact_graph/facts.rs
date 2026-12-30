//! The declaration facts the may-execute rules read (spec §4.4), taken from the
//! owned IR of every source-bearing app: test and handler attributes, variables
//! of type `TestPage`/`TestRequestPage`, `RunObject`/`CardPageId`/`LookupPageId`/`DrillDownPageId`
//! properties and XmlPort table elements. Every object reference is resolved here,
//! from the declaring object's closure, so the projection works on plain ids and
//! its tests can state these facts by hand.

use std::collections::HashMap;

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{ObjectDecl, ObjectKind};

use crate::program::graph::ProgramGraph;
use crate::program::node::{AppRef, ObjKey, ObjectNodeId, RoutineNodeId};
use crate::program::node_extract::ObjectRef;
use crate::program::resolve::edge::CanonicalSpan;
use crate::program::resolve::index::{ObjectRefResolution, ResolveIndex};
use crate::program::resolve::receiver::{
    ParsedType, classify_type_text, receiver_declared_type, strip_namespace, unquote_identifier,
};
use crate::snapshot::ParsedUnit;

/// What a declaration may run.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RunTarget {
    /// The one object the reference resolves to.
    Object(ObjectNodeId),
    /// The reference matches more than one object in the closure: any object of
    /// this kind (a run hub).
    AnyOf(ObjectKind),
}

/// Facts of one source routine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoutineFacts {
    /// Carries `[Test]`.
    pub test: bool,
    /// The routine's root kinds from its source, a mask over
    /// `root_classification::ROOT_KIND_VALUES` (the model's AST classifier,
    /// `root_kind_mask`; the config-only kinds are never set here). Union
    /// over `#if` arms.
    pub root_kinds: u16,
    /// ENG-714: the handlers a `[Test]` routine's `[HandlerFunctions('A,B')]` binds, through the
    /// one binder the engine's `TestHandler` edges use
    /// ([`crate::program::resolve::member_catalog::bound_test_handlers`]: a routine of the same
    /// object with that name, a handler attribute and a build the test may share). A name that
    /// binds a routine of the wrong kind (no handler attribute) or of another build binds
    /// nothing: the test runner never calls it.
    pub handlers: Vec<RoutineNodeId>,
    /// ENG-714: a `HandlerFunctions` name that names no routine of the test's object at all.
    /// The binder cannot tell what runs there, so test selection keeps an open edge (never a
    /// silent loss of a test that may run the code).
    pub unbound_handler_name: bool,
    /// Parameters and locals of type `TestPage` / `TestRequestPage` (rule 2):
    /// a test drives such a page through members the engine resolves as
    /// catalog builtins (`OpenEdit`, a field's `SetValue`, an action's
    /// `Invoke`), so the declaration stands for the run. A `Page`, `Report`,
    /// `XmlPort` or `Query` variable is not here: its run is a site (a typed
    /// `.Run()`/`.RunModal()`, `SaveAsPdf`, `Open` or any other dispatching
    /// builtin on it is an engine `run` edge), and a routine that only declares
    /// one and calls its procedures runs nothing.
    pub test_pages: Vec<RunTarget>,
    /// What the routine exits on first thing, as a table-event subscriber
    /// ([`crate::program::table_event_guard::subscriber_entry_exits`], the
    /// model's `ModelRoutine::table_event_exits` too). What only some `#if` arms exit on, the
    /// routine may exit on (`EntryExits::in_both`).
    pub table_event_exits: crate::program::table_event_guard::EntryExits,
}

/// Facts of one source object.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectFacts {
    /// Globals of type `TestPage` / `TestRequestPage`: every routine of the
    /// object may drive them (see [`RoutineFacts::test_pages`]).
    pub test_pages: Vec<RunTarget>,
    /// Objects its members open: `RunObject` and `CardPageId`.
    pub opens: Vec<RunTarget>,
    /// The `RunObject` subset of [`Self::opens`]: what its actions run (an
    /// entry a user starts, agent-tasks design §3.3).
    pub action_runs: Vec<RunTarget>,
    /// Per page action with a `RunObject`: what it runs and the action's
    /// name as declared (round-2 r2 §2.1 step 3: a page action is one entry
    /// whether it runs through its `OnAction` trigger or its `RunObject`).
    pub action_run_names: Vec<(RunTarget, String)>,
    /// A table's `LookupPageId` and `DrillDownPageId` pages.
    pub lookup_pages: Vec<RunTarget>,
    /// An XmlPort's table elements: an import inserts their records.
    pub tables: Vec<ObjectNodeId>,
    /// A page declared `SourceTableTemporary = true` (in every copy of the
    /// object): the table events of its source table that a user's work in it
    /// raises come with the record temporary
    /// ([`crate::program::table_event_guard::page_source_table_temporary`]).
    pub source_table_temporary: bool,
}

/// [`RoutineFacts`] and [`ObjectFacts`] of every source routine and object.
#[derive(Clone, Debug, Default)]
pub struct SourceFacts {
    pub routines: HashMap<RoutineNodeId, RoutineFacts>,
    pub objects: HashMap<ObjectNodeId, ObjectFacts>,
    /// The configured-dispatch regions of the routines the catalog matched
    /// ([`super::configured_dispatch`]); the projection labels their sites.
    pub configured: HashMap<RoutineNodeId, super::configured_dispatch::Region>,
    /// The catalog's outcome in this program.
    pub catalog: super::configured_dispatch::CatalogReport,
    /// Every source place (path, 1-based first and last line) of a routine
    /// node with more than one declaration in the source (`#if` arms, or two
    /// files, none of them split): `graph`'s `otherDeclarations`.
    pub declaration_places: HashMap<RoutineNodeId, Vec<(String, u32, u32)>>,
    /// ENG-312: the routines an expression outside a routine may call. Set by the graph's
    /// builders, not by [`extract_source_facts`]: it comes from the whole program.
    pub expression_callers: crate::program::expression_calls::ExpressionCallers,
    /// ENG-1095: the routines some build declares a `CommitBehavior::Ignore` on, by attribute or
    /// by their object's `InherentCommitBehavior`.
    pub ignores_commits: std::collections::HashSet<RoutineNodeId>,
    /// ENG-1099: the pages (or extensions of them) whose number the source hands on
    /// ([`pages_out`]), so that code nobody can read may open them, with the first place (path,
    /// 1-based line); `None` for a page the source does not name. Empty when no loaded app may do
    /// that ([`super::unread_page_openers`]).
    pub numbers_out: std::collections::BTreeMap<Option<ObjectNodeId>, (String, u32)>,
    /// ENG-1099: the pages whose plain number a call gets as an argument. The number is handed on
    /// where the call may land in such an app.
    pub numbers_given: Vec<GivenNumber>,
}

/// A page, the call that gets its number (with its app, as two may have a file of one path) and the
/// place (path, 1-based line).
pub type GivenNumber = (ObjectNodeId, (AppRef, CanonicalSpan), (String, u32));

/// Read the facts from every unit in `units` (the workspace and the dependency
/// bodies). Units whose app is not in `graph` are skipped.
#[must_use]
pub fn extract_source_facts(
    graph: &ProgramGraph,
    index: &ResolveIndex,
    units: &[&ParsedUnit],
) -> SourceFacts {
    let mut out = SourceFacts::default();
    let unread = super::unread_page_openers(graph);
    let unread_names = (graph.routines.iter())
        .filter(|r| r.id.params_count > 0 && unread.contains(&r.id.object.app))
        .map(|r| r.id.name_lc.to_string())
        .collect();
    let mut pages: HashMap<i64, Vec<&ObjectNodeId>> = HashMap::new();
    for o in graph
        .objects
        .iter()
        .filter(|o| o.id.kind == ObjectKind::Page)
    {
        if let Some(number) = o.declared_id {
            pages.entry(number).or_default().push(&o.id);
        }
    }
    // Per event subscriber (every `#if` arm of it): the guard all its arms
    // share (the intersection; see `RoutineFacts::table_event_exits`).
    let mut exits: HashMap<RoutineNodeId, crate::program::table_event_guard::EntryExits> =
        HashMap::new();
    let own_is_temporary = crate::program::table_event_guard::OwnIsTemporary::of(graph);
    // Per page (every copy of it): declared `SourceTableTemporary = true`.
    let mut temp_pages: HashMap<ObjectNodeId, bool> = HashMap::new();
    // Per routine node, its declarations' places (`declaration_places`).
    let mut places: HashMap<RoutineNodeId, Vec<(String, u32, u32)>> = HashMap::new();
    for unit in units {
        let Some(app) = graph.apps.find(&unit.app) else {
            continue;
        };
        for pf in &unit.files {
            // A split subscriber's declarations have a node each
            // (`split_decls`), so each keeps its own guard and facts.
            let decl_nodes = crate::program::split_decls::file_declaration_nodes(
                graph,
                &pf.file,
                app,
                &crate::program::split_decls::unit_of_parsed(pf),
            );
            let mut numbers = Vec::new();
            if !unread.is_empty() {
                numbers = numbers_out(&pf.file);
                for (number, line, call) in plain_arguments(&pf.file) {
                    for page in pages.get(&number).into_iter().flatten() {
                        let call = CanonicalSpan {
                            unit: pf.virtual_path.as_str().into(),
                            start: call.start.into(),
                            end: call.end.into(),
                        };
                        let at = (pf.virtual_path.clone(), line);
                        out.numbers_given.push(((*page).clone(), (app, call), at));
                    }
                }
            }
            for (obj_ix, obj) in pf.file.objects.iter().enumerate() {
                let obj_id = ObjectNodeId {
                    app,
                    kind: obj.kind,
                    key: ObjKey::from_source(obj),
                };
                for (routine_ix, routine) in obj.routines.iter().enumerate().filter(|(_, r)| {
                    r.attributes_parsed
                        .iter()
                        .any(|a| a.name.eq_ignore_ascii_case("eventsubscriber"))
                }) {
                    // As the model does (`workspace::drop_guards_by_own_names`), but for a table that is
                    // `TableType = Temporary`: only the model knows the tables of apps without source.
                    // Such a subscriber then counts as running here but keeps the mark that it asks a
                    // copy, and a reader that needs a sure answer asks the model (`callers_may_edges`).
                    let e = crate::program::table_event_guard::subscriber_entry_exits(
                        &pf.file, &pf.text, routine,
                    )
                    .settled_but_for_a_copy(own_is_temporary.may_be_of_rec(routine));
                    exits
                        .entry(decl_nodes[obj_ix][routine_ix].clone())
                        .and_modify(|x| *x = x.in_both(e))
                        .or_insert(e);
                }
                if obj.kind == ObjectKind::Page {
                    let t = crate::program::table_event_guard::page_source_table_temporary(obj);
                    temp_pages
                        .entry(obj_id.clone())
                        .and_modify(|x| *x &= t)
                        .or_insert(t);
                }
                if !unread.is_empty() {
                    for (page, line) in pages_out(
                        obj,
                        &obj_id,
                        &pf.text,
                        &numbers,
                        &unread_names,
                        graph,
                        index,
                    ) {
                        let at = (pf.virtual_path.clone(), line);
                        let first = out.numbers_out.entry(page).or_insert_with(|| at.clone());
                        *first = at.min(first.clone());
                    }
                }
                let of = object_facts(obj, &obj_id, graph, index);
                if of != ObjectFacts::default() {
                    let slot = out.objects.entry(obj_id.clone()).or_default();
                    slot.test_pages.extend(of.test_pages);
                    slot.opens.extend(of.opens);
                    slot.action_runs.extend(of.action_runs);
                    slot.action_run_names.extend(of.action_run_names);
                    slot.lookup_pages.extend(of.lookup_pages);
                    slot.tables.extend(of.tables);
                }
                let object_type =
                    crate::program::body::ir_walk::ir_object_type(&obj.kind).unwrap_or("Unknown");
                let obj_prop = |name: &str| {
                    obj.properties
                        .iter()
                        .find(|p| p.name == name)
                        .map(|p| p.value.as_str())
                };
                let subtype = obj_prop("subtype");
                let page_type = crate::program::body::ir_walk::ir_page_type(obj, object_type);
                let object_ignores = obj.properties.iter().any(|p| {
                    p.name == "inherentcommitbehavior"
                        && p.value.fold_identifier().contains("ignore")
                });
                for (routine_ix, routine) in obj.routines.iter().enumerate() {
                    if object_ignores
                        || routine.attributes_parsed.iter().any(|a| {
                            a.name.eq_fold_identifier("commitbehavior")
                                && a.raw.fold_identifier().contains("ignore")
                        })
                    {
                        out.ignores_commits
                            .insert(decl_nodes[obj_ix][routine_ix].clone());
                    }
                    places
                        .entry(decl_nodes[obj_ix][routine_ix].clone())
                        .or_default()
                        .push((
                            pf.virtual_path.clone(),
                            routine.origin.start.row + 1,
                            routine.origin.end.row + 1,
                        ));
                    // An interface's methods are declarations, not routines
                    // the model rows (or a run) can start.
                    let root_kinds = if obj.kind == ObjectKind::Interface {
                        0
                    } else {
                        crate::engine::root_classification::root_kind_mask(
                            &crate::engine::root_classification::RootShape {
                                routine_kind: crate::program::body::ir_walk::ir_routine_kind(
                                    routine,
                                ),
                                routine_name: &routine.name,
                                object_type,
                                member_wrapper: routine
                                    .enclosing_member
                                    .as_ref()
                                    .map(|m| m.1.kind_text()),
                                object_subtype: subtype.filter(|_| object_type == "Codeunit"),
                                page_type,
                                test_attribute: routine
                                    .attributes_parsed
                                    .iter()
                                    .any(|a| a.name.fold_identifier() == "test"),
                                default_access: routine.widest_access().is_none(),
                            },
                        )
                    };
                    let rf = RoutineFacts {
                        root_kinds,
                        test: routine
                            .attributes
                            .iter()
                            .any(|a| a.eq_ignore_ascii_case("test")),
                        handlers: crate::program::resolve::member_catalog::bound_test_handlers(
                            &pf.file, obj, routine,
                        )
                        .map(|(_, ixs)| {
                            ixs.into_iter()
                                .map(|i| decl_nodes[obj_ix][i].clone())
                                .collect()
                        })
                        .unwrap_or_default(),
                        unbound_handler_name: routine
                            .attributes
                            .iter()
                            .any(|a| a.eq_ignore_ascii_case("test"))
                            && routine
                                .attributes_parsed
                                .iter()
                                .filter(|a| a.name.eq_ignore_ascii_case("handlerfunctions"))
                                .filter_map(|a| first_string_arg(&pf.file, a))
                                .flat_map(|list| handler_names(&list))
                                .any(|n| {
                                    !obj.routines.iter().any(|h| {
                                        al_syntax::eq_fold_identifier(
                                            &crate::program::resolve::receiver::unquote_identifier(
                                                &h.name,
                                            ),
                                            &n,
                                        )
                                    })
                                }),
                        test_pages: routine
                            .params
                            .iter()
                            .filter_map(|p| p.ty.as_deref())
                            .chain(routine.locals.iter().filter_map(|v| v.ty.as_deref()))
                            .filter_map(|t| declared_test_page(t, &obj_id, graph, index))
                            .collect(),
                        // Filled after the walk, from `exits`.
                        table_event_exits: Default::default(),
                    };
                    if rf != RoutineFacts::default() {
                        let id = decl_nodes[obj_ix][routine_ix].clone();
                        let slot = out.routines.entry(id).or_default();
                        slot.test |= rf.test;
                        slot.root_kinds |= rf.root_kinds;
                        slot.handlers.extend(rf.handlers);
                        slot.unbound_handler_name |= rf.unbound_handler_name;
                        slot.test_pages.extend(rf.test_pages);
                    }
                }
            }
        }
    }
    places.retain(|_, p| p.len() >= 2);
    for p in places.values_mut() {
        p.sort();
    }
    out.declaration_places = places;
    for (id, e) in exits {
        if !e.is_empty() {
            out.routines.entry(id).or_default().table_event_exits = e;
        }
    }
    for (id, t) in temp_pages {
        if t {
            out.objects.entry(id).or_default().source_table_temporary = true;
        }
    }
    for f in out.routines.values_mut() {
        f.handlers.sort();
        f.handlers.dedup();
        f.test_pages.sort();
        f.test_pages.dedup();
    }
    for f in out.objects.values_mut() {
        for v in [
            &mut f.test_pages,
            &mut f.opens,
            &mut f.action_runs,
            &mut f.lookup_pages,
        ] {
            v.sort();
            v.dedup();
        }
        f.tables.sort();
        f.tables.dedup();
        f.action_run_names.sort();
        f.action_run_names.dedup();
    }
    let (configured, catalog) =
        super::configured_dispatch::extract(super::configured_dispatch::CATALOG, graph, units);
    out.configured = configured;
    out.catalog = catalog;
    out
}

fn object_facts(
    obj: &ObjectDecl,
    obj_id: &ObjectNodeId,
    graph: &ProgramGraph,
    index: &ResolveIndex,
) -> ObjectFacts {
    let prop = |name: &'static str| {
        obj.properties
            .iter()
            .filter(move |p| p.name == name && !p.value.is_empty())
            .map(|p| p.value.as_str())
    };
    let page_ref = |v: &str| {
        resolve(
            obj_id,
            ObjectKind::Page,
            &property_object_ref(v),
            graph,
            index,
        )
    };
    let action_runs: Vec<RunTarget> = obj
        .run_objects
        .iter()
        .filter_map(|v| runnable_type(v, obj_id, graph, index))
        .collect();
    let action_run_names: Vec<(RunTarget, String)> = obj
        .actions
        .iter()
        .flat_map(|a| {
            a.run_object
                .iter()
                .filter_map(|v| runnable_type(v, obj_id, graph, index))
                .map(|t| (t, a.name.clone()))
        })
        .collect();
    let mut opens = action_runs.clone();
    opens.extend(prop("cardpageid").filter_map(page_ref));
    let lookup_pages = if matches!(obj.kind, ObjectKind::Table | ObjectKind::TableExtension) {
        prop("lookuppageid")
            .chain(prop("drilldownpageid"))
            .filter_map(page_ref)
            .collect()
    } else {
        Vec::new()
    };
    let tables = if obj.kind == ObjectKind::XmlPort {
        obj.dataitems
            .iter()
            .filter_map(|(_, table)| {
                match resolve(
                    obj_id,
                    ObjectKind::Table,
                    &property_object_ref(table),
                    graph,
                    index,
                ) {
                    Some(RunTarget::Object(id)) => Some(id),
                    _ => None,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    ObjectFacts {
        test_pages: obj
            .globals
            .iter()
            .filter_map(|v| v.ty.as_deref())
            .filter_map(|t| declared_test_page(t, obj_id, graph, index))
            .collect(),
        opens,
        action_runs,
        action_run_names,
        lookup_pages,
        tables,
        // Filled after the walk, from every copy of the page.
        source_table_temporary: false,
    }
}

/// The object kind a `TestPage X` / `TestRequestPage X` type drives (`Page` /
/// `Report`) and the rest of the text; `None` for any other type. Shared with
/// `digest --tests` (`l5::test_coverage`), so both read a test page alike.
pub(crate) fn test_page_target(text: &str) -> Option<(&'static str, &str)> {
    let t = text.trim();
    let (head, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
    match head.to_ascii_lowercase().as_str() {
        "testpage" => Some(("Page", rest)),
        "testrequestpage" => Some(("Report", rest)),
        _ => None,
    }
}

/// The names in `[HandlerFunctions('A,B')]`, folded, from the attribute's
/// decoded first string argument `list` (`A,B`). Each reader decodes that
/// argument from its own structured form, never by scanning the raw text, which
/// would read an apostrophe-quoted name inside a comment. Shared with
/// `digest --tests` (`l5::test_coverage`).
pub(crate) fn handler_names(list: &str) -> Vec<String> {
    list.split(',')
        .map(|n| unquote_identifier(n.trim()).fold_identifier())
        .filter(|n| !n.is_empty())
        .collect()
}

/// The decoded first argument of an IR attribute when it is a string literal.
pub(crate) fn first_string_arg(
    file: &al_syntax::ir::AlFile,
    a: &al_syntax::ir::AttributeIr,
) -> Option<String> {
    let e = file.ir.expr(*a.args.first()?);
    match &e.kind {
        al_syntax::ir::ExprKind::Literal(al_syntax::ir::Literal::Text(t)) => {
            let t = t.trim();
            let inner = t
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .unwrap_or(t);
            Some(inner.replace("''", "'"))
        }
        _ => None,
    }
}

/// A page's number as an expression gives it.
enum PageNumber<'f> {
    /// `Page::"X"`, and the namespace written before the name (ENG-1302).
    Named(&'f str, Option<&'f str>),
    /// `X.ObjectId()` of this name.
    Of(&'f str),
    /// `ObjectId()` of anything else.
    Any,
    /// `ObjectId` with nothing before it.
    Bare,
}

/// The expressions in `file` that may hand a page's number on, each with its start and 1-based line:
/// `Page::X`, or `ObjectId()`, whose text holds the number. Not one that a run alsem follows names, one that is only compared, or one in an attribute
/// (`[EventSubscriber(…, Page::X, …)]` gives it to no code).
fn numbers_out(file: &al_syntax::ir::AlFile) -> Vec<(usize, u32, PageNumber<'_>)> {
    use al_syntax::ir::{BinaryOp, ExprId, ExprKind, StmtKind};
    let start = |e: ExprId| file.ir.expr(e).origin.byte().start;
    let values = |e| values(file, e);
    let mut stay = std::collections::HashSet::new();
    for r in file.objects.iter().flat_map(|o| &o.routines) {
        for arg in r.attributes_parsed.iter().flat_map(|a| &a.args) {
            stay.extend(values(*arg).into_iter().map(start));
        }
    }
    for e in file.ir.iter_exprs() {
        match &e.kind {
            ExprKind::Binary { op, lhs, rhs } => {
                use BinaryOp::{Eq, Ge, Gt, In, Le, Lt, Ne};
                if matches!(op, Eq | Ne | Lt | Le | Gt | Ge | In) {
                    stay.extend(values(*lhs).into_iter().chain(values(*rhs)).map(start));
                }
            }
            ExprKind::Call { function, args } => {
                if let ExprKind::Member { object, member, .. } = &file.ir.expr(*function).kind
                    && let ExprKind::Identifier(to) = &file.ir.expr(*object).kind
                    && to.eq_fold_identifier("page")
                    && ["run", "runmodal"]
                        .iter()
                        .any(|m| member.eq_fold_identifier(m))
                {
                    let page = args.first().map(|p| values(*p)).unwrap_or_default();
                    stay.extend(page.into_iter().map(start));
                }
            }
            _ => {}
        }
    }
    let mut withs = Vec::new();
    for s in file.ir.iter_stmts() {
        match &s.kind {
            StmtKind::Case { branches, .. } => {
                let labels = branches.iter().flat_map(|b| &b.patterns);
                stay.extend(labels.flat_map(|p| values(*p)).map(start));
            }
            StmtKind::With { .. } => withs.push(s.origin.byte()),
            _ => {}
        }
    }
    let named = file.ir.iter_exprs().filter_map(|e| {
        let page = match &e.kind {
            ExprKind::DatabaseReference(text, namespace) => {
                let (kind, _) = text.split_once("::")?;
                let namespace = namespace.as_ref().map(|n| n.0.as_str());
                (kind.trim().eq_fold_identifier("page"))
                    .then_some(PageNumber::Named(text, namespace))?
            }
            ExprKind::Member { object, member, .. } if is_object_id(member) => {
                match &file.ir.expr(*object).kind {
                    ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => PageNumber::Of(n),
                    _ => PageNumber::Any,
                }
            }
            // `with PageVar do … ObjectId()`.
            ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) if is_object_id(n) => {
                let at = e.origin.byte().start;
                if withs.iter().any(|w| w.contains(&at)) {
                    PageNumber::Any
                } else {
                    PageNumber::Bare
                }
            }
            _ => return None,
        };
        Some((e.origin.byte().start, e.origin.start.row + 1, page))
    });
    named.filter(|(at, ..)| !stay.contains(at)).collect()
}

fn is_object_id(name: &str) -> bool {
    name.trim_matches('"').eq_fold_identifier("objectid")
}

/// The expressions `e` may stand for: through parentheses, lists, ranges and `? :`.
fn values(file: &al_syntax::ir::AlFile, e: al_syntax::ir::ExprId) -> Vec<al_syntax::ir::ExprId> {
    use al_syntax::ir::ExprKind;
    let (mut out, mut next) = (Vec::new(), vec![e]);
    while let Some(e) = next.pop() {
        match &file.ir.expr(e).kind {
            ExprKind::Parenthesized(x) => next.push(*x),
            ExprKind::List(xs) => next.extend(xs),
            ExprKind::RangeExpr { start, end } => next.extend([*start, *end]),
            ExprKind::Ternary {
                then_value,
                else_value,
                ..
            } => next.extend([*then_value, *else_value]),
            _ => out.push(e),
        }
    }
    out
}

/// The plain numbers `file` gives as an argument, each with its 1-based line and the call.
fn plain_arguments(
    file: &al_syntax::ir::AlFile,
) -> impl Iterator<Item = (i64, u32, &al_syntax::ir::Origin)> {
    use al_syntax::ir::{ExprKind, Literal};
    let calls = file.ir.iter_exprs().filter_map(|e| match &e.kind {
        ExprKind::Call { args, .. } => Some((&e.origin, args)),
        _ => None,
    });
    calls.flat_map(move |(call, args)| {
        (args.iter().flat_map(|a| values(file, *a))).filter_map(move |e| {
            let e = file.ir.expr(e);
            match &e.kind {
                ExprKind::Literal(Literal::Int(n)) => {
                    Some((n.parse().ok()?, e.origin.start.row + 1, call))
                }
                _ => None,
            }
        })
    })
}

/// The pages of [`SourceFacts::numbers_out`] that `obj`, with id `from`, hands on, each with its
/// 1-based line. `numbers` are its file's ([`numbers_out`]), `text` is that file, and `unread_names`
/// are the folded names of the routines with parameters of the apps nobody can read.
fn pages_out(
    obj: &ObjectDecl,
    from: &ObjectNodeId,
    text: &str,
    numbers: &[(usize, u32, PageNumber<'_>)],
    unread_names: &std::collections::HashSet<String>,
    graph: &ProgramGraph,
    index: &ResolveIndex,
) -> Vec<(Option<ObjectNodeId>, u32)> {
    let mut out = Vec::new();
    // Every page a name may mean: two pages of one name are two pages, not any page.
    let objects =
        |r: &ObjectRef| index.object_ref_candidates(graph, from.clone(), ObjectKind::Page, r);
    let own_object_id = obj.routines.iter().any(|r| is_object_id(&r.name));
    let inside = obj.origin.byte();
    for (at, line, number) in numbers.iter().filter(|(at, ..)| inside.contains(at)) {
        // The declared type of a variable in the routine around it.
        let typed = |name: &str| {
            let routine = (obj.routines.iter()).find(|r| r.origin.byte().contains(at))?;
            receiver_declared_type(&name.fold_identifier(), routine, &obj.globals)
                .map(classify_type_text)
        };
        let pages = match number {
            PageNumber::Named(page, written) => {
                let mut page = property_object_ref(page);
                if let ObjectRef::Name { namespace, .. } = &mut page {
                    *namespace = written.map(str::to_string);
                }
                objects(&page)
            }
            PageNumber::Of(name) if name.eq_fold_identifier("currpage") => vec![from.clone()],
            PageNumber::Of(name) => match typed(name) {
                Some(ParsedType::Object {
                    kind: ObjectKind::Page,
                    object_ref,
                }) => objects(&object_ref),
                Some(_) => continue,
                // The platform's own objects, and a record without a declaration.
                None if ["currreport", "currxmlport", "rec", "xrec"]
                    .into_iter()
                    .chain(obj.dataitems.iter().map(|(item, _)| item.as_str()))
                    .any(|n| n.eq_fold_identifier(name.trim_matches('"'))) =>
                {
                    continue;
                }
                None => {
                    out.push((None, *line));
                    continue;
                }
            },
            // A procedure or variable of that name.
            PageNumber::Bare if own_object_id || typed("objectid").is_some() => continue,
            PageNumber::Any | PageNumber::Bare => {
                out.push((None, *line));
                continue;
            }
        };
        out.extend(pages.into_iter().map(|p| (Some(p), *line)));
    }
    // Outside a routine (a field's source, a property) the IR keeps how many arguments a call has,
    // not which, and makes no edge: a name one of those apps has is enough.
    for c in (obj.declared_calls.iter()).filter(|c| c.args.unwrap_or(0) > 0 && !c.in_body()) {
        if unread_names.contains(&c.name.fold_identifier()) || names_a_page(text, c) {
            out.push((None, c.origin.start.row + 1));
        }
    }
    // `Page.RunModal(0, Rec)` opens a table's pages: no number needed.
    if matches!(obj.kind, ObjectKind::Table | ObjectKind::TableExtension) {
        for p in (obj.properties.iter())
            .filter(|p| p.name == "lookuppageid" || p.name == "drilldownpageid")
        {
            let page = property_object_ref(strip_namespace(&p.value));
            let line = p.origin.start.row + 1;
            out.extend((objects(&page).into_iter()).map(|page| (Some(page), line)));
        }
    }
    out
}

/// Whether the arguments of `c`, in the file `text`, hold `Page::X` or `ObjectId`.
fn names_a_page(text: &str, c: &al_syntax::ir::DeclaredCall) -> bool {
    let (mut depth, mut quote, mut args) = (0, None, String::new());
    for ch in text[c.origin.byte().end..].chars() {
        match (quote, ch) {
            (Some(q), _) if q == ch => quote = None,
            // A name in quotes, not a text: `Pg."ObjectId"(false)`.
            (Some('"'), _) => args.push(ch),
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(ch),
            (None, '(') => depth += 1,
            (None, ')') if depth <= 1 => break,
            (None, ')') => depth -= 1,
            (None, _) if ch.is_whitespace() => {}
            (None, _) => args.push(ch),
        }
    }
    let args = args.fold_identifier();
    args.contains("page::") || args.contains("objectid")
}

/// A property's object reference: `"Customer List"`, `22`, `Page::"X"`.
pub(crate) fn property_object_ref(value: &str) -> ObjectRef {
    let v = value.trim();
    let v = match v.split_once("::") {
        Some((_, rest)) => rest.trim(),
        None => v,
    };
    match v.parse::<i64>() {
        Ok(n) => ObjectRef::Id(n),
        Err(_) => {
            let raw = unquote_identifier(v);
            let normalized_lc = raw.fold_identifier();
            ObjectRef::Name {
                raw,
                normalized_lc,
                namespace: None,
            }
        }
    }
}

/// A variable's type as a may-run target (rule 2): a `TestPage` /
/// `TestRequestPage` only. Every other runnable type's run is a site the
/// projection reads (a typed `.Run()` and a dispatching builtin on a typed
/// receiver, `ReportVar.SaveAsPdf()`, are engine run edges). Before 2026-11-06 a `Page`, `Report`,
/// `XmlPort` or `Query` declaration counted too, so a routine that only
/// declared `Page "Sales Invoice"` and called a procedure on it ran the page
/// (and its object's every routine did, for a global).
fn declared_test_page(
    text: &str,
    from: &ObjectNodeId,
    graph: &ProgramGraph,
    index: &ResolveIndex,
) -> Option<RunTarget> {
    test_page_target(text)?;
    runnable_type(text, from, graph, index)
}

/// The run target of a type or `RunObject` text naming a runnable object
/// (`Page X`, `Report 50100`, `TestPage "X"`, `TestRequestPage X` -> its report,
/// `Codeunit X` for `RunObject`); `None` for any other type and for an object
/// the program does not contain.
fn runnable_type(
    text: &str,
    from: &ObjectNodeId,
    graph: &ProgramGraph,
    index: &ResolveIndex,
) -> Option<RunTarget> {
    let t = text.trim();
    let rewritten;
    let t = match test_page_target(t) {
        Some((kind, rest)) => {
            rewritten = format!("{kind} {rest}");
            rewritten.as_str()
        }
        None => t,
    };
    match classify_type_text(t) {
        ParsedType::Object { kind, object_ref } => resolve(from, kind, &object_ref, graph, index),
        _ => None,
    }
}

fn resolve(
    from: &ObjectNodeId,
    kind: ObjectKind,
    r: &ObjectRef,
    graph: &ProgramGraph,
    index: &ResolveIndex,
) -> Option<RunTarget> {
    match index.resolve_object_ref(graph, from.clone(), kind, r) {
        ObjectRefResolution::Unique(id) => Some(RunTarget::Object(id)),
        ObjectRefResolution::Ambiguous => Some(RunTarget::AnyOf(kind)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_names_split_and_fold() {
        assert_eq!(
            handler_names("ConfirmYes, \"Modal Handler\""),
            vec!["confirmyes".to_string(), "modal handler".to_string()]
        );
        assert_eq!(handler_names(""), Vec::<String>::new());
    }

    #[test]
    fn property_refs_take_numbers_names_and_qualified_names() {
        assert_eq!(property_object_ref("22"), ObjectRef::Id(22));
        assert!(matches!(
            property_object_ref("Page::\"Customer List\""),
            ObjectRef::Name { ref normalized_lc, .. } if normalized_lc == "customer list"
        ));
    }
}
