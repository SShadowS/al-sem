//! ENG-1014: the calls al-sem could not decide, by the procedures they may run.
//!
//! A bare call in a page or report trigger goes to a procedure of the record's table before one of the
//! object itself. When the app of that table is not loaded, nothing says whether the table has one, so the
//! call has no target: no edge in the call graph and no candidate. Such a call is not "no call". Nor is one
//! whose name an `#if` chooses. A reader that says nobody calls a routine asks here first (d14, d32,
//! `alsem events contract`, `explain`).
//!
//! A call to an object of another app goes to that app, also when the routine is outside the model or the
//! app is not loaded: none of those is here. But a call on a page or report whose app is not loaded may go
//! to a procedure of an extension the project itself declares.

use std::collections::{BTreeSet, HashMap, HashSet};

use al_syntax::{IdentifierFoldExt, fold_identifier};

use crate::program::body::features::{PCallSite, PCallee};
use crate::program::body::node_util::strip_quotes;
use crate::program::body::scope::unescape_al_identifier;
use crate::program::model::calls::{CallEdge, CallTarget, ExternalTypeRef, UnknownReason};
use crate::program::model::taxonomy::{DispatchKind, Resolution};
use crate::program::model::workspace::{Model, ModelObject, ModelRoutine};
use crate::program::node_extract::ObjectRef;
use crate::program::resolve::receiver::{ParsedType, classify_type_text};

pub(crate) struct UndecidedCalls<'a> {
    model: &'a Model,
    /// The id of each call without a target -> the edges that say so.
    undecided: HashMap<&'a str, Vec<&'a CallEdge>>,
    /// A folded name -> each such call that names it, and each call whose `#if` does, with the caller's row.
    by_name: HashMap<String, Vec<(&'a ModelRoutine, &'a PCallSite)>>,
    /// ENG-1243: the overloads of each call that may mean one of several.
    one_of_several: HashSet<&'a str>,
}

/// The page or report of another app that the call of `e` is made on.
fn page_or_report(e: &CallEdge) -> Option<&ExternalTypeRef> {
    let object =
        (e.external_type_ref.as_ref()).filter(|_| e.resolution == Resolution::ExternalTarget);
    object.filter(|t| matches!(t.kind.as_str(), "Page" | "Report"))
}

/// Whether two references, or a reference and a name, may mean one object. A number is not compared.
fn may_be_same(a: &str, b: &str) -> bool {
    let number = |s: &str| s.parse::<i64>().is_ok();
    number(a)
        || number(b)
        || unescape_al_identifier(a).eq_fold_identifier(&unescape_al_identifier(b))
}

/// The name of the object `o` extends, or its own.
fn base_name(o: &ModelObject) -> &str {
    o.extends_target_name.as_deref().unwrap_or(&o.name)
}

impl<'a> UndecidedCalls<'a> {
    pub(crate) fn of(model: &'a Model) -> Self {
        // The calls that run a procedure al-sem found in another app.
        let found: HashSet<&str> = (model.calls.external_targets.iter())
            .map(|t| t.callsite_id.as_str())
            .collect();
        let edges = (model.calls.kept_edges().iter()).filter(|e| match e.resolution {
            // Not the triggers a platform call may run (`CurrPage.Update(true)`): an edge beside the
            // call's own.
            Resolution::Unknown(_) => e.dispatch_kind != DispatchKind::ImplicitTrigger,
            // ENG-1222: every procedure it may run may be absent from the build.
            Resolution::Ambiguous => match &e.target {
                CallTarget::OneOf { ids, .. } => ids.is_empty(),
                CallTarget::One(_) | CallTarget::NotKnown => true,
            },
            _ => page_or_report(e).is_some() && !found.contains(e.callsite_id.as_str()),
        });
        let mut undecided: HashMap<&str, Vec<&CallEdge>> = HashMap::new();
        for e in edges {
            undecided.entry(&e.callsite_id).or_default().push(e);
        }
        let mut by_name: HashMap<String, Vec<_>> = HashMap::new();
        for r in &model.workspace.routines {
            for cs in &r.call_sites {
                // ENG-1186: nor is any call known where the names mean something else in another build.
                if !undecided.contains_key(cs.id.as_str())
                    && cs.varying_names().is_empty()
                    && r.names_vary.is_none()
                {
                    continue;
                }
                // A call that holds an `#if` may name something else in another build.
                let mut names: BTreeSet<String> = cs.varying_names().iter().cloned().collect();
                if let PCallee::Bare { name } | PCallee::Member { method: name, .. } = &cs.callee {
                    names.insert(fold_identifier(strip_quotes(name)));
                }
                for name in names {
                    by_name.entry(name).or_default().push((r, cs));
                }
            }
        }
        let one_of_several = (model.calls.kept_edges().iter())
            // ENG-1227: an open table event is no call, as a certain one is none.
            .filter(|e| e.dispatch_kind != DispatchKind::TableEvent)
            .flat_map(|e| match &e.target {
                CallTarget::OneOf { ids, .. } => ids.as_slice(),
                CallTarget::One(_) | CallTarget::NotKnown => &[],
            })
            .map(String::as_str)
            .collect();
        Self {
            model,
            undecided,
            by_name,
            one_of_several,
        }
    }

