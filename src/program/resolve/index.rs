//! `ResolveIndex` and `WorldMode`: topology-scoped lookup indexes built from a
//! [`ProgramGraph`].
//!
//! ## Scoping model
//!
//! Two scoping modes govern which objects are visible:
//!
//! - **[`WorldMode::CallerClosure`]**: the caller's compile-time view —
//!   `from` itself plus its transitive dependency closure.  Used for
//!   name/id-based object resolution (`object_by_number`).  Mirrors the
//!   semantics of [`ProgramGraph::resolve_object`] but keys on numeric id
//!   rather than name.
//!
//! - **[`WorldMode::AnalyzedSnapshot`]**: whole-program, all-apps view.  Used
//!   for reverse-dependency queries whose answers depend on apps that live
//!   *outside* a caller's closure (extension targets, interface implementers,
//!   event subscribers).
//!
//! The mode is baked into each method signature rather than passed as a
//! runtime parameter, making the scoping visible and compiler-checkable at
//! each call site.

use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::ObjectKind;

use crate::program::graph::{InterfaceBinding, ProgramGraph};
use crate::program::node::{AppRef, ObjectNodeId, RoutineNodeId, SharedStr};
use crate::program::node_extract::{
    FieldNode, InterfaceRef, ObjectNode, ObjectRef, is_in_namespace,
};

use crate::program::resolve::edge::Condition;
use crate::program::resolve::event::{ParsedSubscriberArgs, PublisherKind, subscriber_arity_bound};
use crate::program::resolve::interfaces::InterfaceImplementers;

// ---------------------------------------------------------------------------
// WorldMode
// ---------------------------------------------------------------------------

/// Which slice of the world a lookup is scoped to.
///
/// Callers may carry this value to dispatch between lookup strategies; the
/// `ResolveIndex` methods themselves have the mode baked into their signatures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldMode {
    /// Resolve as seen **from** one specific app: self first, then its
    /// transitive dependency closure.  Objects outside the closure are
    /// invisible — same rule the AL compiler applies.
    CallerClosure(AppRef),
    /// Whole-snapshot view: all apps, no scoping.  Required for queries whose
    /// answer depends on reverse-dependency relationships (extension targets,
    /// interface implementers, event subscribers).
    AnalyzedSnapshot,
}

// ---------------------------------------------------------------------------
// ObjectRefResolution — result of `ResolveIndex::resolve_object_ref`
// ---------------------------------------------------------------------------

/// Result of resolving an [`ObjectRef`] (a `SourceTable`/`TableNo`/page-control
/// target) against the whole-program graph, as seen from one object.
///
/// Fail-closed by construction: only [`Self::Unique`] carries an id. Every
/// other variant is a deliberate decline — callers (Tasks 5–7) must treat a
/// non-`Unique` result as "no table"/"unknown", never fabricate a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectRefResolution {
    /// Exactly one object in `from`'s AL-visible dependency closure matches.
    Unique(ObjectNodeId),
    /// More than one object in the closure matches and no AL shadowing rule
    /// (own-app-wins) picks a single winner — declared uniqueness could not be
    /// proven from the data this index holds. Also when the one match may stand in
    /// another namespace than the written one.
    Ambiguous,
    /// The reference matches a declared object somewhere in the whole
    /// snapshot, but that object's app is not in `from`'s dependency closure
    /// (unreachable, not a resolution — distinct from never having been
    /// declared at all).
    OutOfClosure,
    /// No declared object anywhere in the snapshot matches (wrong/absent kind,
    /// or the id/name was never declared).
    Unresolved,
}

/// Whether one object extends another ([`ResolveIndex::object_extends`]). ENG-1201: "not known" is an
/// answer of its own. There is no way from it to a yes or a no, so each reader says what it does with
/// it, and none matches it with `_`.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extends {
    Yes,
    No,
    NotKnown,
}

// ---------------------------------------------------------------------------
// SubscriberEntry / Subscription — public types produced by the event index
// ---------------------------------------------------------------------------

/// A resolved event-subscriber for one publisher routine.
pub struct SubscriberEntry {
    /// The subscriber routine that will fire when the publisher fires.
    pub subscriber: RoutineNodeId,
    /// Dispatch conditions on this subscription (empty = unconditional).
    pub conditions: Vec<Condition>,
    /// Element filter from the `[EventSubscriber]` attribute, if present.
    pub element: Option<String>,
}

/// One parsed `[EventSubscriber]` attribute and what it bound to (engine-switch
/// S4, spec G7). [`SubscriberIndex`] keeps every one of them, bound or not: an
/// unbound subscription still drives event fan-out coverage, so it must never
/// vanish. Entries of one routine that name one event are ONE `Subscription`
/// (#104), whether they are per-build readings, `#if` arms or duplicate
/// attributes: the first entry's fields, with only the skip conditions every
/// entry carries. Recorded in `graph.routines` order, then first-attribute
/// order; `ordinal` values can therefore have gaps.
pub struct Subscription {
    /// The subscriber routine carrying the attribute.
    pub subscriber: RoutineNodeId,
    /// The attribute's position in the survivor's merged subscriber list (a
    /// routine may subscribe to several events). For a same-signature `#if`
    /// duplicate that list is the survivor's own attributes, then the later
    /// arms' new ones (`build::EventFacts::union`, issue #103).
    pub ordinal: usize,
    /// Publisher object type as written, lowercased (e.g. `"codeunit"`).
    pub publisher_object_type: String,
    /// Publisher object name as written, unquoted and lowercased; empty when the
    /// attribute names the publisher by number (`publisher_id`).
    pub publisher_name: String,
    /// The publisher's object number, when the attribute names it that way.
    pub publisher_id: Option<i64>,
    /// Lowercased event name from the attribute.
    pub event_name_lc: String,
    /// Element filter from the attribute, if present.
    pub element: Option<String>,
    /// Dispatch conditions (manual binding, skip-on-missing-license/permission).
    pub conditions: Vec<Condition>,
    /// True when ANY merged entry carries any condition (the union; #107
    /// Design 2). `conditions` is the intersection, so an empty `conditions`
    /// does not mean "always runs": one reading may skip while another does not.
    pub conditional_any: bool,
    pub outcome: SubscriptionOutcome,
    /// The bound publisher routine is a synthetic platform publisher
    /// (`PublisherKind::Platform`); false when unbound.
    pub platform: bool,
}

/// What a [`Subscription`] bound to.
pub enum SubscriptionOutcome {
    /// Exactly one publisher routine (after the exact-arity / Sender-arity
    /// preference).
    Bound(RoutineNodeId),
    /// The publisher object was found but no single overload could be chosen.
    Ambiguous {
        publisher_object: ObjectNodeId,
        /// Number of candidate overloads that matched the arity filter.
        candidate_count: usize,
    },
    /// The publisher OBJECT was resolved but no publisher-kind routine
    /// candidate existed for the event name + arity bound (Tier-1 remediation,
    /// H-1 fix: this used to be a silent `0 => continue`). Not necessarily a
    /// bug: the attribute can name an event that does not exist (a real AL
    /// compile error) or an arity the publisher never declares — but it must
    /// never be invisible.
    Orphaned { publisher_object: ObjectNodeId },
    /// No object of that type and name is visible from the subscriber's app, or
    /// the object type is not one AL events are published on. Until S4 these
    /// were dropped without a record.
    ObjectUnresolved,
}

impl Subscription {
    /// The publisher object, when one was resolved.
    pub fn publisher_object(&self) -> Option<&ObjectNodeId> {
        outcome_publisher_object(&self.outcome)
    }
}

/// The publisher object an outcome resolved, if any.
fn outcome_publisher_object(outcome: &SubscriptionOutcome) -> Option<&ObjectNodeId> {
    match outcome {
        SubscriptionOutcome::Bound(id) => Some(&id.object),
        SubscriptionOutcome::Ambiguous {
            publisher_object, ..
        }
        | SubscriptionOutcome::Orphaned { publisher_object } => Some(publisher_object),
        SubscriptionOutcome::ObjectUnresolved => None,
    }
}

/// The publisher an `[EventSubscriber]` entry names, for merging one routine's
/// entries in [`SubscriberIndex::build`] (#104): the resolved object when there
/// is one, else the textual `(object type, name, number)` as parsed (already
/// folded at parse time).
#[derive(PartialEq)]
enum PublisherKey<'a> {
    Object(ObjectNodeId),
    Text(&'a str, &'a str, Option<i64>),
}

/// The event an entry subscribes to: `(publisher, event name folded, element)`.
/// The element is `Some` only for a bound PLATFORM publisher, the one case the
/// model keys events per element; for every other outcome it never reaches an
/// id, so two entries that differ only in element are one subscription.
type EventKey<'a> = (PublisherKey<'a>, String, Option<&'a str>);

// ---------------------------------------------------------------------------
// ResolveIndex
// ---------------------------------------------------------------------------

/// The extensions of one base object ([`ResolveIndex::extensions_of`]). ENG-1186: some extend it in
/// some builds only (their `#if` copies name different bases), and a reader that overlooks those
/// takes "nothing extends it so" for certain. So there is no list without them, only [`Self::each`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Extensions<'a> {
    certain: &'a [ObjectNodeId],
    some_builds: &'a [ObjectNodeId],
}

impl<'a> Extensions<'a> {
    /// Every extension, the ones of every build first, each with whether it extends the base in
    /// some builds only: no certain answer may rest on one of those.
    pub fn each(self) -> impl Iterator<Item = (&'a ObjectNodeId, bool)> + Clone {
        (self.certain.iter().map(|e| (e, false))).chain(self.some_builds.iter().map(|e| (e, true)))
    }
}

/// Pre-built lookup indexes over a [`ProgramGraph`].
///
/// All internal `Vec`s are populated by iterating `graph.objects` in its
/// already-sorted (by `NodeId`) order, so every returned list is
/// deterministic without a secondary sort. Routines are not copied in:
/// [`Self::routines_in_object`] reads `graph.routines` directly.
pub struct ResolveIndex {
    /// `(app, kind, declared_id)` → `ObjectNodeId` (first in sorted order for
    /// that app; duplicates within one app silently ignored). Feeds
    /// [`Self::object_by_number`] — self-preferred (own-app shadow), and
    /// fail-closed (I1) on a genuine cross-app collision: more than one app
    /// in the closure matching `(kind, declared_id)` DECLINES (`None`)
    /// instead of picking the lowest `ObjectNodeId`.
    objs_by_number: HashMap<(AppRef, ObjectKind, i64), ObjectNodeId>,
    /// `(kind, declared_id)` → every `ObjectNodeId` across ALL apps sharing
    /// that (kind, id), in `graph.objects` sort order. GLOBAL (whole-snapshot,
    /// not closure-scoped) — unlike `objs_by_number`, which is grouped by
    /// `app` for an O(1) per-app probe, this is grouped by `(kind, id)` alone
    /// so [`Self::resolve_object_ref`] can answer "does this id exist ANYWHERE"
    /// in O(1) without enumerating apps, and can detect a genuine cross-app id
    /// collision (`ObjectRefResolution::Ambiguous`) that `objs_by_number`'s
    /// single-slot-per-app shape cannot represent.
    objects_by_id: HashMap<(ObjectKind, i64), Vec<ObjectNodeId>>,
    /// `(kind, name_lc)` → every `ObjectNodeId` across ALL apps sharing that
    /// (kind, name), in `graph.objects` sort order. The Name-arm counterpart
    /// to `objects_by_id`, used only by [`Self::resolve_object_ref`].
    objects_by_name: HashMap<(ObjectKind, String), Vec<ObjectNodeId>>,
    /// Lowercased `extends_target` of a `TableExtension` → all extension ids.
    table_extensions: HashMap<String, Vec<ObjectNodeId>>,
    /// `TableExtension`s with NO `extends_target`: `#if` alternatives that
    /// extend different tables lose it in the build's merge (#264 N2-1), so
    /// `table_extensions` lists them under no table although they extend one.
    /// "May exist" queries count them for every table.
    untargeted_table_extensions: Vec<ObjectNodeId>,
    /// `TableExtension`s whose `extends_target` is GUID-qualified (`#<guid>#T`, a
    /// symbol-only extension): `table_extensions` keys them by that raw string, so a
    /// lookup by `T`'s name misses them (ENG-492 sol r2).
    guid_targeted_table_extensions: Vec<ObjectNodeId>,
    /// ENG-595: the `PageExtension`s and `ReportExtension`s that `page_extensions` /
    /// `report_extensions` list under no base's name: no `extends_target` (`#if` arms that
    /// extend different objects) or a GUID-qualified one (`#<guid>#Name`, a symbol-only
    /// extension). A sibling search must read them for every base.
    unplaced_page_report_extensions: Vec<ObjectNodeId>,
    /// Lowercased `extends_target` of a `PageExtension` → all extension ids
    /// (pageext-merge-and-final-residual plan, Task 1 — the `Page` analog of
    /// `table_extensions`, needed to close the engine gap: a `PageExtension`'s
    /// routines are indexed under the EXTENSION's own `ObjectNodeId`, so a
    /// base-Page-typed receiver could never reach them without this reverse
    /// lookup; see [`Self::extensions_of`]).
    page_extensions: HashMap<String, Vec<ObjectNodeId>>,
    /// Lowercased `extends_target` of a `ReportExtension` → all extension ids
    /// (roadmap-closure plan, Task 1 — the `Report` analog of
    /// `table_extensions`/`page_extensions`; `extends_target` is populated
    /// for `ReportExtension` identically to `PageExtension` —
    /// `node_extract::extract_nodes` does not kind-gate that field — so this
    /// index is the mechanical third copy of the same reverse lookup; see
    /// [`Self::extensions_of`]).
    report_extensions: HashMap<String, Vec<ObjectNodeId>>,
    /// ENG-1186: (extension kind, folded base name) → the extensions that extend that base in
    /// some builds only; see [`Extensions`].
    some_builds_extensions: HashMap<(ObjectKind, String), Vec<ObjectNodeId>>,
    /// Interface implementers by identity (ENG-152): the one home of the fact,
    /// shared with the model's dispatch meta and the impact hub.
    interfaces: InterfaceImplementers,
}

/// Event subscriptions resolved over a [`ProgramGraph`]: which subscribers
/// each publisher routine has, plus every subscription with its outcome
/// (bound or not).
///
/// Kept apart from [`ResolveIndex`] on purpose. Only
/// `resolver::emit_event_flow_edges` reads it, and it builds one for the
/// length of that call. The LSP updater keeps a `ResolveIndex` alive while
/// idle (rung 1) and never reads subscribers, so holding them there cost
/// memory for nothing (compact-graph step 2, Task 4).
pub struct SubscriberIndex {
    /// Publisher `RoutineNodeId` → ordered list of resolved subscribers.
    subscribers_map: HashMap<RoutineNodeId, Vec<SubscriberEntry>>,
    /// Every subscription, in `graph.routines` order then first-attribute
    /// order (engine-switch S4, G7); one routine's entries naming one event
    /// are one subscription (#104).
    subscriptions: Vec<Subscription>,
}

impl SubscriberIndex {
    /// Resolve every `[EventSubscriber]` in `graph` to its publisher routine.
    /// Entries of one routine that name one event (per-build readings, `#if`
    /// arms or duplicate attributes) are ONE subscription (#104), recorded in
    /// `graph.routines` order then first-attribute order, so ordinals can have
    /// gaps.
    pub fn build(graph: &ProgramGraph) -> Self {
        // `routine_indices_by_obj_name` groups `graph.routines` INDICES (not
        // ids) by `(object, name_lc)`. Indices — not a `RoutineNodeId`-keyed
        // map — are required here: a genuine same-name/same-arity SOURCE
        // overload pair legitimately shares one `RoutineNodeId` (source
        // `sig_fp` is always `0`; see node.rs and
        // `build::dedup_routines_preserving_genuine_overloads`), so a
        // `HashMap<RoutineNodeId, usize>` can hold only ONE of the two
        // physical routines and silently loses the other's `publisher_kind`
        // on the second `insert` — corrupting the subscriber-candidate
        // filter below into either double-counting or dropping a legitimate
        // publisher (beyond-1B.3b Task 2 review fix).
        let mut routine_indices_by_obj_name: HashMap<(ObjectNodeId, SharedStr), Vec<usize>> =
            HashMap::new();
        for (i, r) in graph.routines.iter().enumerate() {
            let key = (r.id.object.clone(), r.id.name_lc.clone());
            routine_indices_by_obj_name.entry(key).or_default().push(i);
        }

        // An event declared in a table, page or report EXTENSION is published on
        // the object it extends: a subscriber names the base (`ObjectType::Table,
        // Database::"Error Message"`), never the extension. So the candidates
        // of a base object include the publishers of its extensions.
        let extensions = PublisherExtensions::build(graph);

        // ── Event subscriber index ────────────────────────────────────────────
        let mut subscribers_map: HashMap<RoutineNodeId, Vec<SubscriberEntry>> = HashMap::new();
        let mut subscriptions: Vec<Subscription> = Vec::new();

        for sub_routine in &graph.routines {
            if sub_routine.event_subscribers.is_empty() {
                continue;
            }
            let sub_app = sub_routine.id.object.app;
            let sub_params = sub_routine.id.params_count;
            // ENG-618: per entry, whether its build has it: `None` in no build
            // (the app's compiled symbols rule every guard out), else whether only
            // some builds have it.
            let present: Vec<Option<bool>> = sub_routine
                .event_subscribers
                .iter()
                .map(|a| some_builds(graph, sub_app, &a.builds))
                .collect();

            // Pass 1 (#104): take every entry through object resolution and
            // candidate selection WITHOUT recording, and key it by the event it
            // names. Several entries of one routine can name one event: per-build
            // readings of one attribute (#80) or `#if` arms of one routine
            // (#103). They are possible builds of one declaration, so pass 2
            // wires them as ONE subscription.
            let mut outcomes: Vec<(SubscriptionOutcome, bool)> = Vec::new();
            let mut keys: Vec<EventKey<'_>> = Vec::new();
            for args in &sub_routine.event_subscribers {
                let event_name_lc = args.event_name.fold_identifier();
                // The outcome, and whether it bound a PLATFORM publisher.
                let (outcome, platform) = 'outcome: {
                    // (a) + (b) The publisher object, by name or number. An unknown
                    // object type or an unresolvable object is recorded, not dropped.
                    let Some(pub_obj) = resolve_subscription_publisher(graph, sub_app, args) else {
                        break 'outcome (SubscriptionOutcome::ObjectUnresolved, false);
                    };
                    let pub_obj_id = pub_obj.id.clone();

                    // (c) Candidates: PHYSICAL routines (by index, not id — see
                    //     the comment on `routine_indices_by_obj_name` above) in
                    //     that object matching name + publisher_kind.is_some() +
                    //     params_count >= sub_params. Counts every matching
                    //     routine even when two share a `RoutineNodeId`. Each
                    //     carries whether it is a PLATFORM publisher, so the
                    //     chosen one decides `Subscription::platform`.
                    //     The object's own routines come first, then those of
                    //     each extension the subscriber's app can see (see
                    //     `PublisherExtensions`).
                    //     A shared extension (several objects carry its base's name,
                    //     ENG-193) is consulted only when these offer no candidate:
                    //     it may extend another object, whose subscribers its
                    //     events must not take.
                    let event_key: SharedStr = event_name_lc.as_str().into();
                    let candidates_in = |objs: &mut dyn Iterator<Item = &ObjectNodeId>| {
                        objs.flat_map(|obj| {
                            routine_indices_by_obj_name
                                .get(&(obj.clone(), event_key.clone()))
                                .map(Vec::as_slice)
                                .unwrap_or(&[])
                        })
                        .filter_map(|&i| {
                            let r = &graph.routines[i];
                            // Sender-tolerant arity bound (Task 1, round-2: CONDITIONAL, never
                            // blanket): an `[IntegrationEvent(IncludeSender: true, …)]` (also
                            // Business/Internal — all three carry `IncludeSender` at arg
                            // position 0) prepends an implicit `Sender` parameter that a
                            // subscriber may capture, so a valid subscriber's arity is at most
                            // the publisher's EXPLICIT arity + 1 — but ONLY when the publisher
                            // actually declares `IncludeSender: true`. A blanket `+1`
                            // regardless of the flag would be SYNCHRONIZED WRONGNESS (the extra
                            // param is illegal AL otherwise). `r.include_sender` is the single
                            // source of truth (populated at ingestion — see
                            // `RoutineNode::include_sender`'s doc); `subscriber_arity_bound` is
                            // the SAME shared helper `differential::verify_event_subscriber_
                            // route`'s independent checker uses, so the two can never drift.
                            // The pre-1B.3b-Task-1 `params_count >= sub_params` bound (no
                            // tolerance at all) dropped every IncludeSender subscriber
                            // (publisher explicit arity 0 vs subscriber arity 1) — a large
                            // orphan class; the disambiguation below still prefers an
                            // exact-arity match over a Sender-tolerant one.
                            let max_arity =
                                subscriber_arity_bound(r.id.params_count, r.include_sender);
                            (sub_params <= max_arity && r.publisher_kind.is_some()).then(|| {
                                (
                                    r.id.clone(),
                                    r.publisher_kind == Some(PublisherKind::Platform),
                                )
                            })
                        })
                        .collect::<Vec<(RoutineNodeId, bool)>>()
                    };
                    let mut candidates =
                        candidates_in(&mut std::iter::once(&pub_obj_id).chain(extensions.visible(
                            graph,
                            &pub_obj_id,
                            sub_app,
                            false,
                        )));
                    // Only when no publisher of that name is declared there at
                    // all: one that fails the arity bound is a mismatch alc
                    // rejects (AL0282), not room for a shared extension.
                    let declared_in_certain = std::iter::once(&pub_obj_id)
                        .chain(extensions.visible(graph, &pub_obj_id, sub_app, false))
                        .any(|obj| {
                            routine_indices_by_obj_name
                                .get(&(obj.clone(), event_key.clone()))
                                .is_some_and(|is| {
                                    is.iter()
                                        .any(|&i| graph.routines[i].publisher_kind.is_some())
                                })
                        });
                    if candidates.is_empty() && !declared_in_certain {
                        candidates = candidates_in(&mut extensions.visible(
                            graph,
                            &pub_obj_id,
                            sub_app,
                            true,
                        ));
                    }

                    // (d) Dispatch on candidate count.
                    let chosen: Option<(RoutineNodeId, bool)> = match candidates.len() {
                        0 => {
                            // H-1 fix: this used to be a bare `continue` — the
                            // subscription vanished with no record at all (see
                            // `SubscriptionOutcome::Orphaned`'s doc); resolution
                            // behavior (no edge emitted) is unchanged.
                            break 'outcome (
                                SubscriptionOutcome::Orphaned {
                                    publisher_object: pub_obj_id,
                                },
                                false,
                            );
                        }
                        1 => Some(candidates[0].clone()),
                        _ => {
                            // MORE THAN ONE: prefer exactly one EXACT-arity match; else fall
                            // back to exactly one Sender-arity (`+1`) match. Only genuine
                            // ambiguity (0 or >1 at the chosen precision) is recorded.
                            let exact: Vec<&(RoutineNodeId, bool)> = candidates
                                .iter()
                                .filter(|(rid, _)| rid.params_count == sub_params)
                                .collect();
                            let picked: Option<&(RoutineNodeId, bool)> = if exact.len() == 1 {
                                Some(exact[0])
                            } else if exact.is_empty() {
                                // `checked_add`: a `params_count` of
                                // `UNKNOWN_ARITY` (`usize::MAX`) must stay
                                // never-equal, not wrap to 0 and admit every
                                // subscriber as a Sender match.
                                let sender: Vec<&(RoutineNodeId, bool)> = candidates
                                    .iter()
                                    .filter(|(rid, _)| {
                                        rid.params_count.checked_add(1) == Some(sub_params)
                                    })
                                    .collect();
                                (sender.len() == 1).then(|| sender[0])
                            } else {
                                None
                            };
                            picked.cloned()
                        }
                    };
                    match chosen {
                        // The chosen physical routine decides `platform`, read
                        // by the element rule below and by the model
                        // (`model/events.rs`), so the two never disagree.
                        Some((rid, platform)) => (SubscriptionOutcome::Bound(rid), platform),
                        None => (
                            SubscriptionOutcome::Ambiguous {
                                publisher_object: pub_obj_id,
                                candidate_count: candidates.len(),
                            },
                            false,
                        ),
                    }
                };
                // The publisher is the resolved object when there is one, so a
                // name and a number for one object are one key.
                let publisher = match outcome_publisher_object(&outcome) {
                    Some(id) => PublisherKey::Object(id.clone()),
                    None => PublisherKey::Text(
                        &args.publisher_object_type,
                        &args.publisher_name,
                        args.publisher_id,
                    ),
                };
                let element = if platform {
                    args.element.as_deref()
                } else {
                    None
                };
                outcomes.push((outcome, platform));
                keys.push((publisher, event_name_lc, element));
            }

