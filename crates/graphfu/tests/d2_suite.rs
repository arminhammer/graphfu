//! D2's end-to-end corpus: lay out every input, compare with the vendored dagre, ELK and TALA
//! boards, and fail where `graphfu` got worse than its own baseline.
//!
//! Slow, so ignored by default: `mise run d2-suite`. `D2_SUITE_ACCEPT=1` rewrites the baseline.
#![cfg(not(target_arch = "wasm32"))]
#![expect(clippy::unwrap_used, reason = "test helpers assert by panicking")]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use graphfu::{LayoutOptions, Scene, layout_scene, render_scene};
use graphfu_eval::analyzer::geometry::{Point, Rect};
use graphfu_eval::suite::{Drawing, Metrics};

const ENGINES: [&str; 3] = ["dagre", "elk", "tala"];

/// What the baseline holds per case; lower is better in every column.
const GATED: [&str; 7] = [
    "missing_nodes",
    "missing_edges",
    "node_overlaps",
    "edge_node_overlaps",
    "edge_crossings",
    "collinear_overlaps",
    "bends",
];

/// The measurements compared against the other engines.
const COMPARED: [&str; 5] = [
    "node_overlaps",
    "edge_node_overlaps",
    "edge_crossings",
    "collinear_overlaps",
    "bends",
];

const fn compared(m: &Metrics) -> [usize; 5] {
    [
        m.node_overlaps,
        m.edge_node_overlaps,
        m.edge_crossings,
        m.collinear_edge_overlaps,
        m.bends,
    ]
}

fn drawing(scene: &Scene) -> Drawing {
    let mut drawing = Drawing::default();
    for node in &scene.layout.nodes {
        let b = node.bbox;
        drawing.add_node(&node.id, Rect::new(b.x, b.y, b.x + b.width, b.y + b.height));
    }
    for edge in &scene.layout.edges {
        let points = edge.polyline.iter().map(|p| Point::new(p.x, p.y)).collect();
        let directed = edge.directed || edge.bidirectional;
        let end = &edge.target.node_id;
        let target = if edge.style.lifeline {
            // D2 names the far end after the actor alone, without its path.
            let name = end.rsplit_once('.').map_or(end.as_str(), |(_, name)| name);
            format!("{name}-lifeline-end")
        } else {
            end.clone()
        };
        drawing.add_edge(&edge.source.node_id, &target, points, directed);
    }
    drawing
}

/// Directories holding an `input.d2`, by path relative to `root`.
fn cases(root: &Path) -> BTreeMap<String, PathBuf> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        if dir.join("input.d2").is_file() {
            let name = dir.strip_prefix(root).unwrap().to_string_lossy();
            found.insert(name.into_owned(), dir);
            continue;
        }
        let entries = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path());
        pending.extend(entries.filter(|p| p.is_dir()));
    }
    found
}

fn url(path: &str) -> String {
    path.replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
}

/// Cases where `graphfu` measures better than, the same as and worse than an engine.
#[derive(Default)]
struct Tally([[usize; 3]; 5]);

impl Tally {
    fn add(&mut self, ours: &Metrics, theirs: &Metrics) {
        for (slot, (a, b)) in self
            .0
            .iter_mut()
            .zip(compared(ours).into_iter().zip(compared(theirs)))
        {
            let [better, same, worse] = slot;
            let count: &mut usize = match a.cmp(&b) {
                std::cmp::Ordering::Less => better,
                std::cmp::Ordering::Equal => same,
                std::cmp::Ordering::Greater => worse,
            };
            *count = count.saturating_add(1);
        }
    }
}

/// The lines of `current` that are new or worse than `baseline`.
fn regressions(baseline: &str, current: &BTreeMap<String, Option<[usize; 7]>>) -> Vec<String> {
    let old: BTreeMap<&str, Option<Vec<usize>>> = baseline
        .lines()
        .skip(1)
        .filter_map(|line| {
            let (name, values) = line.split_once('\t')?;
            let values = values.split('\t').map(|v| v.parse().ok()).collect();
            Some((name, values))
        })
        .collect();
    let mut worse = Vec::new();
    for (name, now) in current {
        match (old.get(name.as_str()), now) {
            (None, _) => worse.push(format!("{name}: not in the baseline")),
            (Some(Some(_)), None) => worse.push(format!("{name}: no longer lays out")),
            (Some(Some(then)), Some(now)) => {
                for ((column, then), now) in GATED.iter().zip(then).zip(now) {
                    if now > then {
                        worse.push(format!("{name}: {column} {then} -> {now}"));
                    }
                }
            }
            (Some(None), _) => {}
        }
    }
    worse
}

