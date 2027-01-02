//! **What a user can do to a page's records through the page** (round-3 fact
//! check n09 and m03): the page properties that decide whether a user's
//! insert, modify, rename, delete or field edit on a page can run its source
//! table's record triggers and table events.
//!
//! A page's lifecycle site into its source table's triggers
//! ([`crate::program::impact_graph::project`]) stands for a user working in
//! the page. Before this module the site was added for every trigger whatever
//! the page declared, so `Page "CDO E-Mail/Print Statement"` (`DeleteAllowed =
//! false`) was an established UI route to the Customer `OnAfterDeleteEvent`.
//!
//! The rules (Microsoft Learn, page properties; runtime 1.0):
//!
//! | Property, written literally `false` | Blocks through the page |
//! |---|---|
//! | `InsertAllowed` | insert |
//! | `ModifyAllowed` | modify, rename (renaming is editing a key field of an existing record) |
//! | `DeleteAllowed` | delete |
//! | `Editable` | insert, modify, rename. **Not delete**: Microsoft Learn says "Do not use `CurrPage.Editable` to prevent users from deleting entries"; a user deletes on a non-editable list page (Base Application's `Customer List` is `Editable = false`) |
//!
//! A field edit (`validate`) needs either a new record (insert) or an
//! existing one (modify): it is blocked when both are.
//!
//! - `InsertAllowed`, `ModifyAllowed` and `DeleteAllowed` apply to a Page or a
//!   request page only (not a page extension) and no AL method sets them at
//!   runtime (the `Page` data type's methods: `Editable` is the only one of the
//!   four), so a literal `false` is certain.
//! - `Editable` can be changed at runtime: `Page.Editable([Boolean])` "gets or
//!   sets the default editability of the page". A block that comes from
//!   `Editable = false` alone is therefore certain only when no code in the
//!   program may set it on that page, by `Editable(…)` or `Editable := …`
//!   ([`EditableSetter`]), and no code was lost; otherwise it is a CANDIDATE: the lifecycle site
//!   stays, and its relation is not established
//!   ([`crate::engine::impact::up::site_bits`]).
//! - A property with a `#if` arm that is not literal `false` (or any other
//!   value) blocks nothing. Neither does a property that only some builds
//!   write (every entry in a `#if` arm or under a whole-value `#if`, engine
//!   limits B2): a build without it has the default, `true`. Imprecise in one
//!   direction only: `#if X DeleteAllowed = false; #else DeleteAllowed =
//!   false; #endif` covers every build and still blocks nothing.
//! - `SourceTableTemporary = true` is not here: a user's work in such a page
//!   still runs the table's own triggers (they run on temporary records), and
//!   its table events come with the record temporary, which the existing
//!   table-event guard already carries (`Site::guard`, `TEMPORARY_REC`).
//!
//! The facts live on [`crate::program::node_extract::ObjectNode::page_ui`]
//! (source pages from their properties and bodies, symbol-only pages from the
//! symbol reference), and [`page_ui_blocks`] reads them from the program graph,
//! so the sited graph (impact, tests) and the model (`explain`'s potential UI
//! surfaces) read one answer.

use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{AlFile, ExprKind, Literal, ObjectDecl, ObjectKind, RoutineDecl, StmtKind};
use serde::{Deserialize, Serialize};

use crate::program::graph::ProgramGraph;
use crate::program::node::ObjectNodeId;
use crate::program::node_extract::{ObjectNode, ObjectRef, PageControlKind};

/// The record operations a page can block, as bits over
/// [`crate::program::impact_graph::sited::RECORD_OPS`] indexes (insert 0,
/// modify 1, delete 2, rename 3, validate 4).
pub mod op {
    pub const INSERT: u8 = 1 << 0;
    pub const MODIFY: u8 = 1 << 1;
    pub const DELETE: u8 = 1 << 2;
    pub const RENAME: u8 = 1 << 3;
    pub const VALIDATE: u8 = 1 << 4;

    /// The bit of the operation at `RECORD_OPS` index `i`.
    #[must_use]
    pub fn of_index(i: u8) -> u8 {
        1u8.checked_shl(u32::from(i)).unwrap_or(0)
    }
}

/// One code site that may make a page editable at runtime: a call
/// `X.Editable(<argument>)` (the setter form; the bare getter `Editable()`
/// changes nothing) or an assignment `X.Editable := <value>`. What `X` names,
/// as far as the file's declarations say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditableSetter {
    /// `CurrPage.Editable(…)` (or an unqualified `Editable(…)` in a page
    /// file that declares no procedure of that name, and for an assignment
    /// no variable of it): the declaring page, or
    /// for a page extension its base page.
    CurrPage,
    /// A variable or parameter declared `Page X` in the file.
    Page(ObjectRef),
    /// `CurrPage.<part>.Page.Editable(…)` (or `CurrPage.<part>.Editable(…)`):
    /// the page the part control shows; the control's name, folded.
    Part(String),
    /// A receiver the file's declarations do not type (a call result, a
    /// variable the file does not declare): any page.
    Unknown,
}

/// A page's declared UI permissions and the setters in its object's code
/// that may change its editability. `Default` (nothing blocked, no setter)
/// for every object that is not a page and every page that declares none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageUiDecl {
    /// `Editable` written literally `false` (in every `#if` arm).
    pub editable_false: bool,
    /// `InsertAllowed` written literally `false`.
    pub insert_false: bool,
    /// `ModifyAllowed` written literally `false`.
    pub modify_false: bool,
    /// `DeleteAllowed` written literally `false`.
    pub delete_false: bool,
    /// The `Editable` setters in this object's code (any object kind),
    /// deduplicated: the calls by first appearance, then the assignments.
    pub editable_setters: Vec<EditableSetter>,
}

