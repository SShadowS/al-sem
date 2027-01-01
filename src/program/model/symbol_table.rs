//! Workspace symbol table — the object/table half of al-sem's
//! `src/resolve/symbol-table.ts` (`buildSymbolTable`). Its routine and interface
//! indexes served only the legacy L3 call resolver and were deleted with it in
//! engine-switch S9.6; record typing (`record_types`) is the one consumer left.
//!
//! A read-only lookup index over the assembled workspace model. All name
//! lookups are case-insensitive (AL identifiers are case-insensitive).
//!
//! COLLISION RESOLUTION IS ORDER-DEPENDENT (critical): every name/number index
//! uses `HashMap::insert` (LAST-wins), iterating in the assembled order — so the
//! LAST object/table with a colliding key wins, matching al-sem's `Map.set`.
//! Build this over a workspace assembled in the deterministic ingestion order
//! (POSIX-path-sorted files → per-file document order) or collisions resolve
//! differently.

use super::workspace::{ModelObject, ModelTable};
use al_syntax::IdentifierFoldExt;
use std::collections::HashMap;

/// A read-only lookup index over a workspace model's objects and tables.
///
/// BORROWS the assembled workspace slices — it never owns a copy (deep-cloning
/// them cost ~1.7 GB per table on an 8020-file corpus). So the workspace must
/// outlive the table; `workspace::resolve` mutates only `routines` while one is
/// alive, which the disjoint borrow allows.
pub struct SymbolTable<'a> {
    /// `${objectType_lc}/${objectNumber}` → object index.
    by_type_number: HashMap<String, usize>,
    /// `${objectType_lc}/${name_lc}` → object index.
    by_type_name: HashMap<String, usize>,
    /// ENG-194: `${objectType_lc}/${name_lc}` → every object of the key, in
    /// order ([`Self::object_by_type_name_from`]).
    objects_named: HashMap<String, Vec<usize>>,
    objects: &'a [ModelObject],

    /// `${name_lc}` → table index.
    tables_by_name: HashMap<String, usize>,
    /// ENG-194: `${name_lc}` → every REAL table of the name, in order
    /// ([`Self::table_by_name_from`]; ENG-1318: a stub's id may be another table's).
    tables_named: HashMap<String, Vec<usize>>,
    /// ENG-194: table number → every REAL table of the number, in order
    /// ([`Self::table_by_number_from`]; a stub's number is its extension's).
    tables_numbered: HashMap<i64, Vec<usize>>,
    /// `${tableId}` → table index.
    tables_by_id: HashMap<String, usize>,
    tables: &'a [ModelTable],
    /// ENG-194: the program's view of who sees which table
    /// ([`Self::table_by_name_from`]); `None`: unscoped.
    scope: Option<&'a TableScope>,
}

