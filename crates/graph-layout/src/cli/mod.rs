//! The `graph-layout` command line.

mod benchmark;
mod calibrate;
mod compare_html;
mod eval;
mod icon;
mod layout;
mod raster;

use anyhow::Result;
use clap::{Parser, Subcommand};

/// Lay out D2 diagrams, draw isometric icons, and evaluate layouts against other engines.
#[derive(Debug, Parser)]
#[command(name = "graph-layout", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Lay out a D2 diagram and write SVG (or geometry JSON).
    Layout(Box<layout::LayoutArgs>),
    /// Draw isometric icons: compute modules with artwork, containers, hosts or catalog shapes.
    Icon(icon::IconArgs),
    #[command(flatten)]
    Eval(eval::Command),
}

/// Parse the command line and run the chosen command.
pub(crate) fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Layout(args) => layout::run(&args),
        Command::Icon(args) => icon::run(args),
        Command::Eval(command) => eval::run(command),
    }
}
