//! ENG-762: the places of a root's effects that only a configured dispatch reaches.
//!
//! The conditional class ([`crate::engine::l5::digest::ConditionalEffect`]) is per EFFECT: a
//! table's write is conditional only when no code route writes that table. A place of the same
//! write that only an arm reaches was then named nowhere. These rows are per PLACE: every
//! direct fact a live state of the uncut walk holds and no live state of the code walk does
//! ([`LiteralReach::places_beyond`]). Presentation only: no answer, finding or fingerprint
//! reads them.
//!
//! - A place in workspace code is named; one in a dependency is counted (there may be
//!   thousands), and every reader says that it is not listed.
//! - A place is stated only when it is decided that no live code route reaches it. One the
//!   code walk rules out only under the loaded-subscribers assumption, whose record may be
//!   temporary, or that code runs on temporary records only, is counted as not decided.
//! - An error a trap holds on every route is no place, nor a commit a `[CommitBehavior]`
//!   ignores there; a commit it turns into an error is an error.
//! - A read is no place: the conditional class names the tables only an arm reads.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::{Value, json};

use crate::engine::l4::capability_cone::RUN_COMMIT;
use crate::engine::l5::digest::{HopAnchor, edge_from, edge_to};
use crate::engine::l5::literal_reach::{CodeReach, LiteralReach, LiveTree, OpenTree, TrapVerdict};
use crate::engine::l5::snapshot::CapabilitySnapshot;
use crate::engine::l5::terminal_facts::{TerminalRecord, TerminalTemp};
use crate::engine::line_base::shown;
use crate::program::model::role::Role;
use crate::program::model::workspace::Model;

/// One effect's places ([module doc](self)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArmEffect {
    pub effect_type: &'static str,
    pub resource_id: Option<String>,
    pub resource_display: Option<String>,
    /// The places in workspace code, `(file, 0-based line)`, sorted.
    pub workspace: Vec<(String, u32)>,
    /// How many are in dependency code.
    pub other_apps: usize,
    /// How many are not decided.
    pub undecided: usize,
}

/// A root's places ([module doc](self)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArmPlaces {
    /// By effect type, then resource.
    pub effects: Vec<ArmEffect>,
    /// Distinct sites in workspace code, in other apps, not decided (one `Error` is one site
    /// of two effects).
    pub workspace_sites: usize,
    pub other_app_sites: usize,
    pub undecided_sites: usize,
    /// A search stopped at its limit: nothing above is known.
    pub cut_short: bool,
    /// Every workspace operation some arm route may run and no code route runs under the
    /// literal arguments, whatever its effect: no reader may say "no route runs" of one. `false`:
    /// only the loaded-subscribers assumption rules out that code runs it, or that an arm does.
    pub run_by_arm: BTreeMap<String, bool>,
    /// The search for the operations an arm runs only without that assumption hit its limit: of
    /// one not in [`Self::run_by_arm`], whether a route runs it is not known.
    pub open_cut_short: bool,
    /// Every effect the walk over every edge runs, but on records known to be temporary: what
    /// [`unlisted`] holds the lists against. The walk's own answer, not the fold's.
    #[cfg(test)]
    pub run: BTreeSet<(&'static str, String)>,
}

/// An effect's identity for [`unlisted`]: its table, event or checked run; else its type alone.
#[cfg(test)]
fn effect_key<'t>(ty: &'t str, resource: Option<&str>) -> (&'t str, String) {
    let named = ty.starts_with("DB_") || ty == "EVENT_PUBLISH" || resource == Some(RUN_COMMIT);
    let id = resource.filter(|_| named && ty != "ERROR_IMPLICIT");
    (ty, id.unwrap_or("").to_string())
}

