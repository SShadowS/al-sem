//! The edges of the callers' context walk that only MAY run what they lead to: the subscriber of a
//! table event that leaves at once for a temporary record or without `RunTrigger`, where the raising
//! operation does not settle that, a platform event that a filter text only may raise, and (down only)
//! a subscriber that is bound by hand.
//!
//! What is found over such an edge blocks a `no` and is no witness: with nothing else the answer is
//! `unknown`. Up the callers the path carries [`MAY_RUN`]; for the writes before a call
//! [`Visitor::drop_unsure`] reads the edges down from it.

use super::*;
use crate::engine::l5::op_classification::is_db_write;
use crate::engine::l5::pending_writes::Pending;
use crate::program::body::features::{FlowExpr, FlowFact, PAnchor, PCFNNode, PTempState};
use crate::program::body::node_util::strip_quotes;
use crate::program::impact_graph::sited::{Site, condition_mask};
use crate::program::model::workspace::{
    CALL_RESULT_OP_SUFFIX, FIELD_REF_OP_SUFFIX, ModelRecordOperation, PAGE_SAVE_OP_SUFFIX,
};
use crate::program::table_event_guard::{EntryExits, Leaves};

/// The ext bit (all questions): the path passed an edge that only may run.
pub(super) const MAY_RUN: u8 = 64;

/// In the place of a table: a write with no table to name (`CodeCone::unnamed_write_of`).
pub(super) const UNNAMED: &str = "";

/// Whether `call`, which leads into a page, is `Page.Run` or `Page.RunModal` with a page and either no
/// record or a `stored` one. Any other call is not judged, so `false`.
fn runs_page_on_stored(call: &PCallSite, stored: impl Fn(&PTempState) -> bool) -> bool {
    let on_page = match &call.callee {
        PCallee::ObjectRun { object_kind, .. } => object_kind == "Page",
        PCallee::Member { receiver, .. } => receiver.eq_fold_identifier("page"),
        _ => false,
    };
    on_page
        && call.platform_firm()
        && match call.argument_texts.len() {
            0 => false,
            1 => true,
            _ => call.source_temp_state_for(1).is_some_and(stored),
        }
}

/// Whether the record that the subscriber `sub` takes as `Rec` can be a stored one: its table is known and
/// not `TableType = Temporary`. The word `temporary` at a `var` parameter says nothing of what it is handed.
fn takes_stored(sub: &ModelRoutine) -> bool {
    let mut rec = (sub.record_variables.iter())
        .filter(|v| v.is_parameter && v.name.eq_fold_identifier("rec"))
        .peekable();
    rec.peek().is_some()
        && rec.all(|v| v.table_id.is_some() && v.temp_state_known_value() != Some(true))
}

/// Whether `st` only may raise its platform event. A page's event follows a trigger of the page, and
/// is as sure as that one.
pub(super) fn may_raise(g: &SitedGraph, st: &Site) -> bool {
    st.via() == "platformEvent"
        && st.conditions & condition_mask(["mayRaise"]) != 0
        && page_routine_name(g, st.to).is_none()
}

/// ENG-1262: whether `st` is an event's way to code that needs `BindSubscription` first. Never sure, also
/// right behind one: the codeunit itself, or whoever else holds it, may have unbound it.
pub(super) fn bound_by_hand(st: &Site) -> bool {
    st.conditions & condition_mask(["manualBinding"]) != 0
}

/// The call of `r` that makes the call-result operation `o`.
fn call_of<'r>(r: &'r ModelRoutine, o: &ModelRecordOperation) -> Option<&'r PCallSite> {
    let site = o.id.strip_suffix(CALL_RESULT_OP_SUFFIX)?;
    r.call_sites.iter().find(|c| c.id == site)
}

