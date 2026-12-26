//! Which dependency routines a cross-app analysis needs (engine-switch S8.2; spec
//! S8, "demand policy").
//!
//! A workspace's findings can depend only on routines its own code can reach, and
//! on the code around the dependency events it subscribes to. Everything else in a
//! dependency (most of the Base Application) can neither produce a kept finding nor
//! change one, so the cross-app model leaves it out.
//!
//! - **Forward**: from every primary-app routine, every routine an edge reaches —
//!   calls, runs, implicit triggers, and the subscribers of an event a reached
//!   publisher raises (the program report's event-flow edges run publisher ->
//!   subscriber), the platform table events a record op raises included (F1,
//!   `EdgeKind::TableEvent`), and (ENG-691) a builtin's or a page run's platform event
//!   (`EdgeKind::PlatformEvent`) and a test's handlers (`EdgeKind::TestHandler`).
//!   Not a background start (F3): its codeunit runs in another session, which no
//!   detector follows.
//! - **Reverse**: for every dependency publisher a PRIMARY routine subscribes to,
//!   the publisher and each routine that calls it (the "raiser": d43 reads its
//!   IsHandled guard and the writes behind it); both then continue forward, so the
//!   publisher's other subscribers (d44) and the raiser's callees join. A record op
//!   raising a platform table event is not such a raiser (see the edge loop).
//! - A record operation the site facts carry instead of the edge (a call
//!   result's, ENG-12, `GetRef().Modify(true)`; a FieldRef's `Validate`,
//!   ENG-06) reaches its triggers as a call and its table events as one; a page
//!   run's parts' triggers (ENG-828, `part_triggers`) are reached as triggers too.

use std::collections::{HashMap, HashSet};

use crate::fxhash::FxHashMap;

use crate::program::graph::ProgramGraph;
use crate::program::node::{AppRef, ObjectNodeId, RoutineNodeId};
use crate::program::resolve::edge::{EdgeKind, Route, RouteTarget};
use crate::program::resolve::full::{FieldRefValidate, ObligationId};
use crate::program::resolved::EdgeView;

/// What [`cross_app_demand`] gives.
#[derive(Debug)]
pub struct Demand {
    pub routines: HashSet<RoutineNodeId>,
    /// ENG-1091: the demanded routines with a caller that is not: one an edge shows, or one of the same
    /// object with a call that names it and did not resolve or holds an `#if`. Ask it before "these are
    /// all its callers" of a `local` routine; any other may also be called by name from another object.
    pub callers_left_out: HashSet<RoutineNodeId>,
}