    /// The undecided calls that may run `to`, with the caller's row of each.
    pub(crate) fn to(
        &self,
        to: &ModelRoutine,
    ) -> impl Iterator<Item = (&'a ModelRoutine, &'a PCallSite)> {
        self.by_name
            .get(&fold_identifier(strip_quotes(&to.name)))
            .into_iter()
            .flatten()
            .copied()
            .filter(move |(from, cs)| self.fits(from, cs, to))
    }

    /// Whether an undecided call may run `to`, or one that means one of several overloads.
    pub(crate) fn may_call(&self, to: &ModelRoutine) -> bool {
        self.one_of_several.contains(to.id.as_str()) || self.to(to).next().is_some()
    }

    /// Whether the call `cs` in `from`, which names `to`, can be one to it: by the object it can name
    /// and the number of arguments. When nothing here rules it out, it can.
    fn fits(&self, from: &ModelRoutine, cs: &PCallSite, to: &ModelRoutine) -> bool {
        let own = from.object_id == to.object_id;
        let local = to.widest_access() == Some("local");
        if from.app_guid != to.app_guid || (!own && local) {
            return false;
        }
        // An `#if` can change the arguments and the object too. A call it splits (`#if X A(1, #else B(1,
        // #endif 2)`) may have the target of one arm, or none that fits: the routines the arms name are in
        // `expression_called`.
        if !cs.varying_names().is_empty() {
            return self.undecided.contains_key(cs.id.as_str())
                || self.model.calls.expression_called.contains(&to.id);
        }
        if cs.argument_texts.len() != to.parameters.len() {
            return false;
        }
        // The compiler takes a `local` procedure from a bare call and from `this`, from nothing else (AL0161).
        if let PCallee::Member { receiver, .. } = &cs.callee
            && local
            && !receiver.eq_fold_identifier("this")
        {
            return false;
        }
        if from.names_vary.is_some() {
            return true;
        }
        let edges = self.undecided.get(cs.id.as_str());
        (edges.into_iter().flatten()).any(|e| self.object_fits(e, from, cs, to))
    }

    /// Whether `is` holds for the object of `r`, in some build: an `#if` can give it two rows. An object
    /// that is not in the model may be anything.
    fn some_row(&self, r: &ModelRoutine, is: impl Fn(&ModelObject) -> bool) -> bool {
        let mut rows = (self.model.workspace.objects.iter())
            .filter(|o| o.id == r.object_id)
            .peekable();
        rows.peek().is_none() || rows.any(is)
    }

    /// Whether the call `cs` in `from`, which has no target by `e`, can name the object of `to`.
    fn object_fits(
        &self,
        e: &CallEdge,
        from: &ModelRoutine,
        cs: &PCallSite,
        to: &ModelRoutine,
    ) -> bool {
        let extension_of = to.object_type.strip_suffix("Extension");
        // An object of another app has no procedure of this one but those of its extensions here.
        if let Some(object) = page_or_report(e) {
            return extension_of == Some(object.kind.as_str())
                && self.some_row(to, |o| may_be_same(&object.name, base_name(o)));
        }
        // An interface nobody implements here: a codeunit that implements another one may still be meant (an
        // app that is not loaded can derive that one from this).
        if e.resolution == Resolution::Unknown(UnknownReason::InterfaceNoImpl) {
            return to.object_type == "Codeunit"
                && self.some_row(to, |o| o.implements_interfaces.as_deref() != Some(&[]));
        }
        let of_table = matches!(to.object_type.as_str(), "Table" | "TableExtension");
        let PCallee::Member { receiver, .. } = &cs.callee else {
            // The object itself, the one it extends or another extension of that one, the record's table,
            // or what a `with` names.
            return from.object_id == to.object_id
                || of_table
                || cs.under_with()
                || (from.object_type.strip_suffix("Extension")).is_some_and(|base| {
                    (extension_of == Some(base) || to.object_type == base)
                        && self.some_row(from, |f| {
                            self.some_row(to, |o| may_be_same(base_name(f), base_name(o)))
                        })
                });
        };
        let receiver = strip_quotes(receiver);
        let declared =
            (from.variables).find(|v| strip_quotes(&v.name).eq_fold_identifier(receiver));
        let table = match declared.map(|v| classify_type_text(&v.declared_type)) {
            Some(ParsedType::Record { table_ref }) => table_ref,
            None if ["Rec", "xRec"]
                .iter()
                .any(|r| r.eq_fold_identifier(receiver)) =>
            {
                return of_table;
            }
            _ => return true,
        };
        // The record's table or an extension of it.
        of_table
            && self.some_row(to, |o| match &table {
                ObjectRef::Id(n) => o.extends_target_name.is_some() || *n == o.object_number,
                ObjectRef::Name { raw, .. } => may_be_same(raw, base_name(o)),
            })
    }
}