/// Whether `o` surely runs the trigger of its table, as `RunTrigger` tells a subscriber.
fn runs_trigger(r: &ModelRoutine, o: &ModelRecordOperation) -> bool {
    let argument = if o.op.eq_fold_identifier("modifyall") {
        2
    } else {
        0
    };
    let says_true = |c: &PCallSite| {
        let said = c.argument_texts.get(argument);
        said.is_some_and(|a| a.trim().eq_fold_identifier("true"))
    };
    // A `Rename` and a page's save always run it. A call result's operation holds no `RunTrigger`.
    o.run_trigger == Some(true)
        || o.op.eq_fold_identifier("rename")
        || o.id.ends_with(PAGE_SAVE_OP_SUFFIX)
        || call_of(r, o).is_some_and(says_true)
}

/// Whether each value that a statement below `n` returns is a variable that `own` takes.
fn hands_back_only(n: &PCFNNode, own: &dyn Fn(&str) -> bool) -> bool {
    let here = match n.flow.as_deref() {
        Some(FlowFact::ExitValue { expr, .. }) => matches!(expr, FlowExpr::Var(v) if own(v)),
        Some(FlowFact::Opaque) => false,
        _ => true,
    };
    let below = [&n.condition_leaves, &n.children, &n.else_children];
    here && (below.into_iter().flatten().flatten()).all(|c| hands_back_only(c, own))
}

impl Visitor<'_, '_> {
    /// Whether the step from `from` up over `site` is over an edge that only may run.
    pub(super) fn only_may_run(&self, from: WalkState, site: SiteIx) -> bool {
        let st = &self.cx.g.sites()[site as usize];
        may_raise(self.cx.g, st)
            || self.may_exit_at(st, from.guard)
            || st.via() == "eventFlow" && self.may_leave_first(st)
    }

    /// ENG-1281: whether the subscriber that the event step `st` runs may leave first thing: whatever
    /// raised the event, or for what some raise of an event that code declares, or of a page's, hands
    /// it. The raise of a table's event is read where it happens ([`Self::may_exit_at`]).
    pub(super) fn may_leave_first(&self, st: &Site) -> bool {
        let g = self.cx.g;
        let publishers = self.ix.rows_of(g, st.from);
        let subscribers = self.ix.rows_of(g, st.to);
        let handed = |p: &&ModelRoutine| {
            let leaves = |s: &&ModelRoutine| self.leaves_for_handed(p, s, self.cx.only_physical);
            subscribers.iter().any(leaves)
        };
        self.may_always_exit(st)
            || publishers.iter().any(handed)
            || page_routine_name(g, st.from).is_some()
                && subscribers.iter().any(|s| {
                    s.table_event_exits.may_leave().0
                        && !(takes_stored(s) && self.page_is_on_stored(st.from))
                })
    }

    /// Whether the page whose event `publisher` is surely shows stored records: every copy of it is
    /// known and has no `SourceTableTemporary`, and every way into it that the graph has is a call
    /// that [`Self::opens_on_stored`]. Any other way (a page variable, which may have been given a
    /// record; an action, a part, a lookup page, a page chosen at run time) is not judged, so `false`.
    fn page_is_on_stored(&self, publisher: NodeIx) -> bool {
        let g = self.cx.g;
        let Some(Key::Routine(id)) = g.nodes.get(publisher as usize) else {
            return false;
        };
        let Some(page) = g.node_of(&Key::Object(id.object.clone())) else {
            return false;
        };
        let copies = self.page_copies(page);
        let temporary = |o: &&ModelObject| o.source_table_temporary == Some(true);
        let mut into = (g.sites_into(publisher).iter()).chain(g.sites_into(page));
        !copies.is_empty()
            && !copies.iter().any(temporary)
            && into.all(|&s| {
                let st = &g.sites()[s as usize];
                st.from == page || self.opens_on_stored(st)
            })
    }

