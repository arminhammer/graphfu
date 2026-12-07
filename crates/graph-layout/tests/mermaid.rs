//! Cucumber BDD test runner for the `mermaid` input: flowcharts read and drawn.

#[path = "mermaid/steps/mod.rs"]
mod steps;

use cucumber::World as _;

#[tokio::main]
async fn main() {
    steps::DiagramWorld::cucumber()
        .fail_on_skipped()
        .filter_run_and_exit("tests/mermaid/features", |feature, _, scenario| {
            !(feature.tags.iter().chain(&scenario.tags)).any(|t| t == "todo")
        })
        .await;
}