impl PageUiDecl {
    /// The four properties of a source Page (a page extension cannot declare
    /// them), from its lowered properties: `true` only when the property is
    /// present, at least one entry is in every build (not conditional), and
    /// every value (one per `#if` arm) is literally `false`.
    #[must_use]
    pub fn from_properties(obj: &ObjectDecl) -> PageUiDecl {
        if obj.kind != ObjectKind::Page {
            return PageUiDecl::default();
        }
        // Engine limits B2: an entry only some builds have (`#if X DeleteAllowed
        // = false; #endif`) leaves the default (`true`) possible in the others,
        // so a block needs one entry every build has.
        let all_false = |name: &str| {
            let values: Vec<_> = obj
                .properties
                .iter()
                .filter(|p| p.name.eq_ignore_ascii_case(name))
                .collect();
            values.iter().any(|p| !p.conditional)
                && values
                    .iter()
                    .all(|p| p.value.trim().eq_ignore_ascii_case("false"))
        };
        PageUiDecl {
            editable_false: all_false("editable"),
            insert_false: all_false("insertallowed"),
            modify_false: all_false("modifyallowed"),
            delete_false: all_false("deleteallowed"),
            editable_setters: Vec::new(),
        }
    }

    /// A symbol-only page's properties as its symbol reference spells them
    /// (`Some(false)` = written false; a symbol carries the compiled value).
    #[must_use]
    pub fn from_symbols(
        editable: Option<bool>,
        insert_allowed: Option<bool>,
        modify_allowed: Option<bool>,
        delete_allowed: Option<bool>,
    ) -> PageUiDecl {
        PageUiDecl {
            editable_false: editable == Some(false),
            insert_false: insert_allowed == Some(false),
            modify_false: modify_allowed == Some(false),
            delete_false: delete_allowed == Some(false),
            editable_setters: Vec::new(),
        }
    }

    /// Merge another copy of the same object (`#if` arms the program keeps
    /// as one node): a property blocks only when every copy blocks, and the
    /// setters are the union.
    pub fn merge(&mut self, other: &PageUiDecl) {
        self.editable_false &= other.editable_false;
        self.insert_false &= other.insert_false;
        self.modify_false &= other.modify_false;
        self.delete_false &= other.delete_false;
        for s in &other.editable_setters {
            if !self.editable_setters.contains(s) {
                self.editable_setters.push(s.clone());
            }
        }
    }
}

/// The code of `file` that may make a page editable, `X.Editable(<argument>)`
/// and `X.Editable := <value>` (ENG-1279), one list per object of `file`
/// (index-aligned with `file.objects`): a setter belongs to
/// the object whose source span holds it, and its receiver is typed from that
/// object's declarations. One no object's span holds (not expected) is
/// given to every object: more candidates, never a false block.
/// A literal `false` never makes a page editable, so it is left out, unless an `#if` in the call or
/// assignment may give another build another value.
#[must_use]
pub fn editable_setters(file: &AlFile) -> Vec<Vec<EditableSetter>> {
    let mut out: Vec<Vec<EditableSetter>> = vec![Vec::new(); file.objects.len()];
    // (where, the setter, its value, the node that says whether it varies by build)
    let calls = (file.ir.iter_exprs_by_id()).filter_map(|(id, e)| match &e.kind {
        ExprKind::Call { function, args } => Some((&e.origin, *function, *args.first()?, id)),
        _ => None,
    });
    let assignments = file.ir.iter_stmts().filter_map(|s| match &s.kind {
        StmtKind::Assignment { target, value, .. } => Some((&s.origin, *target, *value, *target)),
        _ => None,
    });
    for (origin, set, value, whole) in calls.chain(assignments) {
        let bare = match &file.ir.expr(set).kind {
            ExprKind::Identifier(n) if n.eq_fold_identifier("editable") => None,
            ExprKind::Member { object, member, .. }
                if crate::program::body::node_util::strip_quotes(member)
                    .eq_fold_identifier("editable") =>
            {
                Some(*object)
            }
            _ => continue,
        };
        if matches!(
            file.ir.expr(value).kind,
            ExprKind::Literal(Literal::Bool(false))
        ) && !file.ir.call_is_tainted(whole)
        {
            continue;
        }
        let at = origin.byte().start;
        // Several: the copies of a split header share one body (ENG-1186).
        let mut owners: Vec<usize> = (0..file.objects.len())
            .filter(|&i| file.objects[i].origin.byte().contains(&at))
            .collect();
        if owners.is_empty() {
            owners = (0..file.objects.len()).collect();
        }
        for i in owners {
            let obj = &file.objects[i];
            // The routine the setter is in: its parameters and locals may declare the receiver's name.
            let mut holders = (obj.routines.iter()).filter(|r| r.origin.byte().contains(&at));
            let routine = holders.next();
            // What a name means is known only where the header is the same in every build, and the routine and every
            // list of variables were read whole. Anywhere else it may be any page.
            let names_known = holders.next().is_none()
                && (routine.filter(|r| !r.parse_incomplete))
                    .and_then(|r| r.body)
                    .is_some_and(|b| {
                        file.ir.signature_complete(b)
                            && file.ir.locals_complete(b)
                            && file.ir.globals_complete(b)
                    });
            let in_page = matches!(obj.kind, ObjectKind::Page | ObjectKind::PageExtension);
            let setters = match bare {
                Some(_) if !names_known => vec![EditableSetter::Unknown],
                None if in_page && (!names_known || varies(file, obj, routine, "editable")) => {
                    vec![EditableSetter::Unknown]
                }
                // An unqualified `Editable` in a page: `CurrPage`'s, unless
                // the object declares a procedure of that name, or the
                // assignment sets a variable (`whole` is then its target).
                None if in_page
                    && !(whole == set && declares(obj, routine, "editable"))
                    && !obj
                        .routines
                        .iter()
                        .any(|r| r.name.eq_fold_identifier("editable")) =>
                {
                    vec![EditableSetter::CurrPage]
                }
                None => Vec::new(),
                Some(recv) => setters_of_receiver(file, obj, routine, recv),
            };
            for s in setters {
                if !out[i].contains(&s) {
                    out[i].push(s);
                }
            }
        }
    }
    out
}

