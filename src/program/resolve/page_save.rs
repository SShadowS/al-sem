//! ENG-1126: a page that saves its own row from code (`CurrPage.SaveRecord`, `Update()`,
//! `Update(true)`). Measured in the BC 28.4 web client, 2026-12-25: if the row has a change, the
//! call writes it and runs `OnModifyRecord`, the table's `OnModify` and their event subscribers
//! before it returns; `Editable = false` and `ModifyAllowed = false` don't stop it. If nothing
//! changed, nothing runs. `Update(false)` never saves.
//!
//! So a call counts only where the routine itself shows the change ([`PageSave::of`]): it sets a
//! field of the row before the call, or it validates a value the user typed ([`typed_value`]). And
//! only the modify triggers are followed, so everything that happened to the row before has to be
//! known to leave its primary key alone: reading and filtering it, and setting fields that surely are
//! not in the key ([`Row::changed_field`]). After any other step a changed row is undecided
//! ([`Change::join`]), and so is one in a procedure, whose callers are not read.
//! ENG-1133 has what is not seen yet: a change made by the routine's caller, or through a `var`
//! parameter that is the row, an API page, and the insert triggers a save runs for a new row
//! (`DelayedInsert`).

use std::cell::RefCell;

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BlockId, BlockItem, ExprId, ExprKind, Literal, ObjectDecl, ObjectKind, Origin,
    RoutineDecl, RoutineKind, StmtKind,
};

use crate::fxhash::FxHashMap;
use crate::program::body::node_util::strip_quotes;
use crate::program::model::workspace::SYSTEM_FIELDS;
use crate::program::node::ObjectNodeId;
use crate::program::node_extract::{ObjectNode, ObjectRef};
use crate::program::resolve::closed_enum::unparen;
use crate::program::resolve::edge::{Condition, Route, RouteTarget};
use crate::program::resolve::index::ObjectRefResolution;
use crate::program::resolve::reads::{GraphReads, IndexReads, SurfaceReads};
use crate::program::resolve::receiver::{
    ImplicitRec, RecSource, extension_base_object, implicit_rec_of,
};
use crate::snapshot::TrustTier;

/// What a saving call may write and run, "may" because the new value can equal the old one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageSave {
    /// The page's source table, whose row is written; `None` where it is not loaded or `#if` arms
    /// name different ones.
    pub table: Option<ObjectNodeId>,
    /// `OnModifyRecord` of the page and its extensions, then the table's modify triggers.
    pub triggers: Vec<Route>,
    /// The table's modify event publishers.
    pub table_events: Vec<Route>,
    /// Not all the code it runs is loaded.
    pub code_not_loaded: bool,
    /// Whether the row has an unsaved change ([`Change::Unsure`]), or its key changed
    /// ([`Change::Key`]), is not known: it may write the row and run triggers, or nothing. The fields
    /// above are empty, but for a page extension whose base depends on the build (ENG-1186).
    pub undecided: bool,
    /// Undecided because of this procedure or method: it is called before, on a path to the save, and
    /// may change the row.
    pub changed_by: Option<String>,
}

/// The routine a call site is in.
#[derive(Clone, Copy)]
pub(crate) struct Caller<'a> {
    pub file: &'a AlFile,
    pub obj: &'a ObjectDecl,
    pub routine: &'a RoutineDecl,
    pub node: &'a ObjectNode,
    pub graph: &'a dyn GraphReads,
    pub index: &'a dyn IndexReads,
    /// What the calls of the page's file run.
    pub called: &'a FxHashMap<ExprId, Called>,
}

/// What a call may do to the row of the page it is written in, if it gets at it.
#[derive(Default)]
pub(crate) struct Called {
    /// It may run a procedure, not only the platform's method.
    procedure: bool,
    /// Called on the row, it may change it.
    on_row: bool,
    /// Called on a field of the row, it may change that.
    on_field: bool,
    /// It runs a procedure of the object the call is in.
    own: bool,
    /// One of another page, such as the base page of an extension.
    page: bool,
    /// It is the page's own `SaveRecord` or `Update`.
    save: bool,
    /// Called on the page itself, it may show another row.
    turns: bool,
    /// Per argument: it may change a field given, and a record given.
    by_ref: Vec<(bool, bool)>,
}

impl Called {
    /// What is not known may do anything, and so may a `run` of an object with the record it gets:
    /// that was never measured.
    pub(crate) fn of(
        routes: &[Route],
        run: bool,
        caller: &ObjectNodeId,
        args: usize,
        surface: &dyn SurfaceReads,
    ) -> Self {
        let any = run || routes.is_empty();
        let mut c = Self {
            save: binds_a_save(routes),
            by_ref: vec![(any, any); args],
            ..Self::default()
        };
        for r in routes {
            let id = match &r.target {
                RouteTarget::Routine(id) => id,
                RouteTarget::Builtin(b) => {
                    c.platform(&b.0);
                    continue;
                }
                _ => {
                    (c.procedure, c.on_row, c.on_field, c.page) = (true, true, true, true);
                    c.by_ref.fill((true, true));
                    continue;
                }
            };
            c.procedure = true;
            match id.object.kind {
                ObjectKind::Table | ObjectKind::TableExtension => c.on_row = true,
                ObjectKind::Page | ObjectKind::PageExtension if id.object == *caller => {
                    c.own = true;
                }
                ObjectKind::Page | ObjectKind::PageExtension => c.page = true,
                _ => {}
            }
            // `Runner.Run(Rec)` hands the record to a trigger, which declares no parameter.
            let params = surface.get(id).map(|m| &m.params);
            for (i, (field, record)) in c.by_ref.iter_mut().enumerate() {
                let by_ref = params.is_none_or(|p| p.get(i).is_none_or(|p| p.by_ref));
                (*field, *record) = (*field || by_ref, *record || by_ref);
            }
        }
        if run {
            // The object's number and other values: only the record is handed over.
            c.by_ref.iter_mut().for_each(|(field, _)| *field = false);
        }
        c
    }

    /// A method of a record, `Rec.Name` or `Name`, that the platform alone runs.
    pub(crate) fn record_method(callee: &str, args: usize) -> Self {
        let name = callee.rsplit('.').next().unwrap_or(callee);
        let mut c = Self {
            by_ref: vec![(false, false); args],
            ..Self::default()
        };
        c.platform(&format!("Record::{}", name.fold_identifier()));
        c
    }