impl<'a> SymbolTable<'a> {
    /// [`Self::build`] whose name lookups from an app follow `scope` (ENG-194).
    pub fn build_scoped(
        objects: &'a [ModelObject],
        tables: &'a [ModelTable],
        scope: &'a TableScope,
    ) -> SymbolTable<'a> {
        SymbolTable {
            scope: Some(scope),
            ..SymbolTable::build(objects, tables)
        }
    }

    /// Build the symbol table over an assembled workspace's objects and tables.
    /// The slices MUST be in the deterministic ingestion order (collision
    /// resolution depends on it).
    pub fn build(objects: &'a [ModelObject], tables: &'a [ModelTable]) -> SymbolTable<'a> {
        // --- object indexes (LAST-wins) -------------------------------------
        let mut by_type_number = HashMap::new();
        let mut by_type_name = HashMap::new();
        let mut objects_named: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, o) in objects.iter().enumerate() {
            // An object without a number (`object_number` 0) is not indexed by
            // number: every such object of a kind would share `type/0` (#83).
            if o.object_number != 0 {
                by_type_number.insert(
                    format!("{}/{}", o.object_type.fold_identifier(), o.object_number),
                    i,
                );
            }
            let name_key = format!(
                "{}/{}",
                o.object_type.fold_identifier(),
                o.name.fold_identifier()
            );
            objects_named.entry(name_key.clone()).or_default().push(i);
            by_type_name.insert(name_key, i);
        }

        // --- table indexes (LAST-wins, REAL over stub) ----------------------
        // G-5: a `tableextension` stub's id reuses the EXTENSION's own object
        // number (`${appGuid}/table/${extNumber}`), which collides with a real
        // table sharing that number. A real table always wins the collision
        // (by id AND by name); within the same kind LAST-wins is preserved.
        // `tables_named` and `tables_numbered` leave the stubs out.
        let mut tables_by_name: HashMap<String, usize> = HashMap::new();
        let mut tables_named: HashMap<String, Vec<usize>> = HashMap::new();
        let mut tables_numbered: HashMap<i64, Vec<usize>> = HashMap::new();
        let mut tables_by_id: HashMap<String, usize> = HashMap::new();
        for (i, t) in tables.iter().enumerate() {
            let name_key = t.name.fold_identifier();
            if !t.is_extension_stub {
                tables_named.entry(name_key.clone()).or_default().push(i);
                tables_numbered.entry(t.table_number).or_default().push(i);
            }
            let keep_prev_name = tables_by_name
                .get(&name_key)
                .is_some_and(|&p| !tables[p].is_extension_stub && t.is_extension_stub);
            if !keep_prev_name {
                tables_by_name.insert(name_key, i);
            }
            let keep_prev_id = tables_by_id
                .get(&t.id)
                .is_some_and(|&p| !tables[p].is_extension_stub && t.is_extension_stub);
            if !keep_prev_id {
                tables_by_id.insert(t.id.clone(), i);
            }
        }

        SymbolTable {
            by_type_number,
            by_type_name,
            objects_named,
            objects,
            tables_by_name,
            tables_named,
            tables_numbered,
            tables_by_id,
            tables,
            scope: None,
        }
    }

    /// ENG-194: the table `name` names in code of app `from` (an app guid), as
    /// the program's resolver binds it (`ProgramGraph::resolve_object`): only
    /// tables of `from`'s dependency closure count (`from` itself included and
    /// not preferred), a tableextension stub is no table, and a table
    /// declared `ObsoleteState = Moved`/`Removed` counts only when no live one
    /// remains. Exactly one table left binds; more than one is a collision this
    /// DECLINES (`None`: the table is not known) rather than taking the last
    /// (Fable on ENG-158: two apps' tables of one name gave every record
    /// variable the last one's id). Unscoped (a table built with no program),
    /// every table counts; scoped, an app the program does not hold sees only
    /// its own tables (fail closed, as the resolver: an app outside the closure
    /// never matches; sol r1 on ENG-194).
    pub fn table_by_name_from(&self, from: &str, name: &str) -> Option<&ModelTable> {
        let all = self.tables_named.get(&name.fold_identifier())?;
        // Fable r1 S5: one table of the name (nearly every lookup) needs no
        // filter but visibility, and no allocation.
        if let [i] = all.as_slice() {
            let t = &self.tables[*i];
            return self.sees(from, &t.app_guid).then_some(t);
        }
        let found = all
            .iter()
            .map(|&i| &self.tables[i])
            .filter(|t| self.sees(from, &t.app_guid))
            .collect();
        self.one_live_table(found, None)
    }

    /// ENG-1302: `found`, the table a reference's last name gives in code of app `from`, if it surely
    /// is the one in the namespace written before that name (`None`: none). Unscoped, no namespace is
    /// known.
    pub fn in_written_namespace<'t>(
        &self,
        from: &str,
        found: Option<&'t ModelTable>,
        written: Option<&str>,
    ) -> Option<&'t ModelTable> {
        found.filter(|t| {
            written.is_none_or(|w| (self.scope).is_some_and(|s| s.surely_in_namespace(from, t, w)))
        })
    }

    /// ENG-218: whether app `from` sees any table named `name`, so a
    /// [`Self::table_by_name_from`] that declined can say why (it saw two)
    /// apart from one that found none.
    pub fn sees_table_named(&self, from: &str, name: &str) -> bool {
        self.tables_named
            .get(&name.fold_identifier())
            .is_some_and(|all| {
                all.iter()
                    .any(|&i| self.sees(from, &self.tables[i].app_guid))
            })
    }

    /// ENG-194 (sol r1): the table NUMBER `n` names in code of app `from`
    /// (dependency symbols give a page's `SourceTable` as a number), as the
    /// resolver binds a number (`ProgramGraph::resolve_object_by_number`):
    /// visible tables of that number (a tableextension stub is no table of it:
    /// its id reuses the extension's own number), a moved/removed one only
    /// when no live one remains, `from`'s own table first, else exactly one.
    pub fn table_by_number_from(&self, from: &str, n: i64) -> Option<&ModelTable> {
        let found = self
            .tables_numbered
            .get(&n)?
            .iter()
            .map(|&i| &self.tables[i])
            .filter(|t| self.sees(from, &t.app_guid))
            .collect();
        self.one_live_table(found, Some(from))
    }

    /// ENG-194: every row of an object of `object_type` named `name` app
    /// `from` may mean, as the resolver's `visible_objects`: visible ones only
    /// (sol r1), a moved/removed one only when no live one remains (sol r2),
    /// each `#if` alternative a row of its own.
    pub fn objects_by_type_name_from(
        &self,
        from: &str,
        object_type: &str,
        name: &str,
    ) -> Vec<&ModelObject> {
        let key = format!(
            "{}/{}",
            object_type.fold_identifier(),
            name.fold_identifier()
        );
        let mut found: Vec<&ModelObject> = self
            .objects_named
            .get(&key)
            .into_iter()
            .flatten()
            .map(|&i| &self.objects[i])
            .filter(|o| self.sees(from, &o.app_guid))
            .collect();
        if let Some(s) = self.scope {
            s.retain_live(&mut found, |o| o.id.as_str());
        }
        found
    }

    /// ENG-194: a page extension's base page as its `Rec`'s table reads it:
    /// [`Self::objects_by_type_name_from`]'s rows, those of one id that agree
    /// on `SourceTable` counting as one (an `#if`-split page whose
    /// alternatives name one table has that table in every build); more than
    /// one left (two pages, or alternatives naming different tables) declines
    /// (sol r3, Fable r4). Its `SourceTableTemporary` is
    /// [`Self::base_page_temporary`]'s, not this row's.
    pub fn object_by_type_name_from(
        &self,
        from: &str,
        object_type: &str,
        name: &str,
    ) -> Option<&ModelObject> {
        Self::one_object(self.objects_by_type_name_from(from, object_type, name))
    }

    /// The one object among `found`, as [`Self::object_by_type_name_from`] says.
    fn one_object(mut found: Vec<&ModelObject>) -> Option<&ModelObject> {
        let mut seen = std::collections::HashSet::new();
        found.retain(|o| {
            seen.insert((
                o.id.as_str(),
                o.source_table_name.as_deref().map(|s| s.fold_identifier()),
            ))
        });
        match found.as_slice() {
            [o] => Some(o),
            _ => None,
        }
    }

    /// The name of the base of the extension `ext`, if that says one object (ENG-1201).
    pub(super) fn base_name<'o>(&self, ext: &'o ModelObject) -> Option<&'o str> {
        let shared = self.scope.is_some_and(|s| s.rivals(&ext.id).is_some());
        ext.extends_target_name.as_deref().filter(|_| !shared)
    }

    /// The rows of the page that the page extension `ext` extends: each its app sees by the name.
    fn base_pages(&self, ext: &ModelObject) -> Vec<&ModelObject> {
        self.base_name(ext).map_or_else(Vec::new, |name| {
            self.objects_by_type_name_from(&ext.app_guid, "Page", name)
        })
    }

    /// The page that the page extension `ext` extends ([`Self::object_by_type_name_from`]).
    pub fn base_page_of(&self, ext: &ModelObject) -> Option<&ModelObject> {
        Self::one_object(self.base_pages(ext))
    }

    /// The table that the table extension `ext` extends, as its app sees the name or number.
    pub fn base_table_of(&self, ext: &ModelObject) -> Option<&ModelTable> {
        let target = self.base_name(ext)?;
        match target.trim().parse::<i64>() {
            Ok(n) => self.table_by_number_from(&ext.app_guid, n),
            Err(_) => self.table_by_name_from(&ext.app_guid, target),
        }
    }

    /// ENG-194: the base page's `SourceTableTemporary` for the page extension
    /// `ext`: known only when one page id is meant and every `#if`
    /// alternative of it agrees (absent and `false` both mean not temporary:
    /// sol r4); else `None` (not known, so never forced temporary).
    pub fn base_page_temporary(&self, ext: &ModelObject) -> Option<bool> {
        let found = self.base_pages(ext);
        let first = found.first()?;
        let temp = |o: &&ModelObject| o.source_table_temporary.unwrap_or(false);
        found
            .iter()
            .all(|o| o.id == first.id && temp(o) == temp(first))
            .then(|| temp(first))
    }

    /// Whether code of app `from` sees what app `owner` declares: unscoped,
    /// always; scoped, when `owner` is in `from`'s closure, or is `from` itself
    /// for an app the program does not hold.
    fn sees(&self, from: &str, owner: &str) -> bool {
        match self.scope {
            None => true,
            Some(s) => match s.visible.get(from) {
                Some(v) => v.contains(owner),
                None => from == owner,
            },
        }
    }

    /// The resolver's pick among `found` (visible tables of one name or
    /// number; never a tableextension stub): a live one over a
    /// moved/removed one, then (`own`: a number) `from`'s own, else exactly
    /// one table id; more decline.
    fn one_live_table<'t>(
        &self,
        mut found: Vec<&'t ModelTable>,
        own: Option<&str>,
    ) -> Option<&'t ModelTable> {
        if let Some(s) = self.scope {
            s.retain_live(&mut found, |t| t.id.as_str());
        }
        // One table can have several rows (an `#if`-split declaration), not
        // always adjacent: the first row of each id stands for it.
        let mut seen = std::collections::HashSet::new();
        found.retain(|t| seen.insert(t.id.as_str()));
        if let Some(from) = own
            && let Some(t) = found.iter().find(|t| t.app_guid == from)
        {
            return Some(t);
        }
        match found.as_slice() {
            [t] => Some(t),
            _ => None,
        }
    }

    pub fn object_by_type_number(
        &self,
        object_type: &str,
        object_number: i64,
    ) -> Option<&ModelObject> {
        let key = format!("{}/{}", object_type.fold_identifier(), object_number);
        self.by_type_number.get(&key).map(|&i| &self.objects[i])
    }

    pub fn object_by_type_name(&self, object_type: &str, name: &str) -> Option<&ModelObject> {
        let key = format!(
            "{}/{}",
            object_type.fold_identifier(),
            name.fold_identifier()
        );
        self.by_type_name.get(&key).map(|&i| &self.objects[i])
    }

    pub fn table_by_name(&self, name: &str) -> Option<&ModelTable> {
        self.tables_by_name
            .get(&name.fold_identifier())
            .map(|&i| &self.tables[i])
    }

    pub fn table_by_id(&self, id: &str) -> Option<&ModelTable> {
        self.tables_by_id.get(id).map(|&i| &self.tables[i])
    }
}