            // Pass 2: group by key in first-ordinal order (a routine has a
            // handful of entries, so a linear scan), then record each group
            // once, with its first entry's ordinal, textual fields and element.
            // Two entries with one key always have one outcome: the key fixes
            // the publisher object and event, and the candidates depend only on
            // those and the routine's own arity.
            let mut groups: Vec<Vec<usize>> = Vec::new();
            for i in 0..keys.len() {
                // ENG-618: an entry no build of the app has is no subscription.
                if present[i].is_none() {
                    continue;
                }
                match groups.iter_mut().find(|g| keys[g[0]] == keys[i]) {
                    Some(g) => g.push(i),
                    None => groups.push(vec![i]),
                }
            }
            // Groups are in first-ordinal order, so walking the outcomes in order
            // and keeping each group head's moves every outcome out exactly once.
            for (ordinal, (outcome, platform)) in outcomes.into_iter().enumerate() {
                let Some(group) = groups.iter().find(|g| g[0] == ordinal) else {
                    continue;
                };
                let args = &sub_routine.event_subscribers[ordinal];
                // Not a subscription this index can bind (engine limits B2):
                // `model::events` turns it into a coverage gap.
                if args.is_unreadable() {
                    continue;
                }
                // ENG-618: readings of one subscription whose builds together are
                // every build are a subscription of every build.
                let every = covers_every_build(
                    group
                        .iter()
                        .map(|&i| &sub_routine.event_subscribers[i].builds),
                );
                let present_of = |i: usize| if every { Some(false) } else { present[i] };
                let mut entry = build_entry(sub_routine, args, present_of(ordinal));
                // OR, taken before the `retain` below narrows `conditions`.
                let mut conditional_any = !entry.conditions.is_empty();
                // AND the skip flags: a condition holds for the one edge only
                // when every entry carries it. If some build does not skip, the
                // edge may run without the license/permission; if one entry is
                // in every build, the edge is (ENG-618).
                for &other in &group[1..] {
                    let other = build_entry(
                        sub_routine,
                        &sub_routine.event_subscribers[other],
                        present_of(other),
                    );
                    conditional_any |= !other.conditions.is_empty();
                    entry.conditions.retain(|c| other.conditions.contains(c));
                }
                let bound = match &outcome {
                    SubscriptionOutcome::Bound(rid) => Some(rid.clone()),
                    _ => None,
                };
                subscriptions.push(Subscription {
                    subscriber: sub_routine.id.clone(),
                    ordinal,
                    publisher_object_type: args.publisher_object_type.to_string(),
                    publisher_name: args.publisher_name.to_string(),
                    publisher_id: args.publisher_id,
                    event_name_lc: keys[ordinal].1.clone(),
                    element: entry.element.clone(),
                    conditions: entry.conditions.clone(),
                    conditional_any,
                    outcome,
                    platform,
                });
                if let Some(rid) = bound {
                    subscribers_map.entry(rid).or_default().push(entry);
                }
            }
        }

        // Sort each entry list by subscriber RoutineNodeId for determinism.
        for entries in subscribers_map.values_mut() {
            entries.sort_by(|a, b| a.subscriber.cmp(&b.subscriber));
        }

        SubscriberIndex {
            subscribers_map,
            subscriptions,
        }
    }

    /// All resolved event subscribers of `publisher` — [`WorldMode::AnalyzedSnapshot`].
    ///
    /// Returns a deterministically sorted (by `subscriber` `RoutineNodeId`) slice.
    /// Empty when `publisher` is not a publisher routine or has no subscribers.
    pub fn subscribers_of(&self, publisher: &RoutineNodeId) -> &[SubscriberEntry] {
        self.subscribers_map
            .get(publisher)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Every subscription with its outcome, in `graph.routines` order then
    /// first-attribute order (engine-switch S4, G7). Entries of one routine
    /// that name one event (per-build readings, `#if` arms or duplicate
    /// attributes) are ONE subscription (#104), so ordinals can have gaps.
    pub fn subscriptions(&self) -> &[Subscription] {
        &self.subscriptions
    }

    /// Subscriptions that matched a publisher object but could not be resolved
    /// to a single overload (multiple candidates, no unique strict arity match).
    pub fn ambiguous_subscriptions(&self) -> Vec<&Subscription> {
        self.subscriptions
            .iter()
            .filter(|s| matches!(s.outcome, SubscriptionOutcome::Ambiguous { .. }))
            .collect()
    }

    /// Subscriptions whose publisher object resolved but had zero eligible
    /// routine candidates (see [`SubscriptionOutcome::Orphaned`]).
    pub fn orphaned_subscriptions(&self) -> Vec<&Subscription> {
        self.subscriptions
            .iter()
            .filter(|s| matches!(s.outcome, SubscriptionOutcome::Orphaned { .. }))
            .collect()
    }
}

impl ResolveIndex {
    /// Build all indexes from `graph`.
    ///
    /// `graph.objects` and `graph.routines` are already sorted by `NodeId`;
    /// the index preserves that order so every returned `Vec` is deterministic.
    /// Event subscriptions live in [`SubscriberIndex`], not here.
    pub fn build(graph: &ProgramGraph) -> Self {
        let mut objs_by_number: HashMap<(AppRef, ObjectKind, i64), ObjectNodeId> = HashMap::new();
        let mut objects_by_id: HashMap<(ObjectKind, i64), Vec<ObjectNodeId>> = HashMap::new();
        let mut objects_by_name: HashMap<(ObjectKind, String), Vec<ObjectNodeId>> = HashMap::new();
        let mut table_extensions: HashMap<String, Vec<ObjectNodeId>> = HashMap::new();
        let mut untargeted_table_extensions: Vec<ObjectNodeId> = Vec::new();
        let mut guid_targeted_table_extensions: Vec<ObjectNodeId> = Vec::new();
        let mut unplaced_page_report_extensions: Vec<ObjectNodeId> = Vec::new();
        let mut page_extensions: HashMap<String, Vec<ObjectNodeId>> = HashMap::new();
        let mut report_extensions: HashMap<String, Vec<ObjectNodeId>> = HashMap::new();
        let mut some_builds_extensions: HashMap<(ObjectKind, String), Vec<ObjectNodeId>> =
            HashMap::new();

        for obj in &graph.objects {
            for base in &obj.extends_some_builds {
                some_builds_extensions
                    .entry((obj.id.kind, base.fold_identifier()))
                    .or_default()
                    .push(obj.id.clone());
            }
            // By-number: first sorted entry wins for a given (app, kind, id).
            if let Some(n) = obj.declared_id {
                objs_by_number
                    .entry((obj.id.app, obj.id.kind, n))
                    .or_insert_with(|| obj.id.clone());
                objects_by_id
                    .entry((obj.id.kind, n))
                    .or_default()
                    .push(obj.id.clone());
            }
            objects_by_name
                .entry((obj.id.kind, obj.name.fold_identifier()))
                .or_default()
                .push(obj.id.clone());

            // TableExtension → base table name (lowercased).
            if obj.id.kind == ObjectKind::TableExtension {
                match obj.extends_target {
                    Some(ref target) => {
                        if target.starts_with('#') {
                            guid_targeted_table_extensions.push(obj.id.clone());
                        }
                        table_extensions
                            .entry(target.fold_identifier())
                            .or_default()
                            .push(obj.id.clone())
                    }
                    None => untargeted_table_extensions.push(obj.id.clone()),
                }
            }

            if matches!(
                obj.id.kind,
                ObjectKind::PageExtension | ObjectKind::ReportExtension
            ) && obj
                .extends_target
                .as_deref()
                .is_none_or(|t| t.starts_with('#'))
            {
                unplaced_page_report_extensions.push(obj.id.clone());
            }

            // PageExtension → base page name (lowercased) — the Task 1 analog
            // of the TableExtension index above.
            if obj.id.kind == ObjectKind::PageExtension
                && let Some(ref target) = obj.extends_target
            {
                page_extensions
                    .entry(target.fold_identifier())
                    .or_default()
                    .push(obj.id.clone());
            }

            // ReportExtension → base report name (lowercased) — the
            // roadmap-closure plan Task 1 analog of the Table/Page indexes
            // above.
            if obj.id.kind == ObjectKind::ReportExtension
                && let Some(ref target) = obj.extends_target
            {
                report_extensions
                    .entry(target.fold_identifier())
                    .or_default()
                    .push(obj.id.clone());
            }
        }

        // Interface implementers by identity (ENG-152; ENG-142's bases).
        let interfaces = InterfaceImplementers::build(graph);

        // An object declared `ObsoleteState = Moved`/`Removed` binds no
        // reference while another of its name or number exists
        // (`ObjectNode::obsolete_gone`): Base Application's `Moved` stub of
        // `No. Series` gives way to Business Foundation's table, for its own
        // code and for every app that sees both.
        let gone: HashSet<&ObjectNodeId> = graph
            .objects
            .iter()
            .filter(|o| o.obsolete_gone)
            .map(|o| &o.id)
            .collect();
        if !gone.is_empty() {
            let prune = |ids: &mut Vec<ObjectNodeId>| {
                if ids.iter().any(|id| !gone.contains(id)) {
                    ids.retain(|id| !gone.contains(id));
                }
            };
            objects_by_name.values_mut().for_each(prune);
            objects_by_id.values_mut().for_each(prune);
            objs_by_number.retain(|&(_, kind, n), id| {
                !gone.contains(&*id)
                    || !objects_by_id
                        .get(&(kind, n))
                        .is_some_and(|ids| ids.iter().any(|o| !gone.contains(o)))
            });
        }

        ResolveIndex {
            objs_by_number,
            objects_by_id,
            objects_by_name,
            table_extensions,
            untargeted_table_extensions,
            guid_targeted_table_extensions,
            unplaced_page_report_extensions,
            page_extensions,
            report_extensions,
            some_builds_extensions,
            interfaces,
        }
    }

    /// Census only: move every field out, boxed and named, so a probe can drop
    /// them one at a time and read the heap delta. Production never calls it.
    /// A new field must be added here; `census_parts_names_every_field` fails
    /// until it is.
    #[doc(hidden)]
    pub fn census_parts(self) -> Vec<(&'static str, Box<dyn std::any::Any + Send>)> {
        let ResolveIndex {
            objs_by_number,
            objects_by_id,
            objects_by_name,
            table_extensions,
            untargeted_table_extensions,
            guid_targeted_table_extensions,
            unplaced_page_report_extensions,
            page_extensions,
            report_extensions,
            some_builds_extensions,
            interfaces,
        } = self;
        vec![
            ("objs_by_number", Box::new(objs_by_number)),
            ("objects_by_id", Box::new(objects_by_id)),
            ("objects_by_name", Box::new(objects_by_name)),
            ("table_extensions", Box::new(table_extensions)),
            (
                "untargeted_table_extensions",
                Box::new(untargeted_table_extensions),
            ),
            (
                "guid_targeted_table_extensions",
                Box::new(guid_targeted_table_extensions),
            ),
            (
                "unplaced_page_report_extensions",
                Box::new(unplaced_page_report_extensions),
            ),
            ("page_extensions", Box::new(page_extensions)),
            ("report_extensions", Box::new(report_extensions)),
            ("some_builds_extensions", Box::new(some_builds_extensions)),
            ("interfaces", Box::new(interfaces)),
        ]
    }