    /// Whether `st` is `Page.Run` or `Page.RunModal` with a page and either no record or a stored one.
    fn opens_on_stored(&self, st: &Site) -> bool {
        let g = self.cx.g;
        let Some(a) = st.anchor.filter(|_| st.conf != Conf::Open) else {
            return false;
        };
        let unit = g.unit(a.unit);
        let rows = self.ix.rows_of(g, st.from);
        let stored = |r: &&ModelRoutine| {
            let Some(BodySite::Call(call)) = body_site(r, unit, &a) else {
                return false;
            };
            // Whoever runs the codeunit or opens the page decides what its implicit `Rec` is.
            let own_rec = (call.argument_bindings.iter())
                .filter(|b| b.parameter_index == 1)
                .filter_map(|b| b.source_variable_name.as_deref())
                .any(|n| {
                    (r.record_variables.iter())
                        .any(|v| v.is_implicit_rec && v.name.eq_fold_identifier(strip_quotes(n)))
                });
            runs_page_on_stored(call, |state| {
                self.is_stored(r, Some(state))
                    && match state.parameter_index {
                        // One caller that hands over a stored record is not enough here.
                        Some(i) => {
                            Self::has_left_for(r, Some(state)) || (self.cx.only_physical)(&r.id, i)
                        }
                        None => !own_rec,
                    }
            })
        };
        !rows.is_empty() && rows.iter().all(stored)
    }

    /// Whether `sub` may leave first thing for what `publisher`, an event that code declares, hands it.
    /// `stored`: whether that parameter of that routine is a stored record.
    pub(super) fn leaves_for_handed(
        &self,
        publisher: &ModelRoutine,
        sub: &ModelRoutine,
        stored: &dyn Fn(&str, u32) -> bool,
    ) -> bool {
        // Nobody reads which `RunTrigger` such an event is raised with.
        let (temporary, no_run_trigger, always) = sub.table_event_exits.may_leave();
        let mut parameters = publisher.parameters.iter();
        always
            || no_run_trigger
            || temporary
                && !(takes_stored(sub)
                    && parameters.any(|p| {
                        event_param_names_match(&p.name, "rec") && stored(&publisher.id, p.index)
                    }))
    }

    /// Whether the subscriber that the event step `st` runs may leave first thing whatever raised it.
    /// Asked of the model's rows, as the graph's own copy of the fact doesn't know a table that is
    /// `TableType = Temporary`. Without a row nobody knows that table, so one that asks a copy may.
    fn may_always_exit(&self, st: &Site) -> bool {
        let rows = self.ix.rows_of(self.cx.g, st.to);
        if rows.is_empty() {
            return EntryExits::from_bits(st.guard).may_always_leave_unread();
        }
        rows.iter().any(|r| r.table_event_exits.may_leave().2)
    }

    /// [`Self::may_exit`] for the raising site `st`. An operation that is not found settles nothing.
    fn may_exit_at(&self, st: &Site, guard: u8) -> bool {
        let exits = EntryExits::from_bits(guard);
        // Above a page nothing is sure anyway: its user may do nothing.
        if st.via() != "tableEvent" || exits.is_empty() {
            return false;
        }
        let g = self.cx.g;
        let raising = st.anchor.and_then(|a| {
            let unit = g.unit(a.unit);
            // `GetRow().Modify()` starts where the call of `GetRow` does.
            let here = |o: &ModelRecordOperation| {
                let p = &o.source_anchor;
                same_unit(&p.source_unit_id, unit)
                    && (p.start_line, p.start_column) == (a.start_line, a.start_col)
            };
            self.ix.rows_of(g, st.from).into_iter().find_map(|r| {
                if r.record_operations.iter().any(here) {
                    return Some(self.may_exit_for(r, here, exits));
                }
                body_site(r, unit, &a).map(|b| self.may_exit(r, b.id(), exits))
            })
        });
        raising.unwrap_or(true)
    }

    /// Whether a subscriber that first thing leaves for `exits` may do so for what `r` raises at `site`.
    pub(super) fn may_exit(&self, r: &ModelRoutine, site: &str, exits: EntryExits) -> bool {
        let at = statement_site(site);
        self.may_exit_for(r, |o| statement_site(&o.id) == at, exits)
    }