/// The apps known to set `PropagateDependencies="True"` in their manifest
/// (read from BC 28.1's packages): Microsoft's Application and Base
/// Application. An app that declares one of them sees its dependencies too.
/// shortcut: a fixed list, not the manifest flag (the loader does not keep
/// it yet); upgrade with card `ENG-163-followup-visibility-declared-dependencies`.
const PROPAGATING_APPS: [&str; 2] = [
    "c1335042-3002-4257-bf8a-75c898ccb1b8",
    "437dbf0e-84ff-417a-965d-ed2bb9650972",
];

/// ENG-194: what a table name may bind to, from the program graph: each app's
/// dependency closure (its own guid included) and the model ids of the tables
/// declared `ObsoleteState = Moved`/`Removed` ([`SymbolTable::table_by_name_from`]).
/// No `Default`: an empty scope sees each app's own tables only (`sees` is
/// fail-closed), never "every table" (ENG-218, Fable r1).
#[derive(Debug, Clone)]
pub struct TableScope {
    /// app guid → the app guids it can see (itself included).
    visible: HashMap<String, std::collections::HashSet<String>>,
    /// Model ids of the moved or removed objects: each one's model object id,
    /// and a table's model table id (`{guid}/table/{n}`) too.
    gone: std::collections::HashSet<String>,
    /// app guid → itself and its declared dependencies (implicit
    /// Microsoft-tier ones included), not transitively: ENG-163 (Fable r13,
    /// alc AL0185) — an app outside these is seen only through propagation,
    /// which the engine does not read.
    direct: HashMap<String, std::collections::HashSet<String>>,
    /// ENG-163 (Fable r16): model ids (each object's, and a table's table id)
    /// of the objects declared `Access = Internal`, in source or in the
    /// symbols: only their app and its `internalsVisibleTo` friends name them.
    internal: std::collections::HashSet<String>,
    /// app guid → the app guids it lists in `internalsVisibleTo`.
    friends: HashMap<String, std::collections::HashSet<String>>,
    /// ENG-1201: an extension whose base's name doesn't say one object (its model id) → the objects
    /// it may extend (`ObjectNode::rivals`): a table's model table id, else the model id.
    rivals: HashMap<String, std::collections::HashSet<String>>,
    /// ENG-1201: such a table extension → the folded names of the procedures that those tables and all
    /// their extensions declare. From the program's graph: a cross-app model lacks the routines that
    /// nothing in the workspace reaches.
    rival_procedures: HashMap<String, std::collections::HashSet<String>>,
    /// ENG-1302: a table's model table id → the folded namespaces of the objects with that id
    /// ([`NAMESPACE_NOT_KNOWN`] where one isn't known).
    namespaces: HashMap<String, std::collections::HashSet<String>>,
    /// ENG-1302: an app's guid, where an app of its closure isn't loaded → the tables (model table
    /// ids) and pages (model ids) that a namespace and name in its code surely mean (`reads::surely_names`).
    surely_named: HashMap<String, std::collections::HashSet<String>>,
    /// ENG-1315: the tables (model table ids) that not every build has under one name and namespace.
    varying: std::collections::HashSet<String>,
    /// ENG-1315: the tables (model table ids) that some build marks `Moved` or `Removed`, or may.
    maybe_gone: std::collections::HashSet<String>,
}

