//! Network-simplex layer assignment (Gansner, Koutsofios, North & Vo, 1993).
//!
//! Longest-path layering is feasible but stretches edges: sources float to the top and every
//! long edge later costs one dummy vertex per skipped layer, which is what inflates layered
//! layouts of dense graphs. Network simplex finds the feasible layering that minimises the total
//! edge span `sum(layer(v) - layer(u))`, i.e. the fewest dummy vertices.

use std::collections::VecDeque;

/// Hard cap on exchange iterations (the loop normally ends far sooner).
const MAX_ITERATIONS: usize = 4_000;

/// Minimum-total-span layering of the DAG `edges` (`u -> v` requires `layer(v) >= layer(u) + 1`).
///
/// `initial` must already be a feasible layering (for example longest-path). Returns layers
/// normalised to start at `0`. Falls back to `initial` for malformed input.
#[must_use]
pub fn network_simplex_layers(n: usize, edges: &[(usize, usize)], initial: &[usize]) -> Vec<usize> {
    if n == 0 || initial.len() != n || !is_feasible(initial, edges) {
        return initial.to_vec();
    }
    let mut rank: Vec<i64> = initial.iter().map(|&l| to_i64(l)).collect();
    let mut seen = vec![false; n];
    let adjacency = undirected_adjacency(n, edges);
    for start in 0..n {
        if seen.get(start).copied().unwrap_or(true) {
            continue;
        }
        let component = collect_component(start, &adjacency, &mut seen);
        optimise_component(&component, edges, &mut rank);
    }
    let min = rank.iter().copied().min().unwrap_or(0);
    rank.iter()
        .map(|&r| usize::try_from(r.saturating_sub(min)).unwrap_or(0))
        .collect()
}

fn to_i64(v: usize) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX / 4)
}

fn is_feasible(layers: &[usize], edges: &[(usize, usize)]) -> bool {
    edges
        .iter()
        .all(|&(u, v)| match (layers.get(u), layers.get(v)) {
            (Some(&a), Some(&b)) => b > a,
            _ => false,
        })
}

fn undirected_adjacency(n: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut adj = vec![Vec::new(); n];
    for &(u, v) in edges {
        if let Some(a) = adj.get_mut(u) {
            a.push(v);
        }
        if let Some(a) = adj.get_mut(v) {
            a.push(u);
        }
    }
    adj
}

fn collect_component(start: usize, adj: &[Vec<usize>], seen: &mut [bool]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut queue = VecDeque::from([start]);
    if let Some(s) = seen.get_mut(start) {
        *s = true;
    }
    while let Some(u) = queue.pop_front() {
        out.push(u);
        for &v in adj.get(u).map_or(&[][..], Vec::as_slice) {
            if let Some(s) = seen.get_mut(v)
                && !*s
            {
                *s = true;
                queue.push_back(v);
            }
        }
    }
    out
}

fn rank_of(rank: &[i64], i: usize) -> i64 {
    rank.get(i).copied().unwrap_or(0)
}

fn slack(rank: &[i64], (u, v): (usize, usize)) -> i64 {
    rank_of(rank, v)
        .saturating_sub(rank_of(rank, u))
        .saturating_sub(1)
}

fn optimise_component(component: &[usize], all_edges: &[(usize, usize)], rank: &mut [i64]) {
    if component.len() < 2 {
        return;
    }
    let in_comp = |i: usize| component.contains(&i);
    let edges: Vec<(usize, usize)> = all_edges
        .iter()
        .copied()
        .filter(|&(u, v)| in_comp(u) && in_comp(v))
        .collect();
    let Some(mut tree) = feasible_tight_tree(component, &edges, rank) else {
        return;
    };

    for _ in 0..MAX_ITERATIONS {
        let Some((leave_pos, tail_side)) = find_negative_cut(component, &edges, &tree) else {
            break;
        };
        // Entering edge: non-tree edge from the head component to the tail component with the
        // smallest slack. Shifting the head component later by that slack keeps all edges feasible.
        let entering = edges
            .iter()
            .copied()
            .enumerate()
            .filter(|(i, (u, v))| {
                !tree.contains(i) && !tail_side.contains(u) && tail_side.contains(v)
            })
            .min_by_key(|&(_, e)| slack(rank, e));
        let Some((enter_idx, enter_edge)) = entering else {
            break;
        };
        let delta = slack(rank, enter_edge);
        for &node in component {
            if !tail_side.contains(&node)
                && let Some(r) = rank.get_mut(node)
            {
                *r = r.saturating_add(delta);
            }
        }
        if let Some(slot) = tree.iter_mut().find(|i| **i == leave_pos) {
            *slot = enter_idx;
        }
    }
}

