//! Where a routine's sites run relative to a statement, read from its statement tree alone, and a
//! routine's coverage gaps by site. Shared by the transaction spans (ENG-827, ENG-830) and the
//! loop detectors' confidence (ENG-842).

use std::collections::{BTreeSet, HashMap};

use crate::program::body::features::PCFNNode;

fn kids(v: &Option<Vec<PCFNNode>>) -> &[PCFNNode] {
    v.as_deref().unwrap_or(&[])
}

fn own_ids(n: &PCFNNode) -> impl Iterator<Item = &String> {
    [&n.operation_id, &n.callsite_id].into_iter().flatten()
}

fn lists(n: &PCFNNode) -> [&[PCFNNode]; 3] {
    [
        kids(&n.condition_leaves),
        kids(&n.children),
        kids(&n.else_children),
    ]
}

fn holds(n: &PCFNNode, is: &dyn Fn(&PCFNNode) -> bool) -> bool {
    is(n) || lists(n).iter().flat_map(|l| l.iter()).any(|c| holds(c, is))
}

fn collect_all(n: &PCFNNode, out: &mut BTreeSet<String>) {
    out.extend(own_ids(n).cloned());
    for c in lists(n).iter().flat_map(|l| l.iter()) {
        collect_all(c, out);
    }
}

/// Down the path to the node `is` names, gathering the subtrees of the statements that follow
/// it in each `block`. `false` when no node is the target.
fn after(n: &PCFNNode, is: &dyn Fn(&PCFNNode) -> bool, out: &mut BTreeSet<String>) -> bool {
    if is(n) {
        return true;
    }
    for list in lists(n) {
        if let Some(i) = list.iter().position(|c| holds(c, is)) {
            after(&list[i], is, out);
            if n.kind == "block" {
                for later in &list[i + 1..] {
                    collect_all(later, out);
                }
            }
            return true;
        }
    }
    false
}

/// The sites of `tree` that run after each of `targets` has run: for a target, the subtrees of
/// the statements that follow one holding it in a `block`, at every block on the path from the
/// root to it. A `case` branch or an `if` arm is no sequence: only a block's later statements
/// count. A target in a loop runs again after them; the caller reads this set only for a span
/// proven to fire once. The intersection over `targets`; `None` when a target is not in the
/// tree or there is none.
pub(crate) fn sites_after_all(tree: &PCFNNode, targets: &[&str]) -> Option<BTreeSet<String>> {
    let mut all: Option<BTreeSet<String>> = None;
    for t in targets {
        // ENG-479: an operation on a call's result runs at its call site (as `sites_before`).
        let t = crate::engine::l5::pending_writes::statement_site(t);
        let mut out = BTreeSet::new();
        if !after(tree, &|n| own_ids(n).any(|id| id == t), &mut out) {
            return None;
        }
        all = Some(match all {
            None => out,
            Some(a) => a.intersection(&out).cloned().collect(),
        });
    }
    all
}

/// ENG-842: the sites of the loop node of `tree` whose source range is `range` (its condition,
/// its body, every level below; not its own header for a `for`/`foreach`, which runs once:
/// ENG-1078), and every site of `tree`. `None` when not exactly one loop node has that range.
pub(crate) fn sites_in_loop(
    tree: &PCFNNode,
    range: (u32, u32, u32, u32),
) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    fn find<'n>(n: &'n PCFNNode, range: (u32, u32, u32, u32), hits: &mut Vec<&'n PCFNNode>) {
        if matches!(n.kind.as_str(), "for" | "foreach" | "while" | "repeat")
            && n.source_range == Some(range)
        {
            hits.push(n);
        }
        for c in lists(n).iter().flat_map(|l| l.iter()) {
            find(c, range, hits);
        }
    }
    let mut hits = Vec::new();
    find(tree, range, &mut hits);
    let [lp] = hits.as_slice() else {
        return None;
    };
    let (mut inside, mut all) = (BTreeSet::new(), BTreeSet::new());
    if matches!(lp.kind.as_str(), "for" | "foreach") {
        for c in kids(&lp.children) {
            collect_all(c, &mut inside);
        }
    } else {
        collect_all(lp, &mut inside);
    }
    collect_all(tree, &mut all);
    Some((inside, all))
}

/// ENG-827: each routine's coverage gaps by site (`None`: a gap with no site), with the
/// coverage fold's dead-site rule: the gaps `direct_status` folds, kept per site.
pub(crate) type SiteGaps<'a> = HashMap<&'a str, Vec<Option<&'a str>>>;

/// [`SiteGaps`] over `edges`.
pub(crate) fn site_gaps_of<'e>(
    edges: impl IntoIterator<Item = &'e crate::engine::l4::combined_graph::UncertaintyEdge>,
    dead: &crate::engine::l4::capability_cone::DeadSites<'_>,
) -> SiteGaps<'e> {
    let mut out: SiteGaps<'e> = HashMap::new();
    for ue in edges {
        let site = crate::engine::l4::capability_cone::site_of(
            &ue.uncertainty.callsite_id,
            &ue.uncertainty.operation_id,
        );
        if !dead.contains(&ue.from, site) {
            out.entry(ue.from.as_str()).or_default().push(site);
        }
    }
    out
}
