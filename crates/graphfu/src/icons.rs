//! Isometric icon packs read straight from a directory of SVGs (native only).
//!
//! Icon packs such as `cloud-native-isometric-icons` ship plain SVGs without any metadata about
//! where the drawn object stands. [`measure_svg`] finds it from the rendered outline: the leftmost
//! and rightmost opaque columns of a block-like icon are its left and right vertical edges, and
//! the lowest opaque pixel on each is the corner where that edge meets the floor. The midpoint of
//! those two corners is the footprint center (the anchor) and their distance is the projected
//! footprint width, both in the SVG's own `viewBox` units.
//!
//! Icons whose shape does not fit that model (clouds, people) can be corrected in an optional
//! `<pack>.overrides.json` next to the pack directory, keyed like the icons:
//! `{"cloud/cloud": {"anchor": [50, 80], "footprintWidth": 90}}`.

use graphfu_engine::num::Cast as _;
use std::backtrace::Backtrace;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use resvg::{tiny_skia, usvg};
use serde::Deserialize;

use crate::{IconEntry, IconPack, lookup_key};

/// Width in px the icon is rasterized at for measuring.
const RASTER_WIDTH: u16 = 512;
/// Alpha above which a pixel counts as part of the object (baked-in shadows are mostly fainter).
const ALPHA_THRESHOLD: u8 = 160;
/// Columns scanned inwards from each extreme edge when searching for the lowest opaque pixel.
const EDGE_BAND: u32 = 3;

/// An icon pack could not be read or measured.
#[derive(Debug)]
pub struct IconError {
    kind: Box<IconErrorKind>,
    captured: Backtrace,
}

/// What went wrong.
#[derive(Debug)]
enum IconErrorKind {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Measure {
        path: PathBuf,
        message: String,
    },
    Overrides {
        path: PathBuf,
        source: serde_json::Error,
    },
}

impl IconError {
    fn of(kind: IconErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    pub(crate) fn io(path: PathBuf, source: std::io::Error) -> Self {
        Self::of(IconErrorKind::Io { path, source })
    }

    pub(crate) fn measure(path: PathBuf, message: String) -> Self {
        Self::of(IconErrorKind::Measure { path, message })
    }

    pub(crate) fn overrides(path: PathBuf, source: serde_json::Error) -> Self {
        Self::of(IconErrorKind::Overrides { path, source })
    }

    /// A file or directory could not be read.
    #[must_use]
    pub fn is_io(&self) -> bool {
        matches!(*self.kind, IconErrorKind::Io { .. })
    }

    /// An SVG could not be parsed or rendered, or draws nothing.
    #[must_use]
    pub fn is_measure(&self) -> bool {
        matches!(*self.kind, IconErrorKind::Measure { .. })
    }

    /// The overrides file is not valid JSON of the expected shape.
    #[must_use]
    pub fn is_overrides(&self) -> bool {
        matches!(*self.kind, IconErrorKind::Overrides { .. })
    }

    /// The file involved.
    #[must_use]
    pub fn path(&self) -> &Path {
        match &*self.kind {
            IconErrorKind::Io { path, .. }
            | IconErrorKind::Measure { path, .. }
            | IconErrorKind::Overrides { path, .. } => path,
        }
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for IconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            IconErrorKind::Io { path, source } => {
                write!(f, "failed to read {}: {source}", path.display())
            }
            IconErrorKind::Measure { path, message } => {
                write!(f, "cannot measure icon {}: {message}", path.display())
            }
            IconErrorKind::Overrides { path, source } => {
                write!(f, "invalid icon overrides {}: {source}", path.display())
            }
        }
    }
}

impl Error for IconError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            IconErrorKind::Io { source, .. } => Some(source),
            IconErrorKind::Overrides { source, .. } => Some(source),
            IconErrorKind::Measure { .. } => None,
        }
    }
}

/// Hand corrections for one icon; set fields replace the measured values.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct IconOverride {
    /// Replacement `viewBox`.
    pub view_box: Option<[f64; 4]>,
    /// Replacement footprint center.
    pub anchor: Option<[f64; 2]>,
    /// Replacement footprint width.
    pub footprint_width: Option<f64>,
}