/// The demanded routines: the primary app's, and the dependency routines the rules
/// above reach. `edges` must hold every body's edges and site facts (the
/// workspace's report and `ProgramContext::resolve_dependency_bodies`,
/// `ProgramBody::edge_view`), event flow included. They are walked once.
#[must_use]
pub fn cross_app_demand(primary: AppRef, graph: &ProgramGraph, edges: EdgeView<'_>) -> Demand {
    // The record operations only the site facts carry: (triggers, table events).
    // FxHash (TLS-66): these maps over every edge were hot in the CDO build.
    let fact_routes: FxHashMap<std::borrow::Cow<'_, ObligationId>, (&[Route], &[Route])> = edges
        .site_facts
        .iter()
        .filter_map(|(ob, f)| {
            let f = f.rare();
            if let Some(cr) = &f.call_result_record {
                return Some((ob, (&cr.triggers[..], &cr.table_events[..])));
            }
            if let Some(save) = &f.page_save {
                return Some((ob, (&save.triggers[..], &save.table_events[..])));
            }
            // ENG-828: a page run's parts' triggers (never on a record operation).
            if !f.part_triggers.is_empty() {
                return Some((ob, (&f.part_triggers[..], &[][..])));
            }
            match &f.field_ref_validate {
                Some(FieldRefValidate::Decided {
                    triggers,
                    table_events,
                    ..
                }) => Some((ob, (&triggers[..], &table_events[..]))),
                _ => None,
            }
        })
        .collect();
    // Sized up front (TLS-66): at most one key per graph routine each.
    let routines = graph.routines.len();
    let mut forward: FxHashMap<&RoutineNodeId, Vec<&RoutineNodeId>> =
        FxHashMap::with_capacity_and_hasher(routines, Default::default());
    let mut callers: FxHashMap<&RoutineNodeId, Vec<&RoutineNodeId>> =
        FxHashMap::with_capacity_and_hasher(routines, Default::default());
    let mut publishers_of: FxHashMap<&RoutineNodeId, Vec<&RoutineNodeId>> = FxHashMap::default();
    for ce in edges.all_edges() {
        // A background start's target runs in another session: no finding
        // of the starter's own execution reads it, and the model's calls
        // never carry it (F3). Not demanded through it.
        if ce.edge.kind == EdgeKind::BackgroundStart {
            continue;
        }
        let from = &ce.edge.from;
        if let Some((triggers, table_events)) = fact_routes.get(&ce.obligation_id()) {
            for to in triggers
                .iter()
                .chain(*table_events)
                .filter_map(|r| match &r.target {
                    RouteTarget::Routine(to) => Some(to),
                    _ => None,
                })
            {
                forward.entry(from).or_default().push(to);
            }
            // A trigger's caller, as an implicit trigger edge's (not a table
            // event's, as below).
            for route in *triggers {
                if let RouteTarget::Routine(to) = &route.target {
                    callers.entry(to).or_default().push(from);
                }
            }
        }
        for route in &ce.edge.routes {
            let RouteTarget::Routine(to) = &route.target else {
                continue;
            };
            forward.entry(from).or_default().push(to);
            match ce.edge.kind {
                EdgeKind::EventFlow => publishers_of.entry(to).or_default().push(from),
                // A record op raising a platform table event (F1) is followed
                // forward, but is no "raiser" for the reverse rule: a platform
                // event has no IsHandled for d43 to read, and every routine
                // that writes the table (most of the Base Application for
                // `Customer`) would otherwise be demanded with its whole cone.
                // ENG-691: nor is a builtin raising a platform codeunit's event (every
                // `Round(x)` in the Base Application would be demanded for one subscriber).
                EdgeKind::TableEvent | EdgeKind::PlatformEvent => {}
                // A test's handlers are followed forward; no publisher is reached that way.
                _ => callers.entry(to).or_default().push(from),
            }
        }
    }

    let mut demand: HashSet<RoutineNodeId> = HashSet::new();
    let mut work: Vec<&RoutineNodeId> = Vec::new();
    for r in &graph.routines {
        if r.id.object.app == primary && demand.insert(r.id.clone()) {
            work.push(&r.id);
        }
    }
    let add = |id: &RoutineNodeId, demand: &mut HashSet<RoutineNodeId>| demand.insert(id.clone());
    // Reverse demand, once per primary subscriber.
    let mut reverse: Vec<&RoutineNodeId> = Vec::new();
    for sub in work.iter().copied() {
        for &publisher in publishers_of.get(sub).map(Vec::as_slice).unwrap_or(&[]) {
            if publisher.object.app == primary {
                continue;
            }
            reverse.push(publisher);
            reverse.extend(callers.get(publisher).map(Vec::as_slice).unwrap_or(&[]));
        }
    }
    for id in reverse {
        if add(id, &mut demand) {
            work.push(id);
        }
    }
    while let Some(r) = work.pop() {
        for &to in forward.get(r).map(Vec::as_slice).unwrap_or(&[]) {
            if add(to, &mut demand) {
                work.push(to);
            }
        }
    }
    // What the routines that are not demanded may call by name, per object.
    let mut may_call: HashMap<ObjectNodeId, HashSet<&str>> = HashMap::new();
    for (ob, f) in edges.site_facts.iter() {
        let names = &f.rare().may_call;
        if !names.is_empty()
            && let ObligationId::CallSite { caller, .. } = &*ob
            && !demand.contains(caller)
        {
            let of_object = may_call.entry(caller.object.clone()).or_default();
            of_object.extend(names.iter().map(String::as_str));
        }
    }
    let left_out = |r: &&RoutineNodeId| {
        let mut callers = callers.get(r).into_iter().flatten();
        may_call
            .get(&r.object)
            .is_some_and(|names| names.contains(&*al_syntax::fold_identifier(&r.name_lc)))
            || callers.any(|c| !demand.contains(*c))
    };
    Demand {
        callers_left_out: demand.iter().filter(left_out).cloned().collect(),
        routines: demand,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::impact_graph::project::tests::World;
    use crate::program::node::ObjectKind;
    use crate::program::resolve::edge::{DispatchShape, Evidence, Witness};
    use crate::snapshot::TrustTier;

    fn src(rid: &RoutineNodeId) -> Route {
        Route {
            target: RouteTarget::Routine(rid.clone()),
            evidence: Evidence::Source,
            conditions: vec![],
            witness: Witness::None,
            receiver_tier: None,
        }
    }

    /// F3: a dependency codeunit the workspace only starts in the background
    /// is not demanded (it runs in another session; the model's calls never
    /// carry the start); one it runs is.
    ///
    /// DISCRIMINATION (2026-11-05): removing the `BackgroundStart` skip in
    /// `cross_app_demand` fails "a started codeunit is not demanded".
    #[test]
    fn a_background_start_demands_nothing() {
        let mut w = World::default();
        let a = w.app("W");
        let d = w.app("D");
        w.deps.push((a, d));
        let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
        let bg = w.obj(d, ObjectKind::Codeunit, 2, "Bg", TrustTier::EmbeddedSource);
        let run = w.obj(d, ObjectKind::Codeunit, 3, "Run", TrustTier::EmbeddedSource);
        let p = w.rtn(&cu, "P");
        let bg_run = w.trigger(&bg, "OnRun");
        let run_run = w.trigger(&run, "OnRun");
        w.background(&p, vec![src(&bg_run)], 1);
        w.edge(
            &p,
            EdgeKind::Run,
            DispatchShape::Multicast,
            vec![src(&run_run)],
            2,
        );
        let demand = w.with_inputs(a, |inp| cross_app_demand(a, inp.graph, inp.edges).routines);
        assert!(demand.contains(&run_run), "a run codeunit is demanded");
        assert!(
            !demand.contains(&bg_run),
            "a started codeunit is not demanded"
        );
    }

    /// F1: a primary record op raising a dependency table's platform event
    /// demands the event's dependency subscriber (forward, through the
    /// synthetic publisher's event flow); a dependency routine whose record op
    /// raises the event a primary routine subscribes to is no raiser for the
    /// reverse rule, so it is not demanded. Hand-stated: the publisher is
    /// `PublisherKind::Platform`, the ops' edges are `TableEvent` edges.
    ///
    /// DISCRIMINATION (2026-11-06): counting `TableEvent` edges as callers
    /// (the `_` arm) fails "a dependency writer of the table is no raiser";
    /// skipping `TableEvent` edges altogether fails "the dependency subscriber
    /// is demanded".
    #[test]
    fn a_table_event_demands_its_subscribers_but_not_other_writers() {
        let mut w = World::default();
        let a = w.app("W");
        let d = w.app("D");
        w.deps.push((a, d));
        let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
        let customer = w.obj(
            d,
            ObjectKind::Table,
            18,
            "Customer",
            TrustTier::EmbeddedSource,
        );
        let vendor = w.obj(
            d,
            ObjectKind::Table,
            23,
            "Vendor",
            TrustTier::EmbeddedSource,
        );
        let dep_cu = w.obj(d, ObjectKind::Codeunit, 2, "Dep", TrustTier::EmbeddedSource);
        let platform = |r: &mut crate::program::node_extract::RoutineNode| {
            r.publisher_kind = Some(crate::program::resolve::event::PublisherKind::Platform)
        };
        // Customer's event: only a dependency subscribes; a primary op raises it.
        let customer_event = w.rtn_with(&customer, "OnAfterModifyEvent", platform);
        // Vendor's event: a primary routine subscribes; a dependency op raises it.
        let vendor_event = w.rtn_with(&vendor, "OnAfterModifyEvent", platform);
        let writer = w.rtn(&cu, "Writer");
        let primary_sub = w.rtn(&cu, "PrimarySub");
        let dep_sub = w.rtn(&dep_cu, "DepSub");
        let dep_writer = w.rtn(&dep_cu, "DepWriter");
        w.event(&customer_event, &[&dep_sub]);
        w.event(&vendor_event, &[&primary_sub]);
        w.edge(
            &writer,
            EdgeKind::TableEvent,
            DispatchShape::Multicast,
            vec![src(&customer_event)],
            1,
        );
        w.edge(
            &dep_writer,
            EdgeKind::TableEvent,
            DispatchShape::Multicast,
            vec![src(&vendor_event)],
            2,
        );
        let demand = w.with_inputs(a, |inp| cross_app_demand(a, inp.graph, inp.edges).routines);
        assert!(
            demand.contains(&dep_sub),
            "the dependency subscriber is demanded"
        );
        assert!(
            !demand.contains(&dep_writer),
            "a dependency writer of the table is no raiser"
        );
    }

    /// ENG-12: a record operation on a call result (`GetRef().Modify(true)`)
    /// carries its trigger and table-event routes in the site facts only, the
    /// edge itself routes nowhere. Its dependency trigger and the dependency
    /// table event are demanded. Hand-stated: the site's edge has no route,
    /// its facts hold a `CallResultRecord`.
    ///
    /// A FieldRef's decided `Validate` (ENG-06) likewise demands its trigger.
    ///
    /// DISCRIMINATION (2026-11-12): dropping the `call_result_record` arm of
    /// `fact_routes` fails "the call result's trigger is demanded"; (2026-11-13)
    /// dropping the `FieldRefValidate::Decided` arm fails "the FieldRef's
    /// validate trigger is demanded".
    #[test]
    fn a_call_result_record_op_demands_its_trigger_and_table_event() {
        use crate::program::resolve::full::{CallResultRecord, RareSiteFacts, SiteFacts};
        let mut w = World::default();
        let a = w.app("W");
        let d = w.app("D");
        w.deps.push((a, d));
        let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
        let table = w.obj(d, ObjectKind::Table, 50, "T", TrustTier::EmbeddedSource);
        let platform = |r: &mut crate::program::node_extract::RoutineNode| {
            r.publisher_kind = Some(crate::program::resolve::event::PublisherKind::Platform)
        };
        let on_modify = w.trigger(&table, "OnModify");
        let event = w.rtn_with(&table, "OnAfterModifyEvent", platform);
        let p = w.rtn(&cu, "P");
        let site = w.edge(&p, EdgeKind::Call, DispatchShape::Multicast, vec![], 1);
        w.site_facts.insert(
            site,
            SiteFacts::from(RareSiteFacts {
                call_result_record: Some(CallResultRecord {
                    op: "Modify",
                    table: Some(table.clone()),
                    temporary: None,
                    triggers: vec![src(&on_modify)],
                    table_events: vec![src(&event)],
                    code_not_loaded: false,
                }),
                ..Default::default()
            }),
        );
        // A FieldRef's decided `Validate` (ENG-06), on another site.
        let on_validate = w.trigger(&table, "OnValidate");
        let q = w.rtn(&cu, "Q");
        let fr_site = w.edge(&q, EdgeKind::Call, DispatchShape::Multicast, vec![], 2);
        w.site_facts.insert(
            fr_site,
            SiteFacts::from(RareSiteFacts {
                field_ref_validate: Some(FieldRefValidate::Decided {
                    table: table.clone(),
                    field: "v".into(),
                    triggers: vec![src(&on_validate)],
                    table_events: vec![],
                    code_not_loaded: false,
                }),
                ..Default::default()
            }),
        );
        let demand = w.with_inputs(a, |inp| cross_app_demand(a, inp.graph, inp.edges).routines);
        assert!(
            demand.contains(&on_modify),
            "the call result's trigger is demanded"
        );
        assert!(
            demand.contains(&on_validate),
            "the FieldRef's validate trigger is demanded"
        );
        assert!(
            demand.contains(&event),
            "the call result's table event is demanded"
        );
    }

    /// ENG-828: a dependency part page's trigger that a workspace page run
    /// reaches (the site's `part_triggers`, not its edge) is demanded.
    #[test]
    fn a_page_runs_part_triggers_are_demanded() {
        use crate::program::resolve::full::{RareSiteFacts, SiteFacts};
        let mut w = World::default();
        let a = w.app("W");
        let d = w.app("D");
        w.deps.push((a, d));
        let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
        let part = w.obj(d, ObjectKind::Page, 60, "Part", TrustTier::EmbeddedSource);
        let part_open = w.trigger(&part, "OnOpenPage");
        let p = w.rtn(&cu, "P");
        let site = w.edge(&p, EdgeKind::Run, DispatchShape::Multicast, vec![], 1);
        w.site_facts.insert(
            site,
            SiteFacts::from(RareSiteFacts {
                part_triggers: vec![src(&part_open)],
                ..Default::default()
            }),
        );
        let demand = w.with_inputs(a, |inp| cross_app_demand(a, inp.graph, inp.edges).routines);
        assert!(
            demand.contains(&part_open),
            "the part's trigger is demanded"
        );
    }
}
