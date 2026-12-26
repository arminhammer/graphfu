//! Readers for the input formats: each turns its text into a compound
//! [`GraphDocument`](graphfu_engine::GraphDocument) for the layout engine.
//!
//! New input formats belong here, as modules, not as crates of their own.

pub mod cfn;
pub mod d2;
pub mod k8s;
pub mod mermaid;