    /// [`Self::may_exit`] for the operations of `r` that `raises` picks.
    fn may_exit_for(
        &self,
        r: &ModelRoutine,
        raises: impl Fn(&ModelRecordOperation) -> bool,
        exits: EntryExits,
    ) -> bool {
        let (temporary, no_run_trigger, always) = exits.may_leave();
        let mut ops = r.record_operations.iter().filter(|o| raises(o)).peekable();
        let settled = ops.peek().is_some()
            && ops.all(|o| {
                (!temporary || self.on_stored(r, o)) && (!no_run_trigger || runs_trigger(r, o))
            });
        always || (temporary || no_run_trigger) && !settled
    }

    /// Whether `o` of `r` surely works on a stored record.
    fn on_stored(&self, r: &ModelRoutine, o: &ModelRecordOperation) -> bool {
        let state = o.temp_state.get(r);
        if state.is_none_or(|t| t.kind != "unknown") {
            return self.is_stored(r, state);
        }
        !r.names_opaque
            && o.table_id.is_some()
            && if o.id.ends_with(CALL_RESULT_OP_SUFFIX) {
                self.returns_stored(r, o)
            } else {
                o.receiver_is_record_ref && self.opened_stored(r, o)
            }
    }

    /// Whether a record of `r` with the temp state `state` is surely a stored one.
    fn is_stored(&self, r: &ModelRoutine, state: Option<&PTempState>) -> bool {
        state.is_none_or(|t| t.kind != "unknown")
            && (Self::has_left_for(r, state)
                || Handed::of(state, &r.id, Some(self.cx.handed)) == Handed::Physical)
    }

    /// Whether `r`, a subscriber, has left for a temporary `Rec` and `state` is that record's: it goes on
    /// with a stored one.
    fn has_left_for(r: &ModelRoutine, state: Option<&PTempState>) -> bool {
        let has_left = match (r.table_event_exits).leaves_for(EntryExits::TEMPORARY_REC) {
            Leaves::Surely => true,
            // One that only may leave can go on with a temporary record.
            Leaves::Maybe | Leaves::No => false,
        };
        has_left
            && state
                .and_then(|t| t.parameter_index)
                .and_then(|i| r.parameters.iter().find(|p| p.index == i))
                .is_some_and(|p| p.name.eq_fold_identifier("rec"))
    }

    /// Whether `o`, an operation on a RecordRef or its field, works on a stored record: each `Open` of
    /// `r` opens the table itself, and each `GetTable` takes a stored record.
    fn opened_stored(&self, r: &ModelRoutine, o: &ModelRecordOperation) -> bool {
        use crate::program::model::recref_alias::{RecRefBind, bind_sites};
        // Only a RecordRef whose every binding is known has a table, a FieldRef's too.
        let known = o.id.ends_with(FIELD_REF_OP_SUFFIX)
            || (r.recordref_bindings.iter())
                .any(|(name, _)| event_param_names_match(name, &o.record_variable_name));
        let stored = |name: &String| {
            let mut vars = (r.record_variables.iter())
                .filter(|v| event_param_names_match(&v.name, name))
                .peekable();
            vars.peek().is_some() && vars.all(|v| self.is_stored(r, Some(&v.temp_state)))
        };
        let binds = bind_sites(r);
        let mut binds = (binds.iter())
            .filter_map(|b| match b.how {
                RecRefBind::Open => {
                    let temporary = b.args.get(1);
                    Some(temporary.is_none_or(|t| t.trim().eq_fold_identifier("false")))
                }
                RecRefBind::GetTable => Some(b.args.first().is_some_and(stored)),
                RecRefBind::Get | RecRefBind::Close => None,
            })
            .peekable();
        known && r.varying_line.is_none() && binds.peek().is_some() && binds.all(|ok| ok)
    }

