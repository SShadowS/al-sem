//! ENG-1026: whether the record behind a table event is temporary, followed along the literal search.
//!
//! A subscriber of a table event may start with `if Rec.IsTemporary() then exit`
//! ([`EntryExits::TEMPORARY_REC`]): it runs only for a record that is not temporary. Which record
//! that is may be the caller's to say: `var X: Record T`, with or without the keyword `temporary`,
//! is the caller's own record (measured on BC 28.4). So the search carries, per routine, what it
//! knows of the record parameters that may reach such a subscriber ([`Followed`]):
//! - the record is temporary: the call to the subscriber is not followed;
//! - it is not: the call is followed;
//! - nothing is known, as at the asked routine itself: the first search follows the call, and the
//!   search for a sure route does not. What only the first one runs is neither a `yes` nor a `no`.
//!
//! ENG-1156: with a second condition (`if Rec.IsTemporary() or Other() then exit`) the call to the
//! subscriber is followed, for `Other` runs. For a temporary record nothing after the guard does
//! ([`Followed::past_guard`]). ENG-1227: the same for any routine that starts so for a `var` record it is
//! given, as a procedure that the subscriber calls. Where nothing is known of that record, the search for
//! a sure route doesn't pass the guard ([`Followed::undecided`]), but for the asked routine itself: its
//! caller may hand it a stored one.

use crate::fxhash::FxHashMap;
use std::collections::{HashMap, HashSet};

use super::{EdgeSite, OutEdge};
use crate::engine::l4::summary::TempState;
use crate::engine::l4::summary_runner::{
    event_param_temp_state, pd_temp_state_at_callsite, table_event_param_temp_state,
    trigger_receiver_temp_state,
};
use crate::program::body::features::{PCFNNode, PCallee, RECEIVER_PARAM_INDEX};
use crate::program::model::workspace::ModelRoutine;
use crate::program::table_event_guard::{EntryExits, Leaves};

/// What is known of a routine's record parameters: (parameter, whether its record is temporary),
/// sorted. A parameter that is not listed is undecided.
pub(super) type Temps = Vec<(u32, bool)>;

/// Per routine (stable id), the record parameters whose state a search carries, sorted.
pub(super) type Carried<'a> = FxHashMap<&'a str, Vec<u32>>;

/// The model rows of a routine, by its stable id: one, or one per `#if` arm.
pub(super) trait Rows<'a> {
    fn rows(&self, stable: &str) -> &[&'a ModelRoutine];
    /// The row of `stable` that holds `site`.
    fn row_at(&self, stable: &str, site: &str) -> Option<&'a ModelRoutine>;
}

/// What `subscriber` exits on before it does anything, in all its arms.
fn exits<'a>(rows: &impl Rows<'a>, subscriber: &str) -> EntryExits {
    let arms = rows.rows(subscriber).iter().map(|r| r.table_event_exits);
    arms.reduce(EntryExits::in_both).unwrap_or_default()
}

/// ENG-1074: the model calls the record of a codeunit's `OnRun` physical, but whoever runs the
/// codeunit may hand it a temporary one.
fn is_run_record(caller: &ModelRoutine, name: &str) -> bool {
    use al_syntax::IdentifierFoldExt;
    let plain = |s: &str| s.trim().trim_matches('"').fold_identifier();
    caller.object_type == "Codeunit"
        && caller
            .record_variables
            .iter()
            .any(|v| v.is_implicit_rec && plain(&v.name) == plain(name))
}

/// Whether `subscriber`'s parameter `i` is called `Rec`.
fn is_rec(subscriber: &ModelRoutine, i: u32) -> bool {
    use al_syntax::IdentifierFoldExt;
    (subscriber.parameters.iter())
        .any(|p| p.index == i && p.name.trim_matches('"').eq_fold_identifier("rec"))
}

