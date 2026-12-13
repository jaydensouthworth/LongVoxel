//! Thin a proposed undirected network around its committed edges.
#[derive(Copy, Clone, Debug)]
pub struct NetworkEdge {
    /// Indices in a dense vertex array.
    pub ends: [u32; 2],
    /// Non-negative cost to install this edge.
    pub cost: u32,
    /// Keep even if this edge lies on a cycle.
    pub required: bool,
}

fn root(sets: &mut [usize], mut node: usize) -> usize {
    while sets[node] != node {
        sets[node] = sets[sets[node]];
        node = sets[node];
    }
    node
}

/// Return a selection mask in input order. Two required edges stay
/// connected exactly when they were connected in the original network.
/// Contract the existing links, build a minimum spanning forest with
/// Kruskal's algorithm and trim optional dead ends. This is a heuristic
/// for connecting just the required parts, not a minimum Steiner tree.
/// Input order breaks ties. Self-loops and parallel edges are allowed.
///
/// # Panics
/// All endpoints must be below `vertices`.
pub fn connect(vertices: usize, edges: &[NetworkEdge]) -> Vec<bool> {
    let mut sets: Vec<_> = (0..vertices).collect();
    let mut size = vec![1; vertices];
    let mut active = vec![false; edges.len()];
    let mut order: Vec<_> = (0..edges.len()).collect();
    order.sort_unstable_by_key(|&i| (!edges[i].required, edges[i].cost, i));
    // An optional leaf has just one incident edge. XOR recovers its
    // index after arbitrary removals, without an adjacency allocation.
    let mut degree = vec![0usize; vertices];
    let mut incident = vec![0usize; vertices];
    for i in order {
        let e = edges[i];
        let [a, b] = e.ends.map(|n| n as usize);
        let (mut x, mut y) = (root(&mut sets, a), root(&mut sets, b));
        if x != y {
            if size[x] < size[y] {
                std::mem::swap(&mut x, &mut y);
            }
            sets[y] = x;
            size[x] += size[y];
        } else if !e.required {
            continue;
        }
        active[i] = true;
        for n in [a, b] {
            degree[n] += 1;
            incident[n] ^= i;
        }
    }
    // Walking directly from each leaf suffices. Every time a new
    // leaf appears, it is the opposite end of the edge just removed.
    for start in 0..vertices {
        let mut n = start;
        while degree[n] == 1 {
            let i = incident[n];
            let e = edges[i];
            if e.required {
                break;
            }
            active[i] = false;
            degree[n] = 0;
            n ^= (e.ends[0] ^ e.ends[1]) as usize;
            incident[n] ^= i;
            degree[n] -= 1;
        }
    }
    active
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edge(a: u32, b: u32, cost: u32, required: bool) -> NetworkEdge {
        NetworkEdge {
            ends: [a, b],
            cost,
            required,
        }
    }
    #[test]
    fn reuse_existing_loops_and_keep_the_cheaper_pass() {
        let edges = [
            edge(0, 1, 100, true),
            edge(1, 2, 100, true),
            edge(2, 0, 100, true),
            edge(0, 3, 40, false),
            edge(1, 4, 12, false),
            edge(4, 3, 5, false),
            edge(3, 5, 100, true),
            edge(3, 5, 1, false),
            edge(5, 6, 1, false),
            edge(6, 7, 1, false),
            edge(7, 7, 0, false),
            edge(8, 8, 0, true),
        ];
        assert_eq!(
            connect(9, &edges),
            [true, true, true, false, true, true, true, false, false, false, false, true]
        );
    }
    #[test]
    fn drop_islands_without_anchors_and_break_ties_by_position() {
        let edges = [
            edge(1, 0, 0, false),
            edge(2, 3, 1, true),
            edge(4, 5, 0, true),
            edge(3, 5, 0, false),
            edge(2, 4, 0, false),
            edge(0, 0, 0, false),
        ];
        assert_eq!(connect(6, &edges), [false, true, true, true, false, false]);
        assert!(connect(0, &[]).is_empty());
    }
    #[test]
    fn trim_a_long_branch_without_recursion() {
        let mut edges: Vec<_> = (0..50_000).map(|i| edge(i, i + 1, i, false)).collect();
        edges[137].required = true;
        edges[23_543].required = true;
        let mask = connect(edges.len() + 1, &edges);
        for (i, live) in mask.into_iter().enumerate() {
            assert_eq!(live, (137..=23543).contains(&i));
        }
    }
}
