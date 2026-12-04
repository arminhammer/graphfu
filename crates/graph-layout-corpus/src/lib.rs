#![warn(missing_docs)]
//! Deterministic D2 diagram corpus generator and multi-engine SVG renderer.
//!
//! Generates progressively complex, cross-engine-valid D2 diagrams under
//! `diagrams/<id>.d2`, writes a replayable `manifest.json` capturing graph
//! metrics and exact `d2` CLI flags, and renders SVGs under `svgs/` across
//! `dagre`, all five `elk` algorithms, and `tala`.
//!
//! # Example
//!
//! ```no_run
//! use std::path::PathBuf;
//! use graph_layout_corpus::{GenerateConfig, ProcessD2Runner, RenderConfig, run_corpus};
//!
//! # fn main() -> Result<(), graph_layout_corpus::CorpusError> {
//! let out = PathBuf::from("examples");
//! let gen_cfg = GenerateConfig::new(&out);
//! let render_cfg = RenderConfig::new(out.join("manifest.json"));
//! let runner = ProcessD2Runner::new(&render_cfg.d2_bin);
//! let manifest = run_corpus(&gen_cfg, &render_cfg, &runner)?;
//! assert_eq!(manifest.diagrams.len(), 10);
//! # Ok(())
//! # }
//! ```

pub mod config;
pub mod d2_emit;
pub mod error;
pub mod generator;
pub mod manifest;
pub mod model;
pub mod renderer;

#[doc(inline)]
pub use config::{
    ErrorPolicy, FeatureInclusion, GenerateConfig, LayoutVariant, OutputFormat, RenderConfig,
    ThemeMode, Tier, TierBounds,
};
#[doc(inline)]
pub use d2_emit::emit_d2;
#[doc(inline)]
pub use error::CorpusError;
#[doc(inline)]
pub use generator::{compute_metrics, derive_seed, generate_diagram};
#[doc(inline)]
pub use manifest::{
    DiagramEntry, DiagramMetrics, Manifest, RenderEntry, RenderStatus, analyze_manifest,
    generate_corpus,
};
#[doc(inline)]
pub use model::{Archetype, DiagramSpec, Direction};
#[doc(inline)]
pub use renderer::{
    D2Runner, ProcessD2Runner, RenderOutcome, compute_png_scale, parse_d2raster_exceeded_dimension,
    parse_png_dimensions, parse_svg_viewbox, render_manifest, run_corpus, truncate_error,
};
