//! Evaluation tooling for graph layouts.
//!
//! - [`analyzer`]: a universal SVG layout quality analyzer (GEG metrics, geometric defects and
//!   diagram aesthetics) for D2, Graphviz, Mermaid and arbitrary SVGs.
//! - [`corpus`]: a deterministic D2 diagram corpus generator, manifest manager and multi-engine
//!   `d2` renderer used to benchmark the engine against the D2 layout engines.

pub mod analyzer;
pub mod corpus;
pub mod num;
pub mod suite;
