# Contributing

Contributions are very welcome, especially platform testing (Windows, macOS, Wayland), model providers and example skills (see [Skills](skills.md)).

The full guide is [CONTRIBUTING.md](https://github.com/Suvrakar/glide/blob/main/CONTRIBUTING.md) in the repository. In short:

1. Install Rust via <https://rustup.rs>. On Linux, install the build dependencies:

   ```bash
   sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev libxi-dev libxtst-dev clang
   ```

2. Before opening a PR, run:

   ```bash
   cargo fmt --all
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

3. Tests marked `#[ignore]` touch your **real** screen, mouse and keyboard. Never run `cargo test -- --ignored` unattended or while other work is open on screen.
4. Keep OS-specific code inside the `glide-capture` / `glide-input` backends.
5. Commit style: `feat(scope): ...`, `fix(scope): ...`, `docs: ...`.

The design is in [`docs/superpowers/specs`](https://github.com/Suvrakar/glide/tree/main/docs/superpowers/specs). Security issues: see [SECURITY.md](https://github.com/Suvrakar/glide/blob/main/SECURITY.md). Please follow the [Code of Conduct](https://github.com/Suvrakar/glide/blob/main/CODE_OF_CONDUCT.md).

## Working on these docs

The site is built with [mdBook](https://rust-lang.github.io/mdBook/) from `docs/book`:

```bash
cargo install mdbook --locked --version 0.4.52
mdbook serve docs/book   # http://localhost:3000
```