/// Whether only some of the builds that have `routine` have a local of it or a global of `obj` called `name`: in
/// another build the name is something else.
fn varies(file: &AlFile, obj: &ObjectDecl, routine: Option<&RoutineDecl>, name: &str) -> bool {
    routine.is_none_or(|r| {
        (r.locals.iter().chain(&obj.globals))
            .filter(|v| v.name.eq_fold_identifier(name))
            .any(|v| file.ir.var_wrappers_from(&v.origin, &r.origin).count() > 0)
    })
}

/// Whether a global of `obj`, or a parameter, local or named return value of `routine`, is called `name`.
fn declares(obj: &ObjectDecl, routine: Option<&RoutineDecl>, name: &str) -> bool {
    obj.globals.iter().any(|v| v.name.eq_fold_identifier(name))
        || routine.is_some_and(|r| {
            r.params.iter().any(|p| p.name.eq_fold_identifier(name))
                || r.return_name().is_some_and(|n| n.eq_fold_identifier(name))
                || r.locals.iter().any(|v| v.name.eq_fold_identifier(name))
        })
}

/// The name of an identifier expression, unquoted; `None` for any other shape.
fn ident_name(file: &AlFile, id: al_syntax::ir::ExprId) -> Option<String> {
    match &file.ir.expr(id).kind {
        ExprKind::Identifier(n) => Some(n.clone()),
        ExprKind::QuotedIdentifier(n) => {
            Some(crate::program::body::node_util::strip_quotes(n).replace("\"\"", "\""))
        }
        _ => None,
    }
}

/// Every declared type of `name` in object `o` (its globals, and the
/// parameters and locals of every routine of it: a name that means a page in
/// one routine and something else in another gives both).
fn declared_types<'f>(o: &'f ObjectDecl, name: &str) -> Vec<&'f str> {
    let mut tys: Vec<&str> = o
        .globals
        .iter()
        .filter(|v| v.name.eq_fold_identifier(name))
        .filter_map(|v| v.ty.as_deref())
        .collect();
    for r in &o.routines {
        tys.extend(
            r.params
                .iter()
                .filter(|p| p.name.eq_fold_identifier(name))
                .filter_map(|p| p.ty.as_deref()),
        );
        tys.extend(
            r.locals
                .iter()
                .filter(|v| v.name.eq_fold_identifier(name))
                .filter_map(|v| v.ty.as_deref()),
        );
        // ENG-246 (Fable r2 N2): a named return value declares the name too.
        if r.return_name().is_some_and(|n| n.eq_fold_identifier(name)) {
            tys.extend(r.return_type.as_deref());
        }
    }
    tys
}

/// What the receiver `recv` of an `Editable` setter in object `obj` may
/// name; empty when `obj` declares the receiver with types none of which is
/// a page (a record with a field `Editable`, a codeunit's own `Editable`
/// procedure, a `TestPage`, whose `Editable()` is a getter): no page's
/// editability changes. `routine`'s header is the same in every build, and every variable was read.
fn setters_of_receiver(
    file: &AlFile,
    obj: &ObjectDecl,
    routine: Option<&RoutineDecl>,
    recv: al_syntax::ir::ExprId,
) -> Vec<EditableSetter> {
    use crate::program::resolve::receiver::{ParsedType, classify_type_text};
    let of_this = |id: al_syntax::ir::ExprId| match &file.ir.expr(id).kind {
        ExprKind::Member { object, member, .. }
            if crate::record_ops::is_this(&file.ir, *object) =>
        {
            Some(crate::program::body::node_util::strip_quotes(member).replace("\"\"", "\""))
        }
        _ => None,
    };
    // An element of an array is what the array is declared of.
    let recv = match &file.ir.expr(recv).kind {
        ExprKind::Index { base, .. } => *base,
        _ => recv,
    };
    let varies = |name: &str| varies(file, obj, routine, name);
    // `this.X` is the object's own `X`, whatever the routine declares.
    let routine = routine.filter(|_| of_this(recv).is_none());
    let ident = |id: al_syntax::ir::ExprId| of_this(id).or_else(|| ident_name(file, id));
    // ENG-246: `CurrPage` is the current page only when no parameter, named return value (Fable r2 N2: alc 18.0.41
    // binds `CurrPage.X` in `procedure P() CurrPage: Page "O"` to the return value), local or global declares the name.
    let current_page =
        |name: &str| name.eq_fold_identifier("currpage") && !declares(obj, routine, name);
    if let Some(name) = ident(recv) {
        if varies(&name) {
            return vec![EditableSetter::Unknown];
        }
        if current_page(&name) {
            return vec![EditableSetter::CurrPage];
        }
        if !declares(obj, routine, &name) {
            return match obj.kind {
                ObjectKind::Page | ObjectKind::PageExtension if name.eq_fold_identifier("this") => {
                    vec![EditableSetter::CurrPage]
                }
                // The record the platform declares, or this object: a field or a variable is set.
                _ if ["rec", "xrec", "this"]
                    .iter()
                    .any(|n| name.eq_fold_identifier(n)) =>
                {
                    Vec::new()
                }
                // Declared elsewhere (a base page's `protected var`), whatever another routine calls so: any page.
                _ => vec![EditableSetter::Unknown],
            };
        }
        // Every page the name is declared with: two routines may use it for two pages.
        return declared_types(obj, &name)
            .iter()
            .map(|t| crate::record_ops::receiver_type_of(t))
            .filter_map(|t| match classify_type_text(t) {
                ParsedType::Object {
                    kind: ObjectKind::Page,
                    object_ref,
                } => Some(EditableSetter::Page(object_ref)),
                // A Page type the classifier did not read: any page.
                _ => {
                    let h = t.trim_start().to_ascii_lowercase();
                    (h.starts_with("page") && !h.starts_with("pageextension"))
                        .then_some(EditableSetter::Unknown)
                }
            })
            .collect();
    }
    // `CurrPage.<part>.Page` (and `CurrPage.<part>`): the part's page.
    let part_of = |id: al_syntax::ir::ExprId| match &file.ir.expr(id).kind {
        ExprKind::Member { object, member, .. }
            if ident(*object).is_some_and(|r| current_page(&r)) =>
        {
            Some(
                crate::program::body::node_util::strip_quotes(member)
                    .replace("\"\"", "\"")
                    .fold_identifier(),
            )
        }
        _ => None,
    };
    if let Some(part) = part_of(recv) {
        return vec![EditableSetter::Part(part)];
    }
    if let ExprKind::Member { object, member, .. } = &file.ir.expr(recv).kind
        && crate::program::body::node_util::strip_quotes(member).eq_fold_identifier("page")
        && let Some(part) = part_of(*object)
    {
        return vec![EditableSetter::Part(part)];
    }
    vec![EditableSetter::Unknown]
}

