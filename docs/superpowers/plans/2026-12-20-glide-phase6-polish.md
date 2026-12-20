# Glide Phase 6 (Polish) Implementation Plan

**Goal:** make Glide easy to install and contribute to: tagged releases with prebuilt binaries, one-line installers, a docs site and contributor templates. No Rust code changes.

## Decisions

- **Hand-written release workflow, not cargo-dist.** We need Linux system packages (`libpipewire-0.3-dev`, `libxdo-dev`, ...) installed before the build, a custom archive layout (both LICENSE files + README) and a plain `SHA256SUMS` file that our own `install.sh`/`install.ps1` verify. cargo-dist can do most of this, but it generates a large workflow plus its own installers and adds a `[workspace.metadata.dist]` section we would then have to keep in sync with its versions. A ~100-line workflow that mirrors `ci.yml` is easier to read and review.
- Release actions pinned to major versions, matching `ci.yml` (`actions/checkout@v4`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`), plus `actions/upload-artifact@v4`, `actions/download-artifact@v4` and `softprops/action-gh-release@v2`.
- mdBook pinned to `0.4.52` (installed from the release tarball in CI).

## Tasks

1. **Release workflow** — `.github/workflows/release.yml`.
   On `push: tags: ["v*"]`: matrix build (`x86_64-unknown-linux-gnu` on ubuntu-24.04 with ci.yml's apt deps, `x86_64-pc-windows-msvc` on windows-latest, `aarch64-apple-darwin` on macos-latest, `x86_64-apple-darwin` cross-compiled on macos-latest, since Intel macOS runners are being retired) with `cargo build --release --locked -p glide-agent --target <t>`; package `glide-<target>.tar.gz` / `.zip` containing `glide[.exe]`, `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE`, `README.md`; a `release` job downloads all archives, writes `SHA256SUMS` and creates the GitHub Release.
   *Check:* YAML parses (`python3 -c 'import yaml; ...'`).
2. **Installers** — `install.sh`, `install.ps1`, README install section.
   `install.sh`: POSIX sh, `set -eu`, detect OS/arch → target, curl or wget, download archive + `SHA256SUMS` from `releases/latest/download/`, verify with `sha256sum`/`shasum -a 256`, install to `${GLIDE_INSTALL_DIR:-$HOME/.local/bin}`, PATH hint, never sudo; `--dry-run` / `GLIDE_INSTALL_DRY_RUN=1` prints the URLs and target dir without network; `GLIDE_INSTALL_OS`/`GLIDE_INSTALL_ARCH` overrides for testing. `install.ps1`: download zip + SHA256SUMS, `Get-FileHash`, extract to `$env:LOCALAPPDATA\glide\bin`, add to user PATH.
   *Check:* `sh -n install.sh`; `shellcheck` if installed; dry run with `GLIDE_INSTALL_OS=Linux GLIDE_INSTALL_ARCH=x86_64` prints `.../releases/latest/download/glide-x86_64-unknown-linux-gnu.tar.gz`.
3. **Docs site** — `docs/book/` (`book.toml`, `src/SUMMARY.md`, pages: Introduction, Install, Quickstart, Providers & config, Safety & threat model, MCP, Wayland, Skills (placeholder), Contributing) and `.github/workflows/docs.yml` (build on PRs touching docs, deploy to Pages on push to main with `actions/configure-pages@v5`, `actions/upload-pages-artifact@v3`, `actions/deploy-pages@v4`).
   *Check:* `mdbook build docs/book` (or verify every SUMMARY link exists); YAML parses.
4. **Contributor experience** — `.github/ISSUE_TEMPLATE/{bug_report.yml,feature_request.yml,config.yml}`, `.github/PULL_REQUEST_TEMPLATE.md`, `CONTRIBUTING.md` (dev setup, safe testing, commit style, good first issues), `SECURITY.md`, `CODE_OF_CONDUCT.md` (Contributor Covenant 2.1 by link + summary).
   *Check:* YAML parses.
5. **README accuracy** — install one-liners with "binaries appear with the next tagged release", docs link "(after first deploy)", roadmap row for v1.0 updated honestly.

## Final verification

- `cargo test --workspace` passes (no Rust changes).
- All `.github/**/*.yml` parse.
- `sh -n install.sh`, dry-run output correct.
- `mdbook build docs/book` if available.