/// Stands for a namespace that isn't known; no AL namespace is written so.
const NAMESPACE_NOT_KNOWN: &str = "?";

impl TableScope {
    /// The scope of the program `graph` describes.
    #[must_use]
    pub fn of(graph: &crate::program::graph::ProgramGraph) -> TableScope {
        use crate::program::node::AppRef;
        let mut visible: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
        let mut direct: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
        let mut surely_named: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
        let mut i = 0u32;
        while let Some(app) = graph.apps.try_resolve(AppRef(i)) {
            // `closure` holds the app itself. Two units of one guid (only an
            // empty guid repeats) see the union of their closures.
            let closure = graph.topology.closure(AppRef(i));
            let guid = |a: &AppRef| graph.apps.try_resolve(*a).map(|x| x.guid.clone());
            if !graph.topology.closure_complete(AppRef(i)) {
                surely_named.entry(app.guid.clone()).or_default();
            }
            let seen = closure.iter().filter_map(guid);
            visible.entry(app.guid.clone()).or_default().extend(seen);
            // Its declared dependencies, and through a dependency that
            // propagates, that one's own (recursively while they propagate).
            let near = direct.entry(app.guid.clone()).or_default();
            near.insert(app.guid.clone());
            let mut stack: Vec<AppRef> = graph.topology.direct_of(AppRef(i)).to_vec();
            let mut walked = std::collections::HashSet::new();
            while let Some(d) = stack.pop() {
                let Some(dep) = graph.apps.try_resolve(d) else {
                    continue;
                };
                if walked.insert(d) {
                    near.insert(dep.guid.clone());
                    if PROPAGATING_APPS
                        .iter()
                        .any(|g| g.eq_ignore_ascii_case(&dep.guid))
                    {
                        stack.extend(graph.topology.direct_of(d).iter().copied());
                    }
                }
            }
            i += 1;
        }
        let mut gone = std::collections::HashSet::new();
        for o in graph.objects.iter().filter(|o| o.obsolete_gone) {
            // Its model object id (sol r2: a moved page gives way too), and for
            // a table its model table id.
            gone.insert(crate::program::model::model_object_id(graph, &o.id));
            if o.id.kind == al_syntax::ir::ObjectKind::Table
                && let Some(n) = o.declared_id
            {
                gone.insert(format!("{}/table/{n}", graph.apps.resolve(o.id.app).guid));
            }
        }
        let mut internal = std::collections::HashSet::new();
        for o in graph
            .objects
            .iter()
            .filter(|o| o.internal || o.symbol_internal)
        {
            internal.insert(crate::program::model::model_object_id(graph, &o.id));
            if o.id.kind == al_syntax::ir::ObjectKind::Table
                && let Some(n) = o.declared_id
            {
                internal.insert(format!("{}/table/{n}", graph.apps.resolve(o.id.app).guid));
            }
        }
        let friends = graph
            .friends
            .iter()
            .filter_map(|(owner, trusted)| {
                let owner = graph.apps.try_resolve(*owner)?.guid.clone();
                let trusted = trusted
                    .iter()
                    .filter_map(|a| graph.apps.try_resolve(*a).map(|x| x.guid.clone()))
                    .collect();
                Some((owner, trusted))
            })
            .collect();
        let id = |o: &crate::program::node::ObjectNodeId| {
            crate::program::model::model_object_id(graph, o)
        };
        let rival = |r: &crate::program::node::ObjectNodeId| {
            let table = (r.kind == al_syntax::ir::ObjectKind::Table)
                .then(|| graph.object(r)?.declared_id)
                .flatten();
            table.map_or_else(
                || id(r),
                |n| crate::engine::ids::encode_table_id(&graph.apps.resolve(r.app).guid, n),
            )
        };
        let rivals = (graph.objects.iter())
            .filter(|o| o.base_name_is_shared())
            .map(|o| (id(&o.id), o.rivals().iter().map(rival).collect()))
            .collect();
        // Each table or extension whose procedures count, with the extensions they count for.
        let mut counts_for: HashMap<_, Vec<String>> = HashMap::new();
        let extensions = || {
            (graph.objects.iter())
                .filter(|o| o.id.kind == al_syntax::ir::ObjectKind::TableExtension)
        };
        for o in extensions().filter(|o| o.base_name_is_shared()) {
            let others = extensions()
                .filter(|x| graph.bases_of(x).iter().any(|b| o.rivals().contains(&b.id)))
                .map(|x| &x.id);
            for x in o.rivals().iter().chain(others) {
                counts_for.entry(x).or_default().push(id(&o.id));
            }
        }
        let mut rival_procedures: HashMap<String, std::collections::HashSet<String>> =
            HashMap::new();
        if !counts_for.is_empty() {
            for r in graph.routines.iter().filter(|r| !r.is_trigger) {
                for ext in counts_for.get(&r.id.object).into_iter().flatten() {
                    let names = rival_procedures.entry(ext.clone()).or_default();
                    names.insert(crate::engine::l4::field_touches::field_key(&r.name));
                }
            }
        }
        let mut namespaces: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
        let mut varying = std::collections::HashSet::new();
        let mut maybe_gone = std::collections::HashSet::new();
        for o in graph.objects.iter() {
            let app = &graph.apps.resolve(o.id.app).guid;
            let mut sure = (surely_named.get_mut(app))
                .filter(|_| crate::program::resolve::reads::surely_names(o.id.app, o, graph));
            if o.id.kind == al_syntax::ir::ObjectKind::Page
                && let Some(sure) = &mut sure
            {
                sure.insert(crate::program::model::model_object_id(graph, &o.id));
            }
            if o.id.kind == al_syntax::ir::ObjectKind::Table
                && let Some(n) = o.declared_id
            {
                let id = format!("{app}/table/{n}");
                if let Some(sure) = &mut sure {
                    sure.insert(id.clone());
                }
                if o.own_namespace().is_none()
                    || !crate::program::resolve::reads::every_build_has_it(o)
                {
                    varying.insert(id.clone());
                }
                if o.obsolete_gone
                    || (o.namespaces.as_deref()).is_some_and(|n| n.seen_in_some_builds)
                {
                    maybe_gone.insert(id.clone());
                }
                let own = (o.own_namespace())
                    .map_or_else(|| NAMESPACE_NOT_KNOWN.to_string(), |n| n.fold_identifier());
                namespaces.entry(id).or_default().insert(own);
            }
        }
        TableScope {
            visible,
            gone,
            direct,
            internal,
            friends,
            rivals,
            rival_procedures,
            namespaces,
            surely_named,
            varying,
            maybe_gone,
        }
    }

