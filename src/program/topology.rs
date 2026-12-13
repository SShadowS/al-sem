//! App dependency topology: an app may reference objects in its own dependency
//! closure (itself + transitively declared dependencies), never the whole world.

use crate::program::node::AppRef;
use std::collections::{BTreeSet, HashMap};

/// `Clone` (T3 Task 5, layered graph split): manifest-derived dependency
/// topology is part of [`crate::program::build::DepLayer`] — cloned into
/// each assembled `ProgramGraph` by `assemble_program_graph`.
#[derive(Default, Clone)]
pub struct DependencyGraph {
    direct: HashMap<AppRef, Vec<AppRef>>,
    /// ENG-492: by declaring app, the dependencies the snapshot does not hold as declared.
    missing_dep: HashMap<AppRef, Vec<MissingDependency>>,
}

/// A declared dependency the snapshot does not hold as declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingDependency {
    /// Not loaded: its GUID folded, empty when the manifest gives none.
    Absent(String),
    /// Loaded, but below the declared minimum version: the required one may hold more.
    Outdated(AppRef),
}

impl DependencyGraph {
    pub fn add_dependency(&mut self, from: AppRef, on: AppRef) {
        let deps = self.direct.entry(from).or_default();
        if !deps.contains(&on) {
            deps.push(on);
        }
    }

    /// `from` declares a dependency the snapshot does not hold as declared.
    pub fn add_missing_dependency(&mut self, from: AppRef, dep: MissingDependency) {
        self.missing_dep.entry(from).or_default().push(dep);
    }

    /// Whether every app of `from`'s closure has each declared dependency loaded:
    /// then no unloaded app can add a member `from` sees (a table extension's procedure).
    pub fn closure_complete(&self, from: AppRef) -> bool {
        self.missing_dep.is_empty()
            || self
                .closure(from)
                .iter()
                .all(|a| !self.missing_dep.contains_key(a))
    }

    /// ENG-584: whether a procedure of a table of app `home` that `from` sees may be missing
    /// from the snapshot: a dependency named in `from`'s closure is not held as declared, and
    /// it is `home` itself (too old a version) or may hold an extension of the table. An app
    /// extends a table only when it depends on the table's app, and dependencies have no
    /// cycles, so an app `home`'s own closure depends on never extends it. The dependencies an
    /// outdated app lists prove nothing: the required version may have dropped them (sol r1).
    /// Narrower than [`Self::closure_complete`], which any missing dependency makes false.
    pub fn table_may_have_unseen_members(&self, from: AppRef, home: AppRef) -> bool {
        if self.missing_dep.is_empty() {
            return false;
        }
        let missing: Vec<(AppRef, &MissingDependency)> = self
            .closure(from)
            .into_iter()
            .flat_map(|a| {
                self.missing_dep
                    .get(&a)
                    .into_iter()
                    .flatten()
                    .map(move |m| (a, m))
            })
            .collect();
        if missing.is_empty() {
            return false;
        }
        let outdated: BTreeSet<AppRef> = missing
            .iter()
            .filter_map(|(_, m)| match m {
                MissingDependency::Outdated(d) => Some(*d),
                MissingDependency::Absent(_) => None,
            })
            .collect();
        let below_home = self.closure_up_to(home, &outdated);
        let absent_below_home: BTreeSet<&str> = below_home
            .difference(&outdated)
            .filter_map(|a| self.missing_dep.get(a))
            .flatten()
            .filter_map(|m| match m {
                MissingDependency::Absent(id) => Some(id.as_str()),
                MissingDependency::Outdated(_) => None,
            })
            .collect();
        missing.into_iter().any(|(declarer, m)| match m {
            MissingDependency::Outdated(d) if *d == home => true,
            // `home` depends on the declarer, so also on what it requires, GUID or not.
            _ if below_home.contains(&declarer) => false,
            // Two apps without a GUID are never known to be the same one.
            MissingDependency::Absent(id) => {
                id.is_empty() || !absent_below_home.contains(id.as_str())
            }
            MissingDependency::Outdated(d) => !below_home.contains(d),
        })
    }

    /// `from` + all transitively reachable dependencies. Cycle-safe.
    pub fn closure(&self, from: AppRef) -> BTreeSet<AppRef> {
        self.closure_up_to(from, &BTreeSet::new())
    }