    fn platform(&mut self, id: &str) {
        use crate::program::resolve::platform_writes::{may_write_arg, may_write_ref_arg};
        let (kind, name) = id.split_once("::").unwrap_or(("", id));
        if kind == "Record" {
            self.on_row |= !leaves_alone(kind, name);
        } else {
            self.on_field |= !leaves_alone(kind, name);
        }
        self.turns |= kind == "PageInstance" && !leaves_alone(kind, name);
        // The compiler says which arguments its own methods fill, not what other code does.
        let known = !matches!(kind, "DotNet" | "ControlAddIn");
        // These only read the record they are given, or set filters on it.
        let reads = matches!(
            name,
            "copy"
                | "copyfilters"
                | "copylinks"
                | "setrecord"
                | "setselectionfilter"
                | "settableview"
                | "transferfields"
        );
        for (i, (field, record)) in (0..).zip(&mut self.by_ref) {
            // The table goes by name, and a record's method fills no value, as `Dictionary.Get` does.
            *field |= !known || kind != "Record" && may_write_arg(name, i);
            *record |= !known || !reads && may_write_ref_arg(name, i);
        }
    }
}

/// Whether the platform method `name` surely leaves alone what it is called on: a record, or a value
/// that may be a field of one, or the row of a page. Only what is listed here does: a save after any
/// other one is undecided.
pub(crate) fn leaves_alone(kind: &str, name: &str) -> bool {
    match kind {
        // Filters, keys, marks, links, permissions, names and counts are no fields; `CalcFields` and
        // the like only load what is stored; `ModifyAll` and `DeleteAll` write the table, not this
        // copy; from `find` on, reads that find it unchanged leave it so. Not `Modify`, `Insert`,
        // `Rename` and `Delete`: the triggers and subscribers they run get the row.
        "Record" => matches!(
            name,
            "addlink"
                | "addloadfields"
                | "arefieldsloaded"
                | "ascending"
                | "calcfields"
                | "calcsums"
                | "clearmarks"
                | "consistent"
                | "copyfilter"
                | "copyfilters"
                | "copylinks"
                | "count"
                | "countapprox"
                | "currentcompany"
                | "currentkey"
                | "deleteall"
                | "deletelink"
                | "deletelinks"
                | "fieldactive"
                | "fieldcaption"
                | "fielderror"
                | "fieldname"
                | "fieldno"
                | "filtergroup"
                | "getascending"
                | "getfilter"
                | "getfilters"
                | "getposition"
                | "getrangemax"
                | "getrangemin"
                | "getview"
                | "hasfilter"
                | "haslinks"
                | "isempty"
                | "istemporary"
                | "locktable"
                | "mark"
                | "markedonly"
                | "modifyall"
                | "readconsistency"
                | "readisolation"
                | "readpermission"
                | "recordid"
                | "recordlevellocking"
                | "relation"
                | "reset"
                | "securityfiltering"
                | "setascending"
                | "setautocalcfields"
                | "setbaseloadfields"
                | "setcurrentkey"
                | "setfilter"
                | "loadfields"
                | "setloadfields"
                | "setpermissionfilter"
                | "setrange"
                | "setrecfilter"
                | "setview"
                | "tablecaption"
                | "tablename"
                | "testfield"
                | "writepermission"
                | "find"
                | "findfirst"
                | "findlast"
                | "findset"
                | "get"
                | "getbysystemid"
                | "next"
        ),
        // These types have no method that changes the value itself.
        "Text" | "SecretText" | "Date" | "DateTime" | "Time" | "Duration" | "Guid" | "Scalar"
        | "Enum" | "RecordId" => true,
        "Blob" => matches!(name, "createinstream" | "hasvalue" | "length"),
        "Media" => matches!(
            name,
            "count" | "exportfile" | "exportstream" | "hasvalue" | "item" | "mediaid"
        ),
        // What the page shows, not how it looks: `SetRecord` and `SetTableView` may move it on.
        "PageInstance" => matches!(
            name,
            "activate"
                | "cancelbackgroundtask"
                | "caption"
                | "editable"
                | "enqueuebackgroundtask"
                | "getbackgroundparameters"
                | "getrecord"
                | "lookupmode"
                | "objectid"
                | "promptmode"
                | "setbackgroundtaskresult"
                | "setselectionfilter"
        ),
        _ => false,
    }
}

/// Whether the record is another one after its method `name`, or may differ from what is stored: it
/// reads a row from the database, maybe another one, or changes or deletes the stored rows.
pub(crate) fn touches_row(name: &str) -> bool {
    matches!(
        name,
        "get"
            | "getbysystemid"
            | "find"
            | "findfirst"
            | "findlast"
            | "findset"
            | "next"
            | "deleteall"
            | "modifyall"
    )
}

/// The routes are a `SaveRecord` or `Update` of a page.
pub(crate) fn binds_a_save(routes: &[Route]) -> bool {
    routes.iter().any(|r| {
        r.fires_by_default()
            && matches!(&r.target, RouteTarget::Builtin(b)
                if matches!(b.0.as_str(), "PageInstance::saverecord" | "PageInstance::update"))
    })
}

impl PageSave {
    /// The save the call `site` performs, a [`binds_a_save`], with the publishers of the page's own
    /// `OnModifyRecordEvent`; `None` for any other call and where no change of the row shows.
    pub(crate) fn of(
        cx: &Caller,
        site: ExprId,
        surface: &dyn SurfaceReads,
    ) -> Option<(Self, Vec<Route>)> {
        if is_api_page(cx.obj) {
            return None;
        }
        let place = implicit_rec_of(cx.routine, cx.obj, cx.node, cx.graph, cx.index)
            .into_iter()
            .find(|p| p.rec.source() == RecSource::Page)?;
        let table = match place.rec {
            ImplicitRec::Table { table, .. } => Some(table),
            ImplicitRec::Unsearchable { .. } => None,
        };
        let row = Row::of(cx, table.as_ref());
        if matches!(row.saves(site), None | Some(Saves::No)) {
            return None;
        }
        let helpers = RefCell::default();
        let mut flow = Flow::new(&row, Some(site), &helpers);
        flow.block(cx.routine.body?, typed_value(&row));
        match flow.hit {
            Change::No | Change::Touched => None,
            Change::Yes => Some(Self::runs(cx, table, surface)),
            Change::Unsure(by) | Change::Key(by) => {
                // ENG-1186: which page it is depends on the build. What may run here has this caller.
                let (runs, mut events) = if cx.node.base_varies() {
                    Self::runs(cx, None, surface)
                } else {
                    Default::default()
                };
                for route in &mut events {
                    route.conditions.push(Condition::AmbiguousDispatch);
                }
                let save = Self {
                    undecided: true,
                    changed_by: by.map(|e| called_name(cx.file, e).to_string()),
                    ..runs
                };
                Some((save, events))
            }
        }
    }