    /// ENG-1302: `reads::surely_names` for a table or page by its model id.
    pub(crate) fn surely_names(&self, from: &str, id: &str) -> bool {
        (self.surely_named.get(from)).is_none_or(|sure| sure.contains(id))
    }

    /// ENG-1315: whether the whole name of the table `id` surely means it in the code of every app. While
    /// an app is missing, a writer must have the table itself or declare its app: the compiler refuses a
    /// second table of the whole name in an app it may name (AL0197, AL0275). It may pass over an
    /// `Internal` one, and an app that doesn't declare the table's may mean the missing app's.
    pub(crate) fn surely_named_everywhere(&self, id: &str) -> bool {
        let app = id.split_once("/table/").map_or("", |(app, _)| app);
        self.surely_named.iter().all(|(from, _)| {
            !self.varying.contains(id)
                && (from == app
                    || !self.internal.contains(id)
                        && self.direct.get(from).is_some_and(|d| d.contains(app)))
        })
    }

    /// ENG-1315: whether a build may mark the table with the model table id `id` as `Moved` or `Removed`.
    pub(crate) fn may_be_gone(&self, id: &str) -> bool {
        self.maybe_gone.contains(id)
    }

    /// ENG-1315: the folded namespace of the table with the model table id `id`; `None`: not known.
    pub(crate) fn namespace_of(&self, id: &str) -> Option<&str> {
        let mut own = self.namespaces.get(id)?.iter();
        let one = own.next().filter(|_| own.next().is_none())?;
        (one != NAMESPACE_NOT_KNOWN).then_some(one.as_str())
    }

