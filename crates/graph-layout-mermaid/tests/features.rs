//! Cucumber BDD test runner for `graph-layout-mermaid`: flowcharts read and drawn.

mod steps;

use cucumber::World as _;

#[tokio::main]
async fn main() {
    steps::DiagramWorld::cucumber()
        .fail_on_skipped()
        .filter_run_and_exit("tests/features", |feature, _, scenario| {
            !(feature.tags.iter().chain(&scenario.tags)).any(|t| t == "todo")
        })
        .await;
}
