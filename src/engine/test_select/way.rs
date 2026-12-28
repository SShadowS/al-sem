//! **One way** from a test, or a caller, to a changed routine (ENG-1222): how sure it is, its tier, its
//! kind and its length, in one value. Every answer that names a test takes them from here, so none can
//! show the length and forget that a step is only possible: the fields are private, [`Way::put`] writes
//! them together, and the choices between ways are [`Way::shown`], [`Way::counted`] and [`Way::order`].

use serde_json::{Value, json};

use super::render::TierPick;
use super::select::{Class, tier_name, tier_of};
use crate::program::impact_graph::reverse::Tier;

/// The keys a way has in a JSON object. There is always one for a possible way.
pub(crate) struct Keys {
    pub tier: &'static str,
    pub hops: &'static str,
    pub possible: &'static str,
    /// The keys of `code` or `UI navigation`, and of a page that may be read-only.
    pub relation: Option<(&'static str, &'static str)>,
}

/// A test's way to one changed routine, and an answer's `nearest`.
pub(crate) const REACH: Keys = Keys {
    tier: "tier",
    hops: "hops",
    possible: "possible",
    relation: Some(("relation", "candidate")),
};

/// The way of a changed routine's nearest test, and of a probe's.
pub(crate) const NEAREST: Keys = Keys {
    tier: "nearestTier",
    hops: "nearestHops",
    possible: "nearestPossible",
    relation: Some(("nearestRelation", "nearestCandidate")),
};

/// The way of the nearest test of a caller.
pub(crate) const CALLER: Keys = Keys {
    tier: "nearestTestTier",
    hops: "nearestTestHops",
    possible: "nearestTestPossible",
    relation: None,
};

/// The way of a row's `path`: which entries are possible stands under its key, and the path's names say
/// whether it opens a page.
pub(crate) const PATH: Keys = Keys {
    tier: "tier",
    hops: "hops",
    possible: "pathPossible",
    relation: None,
};

