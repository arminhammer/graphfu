//! The `graph-layout` command-line tool.

#[cfg(not(target_arch = "wasm32"))]
mod cli;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    cli::main()
}

/// The CLI is native-only; on wasm the library's JS bindings are the entry point.
#[cfg(target_arch = "wasm32")]
fn main() {}
