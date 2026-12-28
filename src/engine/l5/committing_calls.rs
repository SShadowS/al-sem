//! ENG-427: the calls before a site of a caller that run a procedure which commits before it
//! returns (`callers-have-pending-writes` only).
//!
//! Such a call is a may-clear ([`sites_before_may`]), as unknown code is: what it ended is a
//! candidate, no firm witness, so the answer goes from `yes` to `unknown` and never to `no`. A
//! `no` would need more than is read here: what another `#if` build calls instead, a platform call
//! that writes further down, a caller that calls itself.
//!
//! Every other call keeps its writes, as before. The call must run one procedure and no other: no
//! interface, no overload with as many parameters. The procedure must be read whole, reach no
//! unknown code, have no `[TryFunction]` (a caught error skips its commit) and no `CommitBehavior`,
//! in any build, and stand in no report or XMLport (`CurrReport.Skip()` leaves it). Of it, only the
//! statements of the outer block are read ([`committed_on_return`]).

use super::*;
use crate::engine::l5::pending_writes::{committed_on_return, outer_calls};

/// How many calls down a commit is looked for: a wrapper round a procedure that commits.
const DEPTH: u8 = 8;

/// What is surely committed when a procedure returns.
#[derive(Clone, Copy)]
pub(super) enum Committed {
    Nothing,
    /// What the procedure itself wrote.
    Own,
    /// That, and what was pending when it was called.
    All,
}

/// The call sites that surely commit, by what they commit.
#[derive(Default)]
pub(super) struct CommittingCalls<'a> {
    pub all: BTreeSet<&'a str>,
    /// With those in `all`; the name of the procedure each runs.
    pub own: BTreeMap<&'a str, &'a str>,
}