/// Where an icon's footprint lies inside its SVG, in `viewBox` units.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct IconGeometry {
    /// The SVG's `viewBox` as `[x, y, width, height]`.
    pub view_box: [f64; 4],
    /// Footprint center on the floor.
    pub anchor: [f64; 2],
    /// Distance between the footprint's left and right floor corners.
    pub footprint_width: f64,
}

/// A directory of SVG icons.
///
/// An icon pack directory: `<dir>/svg/**/*.svg` (or `<dir>/**/*.svg` without an `svg/`
/// folder), keyed by path below that folder without the extension. Icons are measured when
/// they are first asked for, so opening a large pack is cheap.
#[derive(Debug, Clone)]
pub struct IconDir {
    dir: PathBuf,
    files: BTreeMap<String, PathBuf>,
    overrides: BTreeMap<String, IconOverride>,
}

impl IconDir {
    /// Scan `dir` for icons and read `<dir>.overrides.json` if it exists.
    ///
    /// # Errors
    ///
    /// Returns [`IconError`] if the directory or the overrides file cannot be read.
    pub fn open(dir: &Path) -> Result<Self, IconError> {
        let svg_root = if dir.join("svg").is_dir() {
            dir.join("svg")
        } else {
            dir.to_path_buf()
        };
        let mut files = BTreeMap::new();
        collect_svgs(&svg_root, &svg_root, &mut files)?;
        let overrides = match dir.file_name() {
            Some(name) => {
                let mut file = name.to_os_string();
                file.push(".overrides.json");
                read_overrides(&dir.with_file_name(file))?
            }
            None => BTreeMap::new(),
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            files,
            overrides,
        })
    }

    /// The pack directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Enumerate icon keys in lexical order without rasterizing the artwork.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// Number of icons in the pack.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether the pack has no icons.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Find the icon for a D2 `icon:` value, as [`IconPack::lookup`] does. Returns its key and
    /// SVG file.
    #[must_use]
    pub fn lookup(&self, name: &str) -> Option<(&str, &Path)> {
        lookup_key(&self.files, name).map(|(key, path)| (key, path.as_path()))
    }

    /// Measure the icon stored under `key`, with any override applied. Its `file` is relative to
    /// the pack directory.
    ///
    /// # Errors
    ///
    /// Returns [`IconError`] if the key is unknown or the SVG cannot be read or measured.
    pub fn entry(&self, key: &str) -> Result<IconEntry, IconError> {
        let path = self
            .files
            .get(key)
            .ok_or_else(|| IconError::measure(self.dir.join(key), "no such icon".to_owned()))?;
        let data = std::fs::read(path).map_err(|source| IconError::io(path.clone(), source))?;
        let mut geometry =
            measure_svg(&data).map_err(|message| IconError::measure(path.clone(), message))?;
        if let Some(fix) = self.overrides.get(key) {
            geometry.view_box = fix.view_box.unwrap_or(geometry.view_box);
            geometry.anchor = fix.anchor.unwrap_or(geometry.anchor);
            geometry.footprint_width = fix.footprint_width.unwrap_or(geometry.footprint_width);
        }
        let file = path.strip_prefix(&self.dir).unwrap_or(path);
        Ok(IconEntry {
            file: file
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            view_box: geometry.view_box.map(round4),
            anchor: geometry.anchor.map(round4),
            footprint_width: round4(geometry.footprint_width),
        })
    }

    /// Measure every icon into a manifest (for the wasm module, which cannot read directories).
    /// Icons that cannot be measured are left out and returned with their errors.
    #[must_use]
    pub fn to_pack(&self) -> (IconPack, Vec<IconError>) {
        let mut pack = IconPack {
            name: self
                .dir
                .file_name()
                .map_or_default(|n| n.to_string_lossy().into_owned()),
            ..IconPack::default()
        };
        let mut skipped = Vec::new();
        for key in self.files.keys() {
            match self.entry(key) {
                Ok(entry) => {
                    pack.icons.insert(key.clone(), entry);
                }
                Err(err) => skipped.push(err),
            }
        }
        (pack, skipped)
    }
}