/// The effects [`ArmPlaces::run`] has that `entry` names nowhere: neither a code row that still
/// answers nor a conditional row. An error row a trap holds names its error, unless an arm lets
/// it out.
#[cfg(test)]
pub(crate) fn unlisted(
    entry: &crate::engine::l5::digest::DigestEntryResult,
) -> Vec<(&'static str, String)> {
    let mut listed: HashSet<(&str, String)> = HashSet::new();
    for c in &entry.conditional {
        listed.insert(effect_key(c.effect_type, c.resource_id.as_deref()));
    }
    for e in entry.effects.iter().filter(|e| !e.literal_unreachable) {
        if e.flow_notes.as_ref().is_some_and(|n| n.escapes_by_arm) {
            continue;
        }
        let own = e.detail.iter().find(|(k, _)| k == "resourceId");
        // A type with no named resource (`effect_key`) is one effect, grouped or not.
        if e.boundary_group
            && (e.effect_type.starts_with("DB_") || e.effect_type == "EVENT_PUBLISH")
        {
            for (id, _) in &e.group_resources {
                if !e.dead_group_resources.contains(id) {
                    listed.insert(effect_key(&e.effect_type, Some(id)));
                }
            }
        } else {
            listed.insert(effect_key(&e.effect_type, own.map(|(_, v)| v.as_str())));
        }
    }
    let run = entry.arm_places.run.iter();
    run.filter(|k| !listed.contains(*k)).cloned().collect()
}

impl ArmPlaces {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.effects.is_empty() && !self.cut_short
    }

    /// The places of the effects `keep` takes (their counts summed).
    #[must_use]
    pub fn only(&self, keep: impl Fn(&ArmEffect) -> bool) -> ArmPlaces {
        let effects: Vec<ArmEffect> = self.effects.iter().filter(|e| keep(e)).cloned().collect();
        ArmPlaces {
            workspace_sites: effects.iter().map(|e| e.workspace.len()).sum(),
            other_app_sites: effects.iter().map(|e| e.other_apps).sum(),
            undecided_sites: effects.iter().map(|e| e.undecided).sum(),
            effects,
            cut_short: self.cut_short,
            run_by_arm: BTreeMap::new(),
            open_cut_short: self.open_cut_short,
            #[cfg(test)]
            run: BTreeSet::new(),
        }
    }

    /// The document's `conditionalPlaces`: the totals and the workspace places; `detail`:
    /// also each effect's count in other apps and not decided.
    #[must_use]
    pub fn json(&self, detail: bool) -> Value {
        if self.cut_short {
            return json!({"known": false, "reason": "search-limit"});
        }
        let effects: Vec<Value> = self
            .effects
            .iter()
            .filter(|e| detail || !e.workspace.is_empty())
            .map(|e| {
                let mut v = json!({"type": e.effect_type});
                if let Some(id) = &e.resource_id {
                    v["resourceId"] = id.as_str().into();
                }
                if let Some(d) = &e.resource_display {
                    v["resourceDisplay"] = d.as_str().into();
                }
                if !e.workspace.is_empty() {
                    v["places"] = e
                        .workspace
                        .iter()
                        .map(|(f, l)| json!({"file": f, "line": shown(*l)}))
                        .collect();
                }
                if e.other_apps > 0 {
                    v["placesInOtherAppsNotListed"] = e.other_apps.into();
                }
                if e.undecided > 0 {
                    v["placesNotDecided"] = e.undecided.into();
                }
                v
            })
            .collect();
        json!({
            "workspacePlaces": self.workspace_sites,
            "placesInOtherAppsNotListed": self.other_app_sites,
            "placesNotDecided": self.undecided_sites,
            "effects": effects,
        })
    }
}

/// `n in other apps`, then `not_listed` (said once per card), and `n more possible (not
/// decided)`: code may run those too, or only on temporary records. Each when there is one: a
/// reader tells "none" from "not listed" by them.
#[must_use]
pub fn unlisted_words(other_apps: usize, not_listed: &str, undecided: usize) -> Vec<String> {
    use crate::engine::l5::routine_rollup::thousands;
    let mut out = Vec::new();
    if other_apps > 0 {
        out.push(format!(
            "{} in other apps{not_listed}",
            thousands(other_apps)
        ));
    }
    if undecided > 0 {
        out.push(format!(
            "{} more possible (not decided)",
            thousands(undecided)
        ));
    }
    out
}

/// What [`arm_places`] reads of the literal pass.
pub(crate) struct Walks<'p, 't> {
    pub tree: &'t CapabilitySnapshot,
    pub model: &'t Model,
    pub uncut: &'p LiteralReach<'t>,
    pub uncut_tree: Option<&'p LiveTree<'t>>,
    pub code: &'p LiteralReach<'t>,
    pub code_tree: Option<&'p LiveTree<'t>>,
    /// The root's searches that do not assume the loaded subscribers are all: over every edge, and
    /// over code's.
    pub open: &'p [OpenTree<'p, 't>; 2],
    /// The behaviors a commit runs under (`commit_scope`), on every edge and on code.
    pub uncut_commits: Option<&'p crate::engine::l5::commit_scope::CbGraph<'t>>,
    pub code_commits: Option<&'p crate::engine::l5::commit_scope::CbGraph<'t>>,
}