    /// All overloads of `name_lc` declared in `obj` — [`WorldMode::CallerClosure`]
    /// or [`WorldMode::AnalyzedSnapshot`] (no scoping needed; the object id is
    /// already fully-qualified).
    ///
    /// Yields every `graph.routines` row of `(obj, name_lc)` in merged order,
    /// multiplicity kept (physical duplicate rows included). Empty when
    /// nothing is found.
    ///
    /// `RoutineNodeId` sorts by `(object, name_lc, …)` first, so these rows
    /// are one contiguous run of the sorted list: a binary search finds it,
    /// with no per-call allocation and no per-routine map (the map this
    /// replaced was 50.03 of 56.81 MiB per idle updater on the CG corpus,
    /// embedded mode, root 1; see `docs/2026-10-04-step2-index-census.md`).
    /// `graph.routines` must be sorted (the `NodeSet` invariant) and consistent
    /// with the object maps the caller also uses; the index holds no routines.
    pub fn routines_in_object<'g>(
        &self,
        graph: &'g ProgramGraph,
        obj: &ObjectNodeId,
        name_lc: &str,
    ) -> impl ExactSizeIterator<Item = &'g RoutineNodeId> + Clone + use<'g> {
        crate::program::resolve::reads::GraphReads::routines_named(graph, obj, name_lc)
            .map(|r| &r.id)
    }

    /// Resolve an object by its **numeric AL id** as seen from `from`
    /// ([`WorldMode::CallerClosure`]) — fail-closed (I1).
    ///
    /// Search order (by NUMBER: object ids are unique across installed apps, so
    /// the own app may win here, unlike a name, ENG-193):
    /// 1. `from` itself always wins (own-app shadow), short-circuiting before
    ///    computing the closure.
    /// 2. Otherwise, exactly ONE `(kind, declared_id)` match among `from`'s
    ///    transitive dependency closure resolves; more than one VISIBLE
    ///    dependency match is an unprovable cross-app collision and DECLINES
    ///    (`None`) rather than guessing via the lowest-`NodeId` tiebreak (a
    ///    confident WRONG pick is the cardinal sin — I1).
    ///
    /// Objects whose declaring app is NOT in the closure are invisible.
    ///
    /// `graph` is required to compute the transitive closure on demand;
    /// the closure is NOT cached here (Phase 1 — if call-hot, cache in a later
    /// phase or pre-expand into a per-app index).
    pub fn object_by_number(
        &self,
        graph: &ProgramGraph,
        from: AppRef,
        kind: ObjectKind,
        declared_id: i64,
    ) -> Option<ObjectNodeId> {
        crate::program::resolve::reads::probe();
        // Prefer `from` itself (avoids building the closure set in the common case).
        if let Some(oid) = self.objs_by_number.get(&(from, kind, declared_id)) {
            return Some(oid.clone());
        }

        // No own-app declaration: search the rest of the closure (cycle-safe;
        // `from` is skipped below). `objs_by_number` already holds at most
        // one entry per `(app, kind, declared_id)` (first/lowest-id wins on a
        // same-app duplicate), so at most one match can come from any single
        // app — more than one app matching is a genuine cross-app collision.
        let closure = graph.topology.closure(from);
        let mut found: Option<&ObjectNodeId> = None;
        for &app in &closure {
            if app == from {
                continue;
            }
            if let Some(oid) = self.objs_by_number.get(&(app, kind, declared_id)) {
                if found.is_some() {
                    return None; // >1 dependency declares this (kind, id) — decline.
                }
                found = Some(oid);
            }
        }
        found.cloned()
    }

    /// Resolve an [`ObjectRef`] (a `SourceTable`/`TableNo`/page-control target)
    /// of the given `kind`, as seen from `from` — the ONE shared, fail-closed
    /// helper Tasks 5–7 call.
    ///
    /// Unlike [`Self::object_by_number`]/[`ProgramGraph::resolve_object`]
    /// (which silently pick the lowest-`ObjectNodeId` "best" match across the
    /// closure and never signal ambiguity), this is deliberately stricter:
    /// more than one distinct in-closure declaration is an unprovable case and
    /// this DECLINES ([`ObjectRefResolution::Ambiguous`]) rather than guessing
    /// — "a guessed id is the cardinal sin". Only [`ObjectRefResolution::Unique`]
    /// ever carries an id.
    ///
    /// - [`ObjectRef::Id`] matches a declared numeric object id of the SAME
    ///   `kind` only, via [`Self::objects_by_id`] filtered to `from`'s
    ///   dependency closure (self included). An object declared in `from`'s
    ///   OWN app always wins over any dependency's same-`(kind, id)` object
    ///   (own-app shadow by NUMBER only — matches `object_by_number`'s
    ///   self-shortcut; the Name arm below has none since ENG-193), so two DEPENDENCIES
    ///   sharing an id — an anomaly that a merged whole-program snapshot can
    ///   surface even though a real compile never would — is `Ambiguous` only
    ///   when NEITHER is `from` itself.
    /// - [`ObjectRef::Name`] matches by `kind` + lowercased name within the
    ///   closure via [`Self::objects_by_name`], `from`'s own app included and NOT
    ///   preferred (ENG-193): alc ranks no app first by name. Without namespaces
    ///   an own and a dependency object of one name never compile together
    ///   unqualified (AL0275 at the reference), and with namespaces the file's
    ///   `namespace`/`using` decide, so the own app's object may be the wrong one
    ///   (`namespace C; using A;` binds the dependency's `A.X` over the own
    ///   `W.X`). One visible candidate is `Unique`, more `Ambiguous`.
    /// - When the ref matches no declared object anywhere in the whole
    ///   snapshot, the result is [`ObjectRefResolution::Unresolved`]. When it
    ///   matches a declared object whose app is outside `from`'s closure, the
    ///   result is [`ObjectRefResolution::OutOfClosure`] — a distinct, more
    ///   informative decline than `Unresolved` (the reference is real, just
    ///   unreachable from here).
    ///
    /// A namespace written before the name ([`ObjectRef::namespace`]) also decides
    /// (ENG-1302): an object of another namespace isn't meant, and one whose own
    /// namespace isn't known makes the answer `Ambiguous`, even as the only match.
    pub fn resolve_object_ref(
        &self,
        graph: &ProgramGraph,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution {
        crate::program::resolve::reads::probe();
        let Some(in_closure) = self.ref_candidates(graph, &from, kind, r) else {
            return ObjectRefResolution::Unresolved;
        };
        match in_closure.as_slice() {
            [] => ObjectRefResolution::OutOfClosure,
            [(one, true)] => ObjectRefResolution::Unique((*one).clone()),
            _ => ObjectRefResolution::Ambiguous,
        }
    }

    /// The objects [`Self::resolve_object_ref`] chose among: every candidate
    /// visible from `from` (after the own-app shadow for a number), in index
    /// order. Two or more, or one that isn't sure to stand in the written
    /// namespace, is that function's `Ambiguous`; empty is any of its other
    /// declines. ENG-828: a page run follows each candidate of an ambiguous part
    /// as a may-run route.
    pub fn object_ref_candidates(
        &self,
        graph: &ProgramGraph,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> Vec<ObjectNodeId> {
        crate::program::resolve::reads::probe();
        self.ref_candidates(graph, &from, kind, r)
            .unwrap_or_default()
            .into_iter()
            .map(|(o, _)| o.clone())
            .collect()
    }

    /// The one candidate rule of [`Self::resolve_object_ref`] and
    /// [`Self::object_ref_candidates`]: `None` when no object anywhere matches,
    /// else the matches in `from`'s closure, each with whether it surely fits what
    /// is written. A written namespace leaves out the objects of every other one;
    /// one whose own namespace isn't known stays, as a match that isn't sure, and
    /// so does one in place of which an app that isn't loaded may be meant
    /// ([`crate::program::resolve::reads::surely_names`]).
    fn ref_candidates<'s>(
        &'s self,
        graph: &ProgramGraph,
        from: &ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> Option<Vec<(&'s ObjectNodeId, bool)>> {
        let candidates = match r {
            ObjectRef::Id(n) => self.objects_by_id.get(&(kind, *n)),
            ObjectRef::Name { normalized_lc, .. } => {
                self.objects_by_name.get(&(kind, normalized_lc.clone()))
            }
        }
        .map(Vec::as_slice)
        .unwrap_or(&[]);
        if candidates.is_empty() {
            return None;
        }
        // Own-app shadow, for NUMBERS only: `from`'s own declaration wins over
        // any dependency's same-`(kind, id)` object (object numbers are unique
        // across installed apps), as `object_by_number` does. A name has no
        // such shadow since ENG-193: the own app's object competes with every
        // other visible one.
        if matches!(r, ObjectRef::Id(_))
            && let Some(own) = candidates.iter().find(|oid| oid.app == from.app)
        {
            return Some(vec![(own, true)]);
        }
        let closure = graph.topology.closure(from.app);
        // `None`: may fit.
        let fits = |oid: &ObjectNodeId| match r.namespace() {
            None => Some(true),
            Some(written) => {
                let o = graph.object(oid)?;
                is_in_namespace(o.own_namespace(), written).filter(|there| {
                    !there || crate::program::resolve::reads::surely_names(from.app, o, graph)
                })
            }
        };
        Some(
            candidates
                .iter()
                .filter(|oid| closure.contains(&oid.app))
                .filter_map(|oid| match fits(oid) {
                    Some(false) => None,
                    sure => Some((oid, sure.is_some())),
                })
                .collect(),
        )
    }

    /// [`Self::resolve_object_ref`] for proofs that must not guess (#264's
    /// closed-enum facts). The graph holds no namespaces, so a name may mean an
    /// object of another namespace than an own-app one of the same name (a
    /// `using`, or a qualified name whose qualifier is dropped). A NAME
    /// therefore resolves only when it is unique in the whole program
    /// ([`Self::name_is_unique`]); else it is
    /// [`ObjectRefResolution::Ambiguous`]. A NUMBER keeps the own-app rule,
    /// except that two own objects with one number are `Ambiguous`.
    pub fn resolve_object_ref_strict(
        &self,
        graph: &ProgramGraph,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution {
        crate::program::resolve::reads::probe();
        let ambiguous = match r {
            ObjectRef::Id(n) => self
                .objects_by_id
                .get(&(kind, *n))
                .is_some_and(|c| c.iter().filter(|o| o.app == from.app).count() > 1),
            ObjectRef::Name { normalized_lc, .. } => self
                .objects_by_name
                .get(&(kind, normalized_lc.clone()))
                .is_some_and(|c| c.len() > 1),
        };
        if ambiguous {
            return ObjectRefResolution::Ambiguous;
        }
        self.resolve_object_ref(graph, from, kind, r)
    }

    /// Whether exactly one object of `kind` is named `name_lc` (folded) in the
    /// whole program.
    pub fn name_is_unique(&self, kind: ObjectKind, name_lc: &str) -> bool {
        crate::program::resolve::reads::probe();
        self.objects_by_name
            .get(&(kind, name_lc.to_string()))
            .is_some_and(|c| c.len() == 1)
    }

    /// The one object of `kind` named `name_lc` (folded) in the whole program,
    /// or `None` when there is none or more than one.
    pub fn unique_object(&self, kind: ObjectKind, name_lc: &str) -> Option<&ObjectNodeId> {
        crate::program::resolve::reads::probe();
        match self
            .objects_by_name
            .get(&(kind, name_lc.to_string()))?
            .as_slice()
        {
            [only] => Some(only),
            _ => None,
        }
    }

    /// The extensions of kind `extension` (`TableExtension`, `PageExtension` or `ReportExtension`)
    /// that name `base_name_lc` (lowercased) as their base: [`WorldMode::AnalyzedSnapshot`],
    /// whole-program view (extensions live in reverse-dependent apps, outside the base's own
    /// closure). See `resolver::resolve_in_extendable_scope` for the closure- and access-filtered
    /// reader.
    pub fn extensions_of(&self, extension: ObjectKind, base_name_lc: &str) -> Extensions<'_> {
        crate::program::resolve::reads::probe();
        let by_name = match extension {
            ObjectKind::TableExtension => &self.table_extensions,
            ObjectKind::PageExtension => &self.page_extensions,
            ObjectKind::ReportExtension => &self.report_extensions,
            _ => return Extensions::default(),
        };
        // Nearly always empty: no key is built then.
        let some_builds = (!self.some_builds_extensions.is_empty())
            .then(|| (extension, base_name_lc.to_string()))
            .and_then(|key| self.some_builds_extensions.get(&key));
        Extensions {
            certain: by_name.get(base_name_lc).map_or(&[], Vec::as_slice),
            some_builds: some_builds.map_or(&[], Vec::as_slice),
        }
    }

    /// The codeunits implementing interface `iface` or an interface derived
    /// from it (ENG-142), by identity (ENG-152, [`Self::build`]) —
    /// [`WorldMode::AnalyzedSnapshot`], whole-program view (implementers live in
    /// reverse-dependent apps).
    pub fn implementers_of(&self, iface: &ObjectNodeId) -> &[ObjectNodeId] {
        crate::program::resolve::reads::probe();
        self.interfaces.implementers_of(iface)
    }

    /// The codeunits a receiver bound `binding` (typed by `r`) dispatches to
    /// ([`InterfaceImplementers::for_binding`]).
    pub fn implementers_for(
        &self,
        binding: &InterfaceBinding,
        r: &InterfaceRef,
    ) -> Vec<ObjectNodeId> {
        crate::program::resolve::reads::probe();
        self.interfaces.for_binding(false, binding, r)
    }

    /// Whether interface `derived` is `base` or derives from it, transitively,
    /// by identity ([`InterfaceImplementers::is_or_derives`]).
    pub fn interface_is_or_derives(&self, derived: &ObjectNodeId, base: &ObjectNodeId) -> bool {
        crate::program::resolve::reads::probe();
        self.interfaces.is_or_derives(derived, base)
    }

    /// G24: the closed enums implementing `interface_name_lc` that map a value
    /// (an `Implementation`, `DefaultImplementation` or
    /// `UnknownValueImplementation`) to a codeunit that does not resolve,
    /// strictly from the enum's own app, to exactly one codeunit. Such a value
    /// dispatches to code outside the program, whatever routes the site has.
    /// Only closed enums carry their mappings (`ObjectNode::enum_impls`), so an
    /// extensible enum is never listed here. A mapped codeunit must declare
    /// the interface itself, so one that exists anywhere in the program is an
    /// implementer the site's routes cover (or a to-less dependency route):
    /// what this finds is a mapping into an app missing from the closure.
    pub fn unmapped_enum_implementers(
        &self,
        graph: &ProgramGraph,
        binding: &InterfaceBinding,
        r: &InterfaceRef,
    ) -> Vec<ObjectNodeId> {
        crate::program::resolve::reads::probe();
        let enums = self.interfaces.for_binding(true, binding, r);
        enums
            .iter()
            .filter_map(|id| graph.object(id))
            .filter(|o| {
                // ENG-142 (review, Fable; sol r2): an enum's mappings are keyed by
                // the interface it implements, which may derive from this one,
                // whole-object `#if` arms each naming another. Every mapping
                // whose interface is (by identity, ENG-152: bound from the enum's
                // own app) this one or derives from it counts; a mapping key that
                // binds nothing, or a receiver that binds nothing, may be it.
                o.enum_impls
                    .iter()
                    .filter(|(i, _)| {
                        let key = graph.bind_interface(o.id.app, i);
                        key == InterfaceBinding::Unbound
                            || *binding == InterfaceBinding::Unbound
                            || key.ids().iter().any(|k| {
                                binding
                                    .ids()
                                    .iter()
                                    .any(|b| self.interface_is_or_derives(k, b))
                            })
                    })
                    .any(|(_, codeunit)| {
                        !matches!(
                            self.resolve_object_ref_strict(
                                graph,
                                o.id.clone(),
                                ObjectKind::Codeunit,
                                codeunit
                            ),
                            ObjectRefResolution::Unique(_)
                        )
                    })
            })
            .map(|o| o.id.clone())
            .collect()
    }

    /// Resolve field `field_lc` against the VISIBILITY-SCOPED table field
    /// surface for `base` — the base table's own fields plus every
    /// `TableExtension` field visible in `from_object`'s compile-time app
    /// dependency closure (Task 3; mirrors `resolve_in_table_scope`'s
    /// identical base+extension, closure-filtered scoping for ROUTINES —
    /// see that function's doc for the full visibility rationale, which
    /// applies identically here to FIELDS).
    ///
    /// # Visibility scoping (fail-closed, same discipline as routines)
    ///
    /// [`Self::extensions_of`] is whole-snapshot
    /// (`WorldMode::AnalyzedSnapshot` — no app-scoping). A `TableExtension`
    /// declared in an app OUTSIDE `from_object`'s transitive dependency
    /// closure is a symbol `from_object`'s own app never imported — the real
    /// AL compiler could never resolve a field access against it, so it is
    /// dropped from the candidate scope entirely, never merely deprioritized.
    /// `base` itself is gated the same way, defense-in-depth.
    ///
    /// # Cardinality
    ///
    /// A UNIQUE match across base + visible extensions resolves
    /// (`Some(FieldNode)`); zero or more-than-one visible declaration
    /// declines (`None`) — never guess among ambiguous same-name field
    /// declarations (the cardinal sin).
    ///
    /// # Provenance dedup (round-2 addendum)
    ///
    /// Before the cardinality check, matches are deduped BY PROVENANCE: an
    /// IDENTICAL `(declaring object, name, type text)` triple counted more
    /// than once — e.g. a field declared inside BOTH branches of a source
    /// `#if`/`#else` (`FieldDecl` extraction, like `globals`/`locals`,
    /// collects from both branches — see `al_syntax::ir::decl::ObjectDecl`'s
    /// doc) — collapses to ONE, so harmless re-parse duplication never
    /// manufactures an artificial ambiguity. Only a genuinely DIFFERENT
    /// declaration (a different declaring object, or the SAME object
    /// declaring two DIFFERENT types under the same field name) counts as a
    /// real duplicate. Every real duplicate-decline is logged (declaring
    /// object id + field name) for measurement, per the round-2 addendum.
    pub fn field_in_table(
        &self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<FieldNode> {
        self.field_with_owner_in_table(graph, from_object, base, field_lc)
            .map(|(field, _)| field)
    }

    /// [`Self::field_in_table`], with the object that DECLARES the field (the
    /// table, or the table extension that added it): a field's type text is
    /// resolved where it was written (#264).
    pub fn field_with_owner_in_table(
        &self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        self.field_with_owner_in_table_from(graph, from_object.id.app, base, field_lc)
    }

    /// [`Self::field_with_owner_in_table`] from an app: the only part of
    /// `from_object` it reads (the reads facade keys its query by it).
    pub fn field_with_owner_in_table_from(
        &self,
        graph: &ProgramGraph,
        from_app: AppRef,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        self.field_matching_in_table_from(graph, from_app, base, field_lc, |f| {
            f.name_lc == field_lc
        })
    }

    /// [`Self::field_with_owner_in_table_from`] by the field's NUMBER
    /// (`RecRef.Field(<no>)`, ENG-06): the same scope, dedup and
    /// duplicate-decline rules.
    pub fn field_numbered_in_table_from(
        &self,
        graph: &ProgramGraph,
        from_app: AppRef,
        base: &ObjectNodeId,
        number: i64,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        self.field_matching_in_table_from(graph, from_app, base, &number.to_string(), |f| {
            f.number == Some(number)
        })
    }

    /// The one field of `base`'s visible table surface (the table and its
    /// closure-visible extensions) that `is_it` accepts; `what` names it in
    /// the duplicate-decline log.
    fn field_matching_in_table_from(
        &self,
        graph: &ProgramGraph,
        from_app: AppRef,
        base: &ObjectNodeId,
        what: &str,
        is_it: impl Fn(&FieldNode) -> bool,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        let closure = graph.topology.closure(from_app);
        if !closure.contains(&base.app) {
            return None;
        }
        let base_obj = Self::find_object(graph, base)?;

        let mut matches: Vec<(&ObjectNodeId, &FieldNode)> = base_obj
            .fields
            .iter()
            .filter(|f| is_it(f))
            .map(|f| (base, f))
            .collect();

        let base_name_lc = base_obj.name.fold_identifier();
        for (ext_id, some_builds) in self
            .extensions_of(ObjectKind::TableExtension, &base_name_lc)
            .each()
        {
            // A field of some builds is no match (ENG-1186): `table_scope_may_have_field` has it.
            if some_builds || !closure.contains(&ext_id.app) {
                // Outside from_object's dependency closure: invisible, not a
                // candidate (fail-closed — mirrors `resolve_in_table_scope`).
                continue;
            }
            let Some(ext_obj) = Self::find_object(graph, ext_id) else {
                continue;
            };
            matches.extend(
                ext_obj
                    .fields
                    .iter()
                    .filter(|f| is_it(f))
                    .map(|f| (ext_id, f)),
            );
        }

        // Dedupe identical (declaring object, name, type) triples — see this
        // function's doc for why (harmless #if/#else re-parse duplication
        // must never manufacture an artificial ambiguity).
        // Each kept field carries whether any of its equal copies is in some builds only
        // (ENG-625), and their access, `None` when they differ (ENG-631): the fold must not
        // lose that.
        let mut deduped: Vec<(&ObjectNodeId, &FieldNode, bool, _)> = Vec::new();
        for m in matches {
            match deduped.iter_mut().find(|(oid, f, _, _)| {
                // The name and number too (ENG-06): two `#if` declarations
                // of one number with different names, or of one name with
                // different numbers, are two fields.
                **oid == *m.0
                    && f.type_text == m.1.type_text
                    && f.name_lc == m.1.name_lc
                    && f.number == m.1.number
            }) {
                Some((_, _, conditional, access)) => {
                    *conditional |= m.1.conditional;
                    if *access != m.1.access {
                        *access = None;
                    }
                }
                None => deduped.push((m.0, m.1, m.1.conditional, m.1.access)),
            }
        }

        match deduped.as_slice() {
            [(owner, f, conditional, access)] => Some((
                FieldNode {
                    conditional: *conditional,
                    access: *access,
                    ..(*f).clone()
                },
                (*owner).clone(),
            )),
            [] => None,
            _ => {
                log::debug!(
                    "field_in_table: duplicate field {what:?} on table {base:?} declines \
                     (candidates: {:?})",
                    deduped
                        .iter()
                        .map(|(oid, ..)| (*oid).clone())
                        .collect::<Vec<_>>()
                );
                None
            }
        }
    }

    /// Whether a routine (ANY arity, ANY access level) named `name_lc`
    /// exists anywhere in the VISIBILITY-SCOPED table surface for `base` —
    /// the SAME base + closure-visible-`TableExtension` scope
    /// [`Self::field_in_table`] itself consults for fields (round-2
    /// soundness correction, record-field chains plan Task 4).
    ///
    /// # Why this exists: the non-method `Member` AST shape is AMBIGUOUS
    ///
    /// AL's parens are OPTIONAL on a zero-argument procedure call
    /// (`Rec.Insert;` compiles — the Code Cop AA0008 flags the missing
    /// parens as a STYLE issue, not a compile error). A parens-less call
    /// therefore parses to the EXACT SAME AST shape as a plain field/
    /// property access: `ExprKind::Member{object, member}` with no
    /// enclosing `Call` node at all. Every consumer that types a
    /// non-method `Member` as a RECORD FIELD (`infer_compound_member_
    /// receiver`'s field arm, and the bare implicit-Rec quoted-field arm in
    /// `infer_receiver_type`) MUST check this FIRST — if a same-named
    /// routine exists anywhere a parens-less call to it could legally
    /// target, typing `member`/the bare identifier as a field instead would
    /// risk a false `Source`/`Catalog` edge, the cardinal sin. This
    /// function is the fail-closed gate: it only ever WIDENS the decline
    /// set (a `true` result blocks field-typing; it never causes one), so a
    /// caller composing `!table_scope_has_routine(..) && field_in_table(..)`
    /// stays fail-closed by construction.
    ///
    /// # Scope, deliberately NOT access-filtered
    ///
    /// Unlike [`crate::program::resolve::resolver::resolve_in_table_scope`]
    /// (which additionally filters candidates by `Access` — `Local`/
    /// `Internal`/`Protected`/`Public` visibility from the caller), this
    /// function checks EXISTENCE alone across the closure-visible scope. A
    /// routine that would be `Access`-excluded from an actual call still
    /// signals a real symbol collision worth declining over — over-
    /// declining is always the safe direction, and skipping access
    /// filtering keeps this check simple and keeps it in lockstep with
    /// `field_in_table`'s own (access-agnostic — fields have no `Access`
    /// modifier) visibility discipline.
    pub fn table_scope_has_routine(
        &self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        name_lc: &str,
    ) -> bool {
        self.table_scope_has_routine_from(graph, from_object.id.app, base, name_lc)
    }

    /// [`Self::table_scope_has_routine`] from an app (all it reads of
    /// `from_object`).
    pub fn table_scope_has_routine_from(
        &self,
        graph: &ProgramGraph,
        from_app: AppRef,
        base: &ObjectNodeId,
        name_lc: &str,
    ) -> bool {
        let closure = graph.topology.closure(from_app);
        if !closure.contains(&base.app) {
            return false;
        }
        if self
            .routines_in_object(graph, base, name_lc)
            .next()
            .is_some()
        {
            return true;
        }
        let Some(base_obj) = Self::find_object(graph, base) else {
            return false;
        };
        let base_name_lc = base_obj.name.fold_identifier();
        // One of some builds blocks too (ENG-1186): `true` only ever widens the decline.
        for (ext_id, _) in self
            .extensions_of(ObjectKind::TableExtension, &base_name_lc)
            .each()
        {
            if !closure.contains(&ext_id.app) {
                // Outside from_object's dependency closure: invisible, not a
                // candidate — mirrors `field_in_table`'s identical filter.
                continue;
            }
            if self
                .routines_in_object(graph, ext_id, name_lc)
                .next()
                .is_some()
            {
                return true;
            }
        }
        false
    }

    /// Whether a field named `field_lc` is declared anywhere in the
    /// visibility-scoped table surface for `base` (the table and its
    /// closure-visible extensions), whatever its type and however many
    /// declarations it has. Unlike [`Self::field_in_table`], which types a
    /// field only when it is unique, this answers "may the name be a field?"
    /// for proofs that must not mistake an ambiguous field for no field (#264).
    /// `true` when `base` is outside `from_object`'s closure or is not found,
    /// since its fields cannot then be ruled out. An untargeted table
    /// extension (see [`Self::untargeted_table_extensions_in`]) may extend
    /// `base`, so its fields count too.
    pub fn table_scope_may_have_field(
        &self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        self.table_scope_may_have_field_from(graph, from_object.id.app, base, field_lc)
    }

    /// ENG-625 (reviews r2): `base`'s table scope declares a field `field_lc` in EVERY build:
    /// some declaration of it, on the table or a visible name-targeted extension, is not
    /// [`FieldNode::conditional`]. Duplicates do not matter here: the name is a field either way.
    /// ENG-628: nor in a declaration of another app while `from_object`'s closure is not complete
    /// ([`crate::program::topology::DependencyGraph::closure_complete`]): the version that runs
    /// may lack it.
    pub fn table_scope_field_in_every_build(
        &self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        self.table_scope_field_in_every_build_from(graph, from_object.id.app, base, field_lc)
    }

    /// [`Self::table_scope_field_in_every_build`] from an app (all it reads of
    /// `from_object`).
    pub fn table_scope_field_in_every_build_from(
        &self,
        graph: &ProgramGraph,
        from_app: AppRef,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        let closure = graph.topology.closure(from_app);
        if !closure.contains(&base.app) {
            return false;
        }
        let Some(base_obj) = Self::find_object(graph, base) else {
            return false;
        };
        // ENG-628: another app's declaration while the closure is not complete (a dependency
        // missing or loaded below the version required) may not be the one that runs.
        let complete = graph.topology.closure_complete(from_app);
        let declares = |o: &ObjectNode| {
            (complete || o.id.app == from_app)
                && o.fields
                    .iter()
                    .any(|f| f.name_lc.as_ref() == field_lc && !f.conditional)
        };
        declares(base_obj)
            || self
                .extensions_of(ObjectKind::TableExtension, &base_obj.name.fold_identifier())
                .each()
                .filter(|(ext_id, some_builds)| !some_builds && closure.contains(&ext_id.app))
                .filter_map(|(ext_id, _)| Self::find_object(graph, ext_id))
                .any(declares)
    }

    /// [`Self::table_scope_may_have_field`] from an app (all it reads of
    /// `from_object`).
    pub fn table_scope_may_have_field_from(
        &self,
        graph: &ProgramGraph,
        from_app: AppRef,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        let closure = graph.topology.closure(from_app);
        if !closure.contains(&base.app) {
            return true;
        }
        let Some(base_obj) = Self::find_object(graph, base) else {
            return true;
        };
        let declares = |o: &ObjectNode| o.fields.iter().any(|f| f.name_lc.as_ref() == field_lc);
        if declares(base_obj) {
            return true;
        }
        let base_name_lc = base_obj.name.fold_identifier();
        // ENG-628 (sol r2): a GUID-targeted extension is not found by the table's name, so it
        // may extend this table, as the procedure checks read it (`resolver.rs`).
        self.extensions_of(ObjectKind::TableExtension, &base_name_lc)
            .each()
            .map(|(ext_id, _)| ext_id)
            .filter(|ext_id| closure.contains(&ext_id.app))
            .chain(self.untargeted_table_extensions_from(graph, from_app))
            .chain(self.guid_targeted_table_extensions_from(graph, from_app))
            .any(|ext_id| Self::find_object(graph, ext_id).is_none_or(declares))
    }

    /// The table extensions in `from_object`'s closure that have NO
    /// `extends_target` (#264 N2-1: `#if` alternatives extending different
    /// tables). Each may extend any table, so a proof that asks "may this
    /// table have member X?" must read them for every table.
    pub fn untargeted_table_extensions_in<'a>(
        &'a self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
    ) -> impl Iterator<Item = &'a ObjectNodeId> {
        self.untargeted_table_extensions_from(graph, from_object.id.app)
    }

    /// [`Self::untargeted_table_extensions_in`] from an app (all it reads of
    /// `from_object`).
    pub fn untargeted_table_extensions_from<'a>(
        &'a self,
        graph: &ProgramGraph,
        from_app: AppRef,
    ) -> impl Iterator<Item = &'a ObjectNodeId> + use<'a> {
        crate::program::resolve::reads::probe();
        // Nearly always empty, and asked per bare call of a common name (ENG-584).
        let closure = if self.untargeted_table_extensions.is_empty() {
            Default::default()
        } else {
            graph.topology.closure(from_app)
        };
        self.untargeted_table_extensions
            .iter()
            .filter(move |ext_id| closure.contains(&ext_id.app))
    }

    /// The table extensions in `from_object`'s closure whose target is GUID-qualified
    /// (`#<guid>#T`): not found by their table's name, so a proof that asks "may this
    /// table have procedure X?" must read them for every table (ENG-492 sol r2).
    pub fn guid_targeted_table_extensions_in<'a>(
        &'a self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
    ) -> impl Iterator<Item = &'a ObjectNodeId> {
        self.guid_targeted_table_extensions_from(graph, from_object.id.app)
    }

    /// [`Self::guid_targeted_table_extensions_in`] from an app (all it reads of
    /// `from_object`).
    pub fn guid_targeted_table_extensions_from<'a>(
        &'a self,
        graph: &ProgramGraph,
        from_app: AppRef,
    ) -> impl Iterator<Item = &'a ObjectNodeId> + use<'a> {
        crate::program::resolve::reads::probe();
        let closure = if self.guid_targeted_table_extensions.is_empty() {
            Default::default()
        } else {
            graph.topology.closure(from_app)
        };
        self.guid_targeted_table_extensions
            .iter()
            .filter(move |ext_id| closure.contains(&ext_id.app))
    }

    /// ENG-595: the page and report extensions in `from_object`'s closure that are listed
    /// under no base's name (no target, or a `#<guid>#Name` one): each may extend any page
    /// or report, so a sibling search must read them for every base.
    pub fn unplaced_page_report_extensions_in<'a>(
        &'a self,
        graph: &ProgramGraph,
        from_object: &ObjectNode,
    ) -> impl Iterator<Item = &'a ObjectNodeId> {
        self.unplaced_page_report_extensions_from(graph, from_object.id.app)
    }

    /// [`Self::unplaced_page_report_extensions_in`] from an app (all it reads of
    /// `from_object`).
    pub fn unplaced_page_report_extensions_from<'a>(
        &'a self,
        graph: &ProgramGraph,
        from_app: AppRef,
    ) -> impl Iterator<Item = &'a ObjectNodeId> + use<'a> {
        crate::program::resolve::reads::probe();
        let closure = if self.unplaced_page_report_extensions.is_empty() {
            Default::default()
        } else {
            graph.topology.closure(from_app)
        };
        self.unplaced_page_report_extensions
            .iter()
            .filter(move |ext_id| closure.contains(&ext_id.app))
    }

    /// Look up an `ObjectNode` by id (`NodeSet::find`, ENG-84: the element a binary
    /// search finds; `graph.objects` is sorted by `ObjectNodeId` at construction,
    /// `build_program_graph` Step 4 / every in-memory test fixture).
    fn find_object<'g>(graph: &'g ProgramGraph, id: &ObjectNodeId) -> Option<&'g ObjectNode> {
        graph.objects.find(id).map(|i| &graph.objects[i])
    }

    /// Whether `from` is an extension object that DIRECTLY extends `target`,
    /// by RESOLVED OBJECT IDENTITY (never a lowercased-name comparison) —
    /// the visibility test `object_has_visible_member_candidate`
    /// (`resolver.rs`) uses for `Access::Protected` (beyond-1B.3b Task 1),
    /// generalized across every AL extension kind (not hardcoded to
    /// `TableExtension`).
    ///
    /// Three independent guards, ALL required:
    /// 1. **Kind-compatible.** `from.kind.is_extension_kind()` AND
    ///    `from.kind.extension_base_kind() == Some(target.kind)` — a
    ///    `TableExtension` can only extend a `Table`, a `PageExtension` only
    ///    a `Page`, etc. Rules out a same-named-but-wrong-kind object by
    ///    construction, not by luck.
    /// 2. **Direct, never transitive.** Only `from`'s OWN `extends_target` is
    ///    consulted — "extension of an extension" is not an AL construct, so
    ///    there is nothing to walk transitively.
    /// 3. **Identity-resolved.** `from`'s `extends_target` (a raw name) is
    ///    resolved via [`Self::resolve_object_ref`] (dependency-closure-scoped
    ///    from `from`). [`Extends::Yes`] needs EXACTLY `target`'s
    ///    `ObjectNodeId`. Where the name gives no one object, or the extension
    ///    has no one base (ENG-1201), it is [`Extends::NotKnown`] for each
    ///    object that its base, as written, may mean, and `No` for the rest.
    ///
    /// Deliberately **NOT reverse**: a base object does not "extend" its own
    /// extension, so `object_extends(base, extension)` is always `No` — a
    /// base object's `Protected` members stay invisible from a caller that is
    /// itself the extension only via the symmetric self/extends check at the
    /// visibility call site, never via this function returning `Yes`
    /// backwards. And **NEVER peer**: a sibling extension `ExtB`'s
    /// `extends_target` resolves to the shared BASE, never to a co-extension
    /// `ExtA` — so `object_extends(ExtB, ExtA)` is always `No`, closing the
    /// peer-extension `Protected`-bleed gap (the biggest latent false-`Source`
    /// this task closes).
    pub fn object_extends(
        &self,
        graph: &ProgramGraph,
        from: &ObjectNodeId,
        target: &ObjectNodeId,
    ) -> Extends {
        if !from.kind.is_extension_kind() || from.kind.extension_base_kind() != Some(target.kind) {
            return Extends::No;
        }
        // An object that is not in the graph: nothing says what it extends, or what its name is.
        let (Some(from_obj), Some(target_obj)) = (
            Self::find_object(graph, from),
            Self::find_object(graph, target),
        ) else {
            return Extends::NotKnown;
        };
        if let Some(extends) = from_obj.extends_target.as_deref() {
            // Digits are the number: alc 18.0.41 refuses `extends "50107"` (AL0806). It takes
            // `extends Mill."50107"`, where they are a name (ENG-1343).
            let named = (from_obj.namespaces.as_ref()).is_some_and(|n| n.extends.is_some());
            let base = match extends.parse() {
                Ok(number) if !named => ObjectRef::Id(number),
                _ => ObjectRef::Name {
                    raw: extends.to_string(),
                    normalized_lc: extends.fold_identifier(),
                    namespace: None,
                },
            };
            match self.resolve_object_ref(graph, from.clone(), target.kind, &base) {
                ObjectRefResolution::Unique(id) if &id == target => return Extends::Yes,
                ObjectRefResolution::Unique(_) => return Extends::No,
                ObjectRefResolution::Ambiguous
                | ObjectRefResolution::OutOfClosure
                | ObjectRefResolution::Unresolved => {}
            }
        }
        let number = target_obj.declared_id.map(|n| n.to_string());
        let names: Vec<String> = (target_obj.names())
            .map(|n| n.fold_identifier())
            .chain(number)
            .collect();
        // A package's symbols write a base in another app as `#<app>#Name`.
        let may_mean = |base: &SharedStr| {
            let base = base.fold_identifier();
            (names.iter())
                .any(|n| base == *n || base.starts_with('#') && base.ends_with(&format!("#{n}")))
        };
        if from_obj.bases().any(may_mean) {
            Extends::NotKnown
        } else {
            Extends::No
        }
    }
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

