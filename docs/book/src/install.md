# Install

## Prebuilt binaries

> **Note:** binaries are published with tagged releases. No release with binaries has been tagged yet, so until the next tagged release the one-liners below will fail to download. Use [from source](#from-source) for now.

**Linux (x86_64) and macOS (Apple Silicon and Intel):**

```bash
curl -fsSL https://raw.githubusercontent.com/Suvrakar/glide/main/install.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/Suvrakar/glide/main/install.ps1 | iex
```

What the scripts do:

1. Pick the archive for your OS and CPU (`glide-<target>.tar.gz`, or `.zip` on Windows) from the latest GitHub release.
2. Download it and the release's `SHA256SUMS`, and refuse to install if the hash doesn't match.
3. Install `glide` to `~/.local/bin` (override with `GLIDE_INSTALL_DIR`), or `%LOCALAPPDATA%\glide\bin` on Windows, which is added to your user PATH.

The checksum check protects against corrupted or truncated downloads, not against a compromised release: `SHA256SUMS` comes from the same GitHub release as the archive.

They never use sudo or administrator rights. Other options:

| Variable | Effect |
|---|---|
| `GLIDE_VERSION=v0.2.0` | install a specific tag instead of the latest release |
| `GLIDE_INSTALL_DIR=...` | install somewhere else |
| `GLIDE_INSTALL_DRY_RUN=1` (or `install.sh --dry-run`) | print the URLs and target path, download nothing |

When piping to `sh`, pass flags with `sh -s -- --dry-run`. You can of course download the script, read it and run it locally instead.

Release assets:

| Target | Archive |
|---|---|
| Linux x86_64 | `glide-x86_64-unknown-linux-gnu.tar.gz` |
| Windows x86_64 | `glide-x86_64-pc-windows-msvc.zip` |
| macOS Apple Silicon | `glide-aarch64-apple-darwin.tar.gz` |
| macOS Intel | `glide-x86_64-apple-darwin.tar.gz` |

**Linux runtime libraries.** The Linux binary is built on Ubuntu 24.04, so it needs glibc 2.39 or newer, plus `libxdo3 libpipewire-0.3-0t64 libgbm1 libwayland-client0 libxcb1` (Debian/Ubuntu names). For `glide mcp` confirmation dialogs, also install `zenity`. On older or non-Debian distributions, build from source.

**macOS.** The binaries are not signed or notarized yet. Files downloaded by `curl` are not quarantined, but if you download an archive in a browser, macOS may block it; remove the quarantine flag with `xattr -d com.apple.quarantine ./glide`. macOS will ask you to grant Screen Recording and Accessibility permissions to your terminal the first time Glide captures the screen or sends input.

## From source

Requires **Rust 1.94.1+** (install via <https://rustup.rs>).

Linux build dependencies (Debian/Ubuntu):

```bash
sudo apt-get install -y pkg-config libxcb1-dev libxrandr-dev libdbus-1-dev libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libxdo-dev libxi-dev libxtst-dev clang
```

Then:

```bash
cargo install --locked --git https://github.com/Suvrakar/glide glide-agent
```

This installs the `glide` binary into `~/.cargo/bin`.

## Check it works

```bash
glide --version
glide --dry-run key ctrl+s   # prints the action as JSON, touches nothing
```