    fn runs(
        cx: &Caller,
        table: Option<ObjectNodeId>,
        surface: &dyn SurfaceReads,
    ) -> (Self, Vec<Route>) {
        use crate::program::resolve::resolver::{
            make_routine_route, page_event_routes, resolve_implicit_trigger, resolve_table_events,
        };
        let mut out = Self {
            table: table.clone(),
            ..Self::default()
        };
        let mut page_events = Vec::new();
        let varies = cx.node.base_varies();
        let (pages, tables): (Vec<&ObjectNode>, Vec<ObjectNodeId>) = if varies {
            let find = |kind, from: &ObjectNode, name: &ObjectRef| match (cx.index)
                .resolve_object_ref(cx.graph, from.id.clone(), kind, name)
            {
                ObjectRefResolution::Unique(id) => Some(id),
                _ => None,
            };
            let pages: Vec<&ObjectNode> = (cx.node.bases())
                .filter_map(|base| {
                    let name = ObjectRef::Name {
                        raw: base.to_string(),
                        normalized_lc: base.fold_identifier(),
                    };
                    cx.graph
                        .object_first(&find(ObjectKind::Page, cx.node, &name)?)
                })
                .collect();
            let tables = (pages.iter())
                .filter_map(|p| find(ObjectKind::Table, p, p.source_table.as_ref()?))
                .collect();
            out.code_not_loaded = true;
            (pages, tables)
        } else {
            let page = match extension_base_object(cx.node, cx.graph, cx.index) {
                None => Some(cx.node),
                Some(base) => base,
            };
            (page.into_iter().collect(), table.into_iter().collect())
        };
        for page in pages {
            let name_lc = page.name.fold_identifier();
            // ENG-1186: one that extends the page in some builds only may run its trigger.
            let extensions = cx.index.extensions_of(ObjectKind::PageExtension, &name_lc);
            for (id, some_builds) in std::iter::once((&page.id, false)).chain(extensions.each()) {
                let Some(o) = cx.graph.object_first(id) else {
                    continue;
                };
                out.code_not_loaded |= o.tier == TrustTier::SymbolOnly || o.parse_incomplete;
                for r in cx.index.routines_in_object(cx.graph, id, "onmodifyrecord") {
                    if cx.graph.routine(r).is_none_or(|r| r.is_trigger) {
                        let mut route = make_routine_route(r, o.tier, surface, cx.graph);
                        if some_builds || varies {
                            route.conditions.push(Condition::SomeBuilds);
                        }
                        // The extension itself is one of each of its pages.
                        if !out.triggers.contains(&route) {
                            out.triggers.push(route);
                        }
                    }
                }
            }
            let events = page_event_routes(page, "onmodifyrecordevent", true, cx.graph);
            page_events.extend(events);
        }
        // An extension whose base page is not loaded has no known table either.
        out.code_not_loaded |= tables.is_empty();
        for (at, id) in tables.iter().enumerate() {
            let Some(t) = cx.graph.object_first(id) else {
                out.code_not_loaded = true;
                continue;
            };
            if tables[..at].contains(id) {
                continue;
            }
            let (_, _, run) = resolve_implicit_trigger("modify", t, cx.graph, cx.index, surface);
            out.triggers.extend(run);
            (out.table_events).extend(resolve_table_events("modify", t, cx.graph));
            out.code_not_loaded |=
                crate::program::resolve::full::table_code_not_loaded(t, cx.graph, cx.index);
        }
        (out, page_events)
    }
}

/// Whether a page call saves: `Update(false)` doesn't, and `Update(Flag)` may not.
enum Saves {
    Yes,
    Maybe,
    No,
}

/// What a saving call runs on an API page was never measured.
fn is_api_page(obj: &ObjectDecl) -> bool {
    obj.properties
        .iter()
        .any(|p| p.name == "pagetype" && p.value.eq_fold_identifier("api"))
}

/// The page's row and its own names as `cx`'s code writes them.
struct Row<'a> {
    cx: &'a Caller<'a>,
    table: Option<&'a ObjectNodeId>,
    /// `Rec` is the row, not a variable of that name.
    named: bool,
}

impl<'a> Row<'a> {
    fn of(cx: &'a Caller<'a>, table: Option<&'a ObjectNodeId>) -> Self {
        use crate::program::body::ir_walk::{implicit_rec_suffix, object_has_own_record_rec};
        let own = object_has_own_record_rec(cx.obj);
        Self {
            cx,
            table,
            named: implicit_rec_suffix(cx.obj, cx.routine, own) == 0,
        }
    }

    /// `e` is `name`, or `this.name`.
    fn is_own(&self, e: ExprId, name: &str) -> bool {
        let ir = &self.cx.file.ir;
        match &ir.expr(unparen(ir, e)).kind {
            ExprKind::Identifier(n) => n.eq_fold_identifier(name),
            ExprKind::Member { object, member, .. } => {
                member.eq_fold_identifier(name)
                    && matches!(&ir.expr(*object).kind,
                        ExprKind::Identifier(t) if t.eq_fold_identifier("this"))
            }
            _ => false,
        }
    }

    fn is_rec(&self, e: ExprId) -> bool {
        self.named && self.is_own(e, "rec")
    }

    /// A variable or a procedure of the page has the name.
    fn declares(&self, name: &str) -> bool {
        let r = self.cx.routine;
        let base = extension_base_object(self.cx.node, self.cx.graph, self.cx.index).flatten();
        r.params
            .iter()
            .map(|p| p.name.as_str())
            .chain(r.locals.iter().map(|v| v.name.as_str()))
            .chain(r.return_name())
            .chain(self.cx.obj.globals.iter().map(|v| v.name.as_str()))
            .chain(self.cx.obj.routines.iter().map(|r| r.name.as_str()))
            .chain(
                base.iter()
                    .flat_map(|b| b.protected_vars.iter().map(|v| &*v.0)),
            )
            .any(|d| d.eq_fold_identifier(name))
    }