/// Spanning tree of tight edges (slack 0) over `component`, tightening ranks as needed.
/// Returned as indices into `edges`.
fn feasible_tight_tree(
    component: &[usize],
    edges: &[(usize, usize)],
    rank: &mut [i64],
) -> Option<Vec<usize>> {
    let mut in_tree: Vec<usize> = vec![*component.first()?];
    let mut tree_edges: Vec<usize> = Vec::new();
    while in_tree.len() < component.len() {
        // Grow along tight edges.
        let mut grew = true;
        while grew {
            grew = false;
            for (i, &(u, v)) in edges.iter().enumerate() {
                if tree_edges.contains(&i) || slack(rank, (u, v)) != 0 {
                    continue;
                }
                let (iu, iv) = (in_tree.contains(&u), in_tree.contains(&v));
                if iu != iv {
                    in_tree.push(if iu { v } else { u });
                    tree_edges.push(i);
                    grew = true;
                }
            }
        }
        if in_tree.len() >= component.len() {
            break;
        }
        // No tight edge leaves the tree: pull the nearest incident edge tight.
        let (_, &(u, v)) = edges
            .iter()
            .enumerate()
            .filter(|(_, (u, v))| in_tree.contains(u) != in_tree.contains(v))
            .min_by_key(|(_, e)| slack(rank, **e))?;
        let s = slack(rank, (u, v));
        // Moving the tree later by `s` closes the gap when `u` is in the tree; earlier when `v` is.
        let shift = if in_tree.contains(&u) {
            s
        } else {
            s.saturating_neg()
        };
        for &node in &in_tree {
            if let Some(r) = rank.get_mut(node) {
                *r = r.saturating_add(shift);
            }
        }
    }
    Some(tree_edges)
}

/// A tree edge whose cut value is negative, with the node set on its tail side.
fn find_negative_cut(
    component: &[usize],
    edges: &[(usize, usize)],
    tree: &[usize],
) -> Option<(usize, Vec<usize>)> {
    for &t in tree {
        let &(tu, _) = edges.get(t)?;
        // Tail component: nodes reachable from `tu` through tree edges other than `t`.
        let mut side = vec![tu];
        let mut grew = true;
        while grew {
            grew = false;
            for &ti in tree {
                if ti == t {
                    continue;
                }
                let &(a, b) = edges.get(ti)?;
                let (ia, ib) = (side.contains(&a), side.contains(&b));
                if ia != ib {
                    side.push(if ia { b } else { a });
                    grew = true;
                }
            }
        }
        let mut cut = 0_i64;
        for &(u, v) in edges {
            match (side.contains(&u), side.contains(&v)) {
                (true, false) => cut = cut.saturating_add(1),
                (false, true) => cut = cut.saturating_sub(1),
                _ => {}
            }
        }
        if cut < 0 && side.len() < component.len() {
            return Some((t, side));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(layers: &[usize], edges: &[(usize, usize)]) -> usize {
        edges
            .iter()
            .map(|&(u, v)| {
                layers
                    .get(v)
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(layers.get(u).copied().unwrap_or(0))
            })
            .sum()
    }

    fn longest_path(n: usize, edges: &[(usize, usize)]) -> Vec<usize> {
        let mut l = vec![0_usize; n];
        for _ in 0..n {
            for &(u, v) in edges {
                l[v] = l[v].max(l[u].saturating_add(1));
            }
        }
        l
    }

    #[test]
    fn source_is_pulled_next_to_its_deep_sink() {
        // a -> b -> c -> d -> e and x -> e: longest-path puts x at layer 0 (span 4).
        let edges = [(0, 1), (1, 2), (2, 3), (3, 4), (5, 4)];
        let init = longest_path(6, &edges);
        let ns = network_simplex_layers(6, &edges, &init);
        assert!(is_feasible(&ns, &edges), "{ns:?}");
        assert_eq!(span(&ns, &edges), 5, "{ns:?}");
        assert!(span(&init, &edges) > 5);
    }

    #[test]
    fn never_worse_than_the_initial_feasible_layering() {
        let edges = [
            (0, 1),
            (0, 2),
            (1, 3),
            (2, 3),
            (3, 4),
            (0, 4),
            (2, 5),
            (5, 4),
            (6, 5),
            (6, 7),
            (7, 4),
        ];
        let init = longest_path(8, &edges);
        let ns = network_simplex_layers(8, &edges, &init);
        assert!(is_feasible(&ns, &edges), "{ns:?}");
        assert!(
            span(&ns, &edges) <= span(&init, &edges),
            "{ns:?} vs {init:?}"
        );
    }

    #[test]
    fn disconnected_graphs_and_empty_input_are_handled() {
        assert_eq!(network_simplex_layers(0, &[], &[]), Vec::<usize>::new());
        let edges = [(0, 1), (2, 3)];
        let ns = network_simplex_layers(4, &edges, &longest_path(4, &edges));
        assert_eq!(span(&ns, &edges), 2);
    }

    #[test]
    fn infeasible_initial_layering_is_returned_unchanged() {
        let edges = [(0, 1)];
        assert_eq!(network_simplex_layers(2, &edges, &[1, 0]), vec![1, 0]);
    }
}
