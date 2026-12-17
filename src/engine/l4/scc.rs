//! L4 Tarjan SCC (R3a-1 Task 2) — faithful port of al-sem's `tarjanScc`
//! (`src/engine/scc.ts`).
//!
//! ITERATIVE Tarjan (explicit work stack, NO recursion — AL call graphs can be
//! deep). Tarjan emits SCCs in REVERSE-TOPOLOGICAL order naturally (callees before
//! callers), which is exactly the bottom-up order the summary engine (R3a-2) wants.
//! Node iteration follows `nodes` (sorted) and edge iteration follows the pre-sorted
//! per-`from` edge lists, so the result is deterministic.
//!
//! `recursive` flag = SCC size > 1 OR the single member has a self-edge.
//!
//! Operates on INTERNAL routine ids (matching al-sem, which runs over the combined
//! graph's internal `RoutineId`s). The R3a-1 projection maps members to StableRoutineId
//! and re-sorts by the stable id; the internal-id member sort here is the same
//! determinism al-sem's `scc.ts:96` `[...members].sort()` provides.
//!
//! ENG-685: the search runs on dense integers. Every node it can reach is numbered once
//! (`nodes` in order, then edge targets), its edges read once into a flat adjacency
//! array, and the ids map back to names at the end. The visit order (roots in `nodes`
//! order, children in edge-list order) is the string version's, so the SCC order, the
//! members and `recursive` are identical (the property test keeps the string version as
//! its reference).

use std::collections::HashMap;

/// The minimal graph shape `tarjan_scc` needs: sorted nodes + an adjacency map of
/// outgoing `to` targets per node. (Mirrors al-sem's `SccInputGraph`:
/// `{ nodes, edgesByFrom: Map<from, {to}[]> }`.) Edge lists are consumed in the
/// order given (the caller pre-sorts them), so iteration is deterministic.
pub struct SccInputGraph<'a> {
    /// Nodes in deterministic (sorted) order — drives the outer DFS roots.
    pub nodes: &'a [String],
    /// from-id → ordered list of `to` ids (the pre-sorted combined-edge targets).
    pub edges_by_from: &'a HashMap<String, Vec<String>>,
}

/// One strongly-connected component. `members` in internal-id sorted order;
/// `recursive` = size > 1 OR a self-edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scc {
    pub members: Vec<String>,
    pub recursive: bool,
}

/// The SCC result: the reverse-topological SCC list + a member→index map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SccResult {
    /// SCCs in reverse-topological order: callees before callers. ORDER IS PART OF
    /// THE SURFACE.
    pub sccs: Vec<Scc>,
    /// internal routine id → index into `sccs`.
    pub scc_id_by_routine: HashMap<String, usize>,
}

/// A node not reached yet.
const UNVISITED: usize = usize::MAX;

/// The id of `name`, numbering it (in first-seen order) when new.
fn number<'a>(
    name: &'a str,
    names: &mut Vec<&'a str>,
    id_of: &mut HashMap<&'a str, usize>,
) -> usize {
    *id_of.entry(name).or_insert_with(|| {
        names.push(name);
        names.len() - 1
    })
}

