//! ENG-1056: whether an effect counts BY ITSELF on some route of a walk: it runs there, and
//! nothing on the route makes it something else. That is the one rule for what may vouch for a
//! row that also runs on a lost table ([`super::lost`]):
//!
//! - a commit counts where the route sets no `[CommitBehavior]` that ignores it or turns it into
//!   an error ([`crate::engine::l5::commit_scope`]);
//! - an error counts where no definite trap is on the route ([`crate::engine::l5::traps`]);
//! - a write counts where the record is no temporary one, also one passed on as a parameter.
//!
//! The rows themselves are judged over all routes together, each rule on its own. Asked of the
//! walk over known tables, that is not enough: a commit that is ignored on the known route and
//! runs only on the lost one is a commit on neither.

use std::collections::{HashMap, HashSet};

use super::{ALL, Bindings, EdgeSite, LiteralReach, Reached, STATE_CAP, State, TrapScope, Untrap};
use crate::engine::l4::capability_cone::RUN_COMMIT;
use crate::engine::l4::summary::TempState;
use crate::engine::l4::summary_runner::{
    event_param_temp_state, pd_temp_state_at_callsite, table_event_param_temp_state,
    trigger_receiver_temp_state,
};
use crate::engine::l5::commit_scope::{E, N, norm};
use crate::engine::l5::digest_cli::is_error_row_type;
use crate::engine::l5::terminal_facts::{TerminalRecord, TerminalTemp};

/// What the route to a state sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Way {
    /// The commit behaviors ([`crate::engine::l5::commit_scope`]'s raw bits).
    behavior: u8,
    /// It crossed a definite trap.
    trapped: bool,
}

/// Every state a guarded search from one root visits, once per [`Way`] it is entered.
pub(super) struct CountingWalk<'a> {
    at: Vec<(State<'a>, Way)>,
    by_routine: HashMap<&'a str, Vec<u32>>,
    /// Per state, the states that enter it: each with the edge's site and kind.
    entered_from: Vec<Vec<(u32, Option<&'a str>, &'a str)>>,
}

/// The row an effect is asked for.
#[derive(Debug, Clone, Copy)]
pub(super) struct AskedRow<'q> {
    pub effect: &'q str,
    pub by: CountsBy,
}

/// The ways a row may count, each weaker than the one before. A row is judged by the first that
/// holds in the search it comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CountsBy {
    Itself,
    /// A write on the root's own record parameter counts too: the row says it is the caller's.
    CallersRecord,
    /// Its site runs: the row holds by a rule the route does not show (a try call's refusal
    /// error, ENG-10, which another try call does not catch).
    Running,
}

impl<'a> LiteralReach<'a> {
    /// The walk from `root`; `errors`: some row to judge is an error. `None` when it hit its cap,
    /// or when the tables it knows did not settle.
    pub(super) fn counting_walk(&self, root: &'a str, errors: bool) -> Option<CountingWalk<'a>> {
        if self.known_only && !self.flow.usable() {
            return None;
        }
        let commits = self
            .commit_graph
            .as_ref()
            .filter(|c| !c.root_unaffected(root));
        let traps: Option<TrapScope<'a>> = if errors && !self.traps.is_empty() {
            self.trap_scope(root, &self.live_tree(root)?, None)
        } else {
            None
        };
        let start = (
            (root, Bindings::default()),
            Way {
                behavior: commits.map_or(N, |c| c.decl_of(root)),
                trapped: false,
            },
        );
        let mut index = HashMap::from([(start.clone(), 0u32)]);
        let mut w = CountingWalk {
            at: vec![start],
            by_routine: HashMap::from([(root, vec![0])]),
            entered_from: vec![Vec::new()],
        };
        let mut i = 0;
        while i < w.at.len() {
            let ((f, b), way) = w.at[i].clone();
            let from = u32::try_from(i).expect("a state index fits u32");
            for (edge, next) in self.live_out(f, &b, ALL) {
                let &(to, site, _, kind) = edge;
                let id = site.map(|s| match s {
                    EdgeSite::Guarded(s) | EdgeSite::Event(s) => s,
                });
                let stopped = traps.as_ref().is_some_and(|scope| {
                    self.traps.get(f).into_iter().flatten().any(|&(j, k)| {
                        std::ptr::eq(&self.out[f][j as usize], edge)
                            && scope.stops(Untrap::Definite, f, j, k)
                    })
                });
                let way = Way {
                    behavior: commits.map_or(N, |c| {
                        let step = c.step_at(site.and_then(EdgeSite::guarded));
                        c.entered(way.behavior, step, to)
                    }),
                    trapped: way.trapped || stopped,
                };
                let key = (next, way);
                let n = match index.get(&key) {
                    Some(&n) => n,
                    None => {
                        if w.at.len() >= STATE_CAP {
                            return None;
                        }
                        let n = u32::try_from(w.at.len()).expect("a state index fits u32");
                        index.insert(key.clone(), n);
                        w.at.push(key);
                        w.by_routine.entry(to).or_default().push(n);
                        w.entered_from.push(Vec::new());
                        n
                    }
                };
                w.entered_from[n as usize].push((from, id, kind));
            }
            i += 1;
        }
        Some(w)
    }