/// Measurements are only good to about a raster pixel; keep manifests readable.
fn round4(value: f64) -> f64 {
    (value * 1e4).round() / 1e4
}

fn collect_svgs(
    root: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, PathBuf>,
) -> Result<(), IconError> {
    let io = |source| IconError::io(dir.to_path_buf(), source);
    let mut entries = std::fs::read_dir(dir)
        .map_err(io)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(io)?;
    entries.sort_by_key(std::fs::DirEntry::path);
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_svgs(root, &path, files)?;
        } else if path.extension().is_some_and(|ext| ext == "svg") {
            let key = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .with_extension("")
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            files.insert(key, path);
        }
    }
    Ok(())
}

fn read_overrides(path: &Path) -> Result<BTreeMap<String, IconOverride>, IconError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(source) => {
            return Err(IconError::io(path.to_path_buf(), source));
        }
    };
    serde_json::from_str(&text).map_err(|source| IconError::overrides(path.to_path_buf(), source))
}

/// Rasterize an isometric icon and measure its footprint (see the module docs).
///
/// # Errors
///
/// Returns a message if the SVG cannot be parsed or rendered, or draws nothing opaque.
pub fn measure_svg(data: &[u8]) -> Result<IconGeometry, String> {
    let view_box = view_box(data)?;
    let tree = usvg::Tree::from_data(data, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|e| e.to_string())?;
    let size = tree.size();
    let scale = f32::from(RASTER_WIDTH) / size.width();
    let height = (size.height() * scale).ceil().to_u32();
    let mut pixmap =
        tiny_skia::Pixmap::new(u32::from(RASTER_WIDTH), height).ok_or("icon has no area")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let outline = Outline::new(&pixmap).ok_or("icon draws nothing opaque")?;
    let (lx, ly) = outline.lowest_near(outline.left, true);
    let (rx, ry) = outline.lowest_near(outline.right, false);
    let [vx, vy, vw, vh] = view_box;
    let sx = vw / f64::from(pixmap.width());
    let sy = vh / f64::from(pixmap.height());
    Ok(IconGeometry {
        view_box,
        anchor: [
            vx + f64::from(lx.saturating_add(rx)) / 2.0 * sx,
            vy + f64::from(ly.saturating_add(ry)) / 2.0 * sy,
        ],
        footprint_width: f64::from(rx.saturating_sub(lx)) * sx,
    })
}

/// Opaque pixels of a rendered icon.
struct Outline<'a> {
    pixmap: &'a tiny_skia::Pixmap,
    /// Leftmost opaque column.
    left: u32,
    /// One past the rightmost opaque column.
    right: u32,
}

impl<'a> Outline<'a> {
    fn new(pixmap: &'a tiny_skia::Pixmap) -> Option<Self> {
        let mut columns =
            (0..pixmap.width()).filter(|&x| (0..pixmap.height()).any(|y| opaque(pixmap, x, y)));
        let left = columns.next()?;
        let right = columns.next_back().unwrap_or(left).saturating_add(1);
        Some(Self {
            pixmap,
            left,
            right,
        })
    }

    /// The lowest opaque pixel within [`EDGE_BAND`] columns inwards from `edge` (a column index
    /// when `from_left`, else one past one). The returned x is `edge` itself.
    fn lowest_near(&self, edge: u32, from_left: bool) -> (u32, u32) {
        let columns: Vec<u32> = if from_left {
            (edge..edge.saturating_add(EDGE_BAND)).collect()
        } else {
            (edge.saturating_sub(EDGE_BAND)..edge).collect()
        };
        let lowest = columns
            .into_iter()
            .filter(|&x| x < self.pixmap.width())
            .filter_map(|x| {
                (0..self.pixmap.height())
                    .rev()
                    .find(|&y| opaque(self.pixmap, x, y))
            })
            .max()
            .unwrap_or(0);
        (edge, lowest)
    }
}