/// Tarjan's SCC over the combined graph. Iterative (no recursion). Reverse-topo
/// output order; deterministic member sort; `recursive` flag = size > 1 OR self-loop.
///
/// Never panics on malformed input: missing adjacency entries degrade to "no
/// children" (an empty slice), and the explicit stack bounds memory by node count.
pub fn tarjan_scc<'a>(graph: &SccInputGraph<'a>) -> SccResult {
    let nodes: &'a [String] = graph.nodes;
    let edges_by_from: &'a HashMap<String, Vec<String>> = graph.edges_by_from;

    // Number every reachable name once: the roots first, then each numbered node's
    // targets. A target outside `nodes` is searched (with its own edges) as before.
    let mut names: Vec<&'a str> = Vec::with_capacity(nodes.len());
    let mut id_of: HashMap<&'a str, usize> = HashMap::with_capacity(nodes.len());
    let roots: Vec<usize> = nodes
        .iter()
        .map(|n| number(n, &mut names, &mut id_of))
        .collect();
    // Flat adjacency: node `i`'s targets are `targets[offsets[i]..offsets[i + 1]]`.
    let mut offsets: Vec<usize> = Vec::with_capacity(names.len() + 1);
    let mut targets: Vec<usize> = Vec::new();
    offsets.push(0);
    let mut i = 0;
    while i < names.len() {
        if let Some(tos) = edges_by_from.get(names[i]) {
            for to in tos {
                let t = number(to, &mut names, &mut id_of);
                targets.push(t);
            }
        }
        offsets.push(targets.len());
        i += 1;
    }
    let children = |n: usize| &targets[offsets[n]..offsets[n + 1]];

    let count = names.len();
    let mut next_index: usize = 0;
    let mut index: Vec<usize> = vec![UNVISITED; count];
    let mut lowlink: Vec<usize> = vec![0; count];
    let mut on_stack: Vec<bool> = vec![false; count];
    let mut stack: Vec<usize> = Vec::new();
    let mut raw_sccs: Vec<Vec<usize>> = Vec::new();
    // The explicit work stack: a node + its next-child cursor.
    let mut work: Vec<(usize, usize)> = Vec::new();

    for &start in &roots {
        if index[start] != UNVISITED {
            continue;
        }
        work.push((start, 0));

        while let Some(top) = work.last_mut() {
            let (node, child_idx) = *top;

            if child_idx == 0 {
                index[node] = next_index;
                lowlink[node] = next_index;
                next_index += 1;
                stack.push(node);
                on_stack[node] = true;
            }

            let kids = children(node);
            if child_idx < kids.len() {
                let to = kids[child_idx];
                top.1 += 1;
                if index[to] == UNVISITED {
                    work.push((to, 0));
                } else if on_stack[to] {
                    lowlink[node] = lowlink[node].min(index[to]);
                }
                continue;
            }

            // All children processed — settle this node.
            if lowlink[node] == index[node] {
                let mut members: Vec<usize> = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    members.push(w);
                    if w == node {
                        break;
                    }
                }
                raw_sccs.push(members);
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                lowlink[parent] = lowlink[parent].min(lowlink[node]);
            }
        }
    }

    // raw_sccs is already in reverse-topological order (Tarjan property).
    let mut sccs: Vec<Scc> = Vec::with_capacity(raw_sccs.len());
    let mut scc_id_by_routine: HashMap<String, usize> = HashMap::with_capacity(count);
    for members in raw_sccs {
        let recursive = members.len() > 1 || children(members[0]).contains(&members[0]);
        let mut sorted: Vec<String> = members.iter().map(|&m| names[m].to_string()).collect();
        sorted.sort();
        let scc_id = sccs.len();
        for m in &sorted {
            scc_id_by_routine.insert(m.clone(), scc_id);
        }
        sccs.push(Scc {
            members: sorted,
            recursive,
        });
    }

    SccResult {
        sccs,
        scc_id_by_routine,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The string implementation before ENG-685, kept verbatim as the reference.
    fn reference_tarjan_scc(graph: &SccInputGraph) -> SccResult {
        struct Frame {
            node: String,
            child_idx: usize,
        }
        let mut next_index: usize = 0;
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut lowlink: HashMap<String, usize> = HashMap::new();
        let mut on_stack: HashSet<String> = HashSet::new();
        let mut stack: Vec<String> = Vec::new();
        let mut raw_sccs: Vec<Vec<String>> = Vec::new();

        let empty: Vec<String> = Vec::new();

        for start in graph.nodes {
            if index.contains_key(start) {
                continue;
            }
            let mut work: Vec<Frame> = vec![Frame {
                node: start.clone(),
                child_idx: 0,
            }];

            while !work.is_empty() {
                let top = work.len() - 1;
                let node = work[top].node.clone();
                let child_idx = work[top].child_idx;

                if child_idx == 0 {
                    index.insert(node.clone(), next_index);
                    lowlink.insert(node.clone(), next_index);
                    next_index += 1;
                    stack.push(node.clone());
                    on_stack.insert(node.clone());
                }

                let children = graph.edges_by_from.get(&node).unwrap_or(&empty);
                if child_idx < children.len() {
                    let to = children[child_idx].clone();
                    work[top].child_idx += 1;
                    if !index.contains_key(&to) {
                        work.push(Frame {
                            node: to,
                            child_idx: 0,
                        });
                    } else if on_stack.contains(&to) {
                        let cur = *lowlink.get(&node).unwrap_or(&0);
                        let to_idx = *index.get(&to).unwrap_or(&0);
                        lowlink.insert(node.clone(), cur.min(to_idx));
                    }
                    continue;
                }

                if lowlink.get(&node) == index.get(&node) {
                    let mut members: Vec<String> = Vec::new();
                    while let Some(w) = stack.pop() {
                        on_stack.remove(&w);
                        let is_root = w == node;
                        members.push(w);
                        if is_root {
                            break;
                        }
                    }
                    raw_sccs.push(members);
                }
                work.pop();
                if let Some(parent) = work.last() {
                    let parent_node = parent.node.clone();
                    let p_cur = *lowlink.get(&parent_node).unwrap_or(&0);
                    let n_cur = *lowlink.get(&node).unwrap_or(&0);
                    lowlink.insert(parent_node, p_cur.min(n_cur));
                }
            }
        }

        let mut sccs: Vec<Scc> = Vec::new();
        let mut scc_id_by_routine: HashMap<String, usize> = HashMap::new();
        for members in raw_sccs {
            let mut sorted = members;
            sorted.sort();
            let mut recursive = sorted.len() > 1;
            if !recursive && let Some(only) = sorted.first() {
                recursive = graph
                    .edges_by_from
                    .get(only)
                    .map(|tos| tos.iter().any(|t| t == only))
                    .unwrap_or(false);
            }
            let scc_id = sccs.len();
            for m in &sorted {
                scc_id_by_routine.insert(m.clone(), scc_id);
            }
            sccs.push(Scc {
                members: sorted,
                recursive,
            });
        }

        SccResult {
            sccs,
            scc_id_by_routine,
        }
    }

    /// xorshift64*: a seeded, dependency-free generator.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// A random graph over a pool of `pool` names (`r0`, `r1`, .., so string order is not
    /// numeric order). `nodes` takes some of them, sorted (shuffled in about a quarter of
    /// the graphs), with a duplicate now and then;
    /// edges come from any pool name (keys outside `nodes` too) to any pool name (targets
    /// outside `nodes`, self-loops and duplicate edges included); some names have no entry.
    fn random_graph(
        rng: &mut Rng,
        pool: usize,
        edges_per: usize,
    ) -> (Vec<String>, HashMap<String, Vec<String>>) {
        let name = |i: usize| format!("r{i}");
        let mut nodes: Vec<String> = (0..pool).filter(|_| rng.below(4) != 0).map(name).collect();
        if !nodes.is_empty() && rng.below(3) == 0 {
            let dup = nodes[rng.below(nodes.len())].clone();
            nodes.push(dup);
        }
        // Callers pass sorted nodes; every fourth graph shuffles them (r1 review: an
        // accidental sort of the roots must show), duplicates then apart.
        if rng.below(4) == 0 {
            for i in (1..nodes.len()).rev() {
                nodes.swap(i, rng.below(i + 1));
            }
        } else {
            nodes.sort();
        }
        let mut edges: HashMap<String, Vec<String>> = HashMap::new();
        for from in 0..pool {
            if rng.below(5) == 0 {
                continue;
            }
            let k = if edges_per == 0 {
                0
            } else {
                rng.below(2 * edges_per + 1)
            };
            let tos: Vec<String> = (0..k).map(|_| name(rng.below(pool))).collect();
            edges.insert(name(from), tos);
        }
        (nodes, edges)
    }

    fn both(nodes: &[String], edges: &HashMap<String, Vec<String>>) -> (SccResult, SccResult) {
        let g = SccInputGraph {
            nodes,
            edges_by_from: edges,
        };
        (tarjan_scc(&g), reference_tarjan_scc(&g))
    }

    /// ENG-685: the integer search gives the string search's result, SCC order and member
    /// order included, on random graphs of every density.
    ///
    /// Discrimination (made by hand, run, restored): roots visited in reverse order turns
    /// all three tests red; each node's children in reverse order turns this test and the
    /// large-graph one red (the hand shapes do not depend on child order); roots sorted
    /// before the search turns this test red (its shuffled graphs).
    #[test]
    fn integer_tarjan_matches_the_string_reference_on_random_graphs() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for round in 0..3000 {
            let pool = rng.below(80);
            let edges_per = [0, 1, 2, 4][round % 4];
            let (nodes, edges) = random_graph(&mut rng, pool, edges_per);
            let (got, want) = both(&nodes, &edges);
            assert_eq!(got, want, "round {round}: nodes {nodes:?} edges {edges:?}");
        }
    }

    /// ENG-685: the same on one CDO-sized graph (deep chains, large SCCs).
    #[test]
    fn integer_tarjan_matches_the_string_reference_on_a_large_graph() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let (nodes, edges) = random_graph(&mut rng, 40_000, 2);
        let (got, want) = both(&nodes, &edges);
        assert!(
            got.sccs.iter().any(|s| s.members.len() > 100),
            "precondition: a large SCC"
        );
        assert_eq!(got, want);
    }

    /// Hand-stated shapes: a target outside `nodes` is searched with its own edges, a
    /// self-loop is recursive, a duplicate node is one member, an unreachable key is ignored.
    #[test]
    fn integer_tarjan_hand_shapes() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let nodes = s(&["a", "a", "b"]);
        let edges: HashMap<String, Vec<String>> = [
            ("a".to_string(), s(&["x"])),
            ("x".to_string(), s(&["a", "x"])),
            ("b".to_string(), s(&["b"])),
            ("zz".to_string(), s(&["a"])),
        ]
        .into_iter()
        .collect();
        let (got, want) = both(&nodes, &edges);
        assert_eq!(got, want);
        assert_eq!(
            got.sccs,
            vec![
                Scc {
                    members: s(&["a", "x"]),
                    recursive: true
                },
                Scc {
                    members: s(&["b"]),
                    recursive: true
                },
            ]
        );
        assert!(!got.scc_id_by_routine.contains_key("zz"));
    }
}
