//! ENG-254: the raise sites of event publishers, the one owner of this fact (d43's IsHandled
//! analysis, `alsem events contract`, and later ENG-255, TLS-154 and ENG-166 read it).
//!
//! A raise site is an exact, resolved call into a publisher routine (the event graph's
//! `publisher_routine_id`): a cone edge of kind `direct-call` (bare), `variable-typed-call`
//! (`Cu.`/`Rec.`/`Page.`/`this.`) or `object-run-resolved`. Not `interface-dispatch`: a
//! may-call candidate set, not a raise (#271). The caller is the model row (`#if` arm, Engine
//! limits B2) that holds the call; the call site is that row's.
//!
//! Moved from d43's `enumerate_dispatch_sites` (port of al-sem `engine/dispatch-sites.ts`) with
//! no change of rule: d43 now reads it here, and its goldens show nothing moved.

use std::collections::HashMap;

use crate::engine::l4::combined_graph::TypedEdge;
use crate::program::body::features::PCallSite;
use crate::program::model::events::EventGraph;
use crate::program::model::projection::ArmRows;
use crate::program::model::workspace::ModelRoutine;

/// One call into an event publisher.
pub struct RaiseSite<'a> {
    /// The event's id (the event graph's, authoritative).
    pub event_id: &'a str,
    /// The publisher routine (the model row the edge names).
    pub publisher: &'a ModelRoutine,
    /// The caller's row (its `#if` arm) that holds the call.
    pub caller: &'a ModelRoutine,
    /// The call, in `caller`.
    pub call_site: &'a PCallSite,
}

/// Every raise site in the resolved `cone` (the exec relation's typed edges), sorted by
/// (event id, caller id, call site id). `arm_rows` and `routine_by_id` are over the same model.
pub fn raise_sites<'a>(
    cone: &'a [TypedEdge],
    event_graph: &'a EventGraph,
    arm_rows: &ArmRows<'a>,
    routine_by_id: &HashMap<&'a str, &'a ModelRoutine>,
) -> Vec<RaiseSite<'a>> {
    // publisher routine id → event id (from the event graph; authoritative EventId).
    let mut publisher_event_id: HashMap<&str, &str> = HashMap::new();
    for ev in &event_graph.events {
        if let Some(pr) = &ev.publisher_routine_id {
            publisher_event_id.insert(pr.as_str(), ev.id.as_str());
        }
    }
    let mut out = Vec::new();
    for edge in cone {
        // Every exact, resolved call: bare, member (`Cu.`/`Rec.`/`Page.`/`this.`)
        // and object run. Not `interface-dispatch`: a may-call candidate set that
        // the confidence ladder would call `confirmed` (#271).
        if edge.kind != "direct-call"
            && edge.kind != "variable-typed-call"
            && edge.kind != "object-run-resolved"
        {
            continue;
        }
        let Some(to) = &edge.to else {
            continue;
        };
        let Some(event_id) = publisher_event_id.get(to.as_str()).copied() else {
            continue; // target is not a publisher
        };
        let Some(callsite_id) = &edge.callsite_id else {
            continue;
        };
        // Engine limits B2: the caller's row (its `#if` arm) that holds the
        // call; the rest of the site's analysis reads that row.
        let Some(caller) = routine_by_id
            .get(edge.from.as_str())
            .copied()
            .map(|r| arm_rows.row_for(&edge.from, callsite_id, r))
        else {
            continue;
        };
        let Some(publisher) = routine_by_id.get(to.as_str()).copied() else {
            continue;
        };
        // The callsite in the caller's call sites matching the edge's callsiteId.
        let Some(call_site) = caller.call_sites.iter().find(|cs| &cs.id == callsite_id) else {
            continue;
        };
        out.push(RaiseSite {
            event_id,
            publisher,
            caller,
            call_site,
        });
    }
    // Sort: eventId, callerRoutine, callsiteId (compareStrings).
    out.sort_by(|a, b| {
        a.event_id
            .cmp(b.event_id)
            .then_with(|| a.caller.id.cmp(&b.caller.id))
            .then_with(|| a.call_site.id.cmp(&b.call_site.id))
    });
    out
}