/// The routines some arm of a dispatcher the root reaches runs, with guards ignored: more than
/// run, never fewer.
fn arms_reach<'t>(w: &Walks<'_, 't>) -> HashSet<&'t str> {
    let reached = |id: &str| w.uncut_tree.is_some_and(|t| w.uncut.reaches(t, id));
    let mut queue: Vec<&'t str> = (w.tree.configured.edges.iter())
        .map(|&i| &w.tree.typed_edges[i])
        .filter(|e| reached(edge_from(e)))
        .filter_map(edge_to)
        .collect();
    let mut seen: HashSet<&'t str> = queue.iter().copied().collect();
    while let Some(id) = queue.pop() {
        for (to, ..) in w.uncut.out_edges(id) {
            if seen.insert(to) {
                queue.push(to);
            }
        }
    }
    seen
}

/// `root`'s places. `errors` rules the error candidates `(effect type, resource, site)` over
/// every edge, one verdict each; `held`: whether the arms hold the write, read or event of a
/// record at all (the fold's own answer: a write they do only to temporary records is none);
/// `anchor`: a record's display and position.
pub(crate) fn arm_places<'t>(
    root: &str,
    w: &Walks<'_, 't>,
    errors: impl FnOnce(&[(&'static str, Option<&'t str>, &'t str)]) -> Vec<Option<TrapVerdict>>,
    held: impl Fn(&TerminalRecord<'t>) -> bool,
    anchor: impl Fn(&TerminalRecord<'t>) -> (Option<String>, Option<HopAnchor>),
) -> ArmPlaces {
    use crate::engine::l5::commit_scope::{CbGraph, E, N};
    let mut out = ArmPlaces::default();
    let [open, code_open] = w.open;
    let found = match (w.uncut_tree, w.code_tree) {
        (Some(u), Some(c)) => w.uncut.places_beyond(u, w.code, c, code_open),
        _ => None,
    };
    let Some(found) = found else {
        out.cut_short = true;
        return out;
    };
    let states = |g: Option<&CbGraph<'t>>, owner: &str| -> u8 {
        g.filter(|g| !g.root_unaffected(root))
            .and_then(|g| g.states_at(root, owner))
            .unwrap_or(N)
    };
    let in_workspace = |owner: &str| {
        w.uncut
            .routine(owner)
            .is_some_and(|r| w.model.routine_role(r) == Role::Primary)
    };
    // An operation no loaded subscriber lets an arm run, but another could. One code may run so
    // too is code's: its own answer names the assumption.
    match open.sites(w.uncut_tree) {
        Some(sites) => {
            let code = (!sites.is_empty()).then(|| code_open.sites(None));
            let code = code.flatten().unwrap_or_default();
            for (owner, site) in sites.difference(&code) {
                if !site.is_empty() && in_workspace(owner) {
                    out.run_by_arm.insert((*site).to_string(), false);
                }
            }
        }
        None => out.open_cut_short = true,
    }
    // Every class code's own producer solve gives a write through a parameter at `root`.
    let code_on_temporary = |r: &TerminalRecord<'t>| {
        use crate::engine::l4::effect_lattice::TempStateKind;
        let pd = &w.tree.pd_solution;
        let states = pd.by_routine.get(root).into_iter().flatten();
        let mut classes = states
            .map(|&i| &pd.states[i])
            .filter(|s| s.producer_fact == r.fact)
            .peekable();
        classes.peek().is_some() && classes.all(|s| s.temp_state == TempStateKind::Known(true))
    };
    let mut in_arms: Option<HashSet<&'t str>> = None;
    let mut entering = None;
    // (type, record, decided); an error waits for its trap verdict.
    let mut places: Vec<(&'static str, TerminalRecord<'t>, bool)> = Vec::new();
    let mut raised: Vec<(&'static str, TerminalRecord<'t>, bool)> = Vec::new();
    for (r, code) in found {
        let site = r.terminal.id();
        if code != CodeReach::Live && !site.is_empty() && in_workspace(r.owner) {
            let decided = out.run_by_arm.entry(site.to_string()).or_insert(true);
            *decided &= code == CodeReach::No;
        }
        #[cfg(test)]
        {
            let ignored = r.effect_type == "COMMIT"
                && r.resource != Some(RUN_COMMIT)
                && states(w.uncut_commits, r.owner) & N == 0;
            if r.temp != TerminalTemp::Known(true) && !ignored {
                out.run.insert(effect_key(r.effect_type, r.resource));
            }
        }
        let decided = code != CodeReach::Assumed;
        if r.effect_type == "COMMIT" && r.resource != Some(RUN_COMMIT) {
            // The code may reach the commit and never run it as one.
            let by_code = if code == CodeReach::Live {
                states(w.code_commits, r.owner)
            } else {
                0
            };
            let only = states(w.uncut_commits, r.owner) & !by_code;
            if only & N != 0 {
                places.push(("COMMIT", r.clone(), decided));
            }
            if only & E != 0 {
                raised.push(("ERROR_IMPLICIT", r, decided));
            }
            continue;
        }
        if r.temp == TerminalTemp::Known(true) || !held(&r) {
            continue;
        }
        let by_param = matches!(r.temp, TerminalTemp::ParameterDependent(_));
        // Of a place code runs, only one it runs on temporary records alone may be the arms'.
        if code == CodeReach::Live
            && !(by_param
                && code_on_temporary(&r)
                && in_arms
                    .get_or_insert_with(|| arms_reach(w))
                    .contains(r.owner))
        {
            continue;
        }
        // ENG-1026: one every route hands a temporary record writes nothing.
        if let (TerminalTemp::ParameterDependent(i), Some(tree)) = (&r.temp, w.uncut_tree) {
            let entering = entering.get_or_insert_with(|| w.uncut.entering(tree));
            if w.uncut.only_temporary(entering, root, r.owner, *i) {
                continue;
            }
        }
        let decided = decided && !by_param;
        if crate::engine::l5::digest_cli::is_error_row_type(r.effect_type) {
            raised.push((r.effect_type, r, decided));
        } else {
            places.push((r.effect_type, r, decided));
        }
    }
    let asked: Vec<_> = raised
        .iter()
        .map(|(ty, r, _)| (*ty, r.resource, r.terminal.id()))
        .collect();
    let verdicts = if asked.is_empty() {
        Vec::new()
    } else {
        errors(&asked)
    };
    places.extend(
        raised
            .into_iter()
            .zip(verdicts)
            .filter(|(_, v)| !matches!(v, Some(TrapVerdict::Caught(_))))
            .map(|(p, _)| p),
    );

    let mut effects: BTreeMap<(&'static str, Option<&'t str>), ArmEffect> = BTreeMap::new();
    let mut seen: HashSet<(&'static str, Option<&'t str>, &'t str)> = HashSet::new();
    let (mut workspace, mut other, mut undecided) =
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for (ty, r, decided) in &places {
        // A fact with no site of its own is one place of its routine.
        let site = match r.terminal.id() {
            "" => r.owner,
            s => s,
        };
        if !seen.insert((ty, r.resource, site)) {
            continue;
        }
        let (display, at) = anchor(r);
        let e = effects
            .entry((ty, r.resource))
            .or_insert_with(|| ArmEffect {
                effect_type: ty,
                resource_id: r.resource.map(str::to_string),
                resource_display: display,
                ..ArmEffect::default()
            });
        if !decided {
            e.undecided += 1;
            undecided.insert(site);
        } else if in_workspace(r.owner) {
            // One with no position kept is named by its routine.
            let (file, line) = at.map_or_else(
                || (r.owner.to_string(), 0),
                |a| (a.file, a.line.unwrap_or(0)),
            );
            e.workspace.push((file, line));
            workspace.insert(site);
        } else {
            e.other_apps += 1;
            other.insert(site);
        }
    }
    out.effects = effects.into_values().collect();
    for e in &mut out.effects {
        e.workspace.sort();
    }
    out.workspace_sites = workspace.len();
    out.other_app_sites = other.len();
    out.undecided_sites = undecided.len();
    out
}