    /// ENG-1302: whether `table`, found for a name in code of app `from`, surely is the one in the
    /// namespace `written`, the model's twin of `resolver::surely_in_namespace`.
    fn surely_in_namespace(&self, from: &str, table: &ModelTable, written: &str) -> bool {
        self.surely_names(from, &table.id)
            && (self.namespaces.get(&table.id))
                .is_some_and(|own| own.len() == 1 && own.contains(&written.fold_identifier()))
    }

    /// ENG-1201: the ids of the objects that the extension `ext` (its model id) may extend, where its
    /// base's name doesn't say one; `None` when it does.
    #[must_use]
    pub fn rivals(&self, ext: &str) -> Option<&std::collections::HashSet<String>> {
        self.rivals.get(ext)
    }

    /// Whether one of the tables that `ext` may extend, or any extension of theirs, declares a
    /// procedure `name` (folded).
    #[must_use]
    pub fn rivals_declare(&self, ext: &str, name: &str) -> bool {
        (self.rival_procedures.get(ext)).is_some_and(|names| names.contains(name))
    }

    /// ENG-163 (Fable r16): code of app `from` may access what app `owner`
    /// declares `Access = Internal`: the same app, or one `owner` lists in
    /// `internalsVisibleTo`.
    #[must_use]
    pub fn internal_access(&self, from: &str, owner: &str) -> bool {
        from == owner || self.friends.get(owner).is_some_and(|f| f.contains(from))
    }

    /// ENG-163 (Fable r16): code of app `from` may access the object of model
    /// id `id` declared by app `owner`: a public one always, an internal one
    /// per [`Self::internal_access`].
    #[must_use]
    pub fn object_accessible(&self, from: &str, owner: &str, id: &str) -> bool {
        !self.internal.contains(id) || self.internal_access(from, owner)
    }

    /// ENG-194's "gone" rule, the one definition its readers share (the
    /// resolver's name lookups, ENG-163's declared references): a table or
    /// object declared `ObsoleteState = Moved`/`Removed` gives way to a live
    /// one of the name, so when any of `found` is live the gone ones are
    /// dropped; when all are gone, all stay. `id`: each one's model id.
    pub fn retain_live<T: ?Sized>(&self, found: &mut Vec<&T>, id: impl Fn(&T) -> &str) {
        if found.iter().any(|x| !self.gone.contains(id(x))) {
            found.retain(|x| !self.gone.contains(id(x)));
        }
    }

    /// Whether `owner` is `from` or one of its declared dependencies: what
    /// `from` sees without relying on propagation (ENG-163, Fable r13).
    #[must_use]
    pub fn sees_directly(&self, from: &str, owner: &str) -> bool {
        from == owner || self.direct.get(from).is_some_and(|d| d.contains(owner))
    }

    /// Whether code of app `from` sees what app `owner` declares: `owner` is
    /// in `from`'s closure, or is `from` itself for an app the program does
    /// not hold (ENG-163 review sol r12: the declared-reference resolver's
    /// lookups).
    #[must_use]
    pub fn sees(&self, from: &str, owner: &str) -> bool {
        match self.visible.get(from) {
            Some(v) => v.contains(owner),
            None => from == owner,
        }
    }

