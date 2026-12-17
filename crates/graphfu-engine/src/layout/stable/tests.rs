use std::collections::{BTreeMap, BTreeSet};

use super::{PlacedNode, Placement};
use crate::ir::{ContainerSpec, FlowDirection, GraphDocument, NodeShape, NodeSpec, VisualStyle};
use crate::layout::{LayoutConfig, PortfolioEngine};

fn leaf(id: &str) -> NodeSpec {
    NodeSpec {
        id: id.to_owned(),
        label: "n".to_owned(),
        shape: NodeShape::Rectangle,
        width: Some(80.0),
        height: Some(80.0),
        near: None,
        pinned: None,
        ports: Vec::new(),
        detail_lines: Vec::new(),
        style: VisualStyle::default(),
    }
}

/// A two-level document: each group is a container of the numbered leaves.
fn doc(groups: &BTreeMap<u32, BTreeSet<u32>>) -> GraphDocument {
    let containers = groups
        .iter()
        .map(|(group, members)| ContainerSpec {
            id: format!("g{group}"),
            label: format!("group {group}"),
            direction: None,
            grid: None,
            near: None,
            pinned: None,
            style: VisualStyle::default(),
            nodes: members
                .iter()
                .map(|m| leaf(&format!("g{group}.n{m}")))
                .collect(),
            containers: Vec::new(),
        })
        .collect();
    GraphDocument {
        title: None,
        direction: FlowDirection::Down,
        root_nodes: Vec::new(),
        containers,
        edges: Vec::new(),
    }
}

fn groups(count: u32, members: u32) -> BTreeMap<u32, BTreeSet<u32>> {
    (0..count).map(|g| (g, (0..members).collect())).collect()
}

fn by_id(placement: &Placement) -> BTreeMap<&str, &PlacedNode> {
    placement.nodes.iter().map(|n| (n.id.as_str(), n)).collect()
}

fn offset(all: &BTreeMap<&str, &PlacedNode>, node: &PlacedNode) -> (f64, f64) {
    let origin = node
        .parent_id
        .as_deref()
        .map_or((0.0, 0.0), |p| (all[p].bbox.x, all[p].bbox.y));
    (node.bbox.x - origin.0, node.bbox.y - origin.1)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn assert_well_formed(placement: &Placement) {
    let all = by_id(placement);
    for (i, a) in placement.nodes.iter().enumerate() {
        for b in &placement.nodes[i.saturating_add(1)..] {
            if a.parent_id == b.parent_id {
                assert!(
                    !a.bbox.overlaps_with_margin(b.bbox, -0.01),
                    "{} {:?} overlaps {} {:?}",
                    a.id,
                    a.bbox,
                    b.id,
                    b.bbox
                );
            }
        }
        if let Some(parent) = a.parent_id.as_deref() {
            let p = all[parent].bbox;
            assert!(
                a.bbox.x >= p.x
                    && a.bbox.y >= p.y
                    && a.bbox.right() <= p.right() + 1e-6
                    && a.bbox.bottom() <= p.bottom() + 1e-6,
                "{} leaves {parent}",
                a.id
            );
        }
    }
}

fn stable(groups: &BTreeMap<u32, BTreeSet<u32>>, previous: &Placement, slack: f64) -> Placement {
    let placed =
        PortfolioEngine::place_stable(&doc(groups), &LayoutConfig::default(), previous, slack)
            .expect("places");
    assert_well_formed(&placed);
    placed
}

/// Nodes of both placements whose offset inside their parent differs.
fn moved(before: &Placement, after: &Placement) -> Vec<String> {
    let (a, b) = (by_id(before), by_id(after));
    a.iter()
        .filter_map(|(id, node)| {
            let other = b.get(id)?;
            let (from, to) = (offset(&a, node), offset(&b, other));
            (!close(from.0, to.0) || !close(from.1, to.1)).then(|| (*id).to_owned())
        })
        .collect()
}

#[test]
fn a_first_placement_without_slack_is_the_fresh_one() {
    let groups = groups(5, 4);
    let fresh = PortfolioEngine::place(&doc(&groups), &LayoutConfig::default()).expect("places");
    let first = stable(&groups, &Placement::default(), 0.0);
    assert_eq!(fresh.nodes.len(), first.nodes.len());
    for (a, b) in fresh.nodes.iter().zip(&first.nodes) {
        assert!(
            close(a.bbox.x, b.bbox.x) && close(a.bbox.y, b.bbox.y),
            "{}",
            a.id
        );
    }
}

#[test]
fn an_unchanged_graph_is_placed_identically() {
    let groups = groups(6, 5);
    let first = stable(&groups, &Placement::default(), 0.25);
    assert_eq!(first, stable(&groups, &first, 0.25));
}

#[test]
fn adding_and_removing_leaves_the_rest_in_place() {
    let mut groups = groups(6, 5);
    let first = stable(&groups, &Placement::default(), 0.25);

    groups.get_mut(&2).expect("group").insert(99);
    let added = stable(&groups, &first, 0.25);
    assert!(by_id(&added).contains_key("g2.n99"));
    assert!(moved(&first, &added).iter().all(|id| !id.contains('.')));

    groups.get_mut(&2).expect("group").remove(&1);
    let removed = stable(&groups, &added, 0.25);
    assert_eq!(moved(&added, &removed), Vec::<String>::new());
}

#[test]
fn churn_only_moves_containers_that_grew() {
    let mut seed = 7_u64;
    let mut next = move |bound: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        u32::try_from((seed >> 33) % bound).expect("small")
    };
    let mut groups = groups(8, 4);
    let mut placed = stable(&groups, &Placement::default(), 0.25);
    for step in 0..200 {
        let group = next(10);
        if next(3) == 0 {
            if let Some(members) = groups.get_mut(&group) {
                members.pop_first();
                if members.is_empty() {
                    groups.remove(&group);
                }
            }
        } else {
            groups.entry(group).or_default().insert(100 + step);
        }
        let after = stable(&groups, &placed, 0.25);
        let (a, b) = (by_id(&placed), by_id(&after));
        for id in moved(&placed, &after) {
            let (before, now) = (a[id.as_str()], b[id.as_str()]);
            assert!(before.is_container, "step {step}: leaf {id} moved");
            assert!(
                now.bbox.width > before.bbox.width || now.bbox.height > before.bbox.height,
                "step {step}: {id} moved without growing"
            );
        }
        placed = after;
    }
}
