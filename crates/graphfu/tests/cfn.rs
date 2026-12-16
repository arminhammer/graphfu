//! Cucumber BDD test runner for the `cfn` input: the templates `cdk synth` writes for the
//! TypeScript apps of aws-samples/aws-cdk-examples (`fixtures/cloudformation`).

#[path = "cfn/steps/mod.rs"]
mod steps;

use cucumber::World as _;

#[tokio::main]
async fn main() {
    steps::StackWorld::cucumber()
        .fail_on_skipped()
        .filter_run_and_exit("tests/cfn/features", |feature, _, scenario| {
            !(feature.tags.iter().chain(&scenario.tags)).any(|t| t == "todo")
        })
        .await;
}