/// What a page blocks a user from doing to its source table's records
/// through the page: `certain` operations (no site), `candidate` ones (the
/// site stays, its relation not established), as [`op`] bits. An operation
/// is in at most one of the two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageUiBlocks {
    pub certain: u8,
    pub candidate: u8,
}

impl PageUiBlocks {
    /// The blocks a page's declaration gives, `editable_at_runtime` when some
    /// code may set its editability.
    #[must_use]
    pub fn of(d: &PageUiDecl, editable_at_runtime: bool) -> PageUiBlocks {
        let mut b = PageUiBlocks::default();
        let editable = |b: &mut PageUiBlocks, ops: u8| {
            if editable_at_runtime {
                b.candidate |= ops;
            } else {
                b.certain |= ops;
            }
        };
        if d.editable_false {
            editable(&mut b, op::INSERT | op::MODIFY | op::RENAME);
        }
        if d.insert_false {
            b.certain |= op::INSERT;
        }
        if d.modify_false {
            b.certain |= op::MODIFY | op::RENAME;
        }
        if d.delete_false {
            b.certain |= op::DELETE;
        }
        // A field edit needs a new record or an existing one.
        let blocked = |b: &PageUiBlocks, o: u8| (b.certain | b.candidate) & o != 0;
        if b.certain & op::INSERT != 0 && b.certain & op::MODIFY != 0 {
            b.certain |= op::VALIDATE;
        } else if blocked(&b, op::INSERT) && blocked(&b, op::MODIFY) {
            b.candidate |= op::VALIDATE;
        }
        b.candidate &= !b.certain;
        b
    }

    /// Whether operation bit `o` is blocked for certain.
    #[must_use]
    pub fn blocks(self, o: u8) -> bool {
        self.certain & o != 0
    }
}

/// The pages that may have their editability set at runtime, and whether
/// some setter names a page the graph cannot resolve (then every page may).
fn editable_at_runtime(graph: &ProgramGraph) -> (HashSet<ObjectNodeId>, bool) {
    let mut pages: HashSet<ObjectNodeId> = HashSet::new();
    let mut any = false;
    let resolve = |from: &ObjectNode, r: &ObjectRef| -> Option<ObjectNodeId> {
        match r {
            ObjectRef::Id(n) => graph
                .resolve_object_by_number(from.id.app, ObjectKind::Page, *n)
                .map(|o| o.id.clone()),
            ObjectRef::Name { raw, .. } => graph
                .resolve_object(from.id.app, ObjectKind::Page, raw)
                .map(|o| o.id.clone()),
        }
    };
    let base_page = |o: &ObjectNode| -> Option<ObjectNodeId> {
        match o.id.kind {
            ObjectKind::Page => Some(o.id.clone()),
            ObjectKind::PageExtension => graph.base_of(o).map(|b| b.id.clone()),
            _ => None,
        }
    };
    for o in graph.objects.iter() {
        for s in &o.page_ui.editable_setters {
            let target = match s {
                EditableSetter::CurrPage => match base_page(o) {
                    Some(p) => vec![Some(p)],
                    // `CurrPage` outside a page: not a page's editability.
                    None if !matches!(o.id.kind, ObjectKind::Page | ObjectKind::PageExtension) => {
                        continue;
                    }
                    None => vec![None],
                },
                EditableSetter::Page(r) => vec![resolve(o, r)],
                EditableSetter::Part(name) => {
                    // The part controls of the name, one per `#if` arm, declared on this
                    // object or, for a page extension, on its base page.
                    let on_base = (base_page(o).filter(|b| *b != o.id))
                        .and_then(|b| graph.objects.iter().find(|x| x.id == b));
                    let parts: Vec<_> = std::iter::once(o)
                        .chain(on_base)
                        .flat_map(|x| x.page_controls.iter().map(move |c| (x, c)))
                        .filter(|(_, c)| {
                            c.name_lc.as_str() == name.as_str()
                                && c.kind != PageControlKind::VisibleOverride
                        })
                        .map(|(x, c)| resolve(x, &c.target))
                        .collect();
                    if parts.is_empty() { vec![None] } else { parts }
                }
                EditableSetter::Unknown => vec![None],
            };
            for t in target {
                match t {
                    Some(p) => {
                        pages.insert(p);
                    }
                    None => any = true,
                }
            }
        }
    }
    (pages, any)
}