/// The state, in `caller`'s own terms, of the record that `edge` hands to `callee`'s parameter `i`.
/// An edge kind that is not listed, a run of an object, says nothing.
fn handed<'a>(
    rows: &impl Rows<'a>,
    from: &str,
    &(to, site, _, kind): &OutEdge<'_>,
    i: u32,
) -> TempState {
    let callee = rows.rows(to).first().copied();
    let site_id = match site {
        Some(EdgeSite::Guarded(s)) => s,
        _ if kind == "event-dispatch" => {
            // The subscriber's parameter is the publisher's of the same name.
            return match (rows.rows(from), callee) {
                (&[publisher], Some(subscriber)) => {
                    event_param_temp_state(publisher, subscriber, i)
                }
                _ => TempState::Unknown,
            };
        }
        _ => return TempState::Unknown,
    };
    let Some(caller) = rows.row_at(from, site_id) else {
        return TempState::Unknown;
    };
    let op_name = || {
        caller
            .record_operations
            .iter()
            .find(|o| o.id == site_id)
            .map(|o| o.record_variable_name.as_str())
    };
    let (state, name) = match kind {
        "direct-call" | "variable-typed-call" | "interface-dispatch" => {
            let cs = caller.call_sites.iter().find(|c| c.id == site_id);
            let name = cs.and_then(|cs| match &cs.callee {
                PCallee::Member { receiver, .. } if i == RECEIVER_PARAM_INDEX => {
                    Some(receiver.as_str())
                }
                _ => cs
                    .argument_bindings
                    .iter()
                    .find(|b| b.parameter_index == i)
                    .and_then(|b| b.source_variable_name.as_deref()),
            });
            (pd_temp_state_at_callsite(caller, site_id, i), name)
        }
        "implicit-trigger" => (trigger_receiver_temp_state(caller, site_id, i), op_name()),
        // `xRec` by `var` is as temporary as `Rec` (measured on BC 28.4); not used yet, so undecided.
        "table-event" if !callee.is_some_and(|s| is_rec(s, i)) => return TempState::Unknown,
        "table-event" => (
            table_event_param_temp_state(caller, site_id, callee, i),
            op_name(),
        ),
        _ => return TempState::Unknown,
    };
    match state {
        TempState::Known(false) if name.is_some_and(|n| is_run_record(caller, n)) => {
            TempState::Unknown
        }
        state => state,
    }
}

/// The state of the record that raises the table event of `edge`, when its subscriber exits, or may
/// exit, for a temporary one; `None` for any other edge.
fn raised_for<'a>(rows: &impl Rows<'a>, from: &str, edge: &OutEdge<'_>) -> Option<TempState> {
    if edge.3 != "table-event" {
        return None;
    }
    match exits(rows, edge.0).leaves_for(EntryExits::TEMPORARY_REC) {
        Leaves::Surely | Leaves::Maybe => {}
        Leaves::No => return None,
    }
    let subscriber = rows.rows(edge.0)[0];
    let rec =
        (subscriber.parameters.iter()).find(|p| p.is_record && is_rec(subscriber, p.index))?;
    Some(handed(rows, from, edge, rec.index))
}