    /// `name`, without a receiver where that may mean the row, is a field of it: nothing else that
    /// is assigned or typed into can have a name the page doesn't declare.
    fn is_bare_field(&self, name: &str) -> bool {
        !name.eq_fold_identifier("rec") && !name.eq_fold_identifier("xrec") && !self.declares(name)
    }

    /// The page's table has a field of the name; `None` if the table isn't known.
    fn has_field(&self, name: &str) -> Option<bool> {
        let (cx, name) = (self.cx, name.fold_identifier());
        let own = (cx.index).table_scope_may_have_field(cx.graph, cx.node, self.table?, &name);
        Some(own || (SYSTEM_FIELDS.iter()).any(|(system, ..)| *system == name))
    }

    /// The change a new value of the row's field `name` is: a sure one only of a stored field outside
    /// the key that the table or an extension of it declares.
    fn changed_field(&self, name: &str) -> Change {
        let name = name.fold_identifier();
        let (graph, index) = (self.cx.graph, self.cx.index);
        let Some(table) = self.table.and_then(|t| graph.object(t)) else {
            return Change::Key(None);
        };
        // Not one of some builds (ENG-1186): the change would be sure in those only.
        let extensions =
            index.extensions_of(ObjectKind::TableExtension, &table.name.fold_identifier());
        let mut named = (extensions.each().filter(|(_, some_builds)| !some_builds))
            .filter_map(|(x, _)| graph.object_first(x))
            .chain([table])
            .flat_map(|o| &o.fields)
            .filter(|f| *f.name_lc == *name)
            .peekable();
        if named.peek().is_some() && named.all(|f| !f.key_or_flow) {
            Change::Yes
        } else {
            Change::Key(None)
        }
    }

    /// The change a validated value of the field `name` is, typed or given to `Validate`: the field's
    /// triggers and their subscribers get the row too.
    fn validated_field(&self, name: &str) -> Change {
        let change = self.changed_field(name);
        if change == Change::Yes && !self.validates_plainly(name) {
            Change::Key(None)
        } else {
            change
        }
    }

    /// Validating the field `name` surely does no more to the row than set fields outside the key. The
    /// trigger in the table is read ([`crate::program::field_trigger`]); one in a table extension, a
    /// subscriber to the event of any field, and code that isn't loaded may do anything.
    fn validates_plainly(&self, name: &str) -> bool {
        use crate::program::resolve::{
            full::table_code_not_loaded, resolver::resolve_table_events,
        };
        let (graph, index) = (self.cx.graph, self.cx.index);
        let Some(table) = self.table.and_then(|t| graph.object_first(t)) else {
            return false;
        };
        let name = name.fold_identifier();
        let mut own = (table.fields.iter())
            .filter(|f| *f.name_lc == *name)
            .peekable();
        // One of an extension's own fields has an `OnValidate` there.
        let triggers: &[&str] = match own.peek() {
            Some(_) => &["onbeforevalidate", "onaftervalidate"],
            None => &["onvalidate", "onbeforevalidate", "onaftervalidate"],
        };
        let extended = |x: &ObjectNodeId| {
            graph.object_first(x).is_none_or(|o| o.parse_incomplete)
                || (triggers.iter()).any(|t| index.routines_in_object(graph, x, t).next().is_some())
        };
        let name_lc = table.name.fold_identifier();
        own.all(|f| f.plain_validate)
            && !table_code_not_loaded(table, graph, index)
            && !(index
                .extensions_of(ObjectKind::TableExtension, &name_lc)
                .each())
            .any(|(x, _)| extended(x))
            && resolve_table_events("validate", table, graph).is_empty()
    }

    /// Other code may always get at the row before this trigger of `control`, when the user does what
    /// starts it: the base page's own trigger or another extension's before the one a page extension
    /// adds to a control of the base page; whatever an `OnAfter…` trigger comes after; the `OnBefore…`
    /// trigger of an extension, which one without its source may have, or a subscriber to that event, of
    /// any control of the page.
    fn follows_other_code(&self, control: &Origin) -> bool {
        use crate::program::resolve::resolver::page_event_routes;
        let (graph, index, obj) = (self.cx.graph, self.cx.index, self.cx.obj);
        // Of the extension's own: an action, or a control with a source expression.
        let own = obj.actions.iter().any(|a| a.origin == *control)
            || (obj.declared_calls.iter())
                .any(|c| c.property.is_empty() && control.byte().contains(&c.origin.byte().start));
        let page = match extension_base_object(self.cx.node, graph, index) {
            None => self.cx.node,
            Some(Some(base)) if own => base,
            Some(_) => return true,
        };
        let trigger = self.cx.routine.name.fold_identifier();
        let before = trigger.replacen("on", "onbefore", 1);
        // Symbols name no triggers. An app that can't see this object's has none for a control of it.
        let unread = |x: &ObjectNodeId| {
            (graph.object_first(x))
                .is_none_or(|o| o.tier == TrustTier::SymbolOnly || o.parse_incomplete)
                && graph.closure(x.app).contains(&self.cx.node.id.app)
        };
        let name_lc = page.name.fold_identifier();
        trigger.starts_with("onafter")
            || (index
                .extensions_of(ObjectKind::PageExtension, &name_lc)
                .each())
            .any(|(x, _)| {
                unread(x) || (index.routines_in_object(graph, x, &before).next()).is_some()
            })
            || !page_event_routes(page, &format!("{before}event"), true, graph).is_empty()
    }

    /// `name` is a setting of the record, such as `FilterGroup`, and no field of it.
    fn is_setting(&self, name: &str) -> bool {
        self.has_field(name) != Some(true) && leaves_alone("Record", &name.fold_identifier())
    }

    /// The page's table has a procedure of the name, which a bare call reaches before the platform's.
    fn table_has(&self, name: &str) -> bool {
        self.table.is_some_and(|t| {
            let (graph, index) = (self.cx.graph, self.cx.index);
            let mut own = index.routines_in_object(graph, t, &name.fold_identifier());
            own.next().is_some()
        })
    }

