set shell := ["bash", "-euo", "pipefail", "-c"]

fmt:
    cargo fmt --all -- --check

lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

test:
    cargo test --workspace --locked

test-slow:
    BDD_SLOW=1 cargo test --workspace --test features --locked

doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

ci: fmt lint test doc

corpus:
    cargo run --release --locked -- run --count 50 --timeout-secs 120 --ignore-failures

benchmark:
    cargo run --release --locked -- benchmark --manifest examples/manifest.json --presets tests/fixtures/tala-layouts --save-svgs out
