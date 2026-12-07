//! Cucumber BDD test runner for the `k8s` input: real Helm charts, rendered by Helm.

#[path = "k8s/steps/mod.rs"]
mod steps;

use cucumber::World as _;

#[tokio::main]
async fn main() {
    steps::ChartWorld::cucumber()
        .fail_on_skipped()
        .filter_run_and_exit("tests/k8s/features", |feature, _, scenario| {
            !(feature.tags.iter().chain(&scenario.tags)).any(|t| t == "todo")
        })
        .await;
}