    /// The platform method `e` calls and its arguments: on `on`'s receiver, or without one if `bare`.
    fn method(
        &self,
        e: ExprId,
        on: impl Fn(ExprId) -> bool,
        bare: bool,
    ) -> Option<(String, &[ExprId])> {
        let ir = &self.cx.file.ir;
        let (function, args) = match &ir.expr(e).kind {
            ExprKind::Call { function, args } => (*function, args.as_slice()),
            _ => (e, &[][..]),
        };
        let name = match &ir.expr(function).kind {
            ExprKind::Identifier(name) if bare && !self.declares(name) && !self.table_has(name) => {
                name
            }
            ExprKind::Member { object, member, .. } if on(*object) => member,
            _ => return None,
        };
        Some((name.fold_identifier(), args))
    }

    /// Whether `e`, a `SaveRecord` or `Update` of the page it is written in, saves it; `None` for
    /// any other expression.
    fn saves(&self, e: ExprId) -> Option<Saves> {
        let ir = &self.cx.file.ir;
        let (name, args) = self.method(e, |o| self.is_own(o, "currpage"), true)?;
        let arg = args.first().map(|a| &ir.expr(unparen(ir, *a)).kind);
        match (name.as_str(), arg) {
            ("update", Some(ExprKind::Literal(Literal::Bool(false)))) => Some(Saves::No),
            ("saverecord", _) | ("update", None | Some(ExprKind::Literal(Literal::Bool(true)))) => {
                Some(Saves::Yes)
            }
            ("update", _) => Some(Saves::Maybe),
            _ => None,
        }
    }
}

/// The change the routine starts with: none only in a trigger of a control or an action, and only if no
/// other code always runs before it in the same step of the user ([`Row::follows_other_code`]). What the
/// caller of a procedure did to the row is not known, and in a trigger of the page the row may not be
/// loaded, may be new (`OnNewRecord`, `OnInsertRecord`) or on its way out (`OnDeleteRecord`).
///
/// In the `OnValidate` of a page control bound to a field of the row the user's value is in the row and
/// not saved yet. Measured in the BC 28.4 web client, 2026-12-25, on a card and in
/// a list: a typed value isn't stored when the field's `OnValidate` starts, and the saving call
/// writes it. No other trigger: a click in the same row saved the value before its `OnAssistEdit`
/// started, and the saving call there wrote nothing.
///
/// In the `OnBeforeValidate` or `OnAfterValidate` of a page extension's `modify(X)` the save writes
/// the value too, but only the test runner has shown that, and the source of the base page's control
/// isn't at hand: undecided.
///
/// The control's source expression is what `declared_calls` keeps under its name (`Rec.Total` may be
/// a field as well as a procedure there).
fn typed_value(row: &Row) -> Change {
    let Some((_, control)) = &row.cx.routine.enclosing_member else {
        return Change::Touched;
    };
    let trigger = |name: &str| row.cx.routine.name.eq_fold_identifier(name);
    if trigger("onbeforevalidate") || trigger("onaftervalidate") {
        return Change::Unsure(None);
    }
    let start = if row.follows_other_code(control) {
        Change::Touched
    } else {
        Change::No
    };
    if !trigger("onvalidate") {
        return start;
    }
    let control = control.byte();
    let rec = |name: &str| row.named && name.eq_fold_identifier("rec");
    // `Rec.V` is kept as `V` on `Rec`, and as `Rec`.
    let changes: Option<Vec<Change>> = (row.cx.obj.declared_calls.iter())
        .filter(|c| c.property.is_empty() && control.contains(&c.origin.byte().start))
        .filter(|c| c.receiver.is_some() || !rec(&c.name))
        .map(|c| {
            let field = c.args.is_none()
                && c.receiver
                    .as_deref()
                    .map_or_else(|| row.is_bare_field(&c.name), rec);
            field.then(|| row.validated_field(&c.name))
        })
        .collect();
    start.join(changes.into_iter().flatten().max().unwrap_or(Change::No))
}

/// May the row have an unsaved change, and what else happened to it?
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    /// None, and nothing that isn't known to leave the row alone. Also where no path arrives.
    No,
    /// None shows, but the row may be another one or lack what it had: code read it from the database or
    /// changed the stored rows ([`touches_row`]), or may have moved the page on ([`Called::turns`]) or
    /// called an `Update` that may not save ([`Saves`]), or the routine is none that was measured
    /// ([`typed_value`]).
    Touched,
    /// Something may have changed the row, the call given here ([`Flow::may_change`]) or a write of it
    /// as a whole; or the user typed a value and a page extension's trigger runs ([`typed_value`]).
    Unsure(Option<ExprId>),
    /// Surely, and only in fields outside the primary key.
    Yes,
    /// It is changed, and more may have happened to it, by the call given here if there is one: a field
    /// changed that may be in the key, or one of the states above but `No` met a change. Whether the
    /// save then writes, and runs the modify triggers, the rename triggers or both, was not measured in
    /// the web client.
    Key(Option<ExprId>),
}

impl Change {
    /// Both: one after the other, or on two paths that meet.
    fn join(self, other: Self) -> Self {
        match (self.min(other), self.max(other)) {
            (Self::Touched, Self::Yes) => Self::Key(None),
            (Self::Unsure(by), Self::Yes) => Self::Key(by),
            (Self::Unsure(by), Self::Key(also)) => Self::Key(by.max(also)),
            (_, greater) => greater,
        }
    }
}

/// `e` is the word `false`.
fn is_false(file: &AlFile, e: ExprId) -> bool {
    let kind = &file.ir.expr(unparen(&file.ir, e)).kind;
    matches!(kind, ExprKind::Literal(Literal::Bool(false)))
}

/// The name in the call `e`.
fn called_name(file: &AlFile, e: ExprId) -> &str {
    let function = match &file.ir.expr(e).kind {
        ExprKind::Call { function, .. } => *function,
        _ => e,
    };
    match &file.ir.expr(function).kind {
        ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => strip_quotes(n),
        ExprKind::Member { member, .. } => strip_quotes(member),
        _ => "",
    }
}