    /// Whether the function whose result `o` works on hands back a stored record: it is known, does not
    /// declare the result `temporary`, has no record of that table that may be a temporary one, and each
    /// `exit(..)` hands back such a record by its name. Not known: what BC makes of a temporary record in
    /// `exit(..)`, an array's element or another function's result.
    fn returns_stored(&self, r: &ModelRoutine, o: &ModelRecordOperation) -> bool {
        use crate::program::model::workspace::declares_temporary;
        let start = |a: &PAnchor| (a.start_line, a.start_column);
        let end = |a: &PAnchor| (a.end_line, a.end_column);
        let whole = &o.source_anchor;
        // `A().B().Modify()`: the longest call that starts there and ends before the operation does.
        let calls = r.call_sites.iter().filter(|c| {
            let a = &c.source_anchor;
            a.source_unit_id == whole.source_unit_id
                && start(a) == start(whole)
                && end(a) < end(whole)
        });
        let Some(call) = calls.max_by_key(|c| end(&c.source_anchor)) else {
            return false;
        };
        let stored = |f: &ModelRoutine| {
            let vars: Vec<_> = (f.record_variables.iter())
                .filter(|v| v.table_id.as_deref() == o.table_id.as_deref())
                .collect();
            let own = |name: &str| vars.iter().any(|v| event_param_names_match(&v.name, name));
            f.return_type
                .as_deref()
                .is_some_and(|t| !declares_temporary(t))
                && !vars.is_empty()
                && (vars.iter()).all(|v| v.temp_state_known_value() == Some(false))
                && !f.names_opaque
                && f.varying_line.is_none()
                && (f.statement_tree.as_deref()).is_some_and(|t| hands_back_only(t, &own))
        };
        let mut edges = (self.ix.model.calls.kept_edges().iter())
            .filter(|e| e.from == r.id && e.callsite_id == call.id)
            .peekable();
        // Without the last call's parentheses that call may be none of these.
        o.record_variable_name.ends_with(')')
            && edges.peek().is_some()
            && edges.all(|e| match &e.target {
                CallTarget::One(to) => self.ix.by_id.get(to.as_str()).is_some_and(|f| stored(f)),
                // Which function hands the record back is not known.
                CallTarget::OneOf { .. } | CallTarget::NotKnown => false,
            })
    }

    /// The blocker in place of a witness found over an edge that only may run.
    pub(super) fn block_may_run(&mut self, key: String, what: String, at: Option<(String, u32)>) {
        self.block(
            "effects-incomplete",
            format!("{key}|may"),
            // Not "only": there may be another way, over a call whose target is not known.
            format!(
                "{what}; one way found goes through an event that may not run the code behind it"
            ),
            at,
        );
    }

    /// Takes from `p`, what `r` has pending after the sites of `before`, the tables that are written
    /// only over an edge that only may run, and returns the first of them.
    pub(super) fn drop_unsure(
        &self,
        r: &ModelRoutine,
        before: &Before,
        facts: &CallerFacts,
        pcx: &PendingCtx<'_>,
        p: &mut Pending,
    ) -> Option<String> {
        let ran = |id: &str| before.sites.contains(statement_site(id));
        let unsure = |t: &String| {
            let own = r.record_operations.iter().any(|o| {
                ran(&o.id)
                    && is_db_write(&o.op)
                    && o.table_id.as_ref() == Some(t)
                    && Handed::of(o.temp_state.get(r), &r.id, Some(self.cx.handed))
                        == Handed::Physical
            });
            let mut writers = (facts.fwd.iter())
                .filter(|run| {
                    run.0.as_deref().is_some_and(ran)
                        && self.code_writes(&run.1, t)
                        && self.writes_stored(r, run, t, pcx)
                })
                .peekable();
            let sure = |(site, id): &(Option<String>, String)| {
                self.sure_write(facts, site.as_deref().unwrap_or_default(), id, t)
            };
            !own && writers.peek().is_some() && !writers.any(sure)
        };
        let (gone, kept) = std::mem::take(&mut p.tables).into_iter().partition(unsure);
        p.tables = kept;
        let gone: BTreeSet<String> = gone;
        gone.into_iter().next()
    }

