//! Cucumber BDD test runner for the `graphfu` command line.

#[path = "cli/steps/mod.rs"]
mod steps;

use cucumber::World as _;

#[tokio::main]
async fn main() {
    steps::CliWorld::cucumber()
        .fail_on_skipped()
        .filter_run_and_exit("tests/cli/features", |feature, _, scenario| {
            !(feature.tags.iter().chain(&scenario.tags)).any(|t| t == "todo")
        })
        .await;
}