/// Whether a subscriber entry of app `app` with `builds` is in the build
/// (ENG-618): `None` in no build, `Some(true)` in some builds only (which, not
/// known), `Some(false)` in every build. Decided only by the symbols the app was
/// compiled with; without them a guarded entry is `Some(true)`.
fn some_builds(
    graph: &ProgramGraph,
    app: crate::program::node::AppRef,
    builds: &crate::program::resolve::event::SubscriberBuilds,
) -> Option<bool> {
    use crate::program::resolve::event::SubscriberBuilds;
    let guards = match builds {
        SubscriberBuilds::Every => return Some(false),
        SubscriberBuilds::Unknown => return Some(true),
        SubscriberBuilds::Guarded(guards) => guards,
    };
    let Some(symbols) = graph.compiled_symbols.get(&app) else {
        return Some(true);
    };
    let mut undecided = false;
    for g in guards {
        match crate::snapshot::compilation::preproc_holds(g, symbols) {
            Some(true) => return Some(false),
            Some(false) => {}
            None => undecided = true,
        }
    }
    undecided.then_some(true)
}

/// Whether readings with `builds` together are in every build (ENG-618): one
/// is `Every`, or the guards of all of them hold under every value of the
/// symbols they name (at most 12 symbols; more reads as not known, `false`).
/// A guard literal that names a whole condition (`"(A or B)"`) is one more
/// symbol here: it has one value per build, so the answer stays sound.
fn covers_every_build<'a>(
    builds: impl IntoIterator<Item = &'a crate::program::resolve::event::SubscriberBuilds>,
) -> bool {
    use crate::program::resolve::event::SubscriberBuilds;
    let mut guards: Vec<&al_syntax::ir::PreprocSymbols> = Vec::new();
    for b in builds {
        match b {
            SubscriberBuilds::Every => return true,
            SubscriberBuilds::Unknown => return false,
            SubscriberBuilds::Guarded(g) => guards.extend(g),
        }
    }
    let mut names: Vec<&str> = guards
        .iter()
        .flat_map(|g| g.iter().map(|(s, _)| s.as_str()))
        .collect();
    names.sort_unstable();
    names.dedup();
    if guards.is_empty() || names.len() > 12 {
        return false;
    }
    (0u32..1 << names.len()).all(|bits| {
        let value = |s: &str| {
            let i = names.binary_search(&s).expect("named");
            bits & (1 << i) != 0
        };
        guards.iter().any(|g| g.iter().all(|(s, v)| value(s) == *v))
    })
}

/// Build a [`SubscriberEntry`] from a resolved subscriber routine + parsed args;
/// `present` is [`some_builds`]' answer for the entry.
fn build_entry(
    sub_routine: &crate::program::node_extract::RoutineNode,
    args: &ParsedSubscriberArgs,
    present: Option<bool>,
) -> SubscriberEntry {
    let mut conditions = Vec::new();
    if present == Some(true) {
        conditions.push(Condition::SomeBuilds);
    }
    if sub_routine.subscriber_instance_manual {
        conditions.push(Condition::ManualBinding);
    }
    if args.skip_on_missing_license {
        conditions.push(Condition::SkipOnMissingLicense);
    }
    if args.skip_on_missing_permission {
        conditions.push(Condition::SkipOnMissingPermission);
    }
    SubscriberEntry {
        subscriber: sub_routine.id.clone(),
        conditions,
        element: args.element.as_deref().map(str::to_string),
    }
}

/// The publisher object an `[EventSubscriber]` names, as seen from the
/// subscriber's app `from`: by name, or by number (`Codeunit, 50`;
/// engine-switch S4.3b). `None` when the type is not one events are published
/// on, or no single object matches (both lookups fail closed on a cross-app
/// collision). The one resolver for subscriber wiring, the platform-publisher
/// injection and the IncludeSender preflight.
pub(crate) fn resolve_subscription_publisher<'g>(
    graph: &'g ProgramGraph,
    from: AppRef,
    args: &ParsedSubscriberArgs,
) -> Option<&'g ObjectNode> {
    if args.is_unreadable() {
        return None;
    }
    let kind = kind_from_object_type_str(&args.publisher_object_type)?;
    match args.publisher_id {
        Some(n) => graph.resolve_object_by_number(from, kind, n),
        None => graph.resolve_object(from, kind, &args.publisher_name),
    }
}

/// The table, page and report extensions of each base object, for event
/// subscription: an `[IntegrationEvent]` / `[BusinessEvent]` declared in an
/// extension is published on the object it extends, so a subscriber names the
/// base (`[EventSubscriber(ObjectType::Table, Database::"Error Message",
/// 'OnDrillDownSource', …)]` binds to the event Base Application's
/// `tableextension "Error Message Extension"` declares). Without this the
/// subscription was `Orphaned` and its event-flow edge was missing.
///
/// An extension is listed under the objects its app sees by its
/// `extends_target` name ([`ProgramGraph::visible_objects`]). When that is one
/// object, the extension is a CERTAIN extension of it. When several apps'
/// objects share the name (ENG-193), it is a SHARED extension of each: which
/// one it extends is not known, so a binding consults it only when the named
/// object and its certain extensions offer no candidate
/// ([`Self::visible`]). An extension whose `#if` copies extend different
/// objects is a shared extension of each too (ENG-1186). Enum extensions are
/// left out: enums publish no events.
pub(crate) struct PublisherExtensions {
    /// Base object → its certain extensions, in `graph.objects` order.
    by_base: HashMap<ObjectNodeId, Vec<ObjectNodeId>>,
    /// Base object → its shared extensions, in `graph.objects` order.
    shared_by_base: HashMap<ObjectNodeId, Vec<ObjectNodeId>>,
    /// Extension → every object it may extend, in closure order.
    bases_of: HashMap<ObjectNodeId, Vec<ObjectNodeId>>,
}

impl PublisherExtensions {
    pub(crate) fn build(graph: &ProgramGraph) -> Self {
        let mut by_base: HashMap<ObjectNodeId, Vec<ObjectNodeId>> = HashMap::new();
        let mut shared_by_base: HashMap<ObjectNodeId, Vec<ObjectNodeId>> = HashMap::new();
        let mut bases_of: HashMap<ObjectNodeId, Vec<ObjectNodeId>> = HashMap::new();
        for obj in &graph.objects {
            if !matches!(
                obj.id.kind,
                ObjectKind::TableExtension
                    | ObjectKind::PageExtension
                    | ObjectKind::ReportExtension
            ) {
                continue;
            }
            // Every base the extension's app sees by that name (ENG-193), or every one of a shared name
            // (ENG-1201).
            let bases = graph.bases_of(obj);
            let index = if bases.len() == 1 && obj.extends_target.is_some() {
                &mut by_base
            } else {
                &mut shared_by_base
            };
            for base in &bases {
                index
                    .entry(base.id.clone())
                    .or_default()
                    .push(obj.id.clone());
            }
            if !bases.is_empty() {
                bases_of.insert(obj.id.clone(), bases.iter().map(|b| b.id.clone()).collect());
            }
        }
        PublisherExtensions {
            by_base,
            shared_by_base,
            bases_of,
        }
    }

