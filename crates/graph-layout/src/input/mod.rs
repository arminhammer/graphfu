//! Readers for the inputs that are not D2: each turns its text into a compound
//! [`GraphDocument`](graph_layout_engine::GraphDocument) for the layout engine.
//!
//! New input formats belong here, as modules, not as crates of their own.

pub mod cfn;
pub mod k8s;
pub mod mermaid;