    /// [`Self::closure`], without following the dependencies of an app in `stop` (the app
    /// itself is kept).
    fn closure_up_to(&self, from: AppRef, stop: &BTreeSet<AppRef>) -> BTreeSet<AppRef> {
        crate::program::resolve::reads::probe();
        let mut seen = BTreeSet::new();
        let mut stack = vec![from];
        while let Some(a) = stack.pop() {
            if seen.insert(a)
                && !stop.contains(&a)
                && let Some(deps) = self.direct.get(&a)
            {
                stack.extend(deps.iter().copied());
            }
        }
        seen
    }

    /// `from`'s declared dependencies (implicit Microsoft-tier ones included),
    /// not transitively. ENG-163 (Fable r13): alc lets an app name only these
    /// apps' objects and what they propagate.
    pub fn direct_of(&self, from: AppRef) -> &[AppRef] {
        self.direct.get(&from).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::node::AppRef;

    #[test]
    fn closure_includes_self_and_transitive_deps_cycle_safe() {
        let mut g = DependencyGraph::default();
        let (a, b, c) = (AppRef(0), AppRef(1), AppRef(2));
        g.add_dependency(a, b);
        g.add_dependency(b, c);
        g.add_dependency(c, a); // cycle — must not loop forever
        let cl = g.closure(a);
        assert!(cl.contains(&a) && cl.contains(&b) && cl.contains(&c));
        let only_c = g.closure(c);
        assert!(only_c.contains(&c) && only_c.contains(&a) && only_c.contains(&b));
    }

    /// ENG-584: workspace `W` depends on `Base`, `Base` on `Sys`, `Sys` on `X`. Only a missing
    /// dependency that may depend on the table's app leaves the table's procedures open.
    ///
    /// Red proofs (2026-12-13, each break then restored): following an outdated app's
    /// dependencies, trusting its missing list, not reading the declaring app, and taking two
    /// apps without a GUID for one each fail the row that names it.
    #[test]
    fn only_a_missing_app_that_may_extend_the_table_leaves_it_open() {
        let (w, base, sys, x) = (AppRef(0), AppRef(1), AppRef(2), AppRef(3));
        let absent = |id: &str| MissingDependency::Absent(id.to_string());
        let graph = |missing: &[(AppRef, MissingDependency)]| {
            let mut g = DependencyGraph::default();
            g.add_dependency(w, base);
            g.add_dependency(base, sys);
            g.add_dependency(sys, x);
            for (from, dep) in missing {
                g.add_missing_dependency(*from, dep.clone());
            }
            g
        };
        let open = |missing: &[(AppRef, MissingDependency)], home: AppRef| {
            graph(missing).table_may_have_unseen_members(w, home)
        };
        assert!(!open(&[], base), "everything loaded");
        let m = [(w, absent("m"))];
        assert!(open(&m, base), "W's missing app may extend a Base table");
        assert!(
            !open(&m, w),
            "W depends on it, so it cannot extend W's table"
        );
        let m = [(base, absent("m"))];
        assert!(!open(&m, base), "Base depends on it");
        assert!(open(&m, sys), "it may extend a Sys table");
        let m = [(w, absent("m")), (base, absent("m"))];
        assert!(!open(&m, base), "W names it too, but Base depends on it");
        let m = [(w, MissingDependency::Outdated(base))];
        assert!(open(&m, base), "the required Base may declare more");
        assert!(open(&m, sys), "the required Base may extend a Sys table");
        let m = [(base, MissingDependency::Outdated(sys))];
        assert!(!open(&m, base), "Sys cannot extend a Base table");
        let m = [(w, absent("")), (base, absent(""))];
        assert!(open(&m, base), "no GUID: not known to be the same app");
        assert!(!open(&m, w), "W names both itself, GUID or not");
        // sol r1: the loaded Sys is older than W requires. Its own dependency on M proves
        // nothing about the required Sys, so M may depend on Base and extend its table.
        let m = [
            (w, MissingDependency::Outdated(sys)),
            (w, absent("m")),
            (sys, absent("m")),
        ];
        assert!(open(&m, base), "the required Sys may have dropped M");
        let m = [
            (w, MissingDependency::Outdated(sys)),
            (w, absent("m")),
            (x, absent("m")),
        ];
        assert!(open(&m, base), "the required Sys may have dropped X");
        let m = [(w, absent("m")), (sys, absent("m"))];
        assert!(!open(&m, base), "Sys as required: Base depends on M");
        let m = [(w, MissingDependency::Outdated(sys)), (sys, absent("m"))];
        assert!(!open(&m, base), "only Sys, which Base needs, brings M in");
    }
}