/// Walks a routine in order with one question: [`Change`]. Nothing but the page's own save surely
/// ends a change.
///
/// What a save does after a change and one of the other steps is not known from the web client. The BC
/// 28 test runner (2026-12-25), which has shown another order than the client before, says: after `Update(false)` it writes the change; after a `Modify` in code it writes the row
/// again, also with a `Get` between them; after a `Find` or `Get` alone it writes nothing. After
/// `Insert`, `Rename` and `Delete` in code it was never measured. ENG-1133 has the firm answers.
struct Flow<'a> {
    row: &'a Row<'a>,
    /// The save asked about; `None` in a procedure the routine calls ([`Flow::helper_changes`]).
    site: Option<ExprId>,
    /// Those procedures by folded name, and what they do to a row without a change.
    helpers: &'a RefCell<FxHashMap<String, Change>>,
    /// A name without a receiver may be the row's here.
    bare: bool,
    /// Inside a `with Rec`, where a field of the row comes before a variable of its name.
    with_row: bool,
    /// The change the site was reached with.
    hit: Change,
    /// The one a `break` left the loop around with.
    broke: Change,
    /// The one a `continue` went on to its condition with.
    continued: Change,
    /// The one an `exit` left the routine with.
    exited: Change,
}

impl<'a> Flow<'a> {
    fn new(
        row: &'a Row<'a>,
        site: Option<ExprId>,
        helpers: &'a RefCell<FxHashMap<String, Change>>,
    ) -> Self {
        Self {
            row,
            site,
            helpers,
            // Where `NoImplicitWith` switches that off, such a name doesn't compile.
            bare: true,
            with_row: false,
            hit: Change::No,
            broke: Change::No,
            continued: Change::No,
            exited: Change::No,
        }
    }

    fn block(&mut self, b: BlockId, mut changed: Change) -> Change {
        let ir = &self.row.cx.file.ir;
        for item in &ir.block(b).items {
            changed = match item {
                BlockItem::Stmt(s) => self.stmt(&ir.stmt(*s).kind, changed),
                BlockItem::Preproc(g) => {
                    let past = if g.falls_through { changed } else { Change::No };
                    (g.branches.iter()).fold(past, |c, b| c.join(self.block(*b, changed)))
                }
            };
        }
        changed
    }

    /// The change after a loop whose body starts with `changed`, may run again with what it and the
    /// condition `cond` after it left behind, and may be left on the way.
    fn repeated(&mut self, body: BlockId, cond: Option<ExprId>, mut changed: Change) -> Change {
        let outer = std::mem::replace(&mut self.broke, Change::No);
        let outer_continued = std::mem::replace(&mut self.continued, Change::No);
        let after = loop {
            let end = self.block(body, changed).join(self.continued);
            let after = cond.map_or(end, |c| self.expr(c, end));
            let again = changed.join(after);
            if again == changed {
                break after;
            }
            changed = again;
        };
        self.continued = outer_continued;
        after.join(std::mem::replace(&mut self.broke, outer))
    }