    /// Whether what `run` of `r` writes in `table` stays open and is no write on a record that `r` hands
    /// over and that may be a temporary one.
    fn writes_stored(
        &self,
        r: &ModelRoutine,
        run: &(Option<String>, String),
        table: &str,
        pcx: &PendingCtx<'_>,
    ) -> bool {
        let row = self.ix.by_id.get(run.1.as_str()).copied();
        let call = (r.call_sites.iter()).find(|c| run.0.as_ref() == Some(&c.id));
        !call.is_some_and(|c| is_checked_run(c, row))
            && call.zip(row).is_none_or(|(c, row)| {
                let handed = written_through_arguments(r, c, row, pcx);
                handed.get(table).is_none_or(|h| *h == Handed::Physical)
            })
    }

    /// Whether `site` of a caller surely runs `id`, and that code surely writes `table`.
    pub(super) fn sure_write(
        &self,
        facts: &CallerFacts,
        site: &str,
        id: &str,
        table: &str,
    ) -> bool {
        let edge = (Some(site.to_string()), id.to_string());
        !facts.may.contains(&edge) && self.surely_writes(id, table)
    }

    /// What `id`'s code writes on a way with no edge that only may run, as shown: the first such table,
    /// else such a write with no table to name. Only a table that `counts`.
    pub(super) fn surely_written(&self, id: &str, counts: impl Fn(&str) -> bool) -> Option<String> {
        let cone = self.cx.cone_derived;
        let tables = cone.code_only().physical_write_ids_of(id);
        let tables: BTreeSet<&str> = tables.map(|i| cone.resolve_res(i)).collect();
        let named = (tables.into_iter()).find(|t| counts(t) && self.surely_writes(id, t));
        let unnamed = || self.unnamed_write_of(id).filter(|w| w.1);
        named
            .map(|t| self.ix.table(t).to_string())
            .or_else(|| unnamed().map(|w| w.0.to_string()))
    }

    fn code_writes(&self, id: &str, table: &str) -> bool {
        let cone = self.cx.cone_derived;
        let code = cone.code_only();
        if table == UNNAMED {
            return code.unnamed_write_of(id).is_some_and(|w| w.1);
        }
        code.physical_write_ids_of(id)
            .any(|i| cone.resolve_res(i) == table)
    }

    /// Whether routine `id`, whose code writes `table` (or [`UNNAMED`]), does so on a way with no edge
    /// that only may run.
    pub(super) fn surely_writes(&self, id: &str, table: &str) -> bool {
        let key = (id.to_string(), table.to_string());
        // Not locked while it searches: another question may ask meanwhile.
        if let Some(known) = self.cx.sure_writes.get(&key) {
            return known;
        }
        let sure = self.code_writes(id, table) && self.finds_sure_write(id, table);
        self.cx.sure_writes.keep(key, sure);
        sure
    }

    /// Whether `r` has a write of `table` (or a sure one with no table to name) of its own.
    fn writes_itself(&self, r: &ModelRoutine, table: &str) -> bool {
        let mut writes = r.record_operations.iter().filter(|o| is_db_write(&o.op));
        if table == UNNAMED {
            let stored = |o: &ModelRecordOperation| {
                let known = o.temp_state.get(r).and_then(PTempState::known_value);
                o.table_id.is_none() && known == Some(false)
            };
            return writes.any(stored) || r.call_sites.iter().any(store_write_site);
        }
        writes.any(|o| {
            o.table_id.as_deref() == Some(table)
                && Handed::of(o.temp_state.get(r), &r.id, Some(self.cx.handed)) != Handed::Temporary
        })
    }

