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
//!
//! [`inexact_raise_sites`] is the second half of the fact: calls that MAY raise an event without
//! the resolver binding them to its publisher alone (an ambiguous overload with a publisher among
//! its candidates; an interface dispatch with a publisher among the implementations). d43 does not
//! read them; `alsem events contract` and ENG-255 do.

use std::collections::{BTreeSet, HashMap};

use crate::engine::l4::combined_graph::TypedEdge;
use crate::program::body::features::PCallSite;
use crate::program::model::calls::{CallEdge, CallTarget, ResolvedCalls};
use crate::program::model::events::EventGraph;
use crate::program::model::projection::ArmRows;
use crate::program::model::workspace::ModelRoutine;

/// A call that may raise an event without being bound to its publisher alone.
pub struct InexactRaise<'a> {
    /// The event's id.
    pub event_id: &'a str,
    /// The caller's row (its `#if` arm) that holds the call.
    pub caller: &'a ModelRoutine,
    /// The call, in `caller`.
    pub call_site: &'a PCallSite,
    /// `ambiguous-overload` or `interface-dispatch`.
    pub resolution: &'static str,
}

/// The inexact raises (module doc), sorted by (event id, caller id, call site id), and how many
/// such calls had no caller row or call site in this model (a caller outside the routines given,
/// e.g. dependency code the model did not keep): counted, never dropped silently.
///
/// ENG-835: the ambiguous-overload half reads the model's KEPT calls. A cut cross-app store keeps
/// no dependency caller's, so the dependency code's ambiguous raises are not read there: a reader
/// states that when [`ResolvedCalls::is_cut`] (`calls.is_cut()`), never "no such raise".
pub fn inexact_raise_sites<'a>(
    cone: &'a [TypedEdge],
    calls: &'a ResolvedCalls,
    event_graph: &'a EventGraph,
    arm_rows: &ArmRows<'a>,
    routine_by_id: &HashMap<&'a str, &'a ModelRoutine>,
) -> (Vec<InexactRaise<'a>>, usize) {
    let calls: &'a [CallEdge] = calls.kept_edges();
    let mut publisher_event_id: HashMap<&'a str, &'a str> = HashMap::new();
    for ev in &event_graph.events {
        if let Some(pr) = &ev.publisher_routine_id {
            publisher_event_id.insert(pr.as_str(), ev.id.as_str());
        }
    }
    let publisher_event_id = |id: &str| publisher_event_id.get(id).copied();
    // (event, caller id, call site, resolution): one per call and event, whichever candidates.
    let mut keys: BTreeSet<(&str, &str, &str, &'static str)> = BTreeSet::new();
    for ce in calls {
        let candidates = match &ce.target {
            CallTarget::OneOf { ids, .. } => ids.as_slice(),
            // One target is judged by its typed edge (below), and none names no event.
            CallTarget::One(_) | CallTarget::NotKnown => &[],
        };
        for c in candidates {
            if let Some(ev) = publisher_event_id(c.as_str()) {
                keys.insert((
                    ev,
                    ce.from.as_str(),
                    ce.callsite_id.as_str(),
                    "ambiguous-overload",
                ));
            }
        }
    }
    for te in cone {
        if te.kind == "interface-dispatch"
            && let (Some(to), Some(cs)) = (te.to.as_deref(), te.callsite_id.as_deref())
            && let Some(ev) = publisher_event_id(to)
        {
            keys.insert((ev, te.from.as_str(), cs, "interface-dispatch"));
        }
    }
    let mut out = Vec::new();
    let mut unplaced = 0usize;
    for (event_id, from, callsite_id, resolution) in keys {
        let caller = routine_by_id
            .get(from)
            .copied()
            .map(|r| arm_rows.row_for(from, callsite_id, r));
        match caller.and_then(|c| {
            c.call_sites
                .iter()
                .find(|s| s.id == callsite_id)
                .map(|s| (c, s))
        }) {
            Some((caller, call_site)) => out.push(InexactRaise {
                event_id,
                caller,
                call_site,
                resolution,
            }),
            None => unplaced += 1,
        }
    }
    (out, unplaced)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::test_support::{call_site, routine};
    use crate::program::model::events::EventSymbol;

    fn symbol(id: &str, publisher: &str) -> EventSymbol {
        EventSymbol {
            id: id.to_string(),
            publisher_object_id: "app/Codeunit/1".to_string(),
            publisher_routine_id: Some(publisher.to_string()),
            publisher_stable_routine_id: Some(format!("stable::{publisher}")),
            event_name: "OnX".to_string(),
            event_kind: "integration".to_string(),
            element_name: None,
            signature_hash: String::new(),
            parameters: Vec::new(),
            isolated: None,
            provenance: Vec::new(),
            publisher_ref: None,
        }
    }

    /// An ambiguous call with a publisher among its candidates is an inexact raise of that
    /// publisher's event, once per call (two candidates of one event: one raise); a call whose
    /// caller row the model does not hold is counted, never dropped silently (r3 P3-3). Red proofs
    /// (ENG-254 notes): the `None => unplaced += 1` arm made a no-op -> the count reads 0; keys
    /// without the event dedupe (one per candidate) -> two raises.
    #[test]
    fn inexact_raises_and_the_unplaced_count() {
        let mut caller = routine("C", "procedure");
        caller.call_sites = vec![call_site("C/cs0", "OnX", Vec::new())];
        let routines = vec![caller];
        let arm_rows = ArmRows::build(&routines);
        let routine_by_id: HashMap<&str, &ModelRoutine> =
            routines.iter().map(|r| (r.id.as_str(), r)).collect();
        let graph = EventGraph {
            events: vec![symbol("ev1", "P1"), symbol("ev1", "P2")],
            ..EventGraph::default()
        };
        let ambiguous = |from: &str, cs: &str| {
            let mut e = CallEdge::base(
                crate::program::model::ix::RoutineIx(0),
                from,
                cs,
                &format!("{cs}/op"),
            );
            e.resolution = crate::program::model::taxonomy::Resolution::Ambiguous;
            e.target = CallTarget::OneOf {
                ids: vec!["P1".to_string(), "P2".to_string()],
                why: crate::program::model::calls::OpenChoice::Other,
            };
            e
        };
        // One call from a held caller, one from a caller this model does not hold.
        let calls = ResolvedCalls::new(
            vec![ambiguous("C", "C/cs0"), ambiguous("GONE", "GONE/cs0")],
            crate::program::model::calls::Coverage::Complete,
        );
        let (raises, unplaced) =
            inexact_raise_sites(&[], &calls, &graph, &arm_rows, &routine_by_id);
        assert_eq!(raises.len(), 1, "one raise per call and event");
        assert_eq!(raises[0].event_id, "ev1");
        assert_eq!(raises[0].call_site.id, "C/cs0");
        assert_eq!(raises[0].resolution, "ambiguous-overload");
        assert_eq!(unplaced, 1, "the unheld caller is counted");
    }
}