/// The sites of `routine` that run only for a record that is not temporary, each with that
/// record's parameter: what follows its first `if R.IsTemporary or … then exit`, with nothing but
/// such exits before it. None with several `#if` arms, with a `with`, for an `R` that is no `var`
/// parameter, or in a table event's `subscriber` for any but `Rec` (`xRec` by `var` is as
/// temporary, measured on BC 28.4, but that is not used yet).
fn past_guard<'a>(rows: &impl Rows<'a>, routine: &str, subscriber: bool) -> HashMap<String, u32> {
    use al_syntax::IdentifierFoldExt;
    fn only_exits(nodes: Option<&[PCFNNode]>) -> bool {
        matches!(nodes, Some([n]) if n.kind == "exit"
            || (n.kind == "block" && only_exits(n.children.as_deref())))
    }
    let mut out = HashMap::new();
    let &[r] = rows.rows(routine) else {
        return out;
    };
    let tree = r.statement_tree.as_deref();
    let top = tree
        .filter(|t| t.kind == "block")
        .and_then(|t| t.children.as_deref())
        .unwrap_or_default();
    let guard = top
        .iter()
        .take_while(|n| {
            n.kind == "if" && n.else_children.is_none() && only_exits(n.children.as_deref())
        })
        .enumerate()
        .find_map(|(n, stmt)| Some((n, stmt.temporary_exit_guard()?)));
    let Some((n, name)) = guard else {
        return out;
    };
    let param = r
        .parameters
        .iter()
        .find(|p| p.is_record && p.is_var && p.name.trim_matches('"').eq_fold_identifier(name));
    let is_followed = !r.names_opaque && (!subscriber || name.eq_fold_identifier("rec"));
    let Some(param) = param.filter(|_| is_followed) else {
        return out;
    };
    let mut ids = HashSet::new();
    for later in &top[n + 1..] {
        crate::engine::l5::recref_flow::subtree_ids(later, &mut ids);
    }
    out.extend(ids.into_iter().map(|id| (id, param.index)));
    crate::engine::l4::param_guard::alias_error_ops(r, &mut out);
    out
}

/// Whether the code leaves open that `subscriber` leaves at once where `raised` is known. For a temporary
/// record: its check is in some builds only, or it may leave for any record; for [`EntryExits::NONE`] only
/// the second.
pub(super) fn may_leave<'a>(rows: &impl Rows<'a>, subscriber: &str, raised: EntryExits) -> bool {
    match exits(rows, subscriber).leaves_for(raised) {
        Leaves::Maybe => true,
        Leaves::No | Leaves::Surely => false,
    }
}

/// ENG-1247: whether `edge` hands on, or raises an event with, the record that `from`'s own guard has asked.
/// Only for the reason's text: no answer reads it.
pub(super) fn is_checked_before<'a>(rows: &impl Rows<'a>, from: &str, edge: &OutEdge<'_>) -> bool {
    let site = edge.1.and_then(EdgeSite::guarded);
    let Some(i) = site.and_then(|s| past_guard(rows, from, false).remove(s)) else {
        return false;
    };
    // Then a stored record settles nothing.
    if may_leave(rows, edge.0, EntryExits::NONE) {
        return false;
    }
    let state = raised_for(rows, from, edge).or_else(|| {
        let asked = past_guard(rows, edge.0, edge.3 == "table-event");
        let &asked = asked.values().next()?;
        Some(handed(rows, from, edge, asked))
    });
    state == Some(TempState::ParameterDependent(i))
}

/// `state` of `from`'s frame under what is known there.
fn settled(state: &TempState, known: &Temps) -> Option<bool> {
    match state {
        TempState::Known(b) => Some(*b),
        TempState::ParameterDependent(j) => known.iter().find(|(k, _)| k == j).map(|&(_, b)| b),
        TempState::Unknown => None,
    }
}

/// What a search over a set of edges follows.
#[derive(Debug, Default)]
pub(super) struct Followed<'a> {
    /// The parameters a table event with such a subscriber is raised on, the record parameter of a
    /// routine in `past_guard`, and those handed on to one that is carried.
    pub carried: Carried<'a>,
    /// Per routine, its table-event edges to such a subscriber (positions in its out-edges).
    pub raises: FxHashMap<&'a str, Vec<u32>>,
    /// ENG-1156, ENG-1227: per routine an edge enters, its [`past_guard`] sites, where it has any.
    pub past_guard: FxHashMap<&'a str, HashMap<String, u32>>,
}