/// Every page of `graph` that blocks something, with its blocks. Where the parser lost code of some
/// file (`code_lost`), that code may make any page editable.
#[must_use]
pub fn page_ui_blocks(
    graph: &ProgramGraph,
    code_lost: bool,
) -> HashMap<ObjectNodeId, PageUiBlocks> {
    let declares =
        |d: &PageUiDecl| d.editable_false || d.insert_false || d.modify_false || d.delete_false;
    if !graph
        .objects
        .iter()
        .any(|o| o.id.kind == ObjectKind::Page && declares(&o.page_ui))
    {
        return HashMap::new();
    }
    let (runtime, any) = editable_at_runtime(graph);
    graph
        .objects
        .iter()
        .filter(|o| o.id.kind == ObjectKind::Page && declares(&o.page_ui))
        .map(|o| {
            let b = PageUiBlocks::of(&o.page_ui, code_lost || any || runtime.contains(&o.id));
            (o.id.clone(), b)
        })
        .filter(|(_, b)| *b != PageUiBlocks::default())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(e: bool, i: bool, m: bool, d: bool) -> PageUiDecl {
        PageUiDecl {
            editable_false: e,
            insert_false: i,
            modify_false: m,
            delete_false: d,
            editable_setters: Vec::new(),
        }
    }

    #[test]
    fn each_property_blocks_its_operations() {
        assert_eq!(
            PageUiBlocks::of(&decl(false, true, false, false), false),
            PageUiBlocks {
                certain: op::INSERT,
                candidate: 0
            }
        );
        assert_eq!(
            PageUiBlocks::of(&decl(false, false, true, false), false).certain,
            op::MODIFY | op::RENAME
        );
        assert_eq!(
            PageUiBlocks::of(&decl(false, false, false, true), false).certain,
            op::DELETE
        );
        assert_eq!(
            PageUiBlocks::of(&decl(false, true, true, false), false).certain,
            op::INSERT | op::MODIFY | op::RENAME | op::VALIDATE
        );
    }

    /// The setter shapes, each stated in source: `CurrPage`, a `Page`
    /// variable, a part's page (with and without `.Page`), a codeunit's own
    /// `Editable` procedure (no page), a getter (no argument), and a receiver
    /// the file does not declare (any page).
    #[test]
    fn editable_setters_read_each_receiver_shape() {
        let src = r#"page 50100 "S Page"
{
    SourceTable = "S Rec";
    Editable = false;
    InsertAllowed = false;
    layout { area(Content) { part(Lines; "S Part") { } } }
    trigger OnOpenPage()
    var
        P: Page "S Other";
        C: Codeunit "S Cu";
    begin
        CurrPage.Editable(true);
        P.Editable(true);
        CurrPage.Lines.Page.Editable(true);
        CurrPage.Lines.Editable(true);
        C.Editable(true);
        if CurrPage.Editable() then;
        Undeclared.Editable(true);
    end;
}
"#;
        let f = al_syntax::parse(src);
        let got = editable_setters(&f);
        assert_eq!(
            got[0],
            vec![
                EditableSetter::CurrPage,
                EditableSetter::Page(ObjectRef::Name {
                    raw: "S Other".into(),
                    normalized_lc: "s other".into(),
                    namespace: None,
                }),
                EditableSetter::Part("lines".into()),
                EditableSetter::Unknown,
            ],
            "{got:?}"
        );
        let d = PageUiDecl::from_properties(&f.objects[0]);
        assert!(d.editable_false && d.insert_false && !d.modify_false && !d.delete_false);
    }

    /// The setters of page 50100 "Mill Page", whose code is `code` with the variables `vars`.
    fn setters(vars: &str, code: &str) -> Vec<EditableSetter> {
        let src = format!(
            "page 50100 \"Mill Page\"\n{{\n    SourceTable = \"Mill Rec\";\n    trigger OnOpenPage()\n    var\n        \
             Other: Record \"Mill Rec\";\n        {vars}\n    begin\n        {code}\n    end;\n\n    procedure Second()\n    \
             var\n        P: Page \"Mill Two\";\n        Editable: Boolean;\n    begin\n    end;\n}}\n"
        );
        editable_setters(&al_syntax::parse(&src)).remove(0)
    }

    /// ENG-1279: an assignment is read as the call is; a literal `false` opens no page in either form, and a
    /// record's own field `Editable` is no page's property.
    ///
    /// DISCRIMINATION: each of these breaks fails a row: no walk over the statements; `false` as an opener;
    /// `Rec` as any page; only the first declaration of a name; an array element not looked at as its
    /// array; the bare name without the question whether a variable has it.
    #[test]
    fn an_assignment_sets_editable_as_the_call_does() {
        use EditableSetter::{CurrPage, Part, Unknown};
        let page = |name: &str| {
            EditableSetter::Page(ObjectRef::Name {
                raw: name.into(),
                normalized_lc: name.fold_identifier(),
                namespace: None,
            })
        };
        let rows: &[(&str, &str, Vec<EditableSetter>)] = &[
            ("", "CurrPage.Editable := true;", vec![CurrPage]),
            (
                "",
                "CurrPage.\"Editable\" := Other.IsEmpty();",
                vec![CurrPage],
            ),
            ("", "Editable := true;", vec![CurrPage]),
            (
                "",
                "CurrPage.Grain.Page.Editable := true;",
                vec![Part("grain".into())],
            ),
            ("", "CurrPage.Editable := false;", vec![]),
            ("", "CurrPage.Editable(false);", vec![]),
            (
                "Q: Page \"Mill One\";",
                "Q.Editable := true;",
                vec![page("Mill One")],
            ),
            // `Second` declares a `P` too, for another page.
            (
                "P: Page \"Mill One\";",
                "P.Editable := true;",
                vec![page("Mill One"), page("Mill Two")],
            ),
            ("", "Undeclared.Editable := true;", vec![Unknown]),
            // Fields and variables of that name.
            ("", "Rec.Editable := true;", vec![]),
            ("", "xRec.Editable := true;", vec![]),
            ("", "Other.Editable := true;", vec![]),
            (
                "Rows: array[2] of Record \"Mill Rec\";",
                "Rows[1].Editable := true;",
                vec![],
            ),
            ("Editable: Boolean;", "Editable := true;", vec![]),
            // Only an assignment sets a variable.
            ("Editable: Boolean;", "Editable(true);", vec![CurrPage]),
            (
                "Pages: array[2] of Page \"Mill One\";",
                "Pages[1].Editable := true;",
                vec![page("Mill One")],
            ),
            ("", "this.Editable := true;", vec![CurrPage]),
            // A page that a call returns may be any.
            ("", "Lent().Editable := true;", vec![Unknown]),
            // Only the bare literal is a `false`.
            ("", "CurrPage.Editable := (false);", vec![CurrPage]),
            ("", "CurrPage.Editable := not true;", vec![CurrPage]),
            // `false` in one build only.
            (
                "",
                "CurrPage.Editable :=\n#if OLD\nfalse\n#else\ntrue\n#endif\n;",
                vec![CurrPage],
            ),
            (
                "",
                "CurrPage.Editable := false\n#if OLD\nor Other.IsEmpty()\n#endif\n;",
                vec![CurrPage],
            ),
            (
                "",
                "CurrPage.Editable(\n#if OLD\nfalse\n#else\ntrue\n#endif\n);",
                vec![CurrPage],
            ),
            (
                "",
                "CurrPage.Editable(false\n#if OLD\nor Other.IsEmpty()\n#endif\n);",
                vec![CurrPage],
            ),
        ];
        for (vars, code, want) in rows {
            assert_eq!(&setters(vars, code), want, "{vars} {code}");
        }
    }

    /// ENG-1279: what a name means that the setter's own routine and the globals don't declare. An extension may
    /// inherit it from its base, whatever another routine calls so; `this` is the object. Every name is any page where
    /// the header differs by build or a list of variables was not read whole, and so is a name that only some builds
    /// give a variable.
    ///
    /// DISCRIMINATION: take the type that another routine gives the name, and `Mill Ext` is empty; read no `this`, and
    /// the rows with an empty list are `Unknown`. Take every `this.X` for a record, and rows that do open a page are
    /// empty; let a routine's own variable stand for `this.X`, and `Mill Inner` is. Trust the names where the globals
    /// were not all read, and `Mill Asks` is empty; the locals, `Mill Nests`. Trust a routine with a parse error, and
    /// `Mill Typing` is not `Unknown`; nor is `Mill Splits` with the first of two headers trusted, nor `Mill Params`
    /// with one of two lists of parameters. Where only some builds have the
    /// name's variable, `Mill Local`, `Mill Global` and `Mill Lends` are empty without the look at the `#if`; with a
    /// look at every variable instead of the name's, `Mill Others` is `Unknown`.
    #[test]
    fn a_name_the_setters_routine_does_not_declare() {
        let last = |src: &str| editable_setters(&al_syntax::parse(src)).pop().unwrap();
        let mill_page = vec![EditableSetter::Page(ObjectRef::Name {
            raw: "Mill Page".into(),
            normalized_lc: "mill page".into(),
            namespace: None,
        })];
        let record = "var Sub: Record \"Mill Rec\";";
        let globals = "var Sub: Page \"Mill Page\";";
        let other = "procedure Other() var Sub: Record \"Mill Rec\"; begin end;";
        let go = |code: &str| format!("procedure Go() begin {code} end;");
        let set = go("Sub.Editable := true;");
        let rows = [
            (
                format!(
                    "pageextension 50101 \"Mill Ext\" extends \"Mill Base\" {{ {other} {set} }}"
                ),
                vec![EditableSetter::Unknown],
            ),
            (
                format!(
                    "codeunit 50103 \"Mill Scale\" {{ var Editable: Boolean; {} }}",
                    go("this.Editable := true;")
                ),
                vec![],
            ),
            (
                format!(
                    "codeunit 50104 \"Mill Mail\" {{ var Sub: Record \"Mill Rec\"; {} }}",
                    go("this.Sub.Editable := true;")
                ),
                vec![],
            ),
            // Each of these opens a page.
            (
                format!(
                    "page 50105 \"Mill Card\" {{ {} }}",
                    go("this.Editable(true);")
                ),
                vec![EditableSetter::CurrPage],
            ),
            (
                format!(
                    "codeunit 50106 \"Mill Run\" {{ {globals} {} }}",
                    go("this.Sub.Editable := true;")
                ),
                mill_page,
            ),
            (
                "pageextension 50109 \"Mill Inner\" extends \"Mill Base\" { procedure Go() var Sub: Record \"Mill Rec\"; begin this.Sub.Editable := true; end; }".to_string(),
                vec![EditableSetter::Unknown],
            ),
            // A page variable that the lowerer doesn't read hides the global record: a request page's, a local in an
            // `#if` within an `#if`, such a local of one arm of a split header, and a parameter of one arm (twice).
            (
                format!(
                    "report 50107 \"Mill Asks\" {{ requestpage {{ {globals} trigger OnOpenPage() begin Sub.Editable := true; end; }} {record} }}"
                ),
                vec![EditableSetter::Unknown],
            ),
            (
                format!(
                    "codeunit 50108 \"Mill Nests\" {{ {record}\nprocedure Go()\nvar A: Integer;\n#if X\n#if Y\nSub: Page \"Mill Page\";\n#endif\n#endif\nbegin Sub.Editable := true; end; }}"
                ),
                vec![EditableSetter::Unknown],
            ),
            (
                format!(
                    "codeunit 50110 \"Mill Arms\" {{ {record}\n#if X\nprocedure Go()\nvar A: Integer;\n#else\nprocedure Go(B: Integer)\nvar A: Integer;\n#if Y\n#if Z\nSub: Page \"Mill Page\";\n#endif\n#endif\n#endif\nbegin Sub.Editable := true; end; }}"
                ),
                vec![EditableSetter::Unknown],
            ),
            (
                format!(
                    "codeunit 50113 \"Mill Splits\" {{ {record}\n#if X\nprocedure Go()\n#else\nprocedure Go(Sub: Page \"Mill Page\")\n#endif\nbegin Sub.Editable := true; end; }}"
                ),
                vec![EditableSetter::Unknown],
            ),
            (
                format!(
                    "codeunit 50111 \"Mill Params\" {{ {record}\nprocedure Go(\n#if X\nA: Integer\n#else\nSub: Page \"Mill Page\"\n#endif\n)\nbegin Sub.Editable := true; end; }}"
                ),
                vec![EditableSetter::Unknown],
            ),
            // A parse error among the locals.
            (
                format!(
                    "codeunit 50114 \"Mill Typing\" {{ {record} procedure Go() var Sub: Page \"Mill Page\" oops; begin Sub.Editable := true; end; }}"
                ),
                vec![EditableSetter::Unknown],
            ),
            // A variable with another name doesn't matter.
            (
                "page 50112 \"Mill Others\" {\nprocedure Go()\nvar\n#if X\nOther: Page \"Mill Page\";\n#endif\nbegin CurrPage.Editable := true; end; }".to_string(),
                vec![EditableSetter::CurrPage],
            ),
            // A variable of some builds: in the others the name is the page's own, or the base page's.
            (
                "page 50117 \"Mill Local\" {\nprocedure Go()\nvar\n#if X\nEditable: Boolean;\n#endif\nbegin Editable := true; end; }".to_string(),
                vec![EditableSetter::Unknown],
            ),
            (
                format!(
                    "page 50118 \"Mill Global\" {{\nvar\n#if X\nEditable: Boolean;\n#endif\nA: Integer;\n{} }}",
                    go("Editable := true;")
                ),
                vec![EditableSetter::Unknown],
            ),
            (
                format!(
                    "pageextension 50119 \"Mill Lends\" extends \"Mill Base\" {{\nvar\n#if X\nSub: Record \"Mill Rec\";\n#endif\nA: Integer;\n{set} }}"
                ),
                vec![EditableSetter::Unknown],
            ),
        ];
        let mut wrong = String::new();
        for (src, want) in rows {
            let got = last(&src);
            if got != want {
                wrong.push_str(&format!("{got:?} (want {want:?}): {src}\n"));
            }
        }
        assert!(wrong.is_empty(), "{wrong}");
    }

    /// ENG-1279: a part that names another page in another build: the setter reaches both.
    ///
    /// DISCRIMINATION: take the first control of the name and the second page stays closed for certain.
    #[test]
    fn a_part_setter_reaches_the_page_of_every_build() {
        let g = graph_of(
            r#"page 50880 "PU New Lines" { SourceTable = "PU Rec"; Editable = false; }
page 50881 "PU Old Lines" { SourceTable = "PU Rec"; Editable = false; }
page 50882 "PU No Lines" { SourceTable = "PU Rec"; Editable = false; }
page 50883 "PU Host"
{
    layout
    {
        area(Content)
        {
#if CLEAN
            part(Lines; "PU New Lines") { }
#else
            part(Lines; "PU Old Lines") { }
#endif
        }
    }
    trigger OnOpenPage()
    begin
        CurrPage.Lines.Page.Editable := true;
    end;
}
"#,
        );
        let certain = |name: &str| blocks_of(&g, name).certain != 0;
        assert_eq!(
            ["PU New Lines", "PU Old Lines", "PU No Lines"].map(certain),
            [false, false, true]
        );
    }

    /// ENG-1186: a setter in the body that a split header's objects share is each one's.
    #[test]
    fn a_shared_bodys_setter_is_every_copys() {
        let src = r#"#if A
pageextension 50101 "S Ext" extends "S One"
#else
pageextension 50101 "S Ext" extends "S Two"
#endif
{
    trigger OnOpenPage()
    begin
        CurrPage.Editable(true);
    end;
}
"#;
        let got = editable_setters(&al_syntax::parse(src));
        assert_eq!(got, vec![vec![EditableSetter::CurrPage]; 2]);
    }

    /// One-app graph of `src` (the extraction the program build runs).
    fn graph_of(src: &str) -> ProgramGraph {
        use crate::program::graph::ObjectIndex;
        use crate::program::node::AppRegistry;
        use crate::program::node_extract::extract_nodes;
        use crate::snapshot::{AppId, TrustTier};
        let mut apps = AppRegistry::default();
        let app = apps.intern(&AppId {
            guid: String::new(),
            name: "PU".into(),
            publisher: "T".into(),
            version: "1.0.0.0".into(),
        });
        let (mut objects, mut routines) = (Vec::new(), Vec::new());
        extract_nodes(
            app,
            &al_syntax::parse(src),
            TrustTier::Workspace,
            &mut objects,
            &mut routines,
        );
        objects.sort_by(|a, b| a.id.cmp(&b.id));
        routines.sort_by(|a, b| a.id.cmp(&b.id));
        let obj_index = ObjectIndex::build(&objects);
        ProgramGraph {
            apps,
            objects: objects.into(),
            routines: routines.into(),
            obj_index,
            ..Default::default()
        }
    }

    fn blocks_of(g: &ProgramGraph, name: &str) -> PageUiBlocks {
        let id = &g
            .objects
            .iter()
            .find(|o| o.name.as_str() == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .id;
        (page_ui_blocks(g, false).get(id).copied()).unwrap_or_default()
    }

    /// The setters reach the pages they name, a page extension's `CurrPage`
    /// its base page, and only those pages' `Editable = false` blocks become
    /// candidates; an undeclared receiver makes every page's a candidate.
    #[test]
    fn a_setter_makes_only_its_pages_editable_blocks_candidates() {
        let pages = r#"page 50850 "PU Read Only Page" { SourceTable = "PU Rec"; Editable = false; }
page 50855 "PU Read Only Set Page" { SourceTable = "PU Rec"; Editable = false; }
page 50858 "PU Read Only Ext Page" { SourceTable = "PU Rec"; Editable = false; InsertAllowed = false; }
pageextension 50859 "PU Read Only Ext" extends "PU Read Only Ext Page"
{
    trigger OnOpenPage()
    begin
        CurrPage.Editable(true);
    end;
}
codeunit 50865 "PU Run Read Only Set"
{
    trigger OnRun()
    var
        P: Page "PU Read Only Set Page";
    begin
        P.Editable(true);
        P.Run();
    end;
}
"#;
        let g = graph_of(pages);
        let edits = op::INSERT | op::MODIFY | op::RENAME | op::VALIDATE;
        assert_eq!(blocks_of(&g, "PU Read Only Page").certain, edits);
        assert_eq!(blocks_of(&g, "PU Read Only Set Page").candidate, edits);
        assert_eq!(blocks_of(&g, "PU Read Only Set Page").certain, 0);
        let ext = blocks_of(&g, "PU Read Only Ext Page");
        assert_eq!(
            (ext.certain, ext.candidate),
            (op::INSERT, op::MODIFY | op::RENAME | op::VALIDATE),
            "InsertAllowed stays certain beside a runtime Editable"
        );
        let g = graph_of(&format!(
            "{pages}codeunit 50870 \"PU Any\" {{ trigger OnRun() begin Undeclared.Editable(true); end; }}\n"
        ));
        assert_eq!(blocks_of(&g, "PU Read Only Page").candidate, edits);
    }

    /// ENG-828: a page extension's `modify(Lines) { Visible = ...; }` is not the
    /// `Lines` control: the extension's `CurrPage.Lines.Page.Editable(true)` still
    /// reaches the base page's part page.
    #[test]
    fn a_part_setter_skips_a_visible_override() {
        let src = r#"page 50880 "PU Part Page" { SourceTable = "PU Rec"; Editable = false; }
page 50883 "PU Other Page" { SourceTable = "PU Rec"; Editable = false; }
page 50881 "PU Host Page"
{
    SourceTable = "PU Rec";
    layout { area(Content) { part(Lines; "PU Part Page") { } } }
}
pageextension 50882 "PU Host Ext" extends "PU Host Page"
{
    layout { modify(Lines) { Visible = true; } }
    trigger OnOpenPage()
    begin
        CurrPage.Lines.Page.Editable(true);
    end;
}
"#;
        let g = graph_of(src);
        let ext = g
            .objects
            .iter()
            .find(|o| o.name.as_str() == "PU Host Ext")
            .expect("ext");
        assert!(
            ext.page_controls
                .iter()
                .any(|c| c.kind == PageControlKind::VisibleOverride),
            "precondition: the extension carries the override"
        );
        let edits = op::INSERT | op::MODIFY | op::RENAME | op::VALIDATE;
        assert_eq!(blocks_of(&g, "PU Part Page").candidate, edits);
        // Not "any page": an unresolved setter would make this one a candidate too.
        assert_eq!(blocks_of(&g, "PU Other Page").candidate, 0);
        assert_eq!(blocks_of(&g, "PU Other Page").certain, edits);
    }

    /// ENG-246: a local named `CurrPage` (alc 18.0.41 compiles `CurrPage: Page "X"` in a page trigger) is that
    /// page, not the current one: its setter makes the named page's blocks candidates and leaves the current
    /// page's certain.
    #[test]
    fn a_local_named_currpage_is_the_page_it_declares() {
        let src = r#"page 50880 "PU Shadow Target" { SourceTable = "PU Rec"; Editable = false; }
page 50881 "PU Shadow" { SourceTable = "PU Rec"; Editable = false;
    trigger OnOpenPage()
    var
        CurrPage: Page "PU Shadow Target";
    begin
        CurrPage.Editable(true);
    end;
}
"#;
        let g = graph_of(src);
        let edits = op::INSERT | op::MODIFY | op::RENAME | op::VALIDATE;
        let (own, target) = (
            blocks_of(&g, "PU Shadow"),
            blocks_of(&g, "PU Shadow Target"),
        );
        assert_eq!(
            (
                (own.certain, own.candidate),
                (target.certain, target.candidate)
            ),
            ((edits, 0), (0, edits))
        );
        // ENG-246 (Fable r2 N2): a named return value `CurrPage` is the page it declares too (alc 18.0.41), so the
        // current page's blocks stay certain.
        let src = r#"page 50882 "PU Ret Target" { SourceTable = "PU Rec"; Editable = false; }
page 50883 "PU Ret" { SourceTable = "PU Rec"; Editable = false;
    procedure P() CurrPage: Page "PU Ret Target"
    begin
        CurrPage.Editable(true);
    end;
}
"#;
        let g = graph_of(src);
        let own = blocks_of(&g, "PU Ret");
        assert_eq!((own.certain, own.candidate), (edits, 0));
    }

    /// A property blocks only when every `#if` arm writes it `false`.
    #[test]
    fn a_property_with_a_true_arm_blocks_nothing() {
        let src = "page 50101 \"S Arm\"\n{\n    SourceTable = \"S Rec\";\n#if CLEAN\n    DeleteAllowed = false;\n#else\n    DeleteAllowed = true;\n#endif\n    ModifyAllowed = false;\n}\n";
        let f = al_syntax::parse(src);
        let d = PageUiDecl::from_properties(&f.objects[0]);
        assert!(!d.delete_false, "{d:?}");
        assert!(d.modify_false, "{d:?}");
    }

    /// `Editable = false` does not block delete (Microsoft Learn), and a
    /// runtime setter makes its blocks candidates; `InsertAllowed = false`
    /// stays certain beside it.
    #[test]
    fn editable_blocks_edits_not_delete_and_a_setter_makes_them_candidates() {
        let b = PageUiBlocks::of(&decl(true, false, false, false), false);
        assert_eq!(
            b.certain,
            op::INSERT | op::MODIFY | op::RENAME | op::VALIDATE
        );
        assert!(!b.blocks(op::DELETE));
        let b = PageUiBlocks::of(&decl(true, true, false, false), true);
        assert_eq!(b.certain, op::INSERT);
        assert_eq!(b.candidate, op::MODIFY | op::RENAME | op::VALIDATE);
    }
}
