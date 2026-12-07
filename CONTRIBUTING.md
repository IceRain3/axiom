# Contributing

Axiom is in early development. Focus on the smallest testable change and explain the architectural tradeoffs.

Use stable Rust. Before opening a pull request, run:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Discuss major architectural changes before implementation. Performance claims should include reproducible measurements. Contributions are licensed under MIT OR Apache-2.0 unless explicitly agreed otherwise.
