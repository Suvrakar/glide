# Contributing to Glide

Thanks for helping! Contributions are very welcome, especially platform testing (Windows, macOS, Wayland), model providers, docs and, once v0.4 lands, example skills. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md). Security problems go through [SECURITY.md](SECURITY.md), not public issues.

## Dev setup

1. Install Rust via <https://rustup.rs>. `rust-toolchain.toml` selects stable Rust with rustfmt and clippy; the minimum supported Rust version (checked in CI) is 1.94.1.
2. **Linux:** install the build dependencies (the same list CI uses in `.github/workflows/ci.yml`):

   ```bash
   sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev \
     libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev libxi-dev libxtst-dev clang
   ```

   For `glide mcp` confirmation dialogs you also need `zenity` at runtime.

   For the optional `voice` feature (`cargo build -p glide-agent --features voice`) also install `cmake libasound2-dev`; whisper.cpp is built from source with cmake and adds about 300 MB to `target/`. Set `GGML_NATIVE=OFF` for a portable (non `-march=native`) build, as CI does. Voice tests never open the microphone or load a real model; the one test that does (`crates/glide-voice/tests/real_whisper.rs`) is `#[ignore]` and manual-only.
3. **Windows / macOS:** no extra packages are needed. On macOS, grant your terminal Screen Recording and Accessibility permissions when you first try real capture or input.
4. Build: `cargo build`. The binary is `target/debug/glide` (package `glide-agent`, in `crates/glide`).

## Running tests safely

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

These are what CI runs, and they never touch your real desktop: the agent loop is tested against a fake desktop and scripted model responses.

> [!WARNING]
> Tests marked `#[ignore]` use your **real** screen, mouse and keyboard: they move the pointer, click and type into whatever is focused. **Never run them unattended**, in a session with unsaved work, or from an automated agent. If you need them, run one at a time (`cargo test -p <crate> <test_name> -- --ignored`) while watching, with nothing important open.

Similarly, when trying the CLI by hand, prefer `glide --dry-run ...` until you know what a command will do.

## Making changes

- Keep OS-specific code inside the `glide-capture` / `glide-input` backends (and `glide-portal` for Wayland).
- Anything that changes safety behaviour (confirmations, the risk heuristic, limits, the audit log, MCP handling, the portal token) should explain its impact in the PR and update the threat model in `docs/superpowers/specs/2026-12-18-glide-design.md` and `docs/book/src/safety.md`.
- User-visible changes: update the README, the docs in `docs/book` and `CHANGELOG.md`.
- Docs site: `mdbook serve docs/book` (install with `cargo install mdbook --locked --version 0.4.52`).

## Commit style

Conventional commits: `feat(scope): ...`, `fix(scope): ...`, `docs: ...`, `ci: ...`, `test(scope): ...`, `refactor(scope): ...`. The scope is usually a crate without the `glide-` prefix (`fix(mcp): ...`, `feat(capture): ...`). Keep commits focused; explain the *why* in the body.

## Good first issues

Look for issues labelled [`good first issue`](https://github.com/Suvrakar/glide/labels/good%20first%20issue). Good places to start without deep context:

- **Platform testing:** try Glide on your OS/desktop (especially Wayland desktops other than GNOME, Windows and macOS) and report what works with the bug report template.
- **Docs:** fix unclear steps in the README or `docs/book`, add provider setup notes.
- **Key names and error messages:** small, well-tested changes in `glide-core` / the CLI.
- **Model providers:** compatibility notes or fixes for OpenAI-compatible servers.

If you want to take something bigger, open an issue first so we can agree on the approach. The full design is in [`docs/superpowers/specs`](docs/superpowers/specs).

## Releases (maintainers)

Pushing a `v*` tag runs `.github/workflows/release.yml`, which builds Linux, Windows and macOS binaries, writes `SHA256SUMS` and creates the GitHub Release that `install.sh` / `install.ps1` download from. Tags containing `-` (e.g. `v0.2.0-rc.1`) are marked as pre-releases, which the installers' "latest" lookup skips.

The docs site is deployed by `.github/workflows/docs.yml` on pushes to `main`. This requires **Settings → Pages → Build and deployment → Source: GitHub Actions** in the repository; without it the deploy job fails.