impl<'a> Followed<'a> {
    pub(super) fn over(out: &HashMap<&'a str, Vec<OutEdge<'a>>>, rows: &impl Rows<'a>) -> Self {
        let mut raises: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
        let mut found: HashSet<(&'a str, u32)> = HashSet::new();
        // Per routine an edge enters, whether it is a table event's subscriber.
        let mut entered: FxHashMap<&'a str, bool> = FxHashMap::default();
        for e in out.values().flatten() {
            *entered.entry(e.0).or_default() |= e.3 == "table-event";
        }
        let past_guard: FxHashMap<&'a str, HashMap<String, u32>> = entered
            .into_iter()
            .map(|(r, subscriber)| (r, past_guard(rows, r, subscriber)))
            .filter(|(_, sites)| !sites.is_empty())
            .collect();
        for (&s, sites) in &past_guard {
            found.extend(sites.values().map(|&i| (s, i)));
        }
        for (&from, edges) in out {
            for (j, e) in (0u32..).zip(edges) {
                let Some(state) = raised_for(rows, from, e) else {
                    continue;
                };
                raises.entry(from).or_default().push(j);
                if let TempState::ParameterDependent(i) = state {
                    found.insert((from, i));
                }
            }
        }
        if found.is_empty() {
            return Followed {
                raises,
                ..Default::default()
            };
        }
        let mut callers: HashMap<&str, Vec<(&'a str, &OutEdge<'a>)>> = HashMap::new();
        for (&from, edges) in out {
            for e in edges {
                callers.entry(e.0).or_default().push((from, e));
            }
        }
        let mut todo: Vec<(&'a str, u32)> = found.iter().copied().collect();
        while let Some((to, i)) = todo.pop() {
            for &(from, e) in callers.get(to).into_iter().flatten() {
                if let TempState::ParameterDependent(j) = handed(rows, from, e, i)
                    && found.insert((from, j))
                {
                    todo.push((from, j));
                }
            }
        }
        let mut carried: Carried<'a> = FxHashMap::default();
        for (f, i) in found {
            carried.entry(f).or_default().push(i);
        }
        carried.values_mut().for_each(|v| v.sort_unstable());
        Followed {
            carried,
            raises,
            past_guard,
        }
    }

    /// Whether `site` of `routine`, entered with `known`, comes after a guard that its temporary
    /// record does not pass.
    pub(super) fn stopped(&self, routine: &str, site: &str, known: &Temps) -> bool {
        (self.past_guard.get(routine))
            .and_then(|sites| sites.get(site))
            .is_some_and(|&i| known.contains(&(i, true)))
    }

    /// The record parameter that `routine`'s guard asks, where `known` doesn't say whether it is
    /// temporary.
    pub(super) fn undecided(&self, routine: &str, known: &Temps) -> Option<u32> {
        let &i = self.past_guard.get(routine)?.values().next()?;
        known.iter().all(|&(k, _)| k != i).then_some(i)
    }

    /// [`bound`], of what this search carries.
    pub(super) fn bound(
        &self,
        rows: &impl Rows<'a>,
        from: &str,
        edge: &OutEdge<'_>,
        known: &Temps,
    ) -> Temps {
        bound(rows, &self.carried, from, edge, known)
    }
}

/// What is known in the callee of `edge`, taken from `from` with `known`.
fn bound<'a>(
    rows: &impl Rows<'a>,
    carried: &Carried<'a>,
    from: &str,
    edge: &OutEdge<'_>,
    known: &Temps,
) -> Temps {
    // `carried` is sorted, and so is this.
    carried
        .get(edge.0)
        .into_iter()
        .flatten()
        .filter_map(|&i| Some((i, settled(&handed(rows, from, edge, i), known)?)))
        .collect()
}

/// What the raising record's state does to an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Raise {
    /// Not a table event of such a subscriber, or its record is not temporary.
    Runs,
    /// The record is temporary: the subscriber leaves at once.
    Exits,
    /// Nobody knows.
    Undecided,
}

pub(super) fn raise<'a>(
    rows: &impl Rows<'a>,
    from: &str,
    edge: &OutEdge<'_>,
    known: &Temps,
) -> Raise {
    let Some(state) = raised_for(rows, from, edge) else {
        return Raise::Runs;
    };
    // What the raise proves of the record, and whether the subscriber exits then.
    let (raised, unknown) = match settled(&state, known) {
        Some(true) => (EntryExits::TEMPORARY_REC, false),
        Some(false) => (EntryExits::NONE, false),
        None => (EntryExits::NONE, true),
    };
    match exits(rows, edge.0).leaves_for(raised) {
        Leaves::Surely => Raise::Exits,
        Leaves::Maybe => Raise::Undecided,
        Leaves::No if unknown => Raise::Undecided,
        Leaves::No => Raise::Runs,
    }
}