#[test]
#[ignore = "lays out several hundred diagrams; run with `mise run d2-suite`"]
fn graphfu_is_no_worse_than_its_baseline_on_the_d2_corpus() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let suite = repo.join("tests/fixtures/d2-suite");
    let out = repo.join("out/d2-suite");

    let mut current = BTreeMap::new();
    let mut tallies: [Tally; 3] = Default::default();
    let mut report = format!(
        "case\tengine\tmissing_nodes\tmissing_edges\t{}\tedge_length\tarea\n",
        COMPARED.join("\t")
    );
    let mut page = String::from(
        "<!doctype html><meta charset=\"utf-8\"><title>graphfu and the D2 engines</title>\
         <style>body{font:13px sans-serif}td{vertical-align:top;width:25%}table{table-layout:fixed}img{width:100%;height:420px;object-fit:contain;object-position:top left}</style>\n",
    );
    let found = cases(&suite.join("cases"));
    for (name, dir) in &found {
        let source = fs::read_to_string(dir.join("input.d2")).unwrap();
        let theirs: Vec<Option<Drawing>> = ENGINES
            .iter()
            .map(|engine| {
                let board = fs::read_to_string(dir.join(format!("{engine}.json"))).ok()?;
                Some(Drawing::from_board(&board).unwrap())
            })
            .collect();
        let reference = theirs.iter().flatten().next().unwrap();
        let options = LayoutOptions::default();
        let scene = layout_scene(&source, &options);

        write!(
            page,
            "<h3>{name}</h3><table width=\"100%\"><tr><td>graphfu<br>"
        )
        .unwrap();
        let ours = match &scene {
            Ok(scene) => {
                let svg = out.join("svg").join(format!("{name}.svg"));
                fs::create_dir_all(svg.parent().unwrap()).unwrap();
                fs::write(&svg, render_scene(scene, &options)).unwrap();
                write!(page, "<img loading=\"lazy\" src=\"svg/{}.svg\">", url(name)).unwrap();
                Some(drawing(scene))
            }
            Err(error) => {
                write!(page, "did not lay out").unwrap();
                println!("{name}: {error}");
                None
            }
        };
        // Copied beside the page, so that the report directory stands on its own.
        for engine in ENGINES {
            write!(page, "</td><td>{engine}<br>").unwrap();
            let svg = dir.join(format!("{engine}.svg"));
            if svg.is_file() {
                let copy = out.join("svg").join(format!("{name}.{engine}.svg"));
                fs::create_dir_all(copy.parent().unwrap()).unwrap();
                fs::copy(&svg, copy).unwrap();
                write!(
                    page,
                    "<img loading=\"lazy\" src=\"svg/{}.{engine}.svg\">",
                    url(name)
                )
                .unwrap();
            }
        }
        page.push_str("</td></tr></table>\n");

        let gated = ours.as_ref().map(|ours| {
            let (nodes, edges) = ours.missing(reference);
            let mut row = [nodes, edges, 0, 0, 0, 0, 0];
            for (slot, value) in row.iter_mut().skip(2).zip(compared(&ours.metrics())) {
                *slot = value;
            }
            row
        });
        current.insert(name.clone(), gated);

        let rows = std::iter::once(("graphfu", ours.as_ref()))
            .chain(ENGINES.into_iter().zip(theirs.iter().map(Option::as_ref)));
        for (engine, drawn) in rows {
            let Some(drawn) = drawn else { continue };
            let (m, (nodes, edges)) = (drawn.metrics(), drawn.missing(reference));
            let values = compared(&m).map(|v| v.to_string()).join("\t");
            writeln!(
                report,
                "{name}\t{engine}\t{nodes}\t{edges}\t{values}\t{:.0}\t{:.0}",
                m.edge_length, m.area
            )
            .unwrap();
        }
        // A drawing that leaves things out is not comparable.
        if let Some(ours) = ours.as_ref().filter(|o| o.missing(reference) == (0, 0)) {
            let m = ours.metrics();
            for (tally, theirs) in tallies.iter_mut().zip(&theirs) {
                if let Some(theirs) = theirs {
                    tally.add(&m, &theirs.metrics());
                }
            }
        }
    }

    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("report.tsv"), report).unwrap();
    fs::write(out.join("index.html"), page).unwrap();

    let complete = current
        .values()
        .filter(|v| matches!(v, Some([0, 0, ..])))
        .count();
    let laid_out = current.values().flatten().count();
    println!(
        "{} cases, {laid_out} laid out, {complete} with every box and edge",
        found.len()
    );
    println!("graphfu better / same / worse, over the complete cases:");
    for (engine, tally) in ENGINES.iter().zip(&tallies) {
        for (column, [better, same, worse]) in COMPARED.iter().zip(tally.0) {
            println!("  {engine:5} {column:20} {better:4} {same:4} {worse:4}");
        }
    }
    println!("report: {}", out.join("index.html").display());

    let baseline = suite.join("graphfu-baseline.tsv");
    if std::env::var_os("D2_SUITE_ACCEPT").is_some() {
        let mut text = format!("case\t{}\n", GATED.join("\t"));
        for (name, values) in &current {
            let values = values.map_or_else(
                || "error".to_owned(),
                |v| v.map(|v| v.to_string()).join("\t"),
            );
            writeln!(text, "{name}\t{values}").unwrap();
        }
        fs::write(baseline, text).unwrap();
        return;
    }
    let worse = regressions(&fs::read_to_string(baseline).unwrap_or_default(), &current);
    assert!(
        worse.is_empty(),
        "{} regressions:\n{}",
        worse.len(),
        worse.join("\n")
    );
}

#[test]
fn a_higher_count_or_a_new_failure_is_a_regression() {
    let baseline = "case\tcolumns\na\t0\t0\t0\t0\t1\t0\t2\nb\t0\t0\t0\t0\t0\t0\t0\nc\terror\n";
    let current = BTreeMap::from([
        ("a".to_owned(), Some([0, 0, 0, 0, 2, 0, 1])),
        ("b".to_owned(), None),
        ("c".to_owned(), None),
    ]);
    assert_eq!(
        regressions(baseline, &current),
        ["a: edge_crossings 1 -> 2", "b: no longer lays out"]
    );
}