    /// The sure edges first, then those behind an edge that only may run. A write that is found over
    /// neither counts as before: the graph does not show where it is.
    fn finds_sure_write(&self, id: &str, table: &str) -> bool {
        let (g, ix) = (self.cx.g, self.ix);
        let start = ix.by_id.get(id).map(|r| &r.stable_routine_id);
        let mut todo = start.map_or_else(Vec::new, |s| g.nodes_with_stable_id(s));
        let (mut later, mut sure) = (Vec::new(), true);
        let mut seen: HashSet<NodeIx> = HashSet::new();
        loop {
            let Some(n) = todo.pop() else {
                if later.is_empty() {
                    return true;
                }
                (todo, sure) = (std::mem::take(&mut later), false);
                continue;
            };
            if !seen.insert(n) {
                continue;
            }
            let rows = ix.rows_of(g, n);
            // Behind such an edge only code that writes the table is entered.
            if !sure && !rows.is_empty() || rows.iter().any(|r| self.writes_itself(r, table)) {
                return sure;
            }
            for &s in ix.sites_from(n) {
                let st = &g.sites()[s as usize];
                if matches!(st.boundary, Boundary::Background | Boundary::Open) {
                    continue;
                }
                // The event itself has no code; its subscribers have.
                let next: Vec<(NodeIx, bool)> = if st.via() == "tableEvent" {
                    (ix.sites_from(st.to).iter())
                        .map(|&x| &g.sites()[x as usize])
                        .filter(|x| x.guard & st.guard == 0)
                        .map(|x| {
                            let may = bound_by_hand(x)
                                || self.may_exit_at(st, x.guard)
                                || self.may_always_exit(x);
                            (x.to, may)
                        })
                        .collect()
                } else {
                    let may = st.via() == "eventFlow" && self.may_leave_first(st);
                    // ENG-1243: some build runs another overload.
                    let by_build = g.is_by_build_call(s);
                    let may = may || may_raise(g, st) || bound_by_hand(st) || by_build;
                    vec![(st.to, may)]
                };
                let opened = &ix.model.calls.platform_sites;
                for (to, may) in next {
                    let into = ix.rows_of(g, to);
                    // What it writes on the record it is handed depends on the build (ENG-1227).
                    let may = may
                        || (rows.iter())
                            .any(|r| into.iter().any(|t| opened.only_opened(&r.id, &t.id)));
                    if into.is_empty() || into.iter().any(|r| self.code_writes(&r.id, table)) {
                        // In the second pass every way is behind such an edge.
                        let list = if may && sure { &mut later } else { &mut todo };
                        list.push(to);
                    }
                }
            }
        }
    }
}

impl<'a> Visitor<'a, '_> {
    /// The sites of [`Visitor::write_sites`] but those that write only over an edge that only may run, or
    /// only on a record that `r` hands over and that may be a temporary one.
    pub(super) fn sure_write_sites(&mut self, n: NodeIx, r: &'a ModelRoutine) -> BTreeSet<&'a str> {
        let facts = self.caller_facts(n, r);
        let mut sites = self.write_sites(r);
        let pcx = PendingCtx {
            fwd: &HashMap::new(),
            routines: &self.ix.by_id,
            summaries: self.cx.summaries,
            cone_derived: self.cx.cone_derived,
            collided: &self.ix.collided,
            clean: None,
            unknown: self.cx.unknown,
            passed: Some(self.cx.handed),
            buffers: None,
            wants_keyword: true,
        };
        sites.retain(|&site| {
            let at = |id: &str| statement_site(id) == site;
            let own = (r.record_operations.iter()).any(|o| {
                let temporary =
                    crate::program::body::features::temp_state_suppresses(o.temp_state.get(r));
                at(&o.id) && is_db_write(&o.op) && !temporary
            }) || (r.call_sites.iter()).any(|c| at(&c.id) && store_write_site(c));
            let mut runs = (facts.fwd.iter())
                .filter(|w| w.0.as_deref().is_some_and(at) && self.cone_write(&w.1).is_some())
                .peekable();
            let surely = |w: &(Option<String>, String)| {
                let stored = |t: &str| self.writes_stored(r, w, t, &pcx);
                !facts.may.contains(w) && self.surely_written(&w.1, stored).is_some()
            };
            own || runs.peek().is_none() || runs.any(surely)
        });
        sites
    }
}

#[cfg(test)]
#[path = "callers_may_edges_tests.rs"]
mod tests;
