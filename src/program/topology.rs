//! App dependency topology: an app may reference objects in its own dependency
//! closure (itself + transitively declared dependencies), never the whole world.

use crate::program::node::AppRef;
use std::collections::{BTreeSet, HashMap, HashSet};

/// `Clone` (T3 Task 5, layered graph split): manifest-derived dependency
/// topology is part of [`crate::program::build::DepLayer`] — cloned into
/// each assembled `ProgramGraph` by `assemble_program_graph`.
#[derive(Default, Clone)]
pub struct DependencyGraph {
    direct: HashMap<AppRef, Vec<AppRef>>,
    /// ENG-492: the apps that declare a dependency the snapshot does not hold as declared, and
    /// (ENG-584) the apps loaded below a version an app the workspace needs declares.
    missing_dep: HashSet<AppRef>,
    /// ENG-595 (reviews r2, sol 6): the apps loaded below a version an app the workspace needs
    /// declares (ENG-584's rule): the version that runs may declare more than this one.
    too_old: HashSet<AppRef>,
}

impl DependencyGraph {
    /// `app` is itself loaded below a version required (and so not loaded as declared).
    pub fn add_too_old(&mut self, app: AppRef) {
        self.too_old.insert(app);
        self.missing_dep.insert(app);
    }

    /// Whether `app` itself is loaded below a version an app the workspace needs declares.
    pub fn app_too_old(&self, app: AppRef) -> bool {
        self.too_old.contains(&app)
    }

    pub fn add_dependency(&mut self, from: AppRef, on: AppRef) {
        let deps = self.direct.entry(from).or_default();
        if !deps.contains(&on) {
            deps.push(on);
        }
    }

    /// `from` is not loaded as declared: a dependency of it is missing or too old, or it is
    /// itself the app that is too old.
    pub fn add_missing_dependency(&mut self, from: AppRef) {
        self.missing_dep.insert(from);
    }

    /// Whether every app of `from`'s closure has each declared dependency loaded:
    /// then no unloaded app can add a member `from` sees (a table extension's procedure).
    pub fn closure_complete(&self, from: AppRef) -> bool {
        // Asked per bare call of a common name (ENG-584): no walk when nothing is missing.
        self.missing_dep.is_empty()
            || self
                .closure(from)
                .iter()
                .all(|a| !self.missing_dep.contains(a))
    }

    /// Whether an app that isn't loaded may extend an object of `of` (ENG-1283). It can't where `of` needs
    /// it, directly or through others, since apps can't need each other in a circle. Which app is missing
    /// isn't kept, only who declares it: `of` surely needs it when it needs that one.
    pub fn unloaded_app_may_extend(&self, of: AppRef) -> bool {
        !self.missing_dep.is_empty() && {
            let needed = self.closure(of);
            !self.missing_dep.iter().all(|a| needed.contains(a))
        }
    }

    /// `from` + all transitively reachable dependencies. Cycle-safe.
    pub fn closure(&self, from: AppRef) -> BTreeSet<AppRef> {
        crate::program::resolve::reads::probe();
        let mut seen = BTreeSet::new();
        let mut stack = vec![from];
        while let Some(a) = stack.pop() {
            if seen.insert(a)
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

    /// Which apps an unloaded one may extend, by who declares it.
    #[test]
    fn an_unloaded_app_may_extend_only_what_does_not_need_it() {
        let mut g = DependencyGraph::default();
        let (ours, base, other) = (AppRef(0), AppRef(1), AppRef(2));
        g.add_dependency(ours, base);
        assert!(!g.unloaded_app_may_extend(base), "nothing is missing");
        g.add_missing_dependency(ours);
        assert!(!g.unloaded_app_may_extend(ours));
        assert!(g.unloaded_app_may_extend(base));
        g.add_missing_dependency(other);
        assert!(g.unloaded_app_may_extend(ours), "only `other` needs that");
    }
}
