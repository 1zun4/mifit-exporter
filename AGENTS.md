# mifit-exporter

Rust CLI and library for exporting Mi Fit / Zepp Life scale readings via Xiaomi OAuth.

- Use synthetic test fixtures only; never commit credentials or personal readings.
- Verify with `cargo fmt --all --check && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo test --locked --workspace`.