impl<'a> Visitor<'a, '_> {
    /// Open in `rep`, what is pending before `target`, what the calls of `r` that commit ended.
    /// `stopped`: `r`'s own `Commit()` may do nothing, and `rep` was read so. Under a
    /// `CommitBehavior` of `r` itself such a call commits nothing: `rep` stays.
    pub(super) fn open_at_calls(
        &mut self,
        c: NodeIx,
        r: &'a ModelRoutine,
        target: &str,
        may: &BTreeSet<&str>,
        stopped: bool,
        rep: &mut Before,
    ) {
        let object = self.ix.objects.get(r.object_id.as_str()).copied();
        if rep.all || crate::engine::l5::commit_scope::declared(r, object).is_some() {
            return;
        }
        let sites = |id: &str| rep.sites.contains(id) && !may.contains(id);
        let calls = self.committing_calls(c, r, sites, DEPTH);
        let Some(name) = calls.own.values().next() else {
            return;
        };
        if !calls.all.is_empty() {
            let mut clears: BTreeSet<&str> = may.union(&calls.all).copied().collect();
            if stopped {
                clears.extend(commit_sites(r));
            }
            *rep = sites_before_may(r, &[target], false, !stopped, &clears);
        }
        let own = calls.own.keys().filter(|s| rep.sites.contains(**s));
        rep.open.extend(own.map(|s| s.to_string()));
        let caller = self.ix.display(self.cx.g, c);
        self.called_commits.insert(caller, name.to_string());
    }

    /// Of the call sites `among` of `r` (at node `n`), those that surely commit.
    fn committing_calls(
        &mut self,
        n: NodeIx,
        r: &'a ModelRoutine,
        among: impl Fn(&str) -> bool,
        depth: u8,
    ) -> CommittingCalls<'a> {
        let g = self.cx.g;
        // What each site runs; `None` when that is not one procedure, surely.
        let mut runs: BTreeMap<&'a str, Option<NodeIx>> = BTreeMap::new();
        for &s in self.ix.sites_from(n) {
            let s = g.sites()[s as usize];
            let site = s.anchor.and_then(|a| body_site(r, g.unit(a.unit), &a));
            let Some(BodySite::Call(call)) = site else {
                continue;
            };
            // What follows an `asserterror` runs because the call failed, maybe before its commit.
            let sure = s.boundary == Boundary::Sync
                && call.under_asserterror != Some(true)
                && s.via() == "call"
                && s.conf == Conf::Resolved
                && s.conditions == 0;
            runs.entry(&call.id)
                .and_modify(|to| *to = None)
                .or_insert(sure.then_some(s.to));
        }
        let mut out = CommittingCalls::default();
        for (id, to) in runs {
            let Some(to) = to.filter(|_| among(id)) else {
                continue;
            };
            match self.committed_by(to, depth) {
                Committed::Nothing => continue,
                Committed::Own => {}
                Committed::All => {
                    out.all.insert(id);
                }
            }
            let name = self
                .ix
                .rows_of(g, to)
                .first()
                .map_or("", |p| p.name.as_str());
            out.own.insert(id, name);
        }
        out
    }

    /// What is surely committed when the procedure at node `n` returns.
    fn committed_by(&mut self, n: NodeIx, depth: u8) -> Committed {
        if let Some(known) = self.committed.get(&n) {
            return *known;
        }
        // Until it is read: one that calls itself is not known to commit.
        self.committed.insert(n, Committed::Nothing);
        let found = self.read_committed(n, depth);
        self.committed.insert(n, found);
        found
    }

    fn read_committed(&mut self, n: NodeIx, depth: u8) -> Committed {
        let (g, ix) = (self.cx.g, self.ix);
        let [p] = ix.rows_of(g, n)[..] else {
            return Committed::Nothing;
        };
        let object = ix.objects.get(p.object_id.as_str()).copied();
        let unknown = (self.cx.unknown).is_none_or(|u| {
            u.reach.contains(p.id.as_str()) || u.hidden.is_some_and(|h| h.contains(&p.id))
        });
        use al_syntax::ir::ObjectKind::{Report, ReportExtension, XmlPort};
        let skips = matches!(&g.nodes[n as usize], Key::Routine(id)
            if matches!(id.object.kind, Report | ReportExtension | XmlPort));
        // The model holds the table events of a kept caller only ([`Index::table_events_of`]).
        if depth == 0
            || unknown
            || skips
            || p.varying_line.is_some()
            || p.kind != "procedure"
            || ix.collided.contains(p.id.as_str())
            || !ix.model.calls.keeps(p)
            || has_attr(p, "TryFunction")
            || crate::engine::l5::commit_scope::declared(p, object).is_some()
            || !(self.cx.cone_derived.code_and_arms().code).may_commit_flag(&p.id)
            // Another build may take the other overload.
            || ix.by_id.values().any(|o| {
                o.object_id == p.object_id
                    && o.id != p.id
                    && o.parameters.len() == p.parameters.len()
                    && o.name.eq_fold_identifier(&p.name)
            })
        {
            return Committed::Nothing;
        }
        // A call with no place in the body, or of nothing that is read, may write anywhere.
        let placed = ix.sites_from(n).iter().all(|&s| {
            let s = g.sites()[s as usize];
            let place = s.anchor.and_then(|a| body_site(p, g.unit(a.unit), &a));
            place.is_some()
                && s.boundary != Boundary::Open
                && (s.boundary != Boundary::Sync || ix.row_for(g, s.to, None).is_some())
        });
        if !placed {
            return Committed::Nothing;
        }
        let outer = outer_calls(p);
        let calls = self.committing_calls(n, p, |id| outer.contains(id), depth - 1);
        let facts = self.caller_facts(n, p);
        // A platform call that may write is no write in `facts` (`DataTransfer`, a page's save,
        // `TaskScheduler`).
        let platform = p.call_sites.iter().filter(|s| {
            (s.unmodelled_write_txn || s.rare.as_ref().is_some_and(|x| x.unmodelled_table_write))
                && !is_checked_run(s, None)
        });
        let writes: BTreeSet<&str> = (facts.writes.iter().map(String::as_str))
            .filter(|w| !calls.own.contains_key(w))
            .chain(platform.map(|s| s.id.as_str()))
            .collect();
        if committed_on_return(p, true, &writes, &calls.all) {
            Committed::All
        } else if committed_on_return(p, false, &writes, &calls.all) {
            Committed::Own
        } else {
            Committed::Nothing
        }
    }
}
