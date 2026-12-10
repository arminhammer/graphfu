//! The generated-icon examples, laid out once and drawn in both spatial views.
#![cfg(not(target_arch = "wasm32"))]
#![expect(clippy::unwrap_used, reason = "test helpers assert by panicking")]

use graphmason::{LayoutOptions, Projection, Scene, layout_scene, render_scene};
use std::collections::BTreeMap;

const EXAMPLES: [&str; 3] = [
    "examples/k8s-isometric.d2",
    "examples/aws-isometric.d2",
    "examples/argo-isometric.d2",
];

fn options(projection: Projection) -> LayoutOptions {
    LayoutOptions {
        projection,
        ..LayoutOptions::default()
    }
}

fn scene(path: &str) -> Scene {
    let source = std::fs::read_to_string(path).unwrap();
    layout_scene(&source, &options(Projection::Isometric)).unwrap()
}

fn number(node: roxmltree::Node<'_, '_>, name: &str) -> f64 {
    node.attribute(name).unwrap().parse().unwrap()
}

/// The `<use>` each icon-drawn node is pictured with, by node ID: `[x, y, width, height]`.
fn pictures(svg: &str) -> BTreeMap<String, [f64; 4]> {
    let doc = roxmltree::Document::parse(svg).unwrap();
    doc.descendants()
        .filter(|n| n.has_tag_name("g") && n.attribute("data-member-of").is_none())
        .filter_map(|g| {
            let id = g.attribute("data-node-id")?;
            let pic = g.children().find(|c| c.has_tag_name("use"))?;
            let rect = ["x", "y", "width", "height"].map(|a| number(pic, a));
            Some((id.to_owned(), rect))
        })
        .collect()
}

/// Back from the isometric screen to the floor, at height 0.
fn unproject(x: f64, y: f64) -> (f64, f64) {
    let u = x / 30f64.to_radians().cos();
    (f64::midpoint(u, 2.0 * y), (2.0 * y - u) * 0.5)
}

#[test]
fn both_views_stand_every_icon_on_the_same_floor_spot() {
    for path in EXAMPLES {
        let scene = scene(path);
        let iso = pictures(&render_scene(&scene, &options(Projection::Isometric)));
        let plan = pictures(&render_scene(&scene, &options(Projection::Plan)));
        assert!(plan.len() > 5, "{path}: too few icons drawn");
        assert_eq!(
            iso.keys().collect::<Vec<_>>(),
            plan.keys().collect::<Vec<_>>(),
            "{path}"
        );
        for (id, [px, py, pw, ph]) in &plan {
            let node = scene.layout.nodes.iter().find(|n| &n.id == id).unwrap();
            let icon = &scene.icons[node.style.icon.as_deref().unwrap()];
            // The isometric drawing's anchor is the projected footprint center.
            let [x, y, w, _] = iso[id];
            let [vx, vy, vw, _] = icon.view_box;
            let [ax, ay] = icon.anchor;
            let scale = w / vw;
            let floor = unproject(x + (ax - vx) * scale, y + (ay - vy) * scale);
            let center = (px + pw * 0.5, py + ph * 0.5);
            assert!(
                (floor.0 - center.0).abs() < 0.1 && (floor.1 - center.1).abs() < 0.1,
                "{path}: {id} stands at {floor:?} in isometric but {center:?} in plan"
            );
        }
    }
}

#[test]
fn examples_lay_out_the_same_every_time_without_overlaps() {
    for path in EXAMPLES {
        let first = scene(path);
        let json = serde_json::to_string(&first).unwrap();
        assert_eq!(json, serde_json::to_string(&scene(path)).unwrap(), "{path}");

        let leaves: Vec<_> = first
            .layout
            .nodes
            .iter()
            .filter(|n| !n.is_container)
            .collect();
        for (i, a) in leaves.iter().enumerate() {
            for b in &leaves[i + 1..] {
                let (r, s) = (a.bbox, b.bbox);
                let apart = r.x + r.width <= s.x
                    || s.x + s.width <= r.x
                    || r.y + r.height <= s.y
                    || s.y + s.height <= r.y;
                assert!(apart, "{path}: {} overlaps {}", a.id, b.id);
            }
        }
    }
}

/// Frames of an animated isometric scene freeze every animation as plain attributes.
#[test]
fn frames_draw_animations_still_at_their_moment() {
    let source = "api: API {icon: aws/lambda; style.animated: true; style.led: [\"#22c55e\"; \"#ef4444\"]}\n\
                  queue: Queue {style.animated: true}\n\
                  api -> queue {style.animated: true}\n";
    let opts = options(Projection::Isometric);
    let scene = layout_scene(source, &opts).unwrap();
    let at = |t: f64| {
        Some(graphmason::Clock {
            at: t,
            loop_secs: 2.4,
        })
    };
    let frames = graphmason::render_scene_frames(
        &scene,
        &opts,
        &|_| None,
        &[None, at(0.0), at(0.9), at(2.4)],
    );
    // The live drawing animates with CSS; frames carry none.
    assert!(frames[0].contains("<style>"));
    for frame in &frames[1..] {
        assert!(!frame.contains("<style>") && !frame.contains("--gl-"));
        assert!(frame.contains("stroke-dashoffset=") && frame.contains("scale("));
    }
    // The light changes color during the loop, and the loop ends where it began.
    assert_ne!(frames[1], frames[2]);
    assert_eq!(frames[1], frames[3]);
}

#[test]
fn view_switch_frames_cover_isometric_mid_and_plan_for_examples() {
    for path in EXAMPLES {
        let scene = scene(path);
        let opts = options(Projection::Switch);
        let at = |t: f64| {
            Some(graphmason::Clock {
                at: t,
                loop_secs: 4.8,
            })
        };
        let mut frames = graphmason::render_scene_frames(
            &scene,
            &opts,
            &|_| None,
            &[None, at(0.0), at(1.65), at(2.8), at(4.8)],
        );
        assert_eq!(frames.len(), 5);
        let wrap = frames.pop().unwrap();
        let plan = frames.pop().unwrap();
        let mid = frames.pop().unwrap();
        let iso = frames.pop().unwrap();
        let live = frames.pop().unwrap();
        assert!(live.contains("<style>") && live.contains(r#"data-view="auto""#));
        let doc = roxmltree::Document::parse(&live).unwrap();
        let mut ids: Vec<_> = doc
            .descendants()
            .filter_map(|n| n.attribute("id"))
            .collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "{path}: duplicate SVG IDs");
        for frame in [&iso, &mid, &plan] {
            assert!(!frame.contains("<style>"));
            assert!(roxmltree::Document::parse(frame).is_ok(), "{path}");
        }
        assert_eq!(iso, wrap, "{path}");
        assert_ne!(iso, mid, "{path}");
        assert_ne!(mid, plan, "{path}");
        assert!(iso.contains(r#"data-view-progress="0.000""#), "{path}");
        assert!(plan.contains(r#"data-view-progress="1.000""#), "{path}");
    }
}