/// Per routine, the edges that enter it from a routine a search reaches, each with that routine.
pub(crate) type Entering<'a> = HashMap<&'a str, Vec<(&'a str, OutEdge<'a>)>>;

/// Whether every way from `root` hands `owner`'s parameter `i` a temporary record. `root`'s own
/// parameter is its caller's to decide, as in prove; another caller of a routine on the way is none
/// of the question's.
pub(super) fn only_temporary<'a>(
    rows: &impl Rows<'a>,
    entering: &Entering<'a>,
    root: &str,
    owner: &'a str,
    i: u32,
) -> bool {
    let mut seen = HashSet::from([(owner, i)]);
    let mut todo = vec![(owner, i)];
    while let Some((to, i)) = todo.pop() {
        let edges = entering.get(to).map_or(&[][..], Vec::as_slice);
        if to == root || edges.is_empty() {
            return false;
        }
        for (from, edge) in edges {
            match handed(rows, from, edge, i) {
                TempState::Known(true) => {}
                TempState::ParameterDependent(j) => {
                    if seen.insert((*from, j)) {
                        todo.push((*from, j));
                    }
                }
                TempState::Known(false) | TempState::Unknown => return false,
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::test_support::{dummy_anchor, object_run_call_site, routine};
    use crate::program::body::features::{PCallArgumentBinding, PCallSite, PTempState};
    use crate::program::body::scope::{ts_known, ts_param_dependent};
    use crate::program::model::workspace::{
        ModelParameter, ModelRecordOperation, ModelRecordVariable, OpTemp,
    };

    impl<'a> Rows<'a> for HashMap<&str, Vec<&'a ModelRoutine>> {
        fn rows(&self, stable: &str) -> &[&'a ModelRoutine] {
            self.get(stable).map_or(&[], Vec::as_slice)
        }
        fn row_at(&self, stable: &str, site: &str) -> Option<&'a ModelRoutine> {
            self.rows(stable).iter().copied().find(|r| {
                r.call_sites.iter().any(|c| c.id == site)
                    || r.record_operations.iter().any(|o| o.id == site)
            })
        }
    }

    fn insert(id: &str, on: &str, state: PTempState) -> ModelRecordOperation {
        ModelRecordOperation {
            id: id.to_string(),
            op: "Insert".to_string(),
            record_variable_name: on.to_string(),
            record_variable_id: None,
            table_id: None,
            temp_state: OpTemp::new(Some(state)),
            field_arguments: None,
            source_anchor: dummy_anchor(),
            loop_stack: Vec::new(),
            field_argument_infos: None,
            in_until_condition: false,
            in_statement_position: false,
            run_trigger: None,
            modify_all_field: None,
            transfer_fields_source: None,
            receiver_is_record_ref: false,
            flow_field_reads: Vec::new(),
            dataset_reason: None,
            delete_events_subscribed: false,
            declared_temporary: None,
        }
    }

    /// A call at `id`, its arguments' records in these states.
    fn call(id: &str, args: &[PTempState]) -> PCallSite {
        let mut cs = object_run_call_site(id, "Codeunit", None);
        cs.callee = PCallee::Bare {
            name: "Callee".to_string(),
        };
        cs.argument_bindings = (0..)
            .zip(args)
            .map(|(i, state)| PCallArgumentBinding {
                parameter_index: i,
                source_kind: "variable".into(),
                source_variable_name: Some(format!("Arg{i}")),
                source_record_variable_id: None,
                source_parameter_index: None,
                caller_source_parameter_is_var: None,
                source_temp_state: Some(state.clone()),
                argument_anchor: dummy_anchor(),
            })
            .collect();
        cs
    }

    /// A subscriber of a table event whose parameter 0 is the raising record.
    fn subscriber(exits: EntryExits) -> ModelRoutine {
        let mut r = routine("Sub", "event-subscriber");
        r.parameters = vec![ModelParameter {
            index: 0,
            name: "Rec".to_string(),
            type_text: "Record T".to_string(),
            is_var: true,
            is_record: true,
            table_name: Some("T".to_string()),
            declared_temporary: false,
            copied: Default::default(),
        }];
        r.table_event_exits = exits;
        r
    }

    fn at(site: &'static str) -> Option<EdgeSite<'static>> {
        Some(EdgeSite::Guarded(site))
    }

    const RAISES: OutEdge<'static> = (
        "Sub",
        Some(EdgeSite::Guarded("w/op0")),
        false,
        "table-event",
    );

    /// `Caller` calls `Mid`, which calls `Writer`, whose insert raises the event.
    fn chain() -> [ModelRoutine; 4] {
        let mut caller = routine("Caller", "procedure");
        caller.call_sites = vec![
            call("c/temp", &[ts_known(false), ts_known(true)]),
            call("c/phys", &[ts_known(true), ts_known(false)]),
        ];
        // The record arrives as parameter 1 and is handed on as parameter 0.
        let mut mid = routine("Mid", "procedure");
        mid.call_sites = vec![call("m/cs0", &[ts_param_dependent(1)])];
        let mut writer = routine("Writer", "procedure");
        writer.record_operations = vec![insert("w/op0", "X", ts_param_dependent(0))];
        [caller, mid, writer, subscriber(EntryExits::TEMPORARY_REC)]
    }

    fn rows_of(routines: &[ModelRoutine]) -> HashMap<&str, Vec<&ModelRoutine>> {
        let mut rows: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
        for r in routines {
            rows.entry(r.id.as_str()).or_default().push(r);
        }
        rows
    }

    fn chain_edges() -> HashMap<&'static str, Vec<OutEdge<'static>>> {
        HashMap::from([
            (
                "Caller",
                vec![
                    ("Mid", at("c/temp"), true, "direct-call"),
                    ("Mid", at("c/phys"), true, "direct-call"),
                ],
            ),
            ("Mid", vec![("Writer", at("m/cs0"), true, "direct-call")]),
            ("Writer", vec![RAISES]),
        ])
    }

    #[test]
    fn a_state_follows_the_record_through_calls_that_move_it() {
        let routines = chain();
        let (rows, out) = (rows_of(&routines), chain_edges());
        let carried = Followed::over(&out, &rows).carried;
        assert_eq!(carried.get("Writer"), Some(&vec![0]));
        assert_eq!(carried.get("Mid"), Some(&vec![1]));
        assert_eq!(carried.get("Caller"), None, "its own records are known");

        for (call, temporary, want) in [(0, true, Raise::Exits), (1, false, Raise::Runs)] {
            let mid = bound(&rows, &carried, "Caller", &out["Caller"][call], &vec![]);
            assert_eq!(mid, [(1, temporary)]);
            let writer = bound(&rows, &carried, "Mid", &out["Mid"][0], &mid);
            assert_eq!(writer, [(0, temporary)]);
            assert_eq!(raise(&rows, "Writer", &RAISES, &writer), want);
        }
        assert_eq!(
            raise(&rows, "Writer", &RAISES, &vec![]),
            Raise::Undecided,
            "asked itself"
        );
    }

    #[test]
    fn a_recursive_call_that_swaps_two_records_carries_both() {
        let mut routines = chain();
        routines[2].call_sites = vec![call(
            "w/swap",
            &[ts_param_dependent(1), ts_param_dependent(0)],
        )];
        let rows = rows_of(&routines);
        let mut out = chain_edges();
        let swap: OutEdge = ("Writer", at("w/swap"), true, "direct-call");
        out.get_mut("Writer").unwrap().push(swap);
        let carried = Followed::over(&out, &rows).carried;
        assert_eq!(carried.get("Writer"), Some(&vec![0, 1]));
        let known = vec![(0, true), (1, false)];
        assert_eq!(raise(&rows, "Writer", &RAISES, &known), Raise::Exits);
        let swapped = bound(&rows, &carried, "Writer", &swap, &known);
        assert_eq!(swapped, [(0, false), (1, true)]);
        assert_eq!(raise(&rows, "Writer", &RAISES, &swapped), Raise::Runs);
    }

    #[test]
    fn a_record_is_temporary_only_when_every_way_from_the_root_hands_over_such_a_one() {
        let routines = chain();
        let rows = rows_of(&routines);
        // Whether `Writer` gets a temporary record on every way from `root` over these edges.
        let of = |root: &str, edges: &[(&'static str, OutEdge<'static>)]| {
            let mut entering = Entering::default();
            for &(from, e) in edges {
                entering.entry(e.0).or_default().push((from, e));
            }
            only_temporary(&rows, &entering, root, "Writer", 0)
        };
        let edge = |from: &'static str, to, site| (from, (to, at(site), true, "direct-call"));
        let passes_on = edge("Mid", "Writer", "m/cs0");
        let temporary = edge("Caller", "Mid", "c/temp");
        let physical = edge("Caller", "Mid", "c/phys");
        assert!(of("Caller", &[passes_on, temporary]));
        assert!(!of("Caller", &[passes_on, temporary, physical]), "one");
        // Whoever else calls the public `Mid` counts only when `Mid` is the one asked.
        assert!(!of("Mid", &[passes_on]), "the root's own parameter");
        assert!(!of("Mid", &[passes_on, temporary]), "the root, reached too");
        // An edge the search does not follow, and one with no known caller.
        let unfollowed = ("Caller", ("Mid", None, false, ""));
        assert!(!of("Caller", &[passes_on, temporary, unfollowed]), "call");
        assert!(!of("Caller", &[passes_on]), "no way in");
    }

    #[test]
    fn every_arm_of_the_subscriber_must_exit() {
        let mut routines = chain().to_vec();
        let known = vec![(0, true)];
        assert_eq!(
            raise(&rows_of(&routines), "Writer", &RAISES, &known),
            Raise::Exits
        );
        routines.push(subscriber(EntryExits::NONE));
        assert_eq!(
            raise(&rows_of(&routines), "Writer", &RAISES, &known),
            Raise::Undecided,
            "which arm is built is not known"
        );
        let stored = vec![(0, false)];
        assert_eq!(
            raise(&rows_of(&routines), "Writer", &RAISES, &stored),
            Raise::Runs
        );
        routines.truncate(3);
        assert_eq!(
            raise(&rows_of(&routines), "Writer", &RAISES, &known),
            Raise::Runs,
            "a subscriber nobody loaded exits for nothing"
        );
    }

    #[test]
    fn a_codeunit_run_record_and_an_unlisted_edge_say_nothing() {
        let mut routines = chain();
        // `OnRun` inserts into its own `Rec`, which the model calls physical.
        routines[2].record_operations = vec![insert("w/op0", "Rec", ts_known(false))];
        routines[2].record_variables = vec![
            ModelRecordVariable {
                id: "w/rv/rec".into(),
                name: "Rec".to_string(),
                table_name: None,
                table_id: None,
                is_parameter: false,
                parameter_index: None,
                temp_state: ts_known(false),
                scope: None,
                is_receiver: false,
                is_implicit_rec: true,
            }
            .into(),
        ];
        assert_eq!(
            raise(&rows_of(&routines), "Writer", &RAISES, &vec![]),
            Raise::Undecided
        );
        routines[2].object_type = "Page".to_string();
        assert_eq!(
            raise(&rows_of(&routines), "Writer", &RAISES, &vec![]),
            Raise::Runs
        );

        let carried = Carried::from_iter([("Mid", vec![1])]);
        let run: OutEdge = ("Mid", at("c/temp"), false, "object-run-resolved");
        assert_eq!(
            bound(&rows_of(&routines), &carried, "Caller", &run, &vec![]),
            []
        );
    }
}