    /// The extensions of `base` that an `[EventSubscriber]` in app `from` can
    /// see: those declared in `from`'s dependency closure (itself included),
    /// in `graph.objects` order. `shared` picks the shared extensions (a
    /// fallback, see the type's doc) instead of the certain ones.
    pub(crate) fn visible<'a>(
        &'a self,
        graph: &ProgramGraph,
        base: &ObjectNodeId,
        from: AppRef,
        shared: bool,
    ) -> impl Iterator<Item = &'a ObjectNodeId> + use<'a> {
        let index = if shared {
            &self.shared_by_base
        } else {
            &self.by_base
        };
        let exts = index.get(base).map(Vec::as_slice).unwrap_or(&[]);
        let closure = if exts.is_empty() {
            Default::default()
        } else {
            graph.topology.closure(from)
        };
        exts.iter().filter(move |e| closure.contains(&e.app))
    }

    /// Every object `ext` may extend: one for a certain extension, several for
    /// a shared one, none when it is listed under no base.
    pub(crate) fn bases_of(&self, ext: &ObjectNodeId) -> &[ObjectNodeId] {
        self.bases_of.get(ext).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Map a lowercased publisher-object-type string (as written in an
/// `[EventSubscriber]` attribute) to the corresponding [`ObjectKind`].
/// Returns `None` for unrecognised strings.
pub(crate) fn kind_from_object_type_str(s: &str) -> Option<ObjectKind> {
    match s {
        "codeunit" => Some(ObjectKind::Codeunit),
        "table" => Some(ObjectKind::Table),
        "tableextension" => Some(ObjectKind::TableExtension),
        "page" => Some(ObjectKind::Page),
        "pageextension" => Some(ObjectKind::PageExtension),
        "report" => Some(ObjectKind::Report),
        "reportextension" => Some(ObjectKind::ReportExtension),
        "query" => Some(ObjectKind::Query),
        "xmlport" => Some(ObjectKind::XmlPort),
        "enum" => Some(ObjectKind::Enum),
        "enumextension" => Some(ObjectKind::EnumExtension),
        "interface" => Some(ObjectKind::Interface),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// PREFLIGHT DIAGNOSTIC — Task 1 round-2 addendum, folded in by Task 2
// ---------------------------------------------------------------------------

/// Count event-subscriber routines whose declared arity is EXACTLY the
/// resolved publisher's explicit arity **+1** (i.e. a shape that WOULD wire
/// under the Sender-tolerant `+1` bound, `event::subscriber_arity_bound`)
/// where the publisher's [`RoutineNode::include_sender`] is UNKNOWN
/// (`None`) — the exact population Task 1's fail-closed policy ("no `+1`
/// tolerance without positive evidence") silently declines to wire.
///
/// Task 1's own commit narrative reported a 13,581-entry probe of a real
/// Microsoft Base Application `SymbolReference.json` finding 100%
/// `IncludeSender` coverage (zero `None`s), but never landed that as a CODE
/// diagnostic — this closes that gap (round-2 addendum: "Emit the preflight
/// diagnostic: count of unknown-IncludeSender publishers with +1-arity
/// subscribers"). A CDO gate asserts this is `0` — confirming the
/// fail-closed policy is not silently orphaning a legitimate wiring
/// population on a real workspace. A nonzero count elsewhere is not itself
/// a bug (it may be a genuinely unparseable/absent attribute); it is the
/// exact signal the round-2 addendum asked to surface for adjudication
/// rather than letting the policy discard it silently.
///
/// Deliberately INDEPENDENT of [`ResolveIndex::build`]'s own subscriber
/// wiring loop (rather than instrumenting it) — a diagnostic that shares no
/// code path with the mechanism it audits cannot be silently defeated by a
/// future change to that mechanism.
///
/// It reads where events live from the same [`PublisherExtensions`] as the
/// wiring (an extension's event is published on its base): that is a fact
/// about AL, not part of the wiring it audits.
pub fn count_unknown_include_sender_plus1_subscribers(graph: &ProgramGraph) -> usize {
    let extensions = PublisherExtensions::build(graph);
    let mut count = 0usize;
    for sub_routine in &graph.routines {
        if sub_routine.event_subscribers.is_empty() {
            continue;
        }
        let sub_app = sub_routine.id.object.app;
        let sub_params = sub_routine.id.params_count;

        for args in &sub_routine.event_subscribers {
            let Some(pub_obj) = resolve_subscription_publisher(graph, sub_app, args) else {
                continue;
            };
            let event_name_lc = args.event_name.fold_identifier();
            let mut objects: Vec<&ObjectNodeId> = std::iter::once(&pub_obj.id)
                .chain(extensions.visible(graph, &pub_obj.id, sub_app, false))
                .collect();
            // As the binding does: the shared extensions only when these
            // declare no publisher of that name.
            let declared_in_certain = graph.routines.iter().any(|pr| {
                objects.contains(&&pr.id.object)
                    && pr.id.name_lc == event_name_lc
                    && pr.publisher_kind.is_some()
            });
            if !declared_in_certain {
                objects.extend(extensions.visible(graph, &pub_obj.id, sub_app, true));
            }

            for pr in &graph.routines {
                if objects.contains(&&pr.id.object)
                    && pr.id.name_lc == event_name_lc
                    && pr.publisher_kind.is_some()
                    && pr.include_sender.is_none()
                    // `checked_add`: `UNKNOWN_ARITY` (`usize::MAX`) must stay
                    // never-equal, not wrap to 0.
                    && pr.id.params_count.checked_add(1) == Some(sub_params)
                {
                    count += 1;
                }
            }
        }
    }
    count
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::graph::{ObjectIndex, ProgramGraph};
    use crate::program::node::{AppRef, AppRegistry, ObjKey, ObjectNodeId, RoutineNodeId};
    use crate::program::node_extract::{AbiParams, Access, ObjectNode, RoutineNode};
    use crate::program::resolve::edge::Condition;
    use crate::program::resolve::event::{ParsedSubscriberArgs, PublisherKind, SubscriberBuilds};
    use crate::program::topology::DependencyGraph;
    use crate::snapshot::{AppId, TrustTier};
    use al_syntax::ir::ObjectKind;
    use std::collections::BTreeSet;

    fn make_app_id(name: &str) -> AppId {
        AppId {
            guid: String::new(),
            name: name.into(),
            publisher: "Test".into(),
            version: "1.0.0.0".into(),
        }
    }

    /// ENG-152: the closed enums of the interface named `name_lc` (bound
    /// exactly: these single-app fixtures declare it once) that map a value
    /// into nothing.
    fn unmapped(index: &ResolveIndex, graph: &ProgramGraph, name_lc: &str) -> Vec<ObjectNodeId> {
        let id = graph
            .objects
            .iter()
            .find(|o| o.id.kind == ObjectKind::Interface && o.name.fold_identifier() == name_lc)
            .expect("the interface")
            .id
            .clone();
        index.unmapped_enum_implementers(graph, &InterfaceBinding::Exact(id), &name_lc.into())
    }

    /// ENG-152: the codeunits implementing the interface named `name_lc` (or one
    /// derived from it), by identity; empty when no such interface exists.
    fn impls_named(idx: &ResolveIndex, graph: &ProgramGraph, name_lc: &str) -> Vec<ObjectNodeId> {
        graph
            .objects
            .iter()
            .find(|o| o.id.kind == ObjectKind::Interface && o.name.fold_identifier() == name_lc)
            .map(|o| idx.implementers_of(&o.id).to_vec())
            .unwrap_or_default()
    }

    fn make_obj(
        app: AppRef,
        kind: ObjectKind,
        declared_id: Option<i64>,
        name: &str,
        extends_target: Option<&str>,
        implements: Vec<&str>,
    ) -> ObjectNode {
        let key = match declared_id {
            Some(n) => ObjKey::Id(n),
            None => ObjKey::Name(name.to_ascii_lowercase().into()),
        };
        ObjectNode {
            id: ObjectNodeId { app, kind, key },
            name: name.into(),
            declared_id,
            extends_target: extends_target.map(SharedStr::from),
            extends_some_builds: vec![],
            namespaces: None,
            implements: implements.into_iter().map(InterfaceRef::from).collect(),
            interface_bases: vec![],
            tier: TrustTier::Workspace,
            source_table: None,
            table_no: None,
            source_table_temporary: false,
            source_table_unknown: false,
            presence: Box::default(),
            page_controls: vec![],
            fields: vec![],
            dataitems: vec![],
            query_columns: Vec::new(),
            dataset: Default::default(),
            protected_vars: Vec::new(),
            parse_incomplete: false,
            closed_enum: false,
            internal: false,
            symbol_internal: false,
            enum_impls: Vec::new(),
            lookup_pages: Vec::new(),
            obsolete_gone: false,
            page_ui: Default::default(),
        }
    }

    fn make_routine(obj_id: ObjectNodeId, name: &str) -> RoutineNode {
        RoutineNode {
            id: RoutineNodeId {
                object: obj_id,
                name_lc: name.to_ascii_lowercase().into(),
                enclosing_member_lc: None,
                params_count: 0,
                sig_fp: 0,
                request_page: false,
            },
            name: name.into(),
            is_trigger: false,
            access: Access::Public,
            tier: TrustTier::Workspace,
            event_subscribers: vec![],
            subscriber_instance_manual: false,
            publisher_kind: None,
            include_sender: None,
            publisher_isolated: false,
            abi_routine_kind: None,
            abi_event_kind: None,
            param_sig_key: SharedStr::default(),
            return_type: None,
            return_type_id: None,
            abi_overload_collapsed: false,
            source_overload_aliased: false,
            returns_vary: false,
            preproc_context: Box::default(),
            source_unit: None,
            abi_params: AbiParams::Missing,
            abi_method_id: None,
        }
    }

    fn make_publisher(
        obj_id: ObjectNodeId,
        name: &str,
        params: usize,
        kind: PublisherKind,
        include_sender: Option<bool>,
    ) -> RoutineNode {
        RoutineNode {
            id: RoutineNodeId {
                object: obj_id,
                name_lc: name.to_ascii_lowercase().into(),
                enclosing_member_lc: None,
                params_count: params,
                sig_fp: 0,
                request_page: false,
            },
            name: name.into(),
            is_trigger: false,
            access: Access::Public,
            tier: TrustTier::Workspace,
            event_subscribers: vec![],
            subscriber_instance_manual: false,
            publisher_kind: Some(kind),
            include_sender,
            publisher_isolated: false,
            abi_routine_kind: None,
            abi_event_kind: None,
            param_sig_key: SharedStr::default(),
            return_type: None,
            return_type_id: None,
            abi_overload_collapsed: false,
            source_overload_aliased: false,
            returns_vary: false,
            preproc_context: Box::default(),
            source_unit: None,
            abi_params: AbiParams::Missing,
            abi_method_id: None,
        }
    }

    fn make_subscriber(
        obj_id: ObjectNodeId,
        name: &str,
        params: usize,
        subs: Vec<ParsedSubscriberArgs>,
        manual: bool,
    ) -> RoutineNode {
        RoutineNode {
            id: RoutineNodeId {
                object: obj_id,
                name_lc: name.to_ascii_lowercase().into(),
                enclosing_member_lc: None,
                params_count: params,
                sig_fp: 0,
                request_page: false,
            },
            name: name.into(),
            is_trigger: false,
            access: Access::Public,
            tier: TrustTier::Workspace,
            event_subscribers: subs,
            subscriber_instance_manual: manual,
            publisher_kind: None,
            include_sender: None,
            publisher_isolated: false,
            abi_routine_kind: None,
            abi_event_kind: None,
            param_sig_key: SharedStr::default(),
            return_type: None,
            return_type_id: None,
            abi_overload_collapsed: false,
            source_overload_aliased: false,
            returns_vary: false,
            preproc_context: Box::default(),
            source_unit: None,
            abi_params: AbiParams::Missing,
            abi_method_id: None,
        }
    }

    fn sub_args(pub_name: &str, event: &str) -> ParsedSubscriberArgs {
        ParsedSubscriberArgs {
            publisher_object_type: "codeunit".into(),
            publisher_name: pub_name.into(),
            publisher_id: None,
            event_name: event.into(),
            element: None,
            skip_on_missing_license: false,
            skip_on_missing_permission: false,
            element_text: None,
            builds: Default::default(),
        }
    }

    /// Single-app fixture with Codeunit 1 "Pub" and Codeunit 2 "Sub".
    fn build_event_fixture(
        pub_routines: Vec<RoutineNode>,
        sub_routines: Vec<RoutineNode>,
    ) -> (ProgramGraph, ObjectNodeId, ObjectNodeId) {
        let mut apps = AppRegistry::default();
        let app = apps.intern(&make_app_id("App"));
        let topology = DependencyGraph::default();

        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };

        let pub_obj = make_obj(app, ObjectKind::Codeunit, Some(1), "Pub", None, vec![]);
        let sub_obj = make_obj(app, ObjectKind::Codeunit, Some(2), "Sub", None, vec![]);

        let mut objects = vec![pub_obj, sub_obj];
        objects.sort_by(|x, y| x.id.cmp(&y.id));

        let mut routines: Vec<RoutineNode> = [pub_routines, sub_routines].concat();
        routines.sort_by(|x, y| x.id.cmp(&y.id));

        let obj_index = ObjectIndex::build(&objects);
        (
            ProgramGraph {
                apps,
                topology,
                objects: objects.into(),
                routines: routines.into(),
                obj_index,
                ..Default::default()
            },
            pub_id,
            sub_id,
        )
    }

    /// Builds a two-app fixture:
    ///
    /// - AppA (`a`, AppRef 0) depends on AppB (`b`, AppRef 1).
    /// - AppB has Table 18 "Customer" and Codeunit 50201 "TheirCU" with routine "Do".
    /// - AppA has TableExtension 50100 extending "Customer" and Codeunit 50200
    ///   "SomeImpl" implementing interface "IFoo".
    fn build_fixture() -> (ProgramGraph, AppRef, AppRef) {
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("AppA")); // AppRef(0)
        let b = apps.intern(&make_app_id("AppB")); // AppRef(1)

        let mut topology = DependencyGraph::default();
        topology.add_dependency(a, b); // A sees B's objects; B does not see A's.

        let their_cu_id = ObjectNodeId {
            app: b,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(50201),
        };

        let mut objects = vec![
            make_obj(b, ObjectKind::Table, Some(18), "Customer", None, vec![]),
            make_obj(
                a,
                ObjectKind::TableExtension,
                Some(50100),
                "CustomerExt",
                Some("Customer"),
                vec![],
            ),
            make_obj(
                a,
                ObjectKind::Codeunit,
                Some(50200),
                "SomeImpl",
                None,
                vec!["IFoo"],
            ),
            make_obj(
                b,
                ObjectKind::Codeunit,
                Some(50201),
                "TheirCU",
                None,
                vec![],
            ),
            // ENG-152: the interface `SomeImpl` implements, so its reference
            // binds (from A, which sees B) as real code's does.
            make_obj(b, ObjectKind::Interface, None, "IFoo", None, vec![]),
        ];
        objects.sort_by(|x, y| x.id.cmp(&y.id));

        let mut routines = vec![make_routine(their_cu_id, "Do")];
        routines.sort_by(|x, y| x.id.cmp(&y.id));

        let obj_index = ObjectIndex::build(&objects);
        (
            ProgramGraph {
                apps,
                topology,
                objects: objects.into(),
                routines: routines.into(),
                obj_index,
                ..Default::default()
            },
            a,
            b,
        )
    }

    /// The census must name every `ResolveIndex` field, no more, no fewer. The
    /// field list is read from this file's own struct text, so a new field
    /// fails here even if the destructure in `census_parts` is loosened.
    #[test]
    fn census_parts_names_every_field() {
        let src = include_str!("index.rs");
        let start = src.find("pub struct ResolveIndex {").unwrap();
        let body = &src[start..][..src[start..].find("\n}\n").unwrap()];
        let mut declared: Vec<&str> = body
            .lines()
            .skip(1)
            .filter(|l| !l.trim_start().starts_with("//"))
            .filter_map(|l| l.trim().split_once(':').map(|(n, _)| n))
            .collect();
        declared.sort_unstable();
        let (graph, _a, _b) = build_fixture();
        let mut named: Vec<&str> = ResolveIndex::build(&graph)
            .census_parts()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        named.sort_unstable();
        assert_eq!(named, declared);
    }

    // -- object_by_number tests -----------------------------------------------

    /// G24 with ENG-142 (review, Fable): a closed enum implementing `IBaz
    /// extends IBar` is listed under `IBar` too, and its mappings are keyed by
    /// `IBaz`; one to a codeunit outside the program still opens an `IBar` site.
    /// Mutation (2026-11-19): the derived case back to "the asked interface's
    /// key only" -> not listed (red); restored, green.
    #[test]
    fn a_derived_interfaces_closed_enum_with_an_unmapped_value_is_listed_under_the_base() {
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("AppA"));
        let bar = make_obj(a, ObjectKind::Interface, None, "IBar", None, vec![]);
        let mut baz = make_obj(a, ObjectKind::Interface, None, "IBaz", None, vec![]);
        baz.interface_bases = vec!["IBar".into()];
        let mut kind = make_obj(a, ObjectKind::Enum, Some(50140), "Kind", None, vec!["IBaz"]);
        kind.closed_enum = true;
        kind.enum_impls = vec![(
            "ibaz".into(),
            ObjectRef::Name {
                raw: "Nowhere".into(),
                normalized_lc: "nowhere".into(),
                namespace: None,
            },
        )];
        let kind_id = kind.id.clone();
        let mut objects = vec![bar, baz, kind];
        objects.sort_by(|x, y| x.id.cmp(&y.id));
        let obj_index = ObjectIndex::build(&objects);
        let graph = ProgramGraph {
            apps,
            objects: objects.into(),
            obj_index,
            ..Default::default()
        };
        let index = ResolveIndex::build(&graph);
        assert_eq!(unmapped(&index, &graph, "ibar"), vec![kind_id.clone()]);
        assert_eq!(unmapped(&index, &graph, "ibaz"), vec![kind_id]);
    }

    /// The mixed case (review, sol r2): whole-object `#if` arms implementing
    /// `IBar` and `IBaz extends IBar` merge to one enum implementing both. Its
    /// `IBar` mapping resolves (`Real`), its `IBaz` one does not (`Nowhere`):
    /// an `IBar` site can still dispatch to the missing codeunit, so the enum is
    /// listed. Mutation (2026-11-20): the mapping filter back to "the asked
    /// interface's key only" -> not listed (red); restored, green.
    #[test]
    fn a_mixed_arm_closed_enum_counts_its_derived_interfaces_mapping() {
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("AppA"));
        let bar = make_obj(a, ObjectKind::Interface, None, "IBar", None, vec![]);
        let mut baz = make_obj(a, ObjectKind::Interface, None, "IBaz", None, vec![]);
        baz.interface_bases = vec!["IBar".into()];
        let real = make_obj(
            a,
            ObjectKind::Codeunit,
            Some(50150),
            "Real",
            None,
            vec!["IBar"],
        );
        let mut kind = make_obj(
            a,
            ObjectKind::Enum,
            Some(50140),
            "Kind",
            None,
            vec!["IBar", "IBaz"],
        );
        kind.closed_enum = true;
        let name = |s: &str| ObjectRef::Name {
            raw: s.into(),
            normalized_lc: s.fold_identifier(),
            namespace: None,
        };
        kind.enum_impls = vec![
            ("ibar".into(), name("Real")),
            ("ibaz".into(), name("Nowhere")),
        ];
        let kind_id = kind.id.clone();
        let mut objects = vec![bar, baz, real, kind];
        objects.sort_by(|x, y| x.id.cmp(&y.id));
        let obj_index = ObjectIndex::build(&objects);
        let graph = ProgramGraph {
            apps,
            objects: objects.into(),
            obj_index,
            ..Default::default()
        };
        let index = ResolveIndex::build(&graph);
        assert_eq!(unmapped(&index, &graph, "ibar"), vec![kind_id]);
    }

    /// An interface name that binds to nothing (review, Fable): the relation
    /// answers in the safe direction. `interface_binds` says an interface with
    /// such a base "may bind" any interface parameter (undecided, never a wrong
    /// pick). (ENG-152: an unbound enum mapping key counting as the site's is
    /// pinned through `unmapped_enum_implementers` and `enum_covered_by_routes`.)
    /// Mutation (2026-11-20): the fallback back to `false` -> red; restored, green.
    #[test]
    fn an_unresolved_interface_name_answers_the_safe_way() {
        use crate::program::resolve::arg_dispatch::interface_binds;
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("AppA"));
        let mut der = make_obj(a, ObjectKind::Interface, None, "IDer", None, vec![]);
        der.interface_bases = vec!["IGhost".into()];
        let other = make_obj(a, ObjectKind::Interface, None, "IOther", None, vec![]);
        let (der_id, other_id) = (der.id.clone(), other.id.clone());
        let mut objects = vec![der, other];
        objects.sort_by(|x, y| x.id.cmp(&y.id));
        let obj_index = ObjectIndex::build(&objects);
        let graph = ProgramGraph {
            apps,
            objects: objects.into(),
            obj_index,
            ..Default::default()
        };
        let index = ResolveIndex::build(&graph);
        assert_eq!(
            graph.bind_interface(a, &"IGhost".into()),
            InterfaceBinding::Unbound,
            "precondition: the base binds nothing"
        );
        assert!(interface_binds(&graph, &index, &der_id, &other_id));
    }

    #[test]
    fn object_by_number_finds_dep_in_closure() {
        let (graph, a, b) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        // A depends on B; Customer (Table 18) is in B → visible from A.
        let found = idx.object_by_number(&graph, a, ObjectKind::Table, 18);
        assert!(found.is_some(), "Table 18 must be visible from AppA");
        let oid = found.unwrap();
        assert_eq!(oid.app, b, "must resolve to AppB's Customer");
        assert_eq!(oid.key, ObjKey::Id(18));
    }

    #[test]
    fn object_by_number_prefers_self() {
        // Add a codeunit 50201 to AppA as well — from AppA, it should win.
        let (mut graph, a, _b) = build_fixture();
        let extra = make_obj(a, ObjectKind::Codeunit, Some(50201), "OurCU", None, vec![]);
        graph.objects.push(extra);
        graph.objects.sort_by(|x, y| x.id.cmp(&y.id));
        graph.obj_index = ObjectIndex::build(&graph.objects);

        let idx = ResolveIndex::build(&graph);
        let found = idx.object_by_number(&graph, a, ObjectKind::Codeunit, 50201);
        assert!(found.is_some());
        assert_eq!(found.unwrap().app, a, "own app must be preferred over dep");
    }

    #[test]
    fn object_by_number_outside_closure_returns_none() {
        let (graph, _a, b) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        // B does not depend on A; TableExtension 50100 is in A → invisible from B.
        let found = idx.object_by_number(&graph, b, ObjectKind::TableExtension, 50100);
        assert!(
            found.is_none(),
            "TableExtension 50100 (AppA) must not be visible from AppB"
        );

        // Verify A itself also doesn't have it when queried by a completely unknown AppRef.
        let unknown = AppRef(99);
        let found2 = idx.object_by_number(&graph, unknown, ObjectKind::Table, 18);
        assert!(found2.is_none(), "unknown app has empty closure");
    }

    /// Three-app fixture for `object_by_number`'s I1 root-fix tests:
    /// - AppA (`a`, the `from` app) depends on AppB and AppC.
    /// - AppB and AppC both declare Table 900 (a genuine cross-app id
    ///   collision, neither app is `a` itself).
    /// - AppA and AppB both declare Table 950 (own-app-shadow case: A's own
    ///   declaration must still win over B's colliding one).
    fn build_three_app_fixture() -> (ProgramGraph, AppRef, AppRef, AppRef) {
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("AppA"));
        let b = apps.intern(&make_app_id("AppB"));
        let c = apps.intern(&make_app_id("AppC"));

        let mut topology = DependencyGraph::default();
        topology.add_dependency(a, b);
        topology.add_dependency(a, c);

        let mut objects = vec![
            make_obj(b, ObjectKind::Table, Some(900), "SharedB", None, vec![]),
            make_obj(c, ObjectKind::Table, Some(900), "SharedC", None, vec![]),
            make_obj(a, ObjectKind::Table, Some(950), "OwnShadow", None, vec![]),
            make_obj(b, ObjectKind::Table, Some(950), "OwnShadow", None, vec![]),
        ];
        objects.sort_by(|x, y| x.id.cmp(&y.id));

        let obj_index = ObjectIndex::build(&objects);
        (
            ProgramGraph {
                apps,
                topology,
                objects: objects.into(),
                routines: vec![].into(),
                obj_index,
                ..Default::default()
            },
            a,
            b,
            c,
        )
    }

    #[test]
    fn object_by_number_declines_on_cross_app_dependency_collision_never_lowest_id() {
        let (graph, a, _b, _c) = build_three_app_fixture();
        let idx = ResolveIndex::build(&graph);

        // AppB and AppC both declare Table 900 — neither is A's own app. The
        // pre-fix behavior silently picked the lowest ObjectNodeId (I1); the
        // fixed behavior must decline instead of guessing which dep "wins".
        let found = idx.object_by_number(&graph, a, ObjectKind::Table, 900);
        assert!(
            found.is_none(),
            "cross-app dependency collision on id 900 must decline (None), \
             never silently pick the lowest id"
        );
    }

    #[test]
    fn object_by_number_own_app_shadow_survives_dependency_collision() {
        let (graph, a, b, _c) = build_three_app_fixture();
        let idx = ResolveIndex::build(&graph);

        // A declares its own Table 950; B ALSO declares a same-id table — A's
        // own declaration must still win outright (shadow preserved).
        let found = idx.object_by_number(&graph, a, ObjectKind::Table, 950);
        assert!(found.is_some());
        let oid = found.unwrap();
        assert_eq!(
            oid.app, a,
            "own-app declaration must shadow a colliding dependency"
        );
        assert_ne!(oid.app, b);
    }

    // -- resolve_object_ref tests ----------------------------------------------

    /// Fixture for `resolve_object_ref`:
    /// - AppA (the `from` app) depends on AppB and AppC. AppD is interned but
    ///   never added as a dependency of A — out of A's closure.
    /// - AppA: Table 500 "Shared" (own declaration).
    /// - AppB: Table 501 "Shared" (name collides with A's own — A must shadow
    ///   it); Table 100 "Item"; Table 200 "OnlyInB".
    /// - AppC: Table 100 "Item" (id AND name collide with AppB's — neither is
    ///   `from`'s own app, so both the id- and name-arm see a genuine
    ///   cross-app ambiguity).
    /// - AppD: Table 900 "Foreign" — declared, but AppD is unreachable from A.
    /// - AppA: Table 600 "OwnIdShadow" (own declaration); AppB: Table 600
    ///   "TheirIdShadow" (dep, SAME id, DIFFERENT name — proves the Id arm's
    ///   own-app-shadow matches purely on `(kind, id)`, ignoring name; A's own
    ///   declaration must win outright, never `Ambiguous`).
    fn build_ref_fixture() -> (ProgramGraph, ObjectNodeId) {
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("AppA"));
        let b = apps.intern(&make_app_id("AppB"));
        let c = apps.intern(&make_app_id("AppC"));
        let d = apps.intern(&make_app_id("AppD"));

        let mut topology = DependencyGraph::default();
        topology.add_dependency(a, b);
        topology.add_dependency(a, c);
        // `d` is intentionally never wired in — out of A's closure.

        let mut objects = vec![
            make_obj(a, ObjectKind::Table, Some(500), "Shared", None, vec![]),
            make_obj(b, ObjectKind::Table, Some(501), "Shared", None, vec![]),
            make_obj(b, ObjectKind::Table, Some(100), "Item", None, vec![]),
            make_obj(b, ObjectKind::Table, Some(200), "OnlyInB", None, vec![]),
            make_obj(c, ObjectKind::Table, Some(100), "Item", None, vec![]),
            make_obj(d, ObjectKind::Table, Some(900), "Foreign", None, vec![]),
            make_obj(a, ObjectKind::Table, Some(600), "OwnIdShadow", None, vec![]),
            make_obj(
                b,
                ObjectKind::Table,
                Some(600),
                "TheirIdShadow",
                None,
                vec![],
            ),
        ];
        objects.sort_by(|x, y| x.id.cmp(&y.id));

        let obj_index = ObjectIndex::build(&objects);
        let from = ObjectNodeId {
            app: a,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        (
            ProgramGraph {
                apps,
                topology,
                objects: objects.into(),
                routines: vec![].into(),
                obj_index,
                ..Default::default()
            },
            from,
        )
    }

    fn name_ref(s: &str) -> ObjectRef {
        ObjectRef::Name {
            raw: s.to_string(),
            normalized_lc: s.to_ascii_lowercase(),
            namespace: None,
        }
    }

    #[test]
    fn resolve_object_ref_id_unique_same_kind() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &ObjectRef::Id(200));
        match res {
            ObjectRefResolution::Unique(oid) => {
                assert!(oid.id_equals_number(200));
                assert_eq!(oid.kind, ObjectKind::Table);
            }
            other => panic!("expected Unique, got {other:?}"),
        }
    }

    #[test]
    fn resolve_object_ref_id_wrong_kind_is_unresolved() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        // 500 is declared as a Table, never as a Codeunit.
        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Codeunit, &ObjectRef::Id(500));
        assert_eq!(res, ObjectRefResolution::Unresolved);
    }

    #[test]
    fn resolve_object_ref_id_absent_is_unresolved() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &ObjectRef::Id(999_999));
        assert_eq!(res, ObjectRefResolution::Unresolved);
    }

    #[test]
    fn resolve_object_ref_id_out_of_closure() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        // 900 is declared in AppD, which A does not depend on.
        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &ObjectRef::Id(900));
        assert_eq!(res, ObjectRefResolution::OutOfClosure);
    }

    #[test]
    fn resolve_object_ref_id_ambiguous_cross_app_collision() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        // 100 is declared as Table "Item" in BOTH AppB and AppC — neither is A.
        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &ObjectRef::Id(100));
        assert_eq!(res, ObjectRefResolution::Ambiguous);
    }

    #[test]
    fn resolve_object_ref_id_own_app_shadows_dependency() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);
        let from_app = from.app;

        // 600 is declared as a Table in BOTH A (own app) and B (a dep) — A's
        // own declaration must win outright, mirroring the Name arm's
        // own-app-shadow and matching `object_by_number`'s existing
        // self-shortcut. Never `Ambiguous` when `from`'s own app is one of
        // the colliding declarations.
        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &ObjectRef::Id(600));
        match res {
            ObjectRefResolution::Unique(oid) => {
                assert_eq!(
                    oid.app, from_app,
                    "A's own Table 600 must win over B's same-id dep"
                );
                assert!(oid.id_equals_number(600));
            }
            other => panic!("expected Unique(A's Table 600), got {other:?}"),
        }
    }

    #[test]
    fn resolve_object_ref_name_unique_in_closure() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &name_ref("OnlyInB"));
        match res {
            ObjectRefResolution::Unique(oid) => assert!(oid.id_equals_number(200)),
            other => panic!("expected Unique, got {other:?}"),
        }
    }

    #[test]
    fn resolve_object_ref_name_ambiguous_two_apps() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        // "Item" is declared in both AppB and AppC — neither is A itself.
        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &name_ref("Item"));
        assert_eq!(res, ObjectRefResolution::Ambiguous);
    }

    /// ENG-193: "Shared" is declared in BOTH A (id 500, `from`'s own app) and
    /// its dependency B (id 501). alc ranks no app first: with namespaces the
    /// file's `namespace`/`using` may bind B's (`namespace C; using B;`), so
    /// the own app must not shadow. Discrimination: the old own-app shortcut
    /// restored answers `Unique(500)`.
    #[test]
    fn resolve_object_ref_name_own_and_dependency_of_one_name_are_ambiguous() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);
        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &name_ref("Shared"));
        assert_eq!(res, ObjectRefResolution::Ambiguous);
    }

    #[test]
    fn resolve_object_ref_name_out_of_closure() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        let res = idx.resolve_object_ref(&graph, from, ObjectKind::Table, &name_ref("Foreign"));
        assert_eq!(res, ObjectRefResolution::OutOfClosure);
    }

    #[test]
    fn resolve_object_ref_name_unresolved() {
        let (graph, from) = build_ref_fixture();
        let idx = ResolveIndex::build(&graph);

        let res = idx.resolve_object_ref(
            &graph,
            from,
            ObjectKind::Table,
            &name_ref("NoSuchTableAnywhere"),
        );
        assert_eq!(res, ObjectRefResolution::Unresolved);
    }

    #[test]
    fn resolve_object_ref_is_deterministic_across_two_builds() {
        let (graph1, from1) = build_ref_fixture();
        let idx1 = ResolveIndex::build(&graph1);
        let (graph2, from2) = build_ref_fixture();
        let idx2 = ResolveIndex::build(&graph2);

        let ambiguous1 =
            idx1.resolve_object_ref(&graph1, from1.clone(), ObjectKind::Table, &name_ref("Item"));
        let ambiguous2 =
            idx2.resolve_object_ref(&graph2, from2.clone(), ObjectKind::Table, &name_ref("Item"));
        assert_eq!(ambiguous1, ambiguous2);
        assert_eq!(ambiguous1, ObjectRefResolution::Ambiguous);

        let unique1 =
            idx1.resolve_object_ref(&graph1, from1, ObjectKind::Table, &ObjectRef::Id(200));
        let unique2 =
            idx2.resolve_object_ref(&graph2, from2, ObjectKind::Table, &ObjectRef::Id(200));
        assert_eq!(unique1, unique2);
    }

    // -- extensions_of tests --------------------------------------------------

    fn extensions<'a>(
        idx: &'a ResolveIndex,
        kind: ObjectKind,
        base_name_lc: &str,
    ) -> Vec<&'a ObjectNodeId> {
        idx.extensions_of(kind, base_name_lc)
            .each()
            .map(|(e, _)| e)
            .collect()
    }

    #[test]
    fn table_extensions_of_returns_extension() {
        let (graph, a, _b) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        let exts = extensions(&idx, ObjectKind::TableExtension, "customer");
        assert_eq!(exts.len(), 1, "expected exactly one extension of Customer");
        assert_eq!(exts[0].app, a);
        assert_eq!(exts[0].kind, ObjectKind::TableExtension);
    }

    #[test]
    fn table_extensions_of_missing_returns_empty() {
        let (graph, _, _) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        let exts = extensions(&idx, ObjectKind::TableExtension, "nosuchtable");
        assert!(exts.is_empty());
    }

    // -- page_extensions_of tests (pageext-merge-and-final-residual plan, Task 1) --

    /// Single-app fixture: Page 50400 "PxBase" + PageExtension 50401
    /// "PxBaseExt" extending it.
    fn build_page_ext_fixture() -> (ProgramGraph, AppRef) {
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("PxApp"));
        let topology = DependencyGraph::default();

        let mut objects = vec![
            make_obj(a, ObjectKind::Page, Some(50400), "PxBase", None, vec![]),
            make_obj(
                a,
                ObjectKind::PageExtension,
                Some(50401),
                "PxBaseExt",
                Some("PxBase"),
                vec![],
            ),
        ];
        objects.sort_by(|x, y| x.id.cmp(&y.id));

        let obj_index = ObjectIndex::build(&objects);
        (
            ProgramGraph {
                apps,
                topology,
                objects: objects.into(),
                routines: vec![].into(),
                obj_index,
                ..Default::default()
            },
            a,
        )
    }

    #[test]
    fn page_extensions_of_returns_extension() {
        let (graph, a) = build_page_ext_fixture();
        let idx = ResolveIndex::build(&graph);

        let exts = extensions(&idx, ObjectKind::PageExtension, "pxbase");
        assert_eq!(exts.len(), 1, "expected exactly one extension of PxBase");
        assert_eq!(exts[0].app, a);
        assert_eq!(exts[0].kind, ObjectKind::PageExtension);
    }

    #[test]
    fn page_extensions_of_missing_returns_empty() {
        let (graph, _a) = build_page_ext_fixture();
        let idx = ResolveIndex::build(&graph);

        let exts = extensions(&idx, ObjectKind::PageExtension, "nosuchpage");
        assert!(exts.is_empty());
    }

    #[test]
    fn page_extensions_of_does_not_leak_table_extensions() {
        // A TableExtension named the same shape must never satisfy a
        // page_extensions_of lookup — the two indexes are kind-partitioned
        // at build time (each `if obj.id.kind == ...` guard is independent),
        // never merged into one name-keyed map.
        let (graph, _a, _b) = build_fixture(); // has a TableExtension "CustomerExt" extending "Customer"
        let idx = ResolveIndex::build(&graph);

        assert!(extensions(&idx, ObjectKind::PageExtension, "customer").is_empty());
    }

    // -- report_extensions_of tests (roadmap-closure plan, Task 1) -------------

    /// Single-app fixture: Report 50700 "RxBase" + ReportExtension 50701
    /// "RxBaseExt" extending it — mirrors `build_page_ext_fixture` exactly.
    fn build_report_ext_fixture() -> (ProgramGraph, AppRef) {
        let mut apps = AppRegistry::default();
        let a = apps.intern(&make_app_id("RxApp"));
        let topology = DependencyGraph::default();

        let mut objects = vec![
            make_obj(a, ObjectKind::Report, Some(50700), "RxBase", None, vec![]),
            make_obj(
                a,
                ObjectKind::ReportExtension,
                Some(50701),
                "RxBaseExt",
                Some("RxBase"),
                vec![],
            ),
        ];
        objects.sort_by(|x, y| x.id.cmp(&y.id));

        let obj_index = ObjectIndex::build(&objects);
        (
            ProgramGraph {
                apps,
                topology,
                objects: objects.into(),
                routines: vec![].into(),
                obj_index,
                ..Default::default()
            },
            a,
        )
    }

    #[test]
    fn report_extensions_of_returns_extension() {
        let (graph, a) = build_report_ext_fixture();
        let idx = ResolveIndex::build(&graph);

        let exts = extensions(&idx, ObjectKind::ReportExtension, "rxbase");
        assert_eq!(exts.len(), 1, "expected exactly one extension of RxBase");
        assert_eq!(exts[0].app, a);
        assert_eq!(exts[0].kind, ObjectKind::ReportExtension);
    }

    #[test]
    fn report_extensions_of_missing_returns_empty() {
        let (graph, _a) = build_report_ext_fixture();
        let idx = ResolveIndex::build(&graph);

        let exts = extensions(&idx, ObjectKind::ReportExtension, "nosuchreport");
        assert!(exts.is_empty());
    }

    #[test]
    fn report_extensions_of_does_not_leak_page_or_table_extensions() {
        // A TableExtension/PageExtension named the same shape must never
        // satisfy a report_extensions_of lookup — all three indexes are
        // kind-partitioned at build time (each `if obj.id.kind == ...` guard
        // is independent), never merged into one name-keyed map.
        let (graph_t, _a, _b) = build_fixture(); // TableExtension "CustomerExt" extending "Customer"
        let idx_t = ResolveIndex::build(&graph_t);
        assert!(extensions(&idx_t, ObjectKind::ReportExtension, "customer").is_empty());

        let (graph_p, _a2) = build_page_ext_fixture(); // PageExtension "PxBaseExt" extending "PxBase"
        let idx_p = ResolveIndex::build(&graph_p);
        assert!(extensions(&idx_p, ObjectKind::ReportExtension, "pxbase").is_empty());
    }

    // -- field_in_table tests (Task 3) -----------------------------------------
    //
    // Reuses `build_fixture`'s topology: App A (`a`) depends on App B (`b`);
    // App B does NOT depend on App A. Table 18 "Customer" lives in App B;
    // TableExtension 50100 "CustomerExt" (extends "Customer") lives in App A.
    // So from App A's perspective, BOTH the base table and its extension are
    // visible; from App B's perspective, the base table is visible (it's
    // B's own) but the extension is OUT OF CLOSURE (B never imported A).

    fn customer_table_id(b: AppRef) -> ObjectNodeId {
        ObjectNodeId {
            app: b,
            kind: ObjectKind::Table,
            key: ObjKey::Id(18),
        }
    }

    fn find_obj_mut<'g>(graph: &'g mut ProgramGraph, id: &ObjectNodeId) -> &'g mut ObjectNode {
        graph
            .objects
            .iter_mut()
            .find(|o| &o.id == id)
            .expect("object must exist in fixture")
    }

    #[test]
    fn field_in_table_unique_base_field_resolves() {
        let (mut graph, _a, b) = build_fixture();
        let customer_id = customer_table_id(b);
        find_obj_mut(&mut graph, &customer_id)
            .fields
            .push(FieldNode {
                name_lc: "no.".into(),
                type_text: "Code[20]".into(),
                number: None,
                conditional: false,
                access: Some(Access::Public),
                key_or_flow: false,
                plain_validate: false,
            });
        let idx = ResolveIndex::build(&graph);
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();

        let found = idx.field_in_table(&graph, &from_obj, &customer_id, "no.");
        assert_eq!(
            found,
            Some(FieldNode {
                name_lc: "no.".into(),
                type_text: "Code[20]".into(),
                number: None,
                conditional: false,
                access: Some(Access::Public),
                key_or_flow: false,
                plain_validate: false,
            })
        );
    }

    #[test]
    fn field_in_table_unknown_field_name_declines() {
        let (mut graph, _a, b) = build_fixture();
        let customer_id = customer_table_id(b);
        find_obj_mut(&mut graph, &customer_id)
            .fields
            .push(FieldNode {
                name_lc: "no.".into(),
                type_text: "Code[20]".into(),
                number: None,
                conditional: false,
                access: Some(Access::Public),
                key_or_flow: false,
                plain_validate: false,
            });
        let idx = ResolveIndex::build(&graph);
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();

        assert_eq!(
            idx.field_in_table(&graph, &from_obj, &customer_id, "no such field"),
            None
        );
    }

    #[test]
    fn field_in_table_extension_field_folds_into_base_scope() {
        let (mut graph, a, b) = build_fixture();
        let ext_id = ObjectNodeId {
            app: a,
            kind: ObjectKind::TableExtension,
            key: ObjKey::Id(50100),
        };
        find_obj_mut(&mut graph, &ext_id).fields.push(FieldNode {
            name_lc: "ext blob".into(),
            type_text: "Blob".into(),
            number: None,
            conditional: false,
            access: Some(Access::Public),
            key_or_flow: false,
            plain_validate: false,
        });
        let idx = ResolveIndex::build(&graph);
        // Referencing object lives in App A — sees both Customer (its dep,
        // App B) and CustomerExt (its own app).
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();
        let customer_id = customer_table_id(b);

        let found = idx.field_in_table(&graph, &from_obj, &customer_id, "ext blob");
        assert_eq!(
            found,
            Some(FieldNode {
                name_lc: "ext blob".into(),
                type_text: "Blob".into(),
                number: None,
                conditional: false,
                access: Some(Access::Public),
                key_or_flow: false,
                plain_validate: false,
            }),
            "an extension field visible in from_object's closure must fold into the base scope"
        );
    }

    #[test]
    fn field_in_table_out_of_closure_extension_field_declines() {
        let (mut graph, a, b) = build_fixture();
        let ext_id = ObjectNodeId {
            app: a,
            kind: ObjectKind::TableExtension,
            key: ObjKey::Id(50100),
        };
        find_obj_mut(&mut graph, &ext_id).fields.push(FieldNode {
            name_lc: "ext blob".into(),
            type_text: "Blob".into(),
            number: None,
            conditional: false,
            access: Some(Access::Public),
            key_or_flow: false,
            plain_validate: false,
        });
        let idx = ResolveIndex::build(&graph);
        // Referencing object lives in App B — App B does NOT depend on App A
        // (build_fixture wires only `a -> b`), so CustomerExt (App A) is
        // outside B's closure — fail-closed: must NOT resolve, even though
        // the base table itself (Customer, App B) is B's own object.
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "TheirCU")
            .unwrap()
            .clone();
        let customer_id = customer_table_id(b);

        let found = idx.field_in_table(&graph, &from_obj, &customer_id, "ext blob");
        assert_eq!(
            found, None,
            "an extension field OUTSIDE from_object's dependency closure must never resolve"
        );
    }

    #[test]
    fn field_in_table_duplicate_across_base_and_extension_declines() {
        let (mut graph, a, b) = build_fixture();
        let customer_id = customer_table_id(b);
        let ext_id = ObjectNodeId {
            app: a,
            kind: ObjectKind::TableExtension,
            key: ObjKey::Id(50100),
        };
        find_obj_mut(&mut graph, &customer_id)
            .fields
            .push(FieldNode {
                name_lc: "dup field".into(),
                type_text: "Blob".into(),
                number: None,
                conditional: false,
                access: Some(Access::Public),
                key_or_flow: false,
                plain_validate: false,
            });
        find_obj_mut(&mut graph, &ext_id).fields.push(FieldNode {
            name_lc: "dup field".into(),
            type_text: "Text[50]".into(),
            number: None,
            conditional: false,
            access: Some(Access::Public),
            key_or_flow: false,
            plain_validate: false,
        });
        let idx = ResolveIndex::build(&graph);
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();

        let found = idx.field_in_table(&graph, &from_obj, &customer_id, "dup field");
        assert_eq!(
            found, None,
            "a same-name field declared by BOTH the base and a visible extension \
             must decline (fail-closed ambiguity), never guess"
        );
    }

    #[test]
    fn field_in_table_identical_duplicate_by_provenance_dedupes_and_resolves() {
        // Mirrors a source field declared inside BOTH branches of a `#if`/
        // `#else` (`FieldDecl` extraction collects from both — see
        // `al_syntax::ir::decl::ObjectDecl`'s doc): the SAME declaring
        // object ends up with two IDENTICAL (name, type) entries. This must
        // NOT manufacture an artificial ambiguity.
        let (mut graph, _a, b) = build_fixture();
        let customer_id = customer_table_id(b);
        let obj = find_obj_mut(&mut graph, &customer_id);
        obj.fields.push(FieldNode {
            name_lc: "no.".into(),
            type_text: "Code[20]".into(),
            number: None,
            conditional: false,
            access: Some(Access::Public),
            key_or_flow: false,
            plain_validate: false,
        });
        obj.fields.push(FieldNode {
            name_lc: "no.".into(),
            type_text: "Code[20]".into(),
            number: None,
            conditional: false,
            access: Some(Access::Public),
            key_or_flow: false,
            plain_validate: false,
        });
        let idx = ResolveIndex::build(&graph);
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();

        let found = idx.field_in_table(&graph, &from_obj, &customer_id, "no.");
        assert_eq!(
            found,
            Some(FieldNode {
                name_lc: "no.".into(),
                type_text: "Code[20]".into(),
                number: None,
                conditional: false,
                access: Some(Access::Public),
                key_or_flow: false,
                plain_validate: false,
            }),
            "an identical (object, name, type) duplicate must dedupe to one candidate, not decline"
        );
    }

    /// ENG-625: the dedup keeps whether ANY of the equal entries is in some builds only.
    /// Stated precondition: two equal entries by assignment, the first unconditional and
    /// the second conditional (the first one wins the fold).
    #[test]
    fn field_in_table_dedup_keeps_a_conditional_copy() {
        let (mut graph, _a, b) = build_fixture();
        let customer_id = customer_table_id(b);
        let obj = find_obj_mut(&mut graph, &customer_id);
        for (conditional, access) in [(false, Access::Public), (true, Access::Local)] {
            obj.fields.push(FieldNode {
                name_lc: "no.".into(),
                type_text: "Code[20]".into(),
                number: None,
                conditional,
                access: Some(access),
                key_or_flow: false,
                plain_validate: false,
            });
        }
        let idx = ResolveIndex::build(&graph);
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();
        let found = idx
            .field_in_table(&graph, &from_obj, &customer_id, "no.")
            .expect("precondition: the equal entries fold to one field");
        assert!(found.conditional, "the fold lost the conditional copy");
        assert_eq!(found.access, None, "the fold lost that the access differs");
    }

    // -- table_scope_has_routine tests (round-2, Task 4) -----------------------

    #[test]
    fn table_scope_has_routine_finds_base_routine() {
        let (mut graph, _a, b) = build_fixture();
        let customer_id = customer_table_id(b);
        graph
            .routines
            .push(make_routine(customer_id.clone(), "GetThing"));
        graph.routines.sort_by(|x, y| x.id.cmp(&y.id));
        let idx = ResolveIndex::build(&graph);
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();

        assert!(idx.table_scope_has_routine(&graph, &from_obj, &customer_id, "getthing"));
    }

    #[test]
    fn table_scope_has_routine_finds_extension_routine_in_closure() {
        let (mut graph, a, b) = build_fixture();
        let ext_id = ObjectNodeId {
            app: a,
            kind: ObjectKind::TableExtension,
            key: ObjKey::Id(50100),
        };
        graph.routines.push(make_routine(ext_id, "GetThing"));
        graph.routines.sort_by(|x, y| x.id.cmp(&y.id));
        let idx = ResolveIndex::build(&graph);
        // Referencing object lives in App A — sees CustomerExt (its own app).
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();
        let customer_id = customer_table_id(b);

        assert!(
            idx.table_scope_has_routine(&graph, &from_obj, &customer_id, "getthing"),
            "an extension routine visible in from_object's closure must count"
        );
    }

    #[test]
    fn table_scope_has_routine_out_of_closure_extension_routine_declines() {
        let (mut graph, a, b) = build_fixture();
        let ext_id = ObjectNodeId {
            app: a,
            kind: ObjectKind::TableExtension,
            key: ObjKey::Id(50100),
        };
        graph.routines.push(make_routine(ext_id, "GetThing"));
        graph.routines.sort_by(|x, y| x.id.cmp(&y.id));
        let idx = ResolveIndex::build(&graph);
        // Referencing object lives in App B — App B does NOT depend on App A,
        // so CustomerExt (App A) is outside B's closure.
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "TheirCU")
            .unwrap()
            .clone();
        let customer_id = customer_table_id(b);

        assert!(
            !idx.table_scope_has_routine(&graph, &from_obj, &customer_id, "getthing"),
            "an extension routine OUTSIDE from_object's dependency closure must not count"
        );
    }

    #[test]
    fn table_scope_has_routine_absent_returns_false() {
        let (graph, _a, b) = build_fixture();
        let idx = ResolveIndex::build(&graph);
        let from_obj = graph
            .objects
            .iter()
            .find(|o| o.name == "SomeImpl")
            .unwrap()
            .clone();
        let customer_id = customer_table_id(b);

        assert!(!idx.table_scope_has_routine(&graph, &from_obj, &customer_id, "nosuchroutine"));
    }

    // -- implementers_of tests ------------------------------------------------

    #[test]
    fn implementers_of_returns_codeunit() {
        let (graph, a, _b) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        let impls = impls_named(&idx, &graph, "ifoo");
        assert_eq!(impls.len(), 1, "expected exactly one implementer of IFoo");
        assert_eq!(impls[0].app, a);
        assert_eq!(impls[0].kind, ObjectKind::Codeunit);
    }

    /// S9.0e: an enum that `implements` the interface is not a method
    /// implementer, and a codeunit listing the interface twice (one per `#if`
    /// arm of a split header) is one implementer.
    #[test]
    fn implementers_of_is_codeunits_once_each() {
        let (mut graph, _a, _b) = build_fixture();
        let cu = graph
            .objects
            .iter_mut()
            .find(|o| {
                o.implements
                    .iter()
                    .any(|i| i.name.eq_ignore_ascii_case("ifoo"))
            })
            .expect("fixture implementer");
        cu.implements.push("IFoo".into());
        let mut en = cu.clone();
        en.id.kind = ObjectKind::Enum;
        en.name = "IFooEnum".into();
        graph.objects.push(en);
        let idx = ResolveIndex::build(&graph);

        let impls = impls_named(&idx, &graph, "ifoo");
        assert_eq!(impls.len(), 1, "{impls:?}");
        assert_eq!(impls[0].kind, ObjectKind::Codeunit);
    }

    #[test]
    fn implementers_of_missing_returns_empty() {
        let (graph, _, _) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        assert!(impls_named(&idx, &graph, "ibar").is_empty());
    }

    // -- routines_in_object test ----------------------------------------------

    #[test]
    fn routines_in_object_finds_routine() {
        let (graph, _a, b) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        let their_cu = ObjectNodeId {
            app: b,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(50201),
        };
        let rids: Vec<_> = idx.routines_in_object(&graph, &their_cu, "do").collect();
        assert_eq!(rids.len(), 1);
        assert_eq!(rids[0].name_lc, "do");
    }

    #[test]
    fn routines_in_object_absent_returns_empty() {
        let (graph, _a, b) = build_fixture();
        let idx = ResolveIndex::build(&graph);

        let their_cu = ObjectNodeId {
            app: b,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(50201),
        };
        assert_eq!(
            idx.routines_in_object(&graph, &their_cu, "notexist").len(),
            0
        );
    }

    // -- subscribers_of tests -------------------------------------------------

    #[test]
    fn subscribers_of_stub_returns_empty() {
        let (graph, a, _b) = build_fixture();
        let idx = SubscriberIndex::build(&graph);

        let fake_pub = RoutineNodeId {
            object: ObjectNodeId {
                app: a,
                kind: ObjectKind::Codeunit,
                key: ObjKey::Id(50200),
            },
            name_lc: "publisher".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            idx.subscribers_of(&fake_pub).is_empty(),
            "unknown publisher must return empty"
        );
    }

    // (a) Basic manual subscriber --------------------------------------------

    #[test]
    fn subscribers_of_basic_manual() {
        let app = AppRef(0); // deterministic: first intern in a fresh registry
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_onafterx_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };

        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id.clone(),
                "OnAfterX",
                0,
                PublisherKind::Integration,
                Some(false),
            )],
            vec![make_subscriber(
                sub_id,
                "Handler",
                0,
                vec![sub_args("pub", "onafterx")],
                true,
            )],
        );

        let idx = SubscriberIndex::build(&graph);
        let subs = idx.subscribers_of(&pub_onafterx_id);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].conditions, vec![Condition::ManualBinding]);
        assert_eq!(subs[0].element, None);
    }

    /// ENG-618: an `[EventSubscriber]` only some builds of its declaration have
    /// (`#if SYM [EventSubscriber(…)] #endif local procedure P()`). The app's
    /// compiled symbols (its manifest's `<PreprocessorSymbols>`) decide it: alc
    /// leaves a ruled-out arm out of the compiled app and the manifest records
    /// every symbol it compiled with, `/define` ones included (alc 18.0.41,
    /// `/work/.al-sem/engine-notes/eng618/define-probe/`). Without them it is a
    /// subscription of some builds, which never fires by default. Hand-stated,
    /// so that the "listed" case is covered too.
    ///
    /// DISCRIMINATION: `some_builds` ignoring `compiled_symbols` (known = false)
    /// -> row 1 keeps a `SomeBuilds` subscriber, not none; reading a guarded
    /// entry as `Every` -> row 1 keeps a definite subscriber.
    #[test]
    fn a_guarded_subscriber_is_decided_by_the_apps_compiled_symbols() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_onafterx_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        let guarded = |builds: SubscriberBuilds| ParsedSubscriberArgs {
            builds,
            ..sub_args("pub", "onafterx")
        };
        let sym = || SubscriberBuilds::Guarded(vec![vec![("SYM".to_string(), true)]]);
        let symbols =
            |s: &[&str]| -> BTreeSet<String> { s.iter().map(|x| x.to_string()).collect() };
        for (row, subs, compiled, want) in [
            // 1. compiled without SYM: no build of the app has it.
            (1, vec![guarded(sym())], Some(symbols(&["OTHER"])), None),
            // 2. compiled with SYM: every build of the app has it.
            (
                2,
                vec![guarded(sym())],
                Some(symbols(&["SYM"])),
                Some(vec![]),
            ),
            // 3. symbols not known (the workspace, a manifest without the element).
            (
                3,
                vec![guarded(sym())],
                None,
                Some(vec![Condition::SomeBuilds]),
            ),
            // 4. builds not recorded: compiled symbols cannot decide it.
            (
                4,
                vec![guarded(SubscriberBuilds::Unknown)],
                Some(symbols(&["SYM"])),
                Some(vec![Condition::SomeBuilds]),
            ),
            // 5. one reading in every build: the edge is in every build.
            (
                5,
                vec![guarded(sym()), sub_args("pub", "onafterx")],
                None,
                Some(vec![]),
            ),
            // 6. a guard of a whole condition (`#if (A or B)`) is not decided.
            (
                6,
                vec![guarded(SubscriberBuilds::Guarded(vec![vec![(
                    "(A or B)".to_string(),
                    true,
                )]]))],
                Some(symbols(&["A"])),
                Some(vec![Condition::SomeBuilds]),
            ),
        ] {
            let (mut graph, _, _) = build_event_fixture(
                vec![make_publisher(
                    pub_id.clone(),
                    "OnAfterX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                )],
                vec![make_subscriber(sub_id.clone(), "Handler", 0, subs, false)],
            );
            if let Some(c) = compiled {
                graph.compiled_symbols.insert(app, c);
            }
            let idx = SubscriberIndex::build(&graph);
            let got: Option<Vec<Condition>> = match idx.subscribers_of(&pub_onafterx_id) {
                [] => None,
                [one] => Some(one.conditions.clone()),
                many => panic!("row {row}: {} subscribers", many.len()),
            };
            assert_eq!(got, want, "row {row}");
        }
    }

    // (b) One handler subscribing to two different events --------------------

    #[test]
    fn subscribers_of_handler_with_two_event_subscriber_attrs() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_onafterx_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        let pub_onbeforex_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onbeforex".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };

        let (graph, _, _) = build_event_fixture(
            vec![
                make_publisher(
                    pub_id.clone(),
                    "OnAfterX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(
                    pub_id.clone(),
                    "OnBeforeX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
            ],
            vec![make_subscriber(
                sub_id,
                "Handler",
                0,
                vec![sub_args("pub", "onafterx"), sub_args("pub", "onbeforex")],
                false,
            )],
        );

        let idx = SubscriberIndex::build(&graph);
        assert_eq!(idx.subscribers_of(&pub_onafterx_id).len(), 1);
        assert_eq!(idx.subscribers_of(&pub_onbeforex_id).len(), 1);
    }

    // (c) SkipOnMissingLicense condition -------------------------------------

    #[test]
    fn subscribers_of_skip_on_missing_license() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_onafterx_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };

        let mut sa = sub_args("pub", "onafterx");
        sa.skip_on_missing_license = true;

        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id.clone(),
                "OnAfterX",
                0,
                PublisherKind::Integration,
                Some(false),
            )],
            vec![make_subscriber(sub_id, "Handler", 0, vec![sa], false)],
        );

        let idx = SubscriberIndex::build(&graph);
        let subs = idx.subscribers_of(&pub_onafterx_id);
        assert_eq!(subs.len(), 1);
        assert!(
            subs[0]
                .conditions
                .contains(&Condition::SkipOnMissingLicense)
        );
        assert!(!subs[0].conditions.contains(&Condition::ManualBinding));
    }

    /// `SubscriberIndex` of Codeunit 1 `OnAfterX` (arity 0, Integration) and a
    /// subscriber `Handler` carrying the hand-stated `subs` (several readings or
    /// `#if` arms of one `[EventSubscriber]`, #104). Returns the publisher id.
    fn index_of_readings(subs: Vec<ParsedSubscriberArgs>) -> (SubscriberIndex, RoutineNodeId) {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let publisher = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id,
                "OnAfterX",
                0,
                PublisherKind::Integration,
                Some(false),
            )],
            vec![make_subscriber(sub_id, "Handler", 0, subs, false)],
        );
        (SubscriberIndex::build(&graph), publisher)
    }

    fn reading(license: bool, permission: bool) -> ParsedSubscriberArgs {
        let mut a = sub_args("pub", "onafterx");
        a.skip_on_missing_license = license;
        a.skip_on_missing_permission = permission;
        a
    }

    /// A3d (#104): a skip flag set in EVERY reading of one subscription is kept;
    /// one set in only some readings is dropped (some build does not skip, so the
    /// condition does not hold for the one edge). Both flags, both directions.
    #[test]
    fn subscriber_readings_keep_only_skip_flags_set_in_every_reading() {
        for (readings, want) in [
            (
                vec![reading(true, true), reading(true, false)],
                vec![Condition::SkipOnMissingLicense],
            ),
            (
                vec![reading(true, true), reading(false, true)],
                vec![Condition::SkipOnMissingPermission],
            ),
        ] {
            let (idx, publisher) = index_of_readings(readings);
            let subs = idx.subscribers_of(&publisher);
            assert_eq!(subs.len(), 1, "one subscriber entry, want {want:?}");
            assert_eq!(subs[0].conditions, want);
            let all = idx.subscriptions();
            assert_eq!(all.len(), 1, "one Subscription, want {want:?}");
            assert_eq!(all[0].conditions, want, "Subscription.conditions");
        }
    }

    /// A5 (#104): #103's arm case, two hand-stated entries of ONE event with
    /// different flags, is one edge too: one entry in `subscribers_of`, one
    /// `Subscription` at the first ordinal, carrying no skip condition.
    #[test]
    fn two_entries_of_one_event_are_one_subscription_at_the_first_ordinal() {
        let (idx, publisher) = index_of_readings(vec![reading(true, false), reading(false, false)]);
        let subs = idx.subscribers_of(&publisher);
        assert_eq!(subs.len(), 1, "subscribers_of(OnAfterX)");
        assert_eq!(subs[0].conditions, vec![]);
        let all: Vec<(usize, Vec<Condition>)> = idx
            .subscriptions()
            .iter()
            .map(|s| (s.ordinal, s.conditions.clone()))
            .collect();
        assert_eq!(all, [(0, vec![])], "(ordinal, conditions) per Subscription");
    }

    /// #107 row 5c (Design 2): `conditions` stays the INTERSECTION over the
    /// readings (empty here, unchanged), and `conditional_any` is the UNION:
    /// true when any reading carries any condition. A single unconditional
    /// reading is `conditional_any == false`; a single skipping reading is
    /// true.
    #[test]
    fn issue107_mixed_readings_set_conditional_any() {
        for (readings, want_conditions, want_any) in [
            (
                vec![reading(true, false), reading(false, false)],
                vec![],
                true,
            ),
            (
                vec![reading(false, true), reading(false, false)],
                vec![],
                true,
            ),
            (vec![reading(false, false)], vec![], false),
            (
                vec![reading(true, false)],
                vec![Condition::SkipOnMissingLicense],
                true,
            ),
        ] {
            let (idx, _) = index_of_readings(readings);
            let all = idx.subscriptions();
            assert_eq!(all.len(), 1, "one Subscription");
            assert_eq!(
                all[0].conditions, want_conditions,
                "Subscription.conditions"
            );
            assert_eq!(
                all[0].conditional_any, want_any,
                "Subscription.conditional_any"
            );
        }
    }

    /// Fixture of publishers `OnAfterX`/`OnAfterY` (arity 0, Integration) and a
    /// subscriber `Handler` carrying the hand-stated `subs`.
    fn index_of_xy_readings(subs: Vec<ParsedSubscriberArgs>) -> SubscriberIndex {
        let app = AppRef(0);
        let obj = |n| ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(n),
        };
        let (graph, _, _) = build_event_fixture(
            vec![
                make_publisher(
                    obj(1),
                    "OnAfterX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(
                    obj(1),
                    "OnAfterY",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
            ],
            vec![make_subscriber(obj(2), "Handler", 0, subs, false)],
        );
        SubscriberIndex::build(&graph)
    }

    /// A5b (#104): groups are recorded in first-ordinal order, each at its FIRST
    /// member's ordinal, keeping that member's textual publisher fields and
    /// element. Readings: `[event Y, event X (A), event X (B)]`.
    #[test]
    fn merged_subscription_sits_at_its_first_members_ordinal_with_its_fields() {
        let mut y = sub_args("pub", "onaftery");
        y.element = Some("Y".into());
        let mut xa = sub_args("pub", "onafterx");
        xa.element = Some("A".into());
        let mut xb = sub_args("PUB", "onafterx");
        xb.element = Some("B".into());
        let idx = index_of_xy_readings(vec![y, xa, xb]);
        let all = idx.subscriptions();
        let got: Vec<(usize, &str)> = all
            .iter()
            .map(|s| (s.ordinal, s.event_name_lc.as_str()))
            .collect();
        assert_eq!(got, [(0, "onaftery"), (1, "onafterx")]);
        assert_eq!(all[1].publisher_name, "pub", "reading A's publisher name");
        assert_eq!(all[1].element.as_deref(), Some("A"), "reading A's element");
    }

    /// A5c (#104): two readings of one event on a publisher that does not
    /// resolve merge on their TEXTUAL publisher: one `Subscription`.
    #[test]
    fn unresolved_publisher_readings_of_one_event_are_one_subscription() {
        let idx = index_of_xy_readings(vec![
            sub_args("no such codeunit", "onafterx"),
            sub_args("no such codeunit", "onafterx"),
        ]);
        let all = idx.subscriptions();
        assert_eq!(all.len(), 1, "one Subscription");
        assert!(matches!(
            all[0].outcome,
            SubscriptionOutcome::ObjectUnresolved
        ));
    }

    // (d) Ambiguous overloads — no strict arity match → AmbiguousSub --------

    #[test]
    fn subscribers_of_ambiguous_overloads_no_strict_match() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_onafterx_1param_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 1,
            sig_fp: 0,
            request_page: false,
        };
        let pub_onafterx_2param_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 2,
            sig_fp: 0,
            request_page: false,
        };

        // Subscriber params=0: both overloads satisfy >=0 but neither equals 0.
        let (graph, _, _) = build_event_fixture(
            vec![
                make_publisher(
                    pub_id.clone(),
                    "OnAfterX",
                    1,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(
                    pub_id.clone(),
                    "OnAfterX",
                    2,
                    PublisherKind::Integration,
                    Some(false),
                ),
            ],
            vec![make_subscriber(
                sub_id,
                "Handler",
                0,
                vec![sub_args("pub", "onafterx")],
                false,
            )],
        );

        let idx = SubscriberIndex::build(&graph);
        assert!(idx.subscribers_of(&pub_onafterx_1param_id).is_empty());
        assert!(idx.subscribers_of(&pub_onafterx_2param_id).is_empty());
        assert_eq!(idx.ambiguous_subscriptions().len(), 1);
        assert!(matches!(
            idx.ambiguous_subscriptions()[0].outcome,
            SubscriptionOutcome::Ambiguous {
                candidate_count: 2,
                ..
            }
        ));
    }

    // (e0) IncludeSender: publisher explicit arity 0, subscriber arity 1 (captures
    // the implicit `Sender`) — the single candidate must bind. Pre-fix, the
    // `params_count >= sub_params` filter dropped it (`0 >= 1` false), orphaning a
    // large class of real subscribers (e.g. `OnRegisterManualSetup`).
    #[test]
    fn subscribers_of_include_sender_publisher_binds_arity_one_subscriber() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_arity0 = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id.clone(),
                "OnAfterX",
                0,
                PublisherKind::Integration,
                Some(true),
            )],
            vec![make_subscriber(
                sub_id,
                "Handler",
                1,
                vec![sub_args("pub", "onafterx")],
                false,
            )],
        );
        let idx = SubscriberIndex::build(&graph);
        assert_eq!(
            idx.subscribers_of(&pub_arity0).len(),
            1,
            "arity-1 (Sender) subscriber must bind to arity-0 IncludeSender publisher \
             when the publisher declares IncludeSender=true"
        );
        assert!(idx.ambiguous_subscriptions().is_empty());
    }

    // (e0-neg) NEGATIVE: IncludeSender=false, 0-arity publisher + 1-arity
    // subscriber — the conditional bound must NOT tolerate the extra param; the
    // subscriber orphans (no candidate), proving the fix is CONDITIONAL, not a
    // blanket re-introduction of the pre-fix strict bound's opposite extreme.
    #[test]
    fn subscribers_of_include_sender_false_publisher_orphans_arity_one_subscriber() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_arity0 = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id.clone(),
                "OnAfterX",
                0,
                PublisherKind::Integration,
                Some(false),
            )],
            vec![make_subscriber(
                sub_id,
                "Handler",
                1,
                vec![sub_args("pub", "onafterx")],
                false,
            )],
        );
        let idx = SubscriberIndex::build(&graph);
        assert!(
            idx.subscribers_of(&pub_arity0).is_empty(),
            "arity-1 subscriber must NOT bind to an arity-0 publisher whose \
             IncludeSender is explicitly false — the +1 tolerance is conditional"
        );
        assert!(
            idx.ambiguous_subscriptions().is_empty(),
            "an orphaned subscriber (no candidate at all) is not ambiguity"
        );
        // H-1 fix: a 0-candidate subscription must surface as an orphan
        // diagnostic instead of vanishing via a bare `continue` with no record.
        assert_eq!(
            idx.orphaned_subscriptions().len(),
            1,
            "a 0-candidate subscription must be recorded as an orphan, not silently dropped"
        );
        assert_eq!(
            idx.orphaned_subscriptions()[0].subscriber.name_lc,
            "handler"
        );
        assert_eq!(
            idx.orphaned_subscriptions()[0].publisher_object(),
            Some(&pub_id)
        );
        assert_eq!(idx.orphaned_subscriptions()[0].event_name_lc, "onafterx");
    }

    // Engine-switch S4 (G7): a subscription whose publisher object cannot be
    // found, or whose object type is not one events are published on, is kept
    // in the inventory with its attribute order. It used to be dropped.
    #[test]
    fn subscriptions_keep_unresolved_publisher_objects_in_attribute_order() {
        let app = AppRef(0);
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let mut bad_type = sub_args("pub", "onafterx");
        // Not a kind `kind_from_object_type_str` maps (`xmlport` would be, and
        // would then fail at the object lookup instead).
        bad_type.publisher_object_type = "controladdin".into();
        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                ObjectNodeId {
                    app,
                    kind: ObjectKind::Codeunit,
                    key: ObjKey::Id(1),
                },
                "OnAfterX",
                0,
                PublisherKind::Integration,
                Some(false),
            )],
            vec![make_subscriber(
                sub_id,
                "Handler",
                0,
                vec![
                    sub_args("pub", "onafterx"),
                    sub_args("no such codeunit", "onafterx"),
                    bad_type,
                ],
                false,
            )],
        );
        let idx = SubscriberIndex::build(&graph);
        let rows: Vec<(usize, &str, bool)> = idx
            .subscriptions()
            .iter()
            .map(|s| {
                (
                    s.ordinal,
                    s.publisher_name.as_str(),
                    matches!(s.outcome, SubscriptionOutcome::ObjectUnresolved),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (0, "pub", false),
                (1, "no such codeunit", true),
                (2, "pub", true),
            ]
        );
    }

    // -------------------------------------------------------------------
    // Task 1 round-2 / Task 2 fold-in: unknown-IncludeSender preflight
    // -------------------------------------------------------------------

    /// A publisher with `include_sender: None` (UNKNOWN) whose sole
    /// subscriber sits at EXACTLY `publisher_arity + 1` must be counted —
    /// this is the population the fail-closed policy silently orphans.
    #[test]
    fn count_unknown_include_sender_plus1_subscribers_counts_the_orphaned_shape() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id,
                "OnAfterX",
                0,
                PublisherKind::Integration,
                None, // UNKNOWN IncludeSender
            )],
            vec![make_subscriber(
                sub_id,
                "Handler",
                1, // publisher_arity(0) + 1
                vec![sub_args("pub", "onafterx")],
                false,
            )],
        );
        assert_eq!(count_unknown_include_sender_plus1_subscribers(&graph), 1);
    }

    /// Control (a): `include_sender: Some(true)` — known, not unknown — must
    /// NOT be counted even though the arity shape is identical.
    #[test]
    fn count_unknown_include_sender_plus1_subscribers_excludes_known_true() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id,
                "OnAfterX",
                0,
                PublisherKind::Integration,
                Some(true),
            )],
            vec![make_subscriber(
                sub_id,
                "Handler",
                1,
                vec![sub_args("pub", "onafterx")],
                false,
            )],
        );
        assert_eq!(count_unknown_include_sender_plus1_subscribers(&graph), 0);
    }

    /// Control (b): `include_sender: None` but the subscriber sits at the
    /// EXACT (non-`+1`) arity — must NOT be counted; this diagnostic is
    /// specifically about the `+1`-shaped population, not every unknown
    /// publisher.
    #[test]
    fn count_unknown_include_sender_plus1_subscribers_excludes_exact_arity() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let (graph, _, _) = build_event_fixture(
            vec![make_publisher(
                pub_id,
                "OnAfterX",
                1,
                PublisherKind::Integration,
                None,
            )],
            vec![make_subscriber(
                sub_id,
                "Handler",
                1, // exact match, not +1
                vec![sub_args("pub", "onafterx")],
                false,
            )],
        );
        assert_eq!(count_unknown_include_sender_plus1_subscribers(&graph), 0);
    }

    // -- ENG-193: a SHARED extension (its base name carried by several visible
    //    objects) is a fallback candidate only --------------------------------

    /// App W (AppRef 0) depends on app D (AppRef 1). D has `Table 61001 T`; W has
    /// its own `Table 50030 T`, `TableExtension 50040 TE extends T` (a shared
    /// extension: W sees two `T`s) and `Codeunit 50031 Sub`. The subscriber
    /// names `Table 50030` by number (W's own `T`).
    fn build_shared_base_fixture(
        routines: impl FnOnce(&ObjectNodeId, &ObjectNodeId, &ObjectNodeId) -> Vec<RoutineNode>,
    ) -> (ProgramGraph, ObjectNodeId, ObjectNodeId) {
        let mut apps = AppRegistry::default();
        let w = apps.intern(&make_app_id("W"));
        let d = apps.intern(&make_app_id("D"));
        let mut topology = DependencyGraph::default();
        topology.add_dependency(w, d);
        let id = |app, kind, n| ObjectNodeId {
            app,
            kind,
            key: ObjKey::Id(n),
        };
        let w_t = id(w, ObjectKind::Table, 50030);
        let te = id(w, ObjectKind::TableExtension, 50040);
        let sub = id(w, ObjectKind::Codeunit, 50031);
        let mut objects = vec![
            make_obj(d, ObjectKind::Table, Some(61001), "T", None, vec![]),
            make_obj(w, ObjectKind::Table, Some(50030), "T", None, vec![]),
            make_obj(
                w,
                ObjectKind::TableExtension,
                Some(50040),
                "TE",
                Some("T"),
                vec![],
            ),
            make_obj(w, ObjectKind::Codeunit, Some(50031), "Sub", None, vec![]),
        ];
        objects.sort_by(|x, y| x.id.cmp(&y.id));
        let mut routines = routines(&w_t, &te, &sub);
        routines.sort_by(|x, y| x.id.cmp(&y.id));
        let obj_index = ObjectIndex::build(&objects);
        (
            ProgramGraph {
                apps,
                topology,
                objects: objects.into(),
                routines: routines.into(),
                obj_index,
                ..Default::default()
            },
            w_t,
            te,
        )
    }

    fn table_50030_args(event: &str) -> ParsedSubscriberArgs {
        ParsedSubscriberArgs {
            publisher_object_type: "table".into(),
            publisher_name: String::new().into(),
            publisher_id: Some(50030),
            event_name: event.into(),
            element: None,
            element_text: None,
            builds: Default::default(),
            skip_on_missing_license: false,
            skip_on_missing_permission: false,
        }
    }

    /// S7: a shared extension's publisher with an UNKNOWN IncludeSender, whose
    /// subscriber names the base by number with one extra (`Sender`) parameter,
    /// is counted: the base declares no `OnX`, so the binding falls back to it.
    /// Discrimination (2026-11-24): the count without the shared fallback -> 0
    /// (red); restored, green.
    #[test]
    fn count_unknown_include_sender_plus1_subscribers_counts_a_shared_extensions_publisher() {
        let (graph, _, _) = build_shared_base_fixture(|_, te, sub| {
            vec![
                make_publisher(te.clone(), "OnX", 0, PublisherKind::Integration, None),
                make_subscriber(sub.clone(), "H", 1, vec![table_50030_args("onx")], false),
            ]
        });
        assert_eq!(count_unknown_include_sender_plus1_subscribers(&graph), 1);
    }

    /// S6 (count): the base declares `OnX` itself (with an arity the subscriber
    /// fails), so the shared extension's `OnX` is not consulted and not counted.
    /// Discrimination (2026-11-24): the gate on "offers a candidate" (arity
    /// filter) instead of "declares a publisher" -> 1 (red); restored, green.
    #[test]
    fn count_unknown_include_sender_plus1_subscribers_skips_a_shared_extension_the_base_shadows() {
        let (graph, _, _) = build_shared_base_fixture(|w_t, te, sub| {
            vec![
                make_publisher(
                    w_t.clone(),
                    "OnX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(te.clone(), "OnX", 0, PublisherKind::Integration, None),
                make_subscriber(sub.clone(), "H", 1, vec![table_50030_args("onx")], false),
            ]
        });
        assert_eq!(count_unknown_include_sender_plus1_subscribers(&graph), 0);
    }

    /// S6 (binding, Fable r4's r10): the base declares `OnX()`, the shared
    /// extension `OnX(A)`, and the subscriber has one parameter. alc rejects it
    /// (AL0282): the subscription is Orphaned, never bound to the extension.
    /// Discrimination (2026-11-24): the fallback gated on "no candidate" alone
    /// binds `TE::OnX` (red); restored, green.
    #[test]
    fn subscribers_of_a_shared_extension_is_no_fallback_when_the_base_declares_the_event() {
        let (graph, _, te) = build_shared_base_fixture(|w_t, te, sub| {
            vec![
                make_publisher(
                    w_t.clone(),
                    "OnX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(
                    te.clone(),
                    "OnX",
                    1,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_subscriber(sub.clone(), "H", 1, vec![table_50030_args("onx")], false),
            ]
        });
        let te_onx = graph
            .routines
            .iter()
            .find(|r| r.id.object == te)
            .unwrap()
            .id
            .clone();
        let idx = SubscriberIndex::build(&graph);
        assert!(
            idx.subscribers_of(&te_onx).is_empty(),
            "not bound to TE::OnX"
        );
        assert_eq!(idx.orphaned_subscriptions().len(), 1);
    }

    /// The fallback itself: the base declares no `OnX`, so the shared
    /// extension's `OnX` binds (r5's shape at unit level).
    #[test]
    fn subscribers_of_a_shared_extension_binds_when_the_base_declares_no_event() {
        let (graph, _, te) = build_shared_base_fixture(|_, te, sub| {
            vec![
                make_publisher(
                    te.clone(),
                    "OnX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_subscriber(sub.clone(), "H", 0, vec![table_50030_args("onx")], false),
            ]
        });
        let te_onx = graph
            .routines
            .iter()
            .find(|r| r.id.object == te)
            .unwrap()
            .id
            .clone();
        let idx = SubscriberIndex::build(&graph);
        assert_eq!(idx.subscribers_of(&te_onx).len(), 1);
    }

    // (e) Unresolvable publisher — no panic ----------------------------------

    #[test]
    fn subscribers_of_unresolvable_publisher_no_panic() {
        let app = AppRef(0);
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };

        let (graph, _, _) = build_event_fixture(
            vec![], // no publishers at all
            vec![make_subscriber(
                sub_id,
                "Handler",
                0,
                vec![sub_args("nonexistent", "onevent")],
                false,
            )],
        );

        let idx = SubscriberIndex::build(&graph);
        // Publisher not found → silently dropped, no panic.
        assert!(idx.ambiguous_subscriptions().is_empty());
    }

    // (f) Two overloads, exactly one strict arity match → resolved -----------

    #[test]
    fn subscribers_of_unique_strict_arity_match_resolves() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let pub_onafterx_0param_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        let pub_onafterx_1param_id = RoutineNodeId {
            object: pub_id.clone(),
            name_lc: "onafterx".into(),
            enclosing_member_lc: None,
            params_count: 1,
            sig_fp: 0,
            request_page: false,
        };

        // Subscriber params=0: both >=0, but exactly ONE has params==0.
        let (graph, _, _) = build_event_fixture(
            vec![
                make_publisher(
                    pub_id.clone(),
                    "OnAfterX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(
                    pub_id.clone(),
                    "OnAfterX",
                    1,
                    PublisherKind::Integration,
                    Some(false),
                ),
            ],
            vec![make_subscriber(
                sub_id,
                "Handler",
                0,
                vec![sub_args("pub", "onafterx")],
                false,
            )],
        );

        let idx = SubscriberIndex::build(&graph);
        assert_eq!(idx.subscribers_of(&pub_onafterx_0param_id).len(), 1);
        assert!(idx.subscribers_of(&pub_onafterx_1param_id).is_empty());
        assert!(idx.ambiguous_subscriptions().is_empty());
    }

    // (g) Pinned subscriber output --------------------------------------------

    /// The subscriber lists, ambiguous list and orphan list for one fixture,
    /// pinned as literal text. The expected text was captured from the build
    /// BEFORE the subscriber maps moved out of `ResolveIndex` (compact-graph
    /// step 2, Task 4), so the move is proven to change nothing: same entries,
    /// same order, same conditions.
    #[test]
    fn subscriber_lists_match_the_pre_move_capture() {
        let app = AppRef(0);
        let pub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(1),
        };
        let sub_id = ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(2),
        };
        let mut license = sub_args("pub", "onafterx");
        license.skip_on_missing_license = true;
        let mut element = sub_args("pub", "onafterx");
        element.element = Some("Field1".into());
        let (graph, _, _) = build_event_fixture(
            vec![
                make_publisher(
                    pub_id.clone(),
                    "OnAfterX",
                    0,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(
                    pub_id.clone(),
                    "OnAmb",
                    1,
                    PublisherKind::Integration,
                    Some(false),
                ),
                make_publisher(
                    pub_id.clone(),
                    "OnAmb",
                    2,
                    PublisherKind::Integration,
                    Some(false),
                ),
            ],
            vec![
                // Declared out of name order on purpose; the graph sorts them.
                make_subscriber(sub_id.clone(), "HandlerC", 0, vec![element], false),
                make_subscriber(
                    sub_id.clone(),
                    "HandlerA",
                    0,
                    vec![sub_args("pub", "onafterx")],
                    true,
                ),
                make_subscriber(sub_id.clone(), "HandlerB", 0, vec![license], false),
                make_subscriber(
                    sub_id.clone(),
                    "HandlerD",
                    0,
                    vec![sub_args("pub", "onamb")],
                    false,
                ),
                make_subscriber(
                    sub_id.clone(),
                    "HandlerE",
                    0,
                    vec![sub_args("pub", "onmissing")],
                    false,
                ),
            ],
        );
        let publisher = |name: &str, params: usize| RoutineNodeId {
            object: pub_id.clone(),
            name_lc: name.into(),
            enclosing_member_lc: None,
            params_count: params,
            sig_fp: 0,
            request_page: false,
        };

        let idx = SubscriberIndex::build(&graph);
        let mut out = String::new();
        for (name, params) in [("onafterx", 0), ("onamb", 1), ("onamb", 2)] {
            for s in idx.subscribers_of(&publisher(name, params)) {
                out.push_str(&format!(
                    "sub {name}/{params} <- {} {:?} {:?}\n",
                    s.subscriber.name_lc, s.conditions, s.element
                ));
            }
        }
        for a in idx.ambiguous_subscriptions() {
            let SubscriptionOutcome::Ambiguous {
                candidate_count, ..
            } = a.outcome
            else {
                unreachable!()
            };
            out.push_str(&format!(
                "ambiguous {} -> {}/{} x{}\n",
                a.subscriber.name_lc,
                a.publisher_object() == Some(&pub_id),
                a.event_name_lc,
                candidate_count
            ));
        }
        for o in idx.orphaned_subscriptions() {
            out.push_str(&format!(
                "orphan {} -> {}/{}\n",
                o.subscriber.name_lc,
                o.publisher_object() == Some(&pub_id),
                o.event_name_lc
            ));
        }
        assert_eq!(
            out,
            "sub onafterx/0 <- handlera [ManualBinding] None\n\
             sub onafterx/0 <- handlerb [SkipOnMissingLicense] None\n\
             sub onafterx/0 <- handlerc [] Some(\"Field1\")\n\
             ambiguous handlerd -> true/onamb x2\n\
             orphan handlere -> true/onmissing\n"
        );
    }

    // -- Events declared in an extension (fix/unbound-subscriptions) ----------

    /// An event declared in a table or page EXTENSION is published on the base
    /// object, so a subscriber that names the base binds to the extension's
    /// publisher. The shape: table "Error Message" lives in System
    /// Application (`sys`); Base Application (`base`, depends on `sys`) adds
    /// `OnDrillDownSource` in a tableextension and subscribes to it as
    /// `ObjectType::Table, Database::"Error Message"`. A third app (`other`,
    /// also on `sys`, NOT in `base`'s closure) declares an event of another
    /// name in its own extension: `base` cannot see it, so that subscription
    /// stays orphaned.
    #[test]
    fn subscriber_naming_the_base_binds_to_an_extension_event() {
        let mut apps = AppRegistry::default();
        let sys = apps.intern(&make_app_id("Sys"));
        let base = apps.intern(&make_app_id("Base"));
        let other = apps.intern(&make_app_id("Other"));
        let mut topology = DependencyGraph::default();
        topology.add_dependency(base, sys);
        topology.add_dependency(other, sys);

        let table = make_obj(
            sys,
            ObjectKind::Table,
            Some(700),
            "Error Message",
            None,
            vec![],
        );
        let page = make_obj(
            sys,
            ObjectKind::Page,
            Some(700),
            "Error Messages",
            None,
            vec![],
        );
        let tableext = make_obj(
            base,
            ObjectKind::TableExtension,
            Some(5000),
            "Error Message Extension",
            Some("Error Message"),
            vec![],
        );
        let pageext = make_obj(
            base,
            ObjectKind::PageExtension,
            Some(5001),
            "Error Messages Extension",
            Some("Error Messages"),
            vec![],
        );
        let other_ext = make_obj(
            other,
            ObjectKind::TableExtension,
            Some(6000),
            "Other Ext",
            Some("Error Message"),
            vec![],
        );
        let sub_cu = make_obj(
            base,
            ObjectKind::Codeunit,
            Some(480),
            "Check Dimensions",
            None,
            vec![],
        );

        let on_drill = make_publisher(
            tableext.id.clone(),
            "OnDrillDownSource",
            3,
            PublisherKind::Integration,
            Some(false),
        );
        let on_open = make_publisher(
            pageext.id.clone(),
            "OnOpenRelatedRecord",
            2,
            PublisherKind::Integration,
            Some(false),
        );
        let on_hidden = make_publisher(
            other_ext.id.clone(),
            "OnHidden",
            0,
            PublisherKind::Integration,
            Some(false),
        );
        let arg = |kind: &str, name: &str, event: &str| ParsedSubscriberArgs {
            publisher_object_type: kind.into(),
            ..sub_args(name, event)
        };
        let subscribers = vec![
            make_subscriber(
                sub_cu.id.clone(),
                "OnErrorMessageDrillDown",
                3,
                vec![arg("table", "error message", "OnDrillDownSource")],
                false,
            ),
            make_subscriber(
                sub_cu.id.clone(),
                "OnOpenRelatedRecord",
                2,
                vec![arg("page", "error messages", "OnOpenRelatedRecord")],
                false,
            ),
            make_subscriber(
                sub_cu.id.clone(),
                "OnHiddenHandler",
                0,
                vec![arg("table", "error message", "OnHidden")],
                false,
            ),
        ];

        let mut objects = vec![table, page, tableext, pageext, other_ext, sub_cu];
        objects.sort_by(|x, y| x.id.cmp(&y.id));
        let mut routines: Vec<RoutineNode> = [
            vec![on_drill.clone(), on_open.clone(), on_hidden],
            subscribers,
        ]
        .concat();
        routines.sort_by(|x, y| x.id.cmp(&y.id));
        let obj_index = ObjectIndex::build(&objects);
        let graph = ProgramGraph {
            apps,
            topology,
            objects: objects.into(),
            routines: routines.into(),
            obj_index,
            ..Default::default()
        };

        let idx = SubscriberIndex::build(&graph);
        let names = |rid: &RoutineNodeId| -> Vec<String> {
            idx.subscribers_of(rid)
                .iter()
                .map(|s| s.subscriber.name_lc.to_string())
                .collect()
        };
        assert_eq!(names(&on_drill.id), ["onerrormessagedrilldown"]);
        assert_eq!(names(&on_open.id), ["onopenrelatedrecord"]);
        let orphans: Vec<String> = idx
            .orphaned_subscriptions()
            .iter()
            .map(|s| s.subscriber.name_lc.to_string())
            .collect();
        assert_eq!(
            orphans,
            ["onhiddenhandler"],
            "an extension outside the subscriber's closure is not visible"
        );
    }

    // -- WorldMode is a value type test ---------------------------------------

    #[test]
    fn world_mode_variants_constructible() {
        let cc = WorldMode::CallerClosure(AppRef(0));
        let snap = WorldMode::AnalyzedSnapshot;
        assert_ne!(cc, snap);
        // CallerClosure equality is by contained AppRef.
        assert_eq!(cc, WorldMode::CallerClosure(AppRef(0)));
        assert_ne!(cc, WorldMode::CallerClosure(AppRef(1)));
    }
}