    /// The scope in a fixed order (each app with the apps it sees, then the
    /// gone ids), for a comparison of two models (the session tests).
    #[must_use]
    #[allow(clippy::type_complexity)]
    pub fn sorted(&self) -> [Vec<(&str, Vec<&str>)>; 11] {
        fn order(m: &HashMap<String, std::collections::HashSet<String>>) -> Vec<(&str, Vec<&str>)> {
            let mut v: Vec<(&str, Vec<&str>)> = m
                .iter()
                .map(|(a, vs)| {
                    let mut vs: Vec<&str> = vs.iter().map(String::as_str).collect();
                    vs.sort_unstable();
                    (a.as_str(), vs)
                })
                .collect();
            v.sort_unstable();
            v
        }
        // A set as one entry, so every part has one shape.
        fn set<'a>(
            name: &'static str,
            s: &'a std::collections::HashSet<String>,
        ) -> Vec<(&'a str, Vec<&'a str>)> {
            let mut v: Vec<&str> = s.iter().map(String::as_str).collect();
            v.sort_unstable();
            vec![(name, v)]
        }
        [
            order(&self.visible),
            set("gone", &self.gone),
            order(&self.direct),
            set("internal", &self.internal),
            order(&self.friends),
            order(&self.rivals),
            order(&self.rival_procedures),
            order(&self.namespaces),
            order(&self.surely_named),
            set("varying", &self.varying),
            set("maybe_gone", &self.maybe_gone),
        ]
    }

    /// A scope stated by hand (tests): `visible` as (app, apps it sees),
    /// `gone` as table model ids.
    #[cfg(test)]
    pub(crate) fn stated(visible: &[(&str, &[&str])], gone: &[&str]) -> TableScope {
        // Every app stated visible is a declared dependency here.
        let visible: HashMap<String, std::collections::HashSet<String>> = visible
            .iter()
            .map(|(a, vs)| {
                (
                    (*a).to_string(),
                    vs.iter().map(|s| (*s).to_string()).collect(),
                )
            })
            .collect();
        TableScope {
            direct: visible.clone(),
            visible,
            gone: gone.iter().map(|s| (*s).to_string()).collect(),
            internal: std::collections::HashSet::new(),
            friends: HashMap::new(),
            rivals: HashMap::new(),
            rival_procedures: HashMap::new(),
            namespaces: HashMap::new(),
            surely_named: HashMap::new(),
            varying: std::collections::HashSet::new(),
            maybe_gone: std::collections::HashSet::new(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A field-less table `name` of `app`, number `n`.
    pub(crate) fn tab(app: &str, n: i64, name: &str, stub: bool) -> ModelTable {
        ModelTable {
            id: format!("{app}/table/{n}"),
            app_guid: app.to_string(),
            table_number: n,
            name: name.to_string(),
            fields: Vec::new(),
            keys: Vec::new(),
            is_temporary: false,
            expects_temporary: false,
            is_extension_stub: stub,
            extends_table_id: None,
            possible_fields: vec![],
            possible_keys: vec![],
        }
    }

    /// ENG-194: a table name binds as the program's resolver binds it, seen
    /// from the referencing app. Hand-stated: apps `base` (a `Moved` stub of
    /// `No. Series`, and `Shared`), `bf` (the live `No. Series`), `other` (its
    /// own `Shared`), the workspace `ws` seeing all three and `lone` seeing
    /// `base` only.
    /// DISCRIMINATION (2026-11-26, each break then restored, green): no
    /// visibility filter fails "lone sees only base's"; no `gone` filter fails
    /// "the Moved stub gives way"; taking the last instead of declining fails
    /// "two live tables decline"; an app the scope does not hold seeing every
    /// table fails "an unknown app is not every app".
    #[test]
    fn a_table_name_binds_as_the_resolver_binds_it() {
        let tables = vec![
            tab("base", 308, "No. Series", false),
            tab("bf", 308, "No. Series", false),
            tab("base", 50, "Shared", false),
            tab("other", 60, "Shared", false),
            tab("ext", 70, "Shared", true),
            tab("other", 61, "Only Other", false),
        ];
        let scope = TableScope::stated(
            &[
                ("ws", &["ws", "base", "bf", "other", "ext"]),
                ("lone", &["lone", "base"]),
            ],
            &["base/table/308"],
        );
        let st = SymbolTable::build_scoped(&[], &tables, &scope);
        let id = |from: &str, name: &str| st.table_by_name_from(from, name).map(|t| t.id.clone());
        assert_eq!(
            id("ws", "no. series").as_deref(),
            Some("bf/table/308"),
            "the Moved stub gives way"
        );
        assert_eq!(id("ws", "Shared"), None, "two live tables decline");
        assert_eq!(
            id("lone", "Shared").as_deref(),
            Some("base/table/50"),
            "lone sees only base's"
        );
        // Precondition of the old bug: the last table of the name wins.
        assert_eq!(
            st.table_by_name("Shared").map(|t| t.id.as_str()),
            Some("other/table/60")
        );
        // sol r1: an app the scope does not hold sees only its own tables
        // (`other`'s lone `Only Other` would bind, failing open).
        assert_eq!(
            id("ws", "Only Other").as_deref(),
            Some("other/table/61"),
            "precondition: the name binds where seen"
        );
        assert_eq!(
            id("ghost", "Only Other"),
            None,
            "an unknown app is not every app"
        );
        // sol r1: a number binds by number: the Moved stub gives way, and two
        // live tables of one number decline unless one is the caller's own.
        let num = |from: &str, n: i64| st.table_by_number_from(from, n).map(|t| t.id.clone());
        assert_eq!(
            num("ws", 308).as_deref(),
            Some("bf/table/308"),
            "by number, live"
        );
        assert_eq!(
            num("lone", 308).as_deref(),
            Some("base/table/308"),
            "lone sees only the Moved stub: with no live one, it binds"
        );
    }

    /// A table id with two namespaces is surely in neither. Two source folders whose `app.json` has no
    /// id share the empty one, and so the ids of their tables.
    #[test]
    fn a_table_id_with_two_namespaces_is_surely_in_neither() {
        let table = tab("", 50, "Crate", false);
        let mut scope = TableScope::stated(&[("", &[""])], &[]);
        for (namespaces, sure) in [(vec!["mill"], true), (vec!["mill", "harbour"], false)] {
            let namespaces = namespaces.into_iter().map(String::from).collect();
            scope.namespaces = HashMap::from([(table.id.clone(), namespaces)]);
            let tables = [table.clone()];
            let st = SymbolTable::build_scoped(&[], &tables, &scope);
            let named = st.table_by_name_from("", "Crate");
            let found = st.in_written_namespace("", named, Some("Mill"));
            assert_eq!(found.is_some(), sure);
        }
    }

    /// ENG-194 (Fable r1 B1): a tableextension stub is no table, beside a real
    /// table of its name or alone (ENG-1318), and an `#if`-split table (two rows,
    /// one id, not adjacent) is one table, not a collision.
    /// DISCRIMINATION: stubs among the names fail "real over stub"; no dedup by
    /// id fails "split is one".
    #[test]
    fn a_stub_gives_way_and_a_split_table_is_one() {
        let tables = vec![
            tab("a", 50, "Split", false),
            tab("e", 70, "Base", true),
            tab("a", 51, "Base", false),
            tab("a", 50, "Split", false),
            tab("e", 71, "Not Loaded", true),
        ];
        let scope = TableScope::stated(&[("w", &["w", "a", "e"])], &[]);
        let st = SymbolTable::build_scoped(&[], &tables, &scope);
        let id = |name: &str| st.table_by_name_from("w", name).map(|t| t.id.clone());
        assert_eq!(id("Base").as_deref(), Some("a/table/51"), "real over stub");
        assert_eq!(id("Split").as_deref(), Some("a/table/50"), "split is one");
        assert_eq!(id("Not Loaded"), None, "a stub alone is no table");
        assert!(!st.sees_table_named("w", "Not Loaded"), "nor is it seen");
    }

    /// ENG-194 (sol r1): a number names a table as the resolver binds a
    /// number: `from`'s own table first, else exactly one visible live table.
    /// DISCRIMINATION (2026-11-26, break then restored, green): no own-app
    /// preference fails "own first".
    #[test]
    fn a_table_number_binds_own_first_then_exactly_one() {
        let tables = vec![tab("a", 5992, "X", false), tab("b", 5992, "Y", false)];
        let scope = TableScope::stated(&[("a", &["a", "b"]), ("w", &["w", "a", "b"])], &[]);
        let st = SymbolTable::build_scoped(&[], &tables, &scope);
        assert_eq!(
            st.table_by_number_from("a", 5992).map(|t| t.id.as_str()),
            Some("a/table/5992"),
            "own first"
        );
        assert_eq!(
            st.table_by_number_from("w", 5992).map(|t| t.id.as_str()),
            None,
            "two visible, neither its own: decline"
        );
    }

    /// ENG-194 (sol r1): a page extension's base page, seen from its app.
    /// DISCRIMINATION (2026-11-26, each break then restored, green): no
    /// closure filter fails the `lone` assertion; no gone filter fails "a
    /// moved object gives way".
    #[test]
    fn an_object_name_binds_within_the_apps_closure() {
        let mut a = numberless("Base");
        a.app_guid = "a".into();
        a.id = "a/Interface/@Base".into();
        let mut b = numberless("Base");
        b.app_guid = "b".into();
        b.id = "b/Interface/@Base".into();
        let objects = vec![a, b];
        let scope = TableScope::stated(&[("lone", &["lone", "a"]), ("w", &["w", "a", "b"])], &[]);
        let st = SymbolTable::build_scoped(&objects, &[], &scope);
        let id = |from: &str| {
            st.object_by_type_name_from(from, "Interface", "base")
                .map(|o| o.id.clone())
        };
        assert_eq!(id("lone").as_deref(), Some("a/Interface/@Base"));
        assert_eq!(id("w"), None, "two visible objects decline");
        // sol r2: a moved/removed object gives way to the live one.
        let gone = TableScope::stated(&[("w", &["w", "a", "b"])], &["a/Interface/@Base"]);
        let st = SymbolTable::build_scoped(&objects, &[], &gone);
        assert_eq!(
            st.object_by_type_name_from("w", "Interface", "base")
                .map(|o| o.id.as_str()),
            Some("b/Interface/@Base"),
            "a moved object gives way"
        );
    }

    /// A numberless Interface `ModelObject` named `name` (#83 tests).
    pub(crate) fn numberless(name: &str) -> ModelObject {
        ModelObject {
            id: format!("app/Interface/@{name}"),
            app_guid: "app".to_string(),
            object_type: "Interface".to_string(),
            object_number: 0,
            object_key: format!("@{name}"),
            name: name.to_string(),
            source_table_name: None,
            extends_target_name: None,
            namespace: Default::default(),
            implements_interfaces: Some(Vec::new()),
            interface_bases: Vec::new(),
            interface_members: Vec::new(),
            object_subtype: None,
            page_type: None,
            inherent_commit_behavior: None,
            inherent_commit_behavior_conditional: false,
            source_table_temporary: None,
            real_record_tables: Vec::new(),
            page_controls: Vec::new(),
            single_instance: None,
            editable: None,
            insert_allowed: None,
            modify_allowed: None,
            delete_allowed: None,
            source_anchor: None,
            declaration_only_routines: Vec::new(),
            run_actions: None,
            enum_impls: None,
            enum_values: Vec::new(),
            declared_refs: None,
        }
    }

    /// #83: two numberless objects of one kind must not answer a lookup by
    /// number 0 (it used to return whichever came last).
    #[test]
    fn numberless_objects_are_not_found_by_number_zero() {
        let objects = [numberless("ifoo"), numberless("ibar")];
        let symbols = SymbolTable::build(&objects, &[]);
        assert!(symbols.object_by_type_number("Interface", 0).is_none());
        assert_eq!(
            symbols
                .object_by_type_name("Interface", "ifoo")
                .map(|o| o.id.as_str()),
            Some("app/Interface/@ifoo")
        );
    }
}