/// The way of a row's `codePath`.
pub(crate) const CODE_PATH: Keys = Keys {
    tier: "codePathTier",
    hops: "codePathHops",
    possible: "codePathPossible",
    relation: None,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Way {
    /// Whether a step of it is a call that isn't decided, into a procedure that it may run. A way over
    /// a hub never says so: its tier says more.
    possible: bool,
    tier: Tier,
    class: Class,
    hops: u32,
}

impl Way {
    pub(crate) fn new(possible: bool, tier: Tier, class: Class, hops: u32) -> Way {
        Way {
            possible: possible && tier != Tier::OnlyOpen,
            tier,
            class,
            hops,
        }
    }

    pub(crate) fn is_possible(self) -> bool {
        self.possible
    }

    pub(crate) fn is_known(self) -> bool {
        self.certainty() == 0
    }

    /// Whether an answer that asks for `pick` takes it.
    pub(crate) fn within(self, pick: TierPick) -> bool {
        pick.takes(self.tier)
    }

    pub(crate) fn tier(self) -> Tier {
        self.tier
    }

    /// The word of its tier in an answer (§8.1).
    pub(crate) fn tier_word(self) -> &'static str {
        crate::engine::vocab::tier_key(tier_name(self.tier))
    }

    pub(crate) fn class(self) -> Class {
        self.class
    }

    pub(crate) fn hops(self) -> usize {
        self.hops as usize
    }

    /// The same way, of a class that its path says.
    pub(crate) fn of_class(self, class: Class) -> Way {
        Way { class, ..self }
    }

    /// What stands before the name of a test, or a procedure, that this way leads to or from.
    pub(crate) fn mark(self) -> &'static str {
        if self.possible {
            super::render::POSSIBLE
        } else {
            ""
        }
    }

    /// Known, possible, over a hub.
    fn certainty(self) -> u8 {
        match (self.tier, self.possible) {
            (Tier::OnlyOpen, _) => 2,
            (_, possible) => u8::from(possible),
        }
    }

    fn is_page(self) -> bool {
        self.class != Class::Code
    }

    /// Between two tests, best first: one whose way is only possible comes last; then calls before a page,
    /// the tier, the length. A way over a hub stays among the known ones, where it was before ENG-1222.
    pub(crate) fn order(self) -> (bool, bool, Tier, u32) {
        (self.possible, self.is_page(), self.tier, self.hops)
    }

    /// The same for the nearest test of one changed routine: an established page before one that may be
    /// read-only.
    pub(crate) fn order_nearest(self) -> (bool, Class, Tier, u32) {
        (self.possible, self.class, self.tier, self.hops)
    }

    /// The same for the nearest test of a caller, whatever kind of way it is.
    pub(crate) fn order_probe(self) -> (bool, Tier, u32) {
        (self.possible, self.tier, self.hops)
    }

    /// Of one test's ways, the one it is shown by: within `pick`, the surest, then by tier and length.
    pub(crate) fn shown(ways: impl IntoIterator<Item = Way>, pick: TierPick) -> Option<Way> {
        ways.into_iter()
            .min_by_key(|w| (!pick.takes(w.tier), w.certainty(), w.tier, w.hops))
    }

    /// Of one test's ways to one changed routine, the one it counts by, calls or a page: within `pick`,
    /// the surest, then calls before a page, and an established page before one that may be read-only.
    pub(crate) fn counted(ways: impl IntoIterator<Item = Way>, pick: TierPick) -> Option<Way> {
        ways.into_iter().min_by_key(|w| {
            let outside = !pick.takes(w.tier);
            (outside, w.certainty(), w.class, w.tier, w.hops)
        })
    }

    /// What an answer says of the way that [`Way::counted`] takes. If that one opens a page that may be
    /// read-only and the test also opens an established page, in whatever tier, it tells that one, as
    /// before ENG-1222: such a test doesn't depend on the page that may be read-only.
    pub(crate) fn told(ways: &[Way], pick: TierPick) -> Option<Way> {
        let way = Way::counted(ways.iter().copied(), pick)?;
        let established = (ways.iter().copied())
            .filter(|w| way.class == Class::Candidate && !way.possible && !w.possible)
            .find(|w| w.class == Class::Navigation);
        Some(established.unwrap_or(way))
    }

    /// Of the ways a test counts by for each changed routine, the one it counts by as a whole. Known
    /// calls count here outside `pick` too, as before ENG-1222.
    pub(crate) fn counted_of_all(
        ways: impl IntoIterator<Item = Way>,
        pick: TierPick,
    ) -> Option<Way> {
        ways.into_iter().min_by_key(|w| {
            let known_calls = w.is_known() && !w.is_page();
            let outside = !known_calls && !pick.takes(w.tier);
            (outside, w.certainty(), w.is_page())
        })
    }

    /// Whether the way is at least as sure as `other`.
    pub(crate) fn as_sure_as(self, other: Way) -> bool {
        self.certainty() <= other.certainty()
    }

    /// Writes the way into `v`.
    pub(crate) fn put(self, v: &mut Value, keys: &Keys) {
        v[keys.tier] = json!(tier_name(self.tier));
        v[keys.hops] = json!(self.hops);
        if let Some((relation, candidate)) = keys.relation {
            v[relation] = json!(self.class.relation());
            if let Some(c) = self.class.candidate() {
                v[candidate] = json!(c);
            }
        }
        if self.possible {
            v[keys.possible] = json!(true);
        }
    }

    /// Takes the way out of `v`, so that no reader finds a part of it there.
    pub(crate) fn take(v: &mut Value, keys: &Keys) -> Option<Way> {
        let m = v.as_object_mut()?;
        let hops = m.remove(keys.hops)?.as_u64()?;
        let tier = m.remove(keys.tier);
        let possible = m.remove(keys.possible).is_some_and(|p| !p.is_null());
        let class = keys.relation.map_or(Class::Code, |(relation, candidate)| {
            let candidate = m.remove(candidate).is_some_and(|c| !c.is_null());
            match m.remove(relation).as_ref().and_then(Value::as_str) {
                None | Some(crate::engine::vocab::RELATION_CODE) => Class::Code,
                Some(_) if candidate => Class::Candidate,
                Some(_) => Class::Navigation,
            }
        });
        let tier = tier_of(tier.as_ref().and_then(Value::as_str).unwrap_or(""));
        Some(Way::new(possible, tier, class, u32::try_from(hops).ok()?))
    }
}