fn opaque(pixmap: &tiny_skia::Pixmap, x: u32, y: u32) -> bool {
    pixmap
        .pixel(x, y)
        .is_some_and(|p| p.alpha() >= ALPHA_THRESHOLD)
}

/// The root element's `viewBox`, or `0 0 width height` without one.
fn view_box(data: &[u8]) -> Result<[f64; 4], String> {
    let text = std::str::from_utf8(data).map_err(|e| e.to_string())?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    let doc = roxmltree::Document::parse_with_options(text, options).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    let numbers = |value: &str| -> Vec<f64> {
        value
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect()
    };
    if let Some([x, y, w, h]) = root
        .attribute("viewBox")
        .map(numbers)
        .and_then(|v| <[f64; 4]>::try_from(v).ok())
    {
        return Ok([x, y, w, h]);
    }
    let length = |name: &str| -> Option<f64> {
        let value = root.attribute(name)?;
        value
            .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%')
            .trim()
            .parse()
            .ok()
    };
    match (length("width"), length("height")) {
        (Some(w), Some(h)) => Ok([0.0, 0.0, w, h]),
        _ => Err("SVG has neither a viewBox nor a width and height".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 200 × 200 cube whose floor corners are (20, 120) and (180, 120) and whose front corner
    /// is (100, 166).
    const CUBE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200">
        <path fill="#4a90d9" d="M20 60 100 14 180 60 180 120 100 166 20 120Z"/>
    </svg>"##;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1.0
    }

    #[test]
    fn measures_a_cube_footprint() {
        let g = measure_svg(CUBE.as_bytes()).unwrap();
        assert_eq!(g.view_box, [0.0, 0.0, 200.0, 200.0]);
        assert!(close(g.anchor[0], 100.0), "{g:?}");
        assert!(close(g.anchor[1], 120.0), "{g:?}");
        assert!(close(g.footprint_width, 160.0), "{g:?}");
    }

    #[test]
    fn measures_in_view_box_units() {
        let svg = CUBE.replace(
            r#"viewBox="0 0 200 200""#,
            r#"viewBox="0 0 200 200" width="50" height="50""#,
        );
        let g = measure_svg(svg.as_bytes()).unwrap();
        assert!(close(g.anchor[1], 120.0), "{g:?}");
        assert!(close(g.footprint_width, 160.0), "{g:?}");
    }

    #[test]
    fn blank_icons_are_rejected() {
        let blank = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"/>"#;
        assert!(measure_svg(blank.as_bytes()).is_err());
    }

    #[test]
    fn icon_dir_scans_looks_up_and_applies_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("pack");
        std::fs::create_dir_all(pack.join("svg/k8s/v6")).unwrap();
        std::fs::write(pack.join("svg/k8s/pod.svg"), CUBE).unwrap();
        std::fs::write(pack.join("svg/k8s/v6/pod.svg"), CUBE).unwrap();
        std::fs::write(pack.join("svg/k8s/readme.txt"), "").unwrap();
        std::fs::write(
            tmp.path().join("pack.overrides.json"),
            r#"{"k8s/v6/pod": {"footprintWidth": 42}}"#,
        )
        .unwrap();

        let dir = IconDir::open(&pack).unwrap();
        assert_eq!(dir.len(), 2);
        assert!(!dir.is_empty());
        assert_eq!(dir.dir(), pack);
        assert_eq!(dir.names().collect::<Vec<_>>(), ["k8s/pod", "k8s/v6/pod"]);
        assert!(dir.entry("nothing").is_err());
        assert_eq!(dir.lookup("pod").unwrap().0, "k8s/pod");

        let entry = dir.entry("k8s/pod").unwrap();
        assert_eq!(entry.file, "svg/k8s/pod.svg");
        assert!(close(entry.footprint_width, 160.0));
        assert!((dir.entry("k8s/v6/pod").unwrap().footprint_width - 42.0).abs() < 1e-9);

        let (manifest, skipped) = dir.to_pack();
        assert!(skipped.is_empty());
        assert_eq!(manifest.name, "pack");
        assert_eq!(manifest.icons.len(), 2);
    }
}