    /// Whether `rec` counts by itself as `row` in some state of `w`. One with no site is its
    /// routine's own: it runs when the routine is entered.
    pub(super) fn counts(
        &self,
        w: &CountingWalk<'a>,
        rec: &TerminalRecord<'a>,
        row: AskedRow<'_>,
    ) -> bool {
        let site = rec.terminal.id();
        self.runs_in(w, rec.owner, site).any(|i| {
            let way = w.at[i as usize].1;
            match rec.effect_type {
                _ if row.by == CountsBy::Running => true,
                "COMMIT" if is_error_row_type(row.effect) => {
                    norm(way.behavior) & E != 0 && !way.trapped
                }
                "COMMIT" => rec.resource == Some(RUN_COMMIT) || norm(way.behavior) & N != 0,
                "DB_INSERT" | "DB_MODIFY" | "DB_DELETE" => match rec.temp {
                    TerminalTemp::Known(temporary) => !temporary,
                    TerminalTemp::ParameterDependent(j) => {
                        self.may_be_physical(w, i, j, row.by == CountsBy::CallersRecord)
                    }
                    TerminalTemp::Unknown | TerminalTemp::Absent => true,
                },
                t => !is_error_row_type(t) || !way.trapped,
            }
        })
    }

    /// Whether what sits at `op` counts by itself as `row` in some state of `w`; `None` when
    /// nothing says which routine holds `op`.
    pub(super) fn site_counts(
        &self,
        w: &CountingWalk<'a>,
        op: &str,
        row: AskedRow<'_>,
    ) -> Option<bool> {
        let mut recs = self.row_facts(op, row.effect).peekable();
        if recs.peek().is_some() {
            return Some(recs.any(|r| self.counts(w, r, row)));
        }
        // A site with no fact of the row's own type (a crossing into a dependency).
        let owner = self.op_owner(op)?;
        let error = is_error_row_type(row.effect) && row.by != CountsBy::Running;
        Some(
            self.runs_in(w, owner, op)
                .any(|i| !error || !w.at[i as usize].1.trapped),
        )
    }

    /// The facts at `op` that a row of type `effect` may stand for.
    fn row_facts<'s>(
        &'s self,
        op: &'s str,
        effect: &'s str,
    ) -> impl Iterator<Item = &'s TerminalRecord<'a>> + 's {
        self.terminals.at(op).filter(move |r| {
            r.effect_type == effect || r.effect_type == "COMMIT" && is_error_row_type(effect)
        })
    }

    /// Whether `site` of `owner` runs in some state of a search (`""`: the routine is entered).
    pub(super) fn runs(&self, reached: &Reached<'a>, owner: &str, site: &str) -> bool {
        let mut states = reached.1.get(owner).into_iter().flatten();
        states.any(|b| site.is_empty() || !self.dead_at_m(owner, site, b, ALL))
    }

    /// [`Self::site_counts`] by [`CountsBy::Running`], read off the search's own states.
    pub(super) fn site_runs(&self, reached: &Reached<'a>, op: &str, effect: &str) -> bool {
        let mut recs = self.row_facts(op, effect).peekable();
        if recs.peek().is_some() {
            return recs.any(|r| self.runs(reached, r.owner, r.terminal.id()));
        }
        self.op_owner(op)
            .is_some_and(|owner| self.runs(reached, owner, op))
    }

    /// The states of `w` in which `site` of `owner` runs (`""`: the routine is entered).
    fn runs_in<'s>(
        &'s self,
        w: &'s CountingWalk<'a>,
        owner: &'s str,
        site: &'s str,
    ) -> impl Iterator<Item = u32> + 's {
        let states = w.by_routine.get(owner).into_iter().flatten().copied();
        states.filter(move |&i| {
            site.is_empty() || !self.dead_at_m(owner, site, &w.at[i as usize].0.1, ALL)
        })
    }

    /// Whether some route to state `i` of `w` passes a record that is not known to be temporary
    /// as parameter `j` of its routine.
    fn may_be_physical(&self, w: &CountingWalk<'a>, i: u32, j: u32, callers_record: bool) -> bool {
        let mut seen = HashSet::from([(i, j)]);
        let mut todo = vec![(i, j)];
        while let Some((i, j)) = todo.pop() {
            // State 0 is the root as its caller enters it.
            if i == 0 && callers_record {
                return true;
            }
            let to = self.routine(w.at[i as usize].0.0);
            for &(from, site, kind) in &w.entered_from[i as usize] {
                let f = w.at[from as usize].0.0;
                let row = site.and_then(|s| self.row_at(f, s));
                let given = match (row.or_else(|| self.routine(f)), site) {
                    (Some(r), _) if kind == "event-dispatch" => {
                        to.map_or(TempState::Unknown, |to| event_param_temp_state(r, to, j))
                    }
                    (Some(r), Some(s)) => match kind {
                        "table-event" => table_event_param_temp_state(r, s, to, j),
                        "implicit-trigger" => trigger_receiver_temp_state(r, s, j),
                        _ => pd_temp_state_at_callsite(r, s, j),
                    },
                    _ => TempState::Unknown,
                };
                match given {
                    TempState::Known(true) => {}
                    TempState::Known(false) | TempState::Unknown => return true,
                    TempState::ParameterDependent(k) => {
                        if seen.insert((from, k)) {
                            todo.push((from, k));
                        }
                    }
                }
            }
        }
        false
    }
}
