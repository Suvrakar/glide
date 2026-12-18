# Contributing to Glide

1. Install Rust via https://rustup.rs (on Linux, also install the packages listed in `.github/workflows/ci.yml`).
2. Before opening a PR, run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
3. Tests that touch the real screen or mouse are `#[ignore]`. Run them with `cargo test -- --ignored`.
4. Keep OS-specific code inside `glide-capture` / `glide-input` backends.
5. Commit style: `feat(scope): ...`, `fix(scope): ...`, `docs: ...`.