    fn stmt(&mut self, kind: &StmtKind, changed: Change) -> Change {
        match kind {
            StmtKind::Assignment { target, value, .. } => {
                let after = self.expr(*value, changed);
                self.assigned(*target, after)
            }
            StmtKind::Call(e) => self.expr(*e, changed),
            StmtKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let c = self.expr(*cond, changed);
                let then = self.block(*then_block, c);
                let other = else_block.map_or(c, |b| self.block(b, c));
                then.join(other)
            }
            StmtKind::Case {
                scrutinee,
                branches,
                else_block,
            } => {
                let mut c = self.expr(*scrutinee, changed);
                let mut after = Change::No;
                for b in branches {
                    c = b.patterns.iter().fold(c, |c, p| self.expr(*p, c));
                    after = after.join(self.block(b.body, c));
                }
                after.join(else_block.map_or(c, |b| self.block(b, c)))
            }
            StmtKind::While { cond, body } => {
                let c = self.expr(*cond, changed);
                self.repeated(*body, Some(*cond), c).join(c)
            }
            StmtKind::Repeat { body, until } => self.repeated(*body, Some(*until), changed),
            StmtKind::For {
                var,
                from,
                to,
                body,
                ..
            } => {
                let c = self.expr(*from, changed);
                let c = self.expr(*to, c);
                let c = self.assigned(*var, c);
                self.repeated(*body, None, c).join(c)
            }
            StmtKind::Foreach {
                var,
                iterable,
                body,
            } => {
                let c = self.expr(*iterable, changed);
                let c = self.assigned(*var, c);
                self.repeated(*body, None, c).join(c)
            }
            StmtKind::With { receiver, body } => {
                let c = self.expr(*receiver, changed);
                let on_row = self.row.is_rec(*receiver);
                let bare = std::mem::replace(&mut self.bare, on_row);
                let with_row = std::mem::replace(&mut self.with_row, on_row);
                let after = self.block(*body, c);
                (self.bare, self.with_row) = (bare, with_row);
                after
            }
            StmtKind::Try { body, catch_block } => {
                let c = self.block(*body, changed);
                catch_block.map_or(c, |b| self.block(b, changed.join(c)).join(c))
            }
            StmtKind::AssertError(b) | StmtKind::Block(b) => self.block(*b, changed),
            // Nothing after it runs on this path.
            StmtKind::Exit(e) => {
                let left = e.map_or(changed, |e| self.expr(e, changed));
                self.exited = self.exited.join(left);
                Change::No
            }
            StmtKind::Break => {
                self.broke = self.broke.join(changed);
                Change::No
            }
            StmtKind::Continue => {
                self.continued = self.continued.join(changed);
                Change::No
            }
            // Code that could not be read.
            StmtKind::Unknown => changed.join(Change::Unsure(None)),
        }
    }

    /// The change after `target` got a value: a field of the row, or the row as a whole.
    fn assigned(&mut self, target: ExprId, changed: Change) -> Change {
        let parts = self.row.cx.file.ir.expr(target).kind.children();
        let after = parts
            .into_iter()
            .fold(changed, |c, part| self.expr(part, c));
        if self.is_field(target) || self.row.is_rec(target) {
            after.join(self.changed(target, Row::changed_field))
        } else if self.may_be_row(target) {
            after.join(Change::Unsure(None))
        } else {
            after
        }
    }

    /// The change a new value of `e` is, the row or a field of it, by what `field` says of a field.
    fn changed(&self, e: ExprId, field: fn(&Row<'a>, &str) -> Change) -> Change {
        let ir = &self.row.cx.file.ir;
        match &ir.expr(unparen(ir, e)).kind {
            _ if self.row.is_rec(e) => Change::Key(None),
            ExprKind::Member { member: n, .. }
            | ExprKind::Identifier(n)
            | ExprKind::QuotedIdentifier(n) => field(self.row, strip_quotes(n)),
            ExprKind::Index { base, .. } => self.changed(*base, field),
            _ => Change::Key(None),
        }
    }

    /// `e` may be the row or a field of it, no call. A name alone may be one inside a `with` too: there
    /// it is the other record's only if that has it, which isn't looked up.
    fn may_be_row(&self, e: ExprId) -> bool {
        let ir = &self.row.cx.file.ir;
        if self.row.cx.called.contains_key(&unparen(ir, e)) {
            return false;
        }
        let field = |name: &str| {
            (self.with_row || self.row.is_bare_field(name))
                && self.row.has_field(name) != Some(false)
                && !self.row.is_setting(name)
        };
        self.row.is_rec(e)
            || match &ir.expr(unparen(ir, e)).kind {
                // Not the result of a procedure called without parentheses.
                ExprKind::Member { member, .. } => {
                    self.is_field(e) && self.row.has_field(strip_quotes(member)) != Some(false)
                }
                ExprKind::Identifier(n) => field(n),
                ExprKind::QuotedIdentifier(n) => field(strip_quotes(n)),
                ExprKind::Index { base, .. } => self.may_be_row(*base),
                _ => false,
            }
    }

    /// `target` is a field of the row.
    fn is_field(&self, target: ExprId) -> bool {
        let ir = &self.row.cx.file.ir;
        let bare = |name: &str| {
            self.bare
                && (self.row.is_bare_field(name)
                    || self.with_row && self.row.has_field(name) == Some(true))
                && !self.row.is_setting(name)
        };
        match &ir.expr(unparen(ir, target)).kind {
            ExprKind::Member { object, member, .. } => {
                self.row.is_rec(*object) && !self.row.is_setting(strip_quotes(member))
            }
            ExprKind::Identifier(n) => bare(n),
            ExprKind::QuotedIdentifier(n) => bare(strip_quotes(n)),
            // One character of a text field.
            ExprKind::Index { base, .. } => self.is_field(*base),
            _ => false,
        }
    }

    /// The call `e` gets at the row, or at a field of it, and isn't known to leave the fields alone:
    /// it is called on one, gets one as an argument it may change, or runs a procedure of the page.
    /// Only the page's own procedures are read ([`Self::helper_changes`]): of the others the
    /// declaration alone is at hand.
    fn may_change(&self, e: ExprId) -> bool {
        let ir = &self.row.cx.file.ir;
        let (function, args) = match &ir.expr(e).kind {
            ExprKind::Call { function, args } => (*function, args.as_slice()),
            _ => (e, &[][..]),
        };
        let Some(called) = self.row.cx.called.get(&e) else {
            // Not taken for a call when the file was resolved, or a call without parentheses that was
            // dropped there: harmless if it is surely a field.
            return args.iter().any(|a| self.may_be_row(*a))
                || match &ir.expr(function).kind {
                    ExprKind::Member { object, member, .. } if self.row.is_rec(*object) => {
                        let name = strip_quotes(member);
                        self.row.has_field(name) != Some(true)
                            && !leaves_alone("Record", &name.fold_identifier())
                    }
                    ExprKind::Identifier(n) => {
                        self.helper_changes(n)
                            || self.bare && !self.row.declares(n) && self.row.table_has(n)
                    }
                    _ => false,
                };
        };
        // The page itself, whose procedures the code can then call.
        let this = |a: ExprId| {
            matches!(&ir.expr(unparen(ir, a)).kind,
                ExprKind::Identifier(n) if n.eq_fold_identifier("this"))
        };
        let given = args.iter().enumerate().any(|(i, a)| {
            let (field, record) = called.by_ref.get(i).copied().unwrap_or((true, true));
            let filled = if self.row.is_rec(*a) {
                record
            } else {
                field && self.may_be_row(*a)
            };
            filled || called.procedure && this(*a)
        });
        let (on_row, on_field, on_page) = match &ir.expr(function).kind {
            // Inside a `with` a platform method is the other record's.
            ExprKind::Identifier(_) | ExprKind::QuotedIdentifier(_) => {
                (self.bare || called.procedure, false, true)
            }
            ExprKind::Member { object, member, .. } => (
                self.row.is_rec(*object),
                self.may_be_row(*object),
                self.row.is_own(function, member) || self.row.is_own(*object, "currpage"),
            ),
            _ => (true, true, true),
        };
        given
            || called.on_row && on_row
            || called.on_field && on_field && !on_row
            || on_page && called.page
            || on_page && called.own && self.helper_changes(called_name(self.row.cx.file, e))
    }

    /// `routine`, an event of the page, hands the page itself to its subscribers, and they can call a
    /// procedure of it that changes the row. Where the page has an extension, not all of them are at
    /// hand.
    fn sender_changes(&self, routine: &RoutineDecl) -> bool {
        let obj = self.row.cx.obj;
        let sends = routine.attributes_parsed.iter().any(|a| {
            ["IntegrationEvent", "BusinessEvent", "InternalEvent"]
                .iter()
                .any(|n| a.name.eq_fold_identifier(n))
                && (a.args.first()).is_some_and(|a| !is_false(self.row.cx.file, *a))
        });
        let public = |r: &&RoutineDecl| {
            r.kind == RoutineKind::Procedure
                && r.access_modifier.as_deref() != Some("local")
                && !r.name.eq_fold_identifier(&routine.name)
        };
        let extended = || {
            let (index, name_lc) = (self.row.cx.index, obj.name.fold_identifier());
            let extensions = index.extensions_of(ObjectKind::PageExtension, &name_lc);
            extensions.each().next().is_some()
        };
        sends
            && (obj.kind == ObjectKind::PageExtension
                || extended()
                || (obj.routines.iter().filter(public)).any(|r| self.helper_changes(&r.name)))
    }

    /// A procedure `name` of the page may leave the row changed.
    fn helper_changes(&self, name: &str) -> bool {
        self.helper(name) > Change::Touched
    }

    /// What a procedure `name` of the page does to a row without a change; `No` if there is none.
    fn helper(&self, name: &str) -> Change {
        let key = name.fold_identifier();
        if let Some(known) = self.helpers.borrow().get(&key) {
            return *known;
        }
        // One that calls itself may do anything, and so may one read meanwhile that calls it.
        let any = Change::Unsure(None);
        self.helpers.borrow_mut().insert(key.clone(), any);
        let own = self.row.cx.obj.routines.iter();
        let done = own
            .filter(|r| r.name.eq_fold_identifier(name))
            .map(|routine| {
                let cx = Caller {
                    routine,
                    ..*self.row.cx
                };
                let row = Row::of(&cx, self.row.table);
                let mut flow = Flow::new(&row, None, self.helpers);
                if self.sender_changes(routine) {
                    return any;
                }
                routine.body.map_or(Change::No, |b| {
                    let end = flow.block(b, Change::No);
                    end.join(flow.exited)
                })
            })
            .fold(Change::No, Change::join);
        self.helpers.borrow_mut().insert(key, done);
        done
    }

    /// What the page's procedure the call `e` runs does to the row; `No` if it runs none.
    fn called_helper(&self, e: ExprId) -> Change {
        let own = match self.row.cx.called.get(&e) {
            Some(called) => called.own,
            None => matches!(self.row.cx.file.ir.expr(e).kind, ExprKind::Identifier(_)),
        };
        if own {
            self.helper(called_name(self.row.cx.file, e))
        } else {
            Change::No
        }
    }

    /// The change after the call `e` itself: one that sets a field of the row, or all of them, or
    /// writes the row to the database or reads it, or may do any of that. A procedure of the page that
    /// surely does no more than set fields outside the key counts as doing that itself, one level deep.
    fn call(&self, e: ExprId, changed: Change) -> Change {
        // The table may have a procedure of the platform method's name.
        let platform = (self.row.cx.called.get(&e)).is_none_or(|c| !c.procedure);
        let on_row = self.row.method(e, |o| self.row.is_rec(o), self.bare);
        let by_system = self.row.method(e, |o| self.row.is_own(o, "system"), true);
        let set = by_system
            .filter(|(name, _)| matches!(name.as_str(), "clear" | "evaluate"))
            .and_then(|(_, args)| args.first())
            .filter(|a| self.is_field(**a) || self.row.is_rec(**a));
        // A field may be named as a method is, such as `Init`: then this reads it.
        let reads_field = !matches!(self.row.cx.file.ir.expr(e).kind, ExprKind::Call { .. })
            && !self.row.cx.called.contains_key(&e)
            && (on_row.as_ref()).is_some_and(|(name, _)| self.row.has_field(name) == Some(true));
        if reads_field {
            return changed;
        }
        let own_page = |o| self.row.is_own(o, "currpage");
        if self.row.cx.called.get(&e).is_some_and(|c| c.turns)
            && self.row.method(e, own_page, true).is_some()
        {
            return changed.join(Change::Touched);
        }
        if let Some(target) = set {
            return changed.join(self.changed(*target, Row::changed_field));
        }
        let args = on_row.as_ref().map_or(&[][..], |(_, args)| args);
        match on_row.as_ref().map(|(m, _)| m.as_str()) {
            Some("validate") if platform => {
                let field = args.first();
                changed.join(field.map_or(Change::Key(None), |a| {
                    self.changed(*a, Row::validated_field)
                }))
            }
            // Its second argument says whether it takes the key over; without one it does.
            Some("transferfields") if platform => changed.join(match args.get(1) {
                Some(a) if is_false(self.row.cx.file, *a) => Change::Yes,
                _ => Change::Key(None),
            }),
            // It leaves the key alone.
            Some("init") if platform => changed.join(Change::Yes),
            Some(name) if platform && touches_row(name) => changed.join(Change::Touched),
            // No test can make this arm fail: without it the general case below answers the same.
            Some("modify" | "insert" | "rename" | "delete") if platform => {
                changed.join(Change::Unsure(Some(e)))
            }
            _ => changed.join(match self.called_helper(e) {
                // Nothing else that may be called, and nothing handed over.
                Change::Yes
                    if self.site.is_some()
                        && (self.row.cx.called.get(&e))
                            .is_some_and(|c| !c.page && !c.on_row && c.by_ref.is_empty()) =>
                {
                    Change::Yes
                }
                helper if helper <= Change::Touched && !self.may_change(e) => helper,
                _ => Change::Unsure(Some(e)),
            }),
        }
    }

    /// The change after `e` ran.
    fn expr(&mut self, e: ExprId, mut changed: Change) -> Change {
        let ir = &self.row.cx.file.ir;
        let kind = &ir.expr(e).kind;
        // A call's own name is no second call: only what it is called on, and its arguments.
        let parts = match kind {
            ExprKind::Call { function, args } => {
                let mut parts = ir.expr(*function).kind.children();
                parts.extend(args);
                parts
            }
            _ => kind.children(),
        };
        // The row in a place that isn't read, such as `(Flag ? Rec : Other)`.
        let read = matches!(
            kind,
            ExprKind::Call { .. } | ExprKind::Member { .. } | ExprKind::Parenthesized(_)
        );
        if !read && parts.iter().any(|p| self.row.is_rec(*p)) {
            changed = changed.join(Change::Unsure(None));
        }
        for part in parts {
            changed = self.expr(part, changed);
        }
        let site = self.site == Some(e);
        if site {
            self.hit = self.hit.join(changed);
        }
        // By what the call runs: a field, or a procedure of another object, may have the name too.
        let page_call = (self.row.cx.called.get(&e))
            .filter(|c| c.save)
            .and_then(|_| self.row.saves(e));
        match page_call {
            // It ends the change, not what else happened to the row; the caller of a procedure sees that
            // its call did more than nothing.
            Some(Saves::Yes) => match changed {
                Change::No | Change::Yes if self.site.is_some() => Change::No,
                _ => Change::Touched,
            },
            Some(Saves::Maybe | Saves::No) => changed.join(Change::Touched),
            // Code that could not be read.
            None if matches!(kind, ExprKind::Unknown) => changed.join(Change::Unsure(None)),
            None => self.call(e, changed),
        }
    }
}
