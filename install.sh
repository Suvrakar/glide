#!/bin/sh
# Glide installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/Suvrakar/glide/main/install.sh | sh
#
# Downloads the latest release binary for this machine, verifies it against the
# release's SHA256SUMS and installs it to ~/.local/bin (or $GLIDE_INSTALL_DIR).
# Never uses sudo.
#
# Options / environment:
#   --dry-run, GLIDE_INSTALL_DRY_RUN=1   print what would be downloaded and where it
#                                        would go, without touching the network or disk
#   GLIDE_INSTALL_DIR                    install directory (default: ~/.local/bin)
#   GLIDE_VERSION                        release tag to install, e.g. v0.2.0 (default: latest)
#   GLIDE_INSTALL_OS, GLIDE_INSTALL_ARCH override `uname -s` / `uname -m` (for testing)

set -eu

REPO="Suvrakar/glide"

say() { printf '%s\n' "$*"; }
err() { printf 'glide-install: error: %s\n' "$*" >&2; exit 1; }

dry_run="${GLIDE_INSTALL_DRY_RUN:-0}"
for arg in "$@"; do
    case "$arg" in
        --dry-run) dry_run=1 ;;
        -h | --help)
            say "usage: install.sh [--dry-run]"
            say "env: GLIDE_INSTALL_DIR (default ~/.local/bin), GLIDE_VERSION (default latest),"
            say "     GLIDE_INSTALL_DRY_RUN=1, GLIDE_INSTALL_OS, GLIDE_INSTALL_ARCH"
            exit 0
            ;;
        *) err "unknown option: $arg" ;;
    esac
done

os="${GLIDE_INSTALL_OS:-$(uname -s)}"
arch="${GLIDE_INSTALL_ARCH:-$(uname -m)}"

case "$os" in
    Linux | linux) os_part="unknown-linux-gnu" ;;
    Darwin | darwin | macos) os_part="apple-darwin" ;;
    *) err "unsupported OS '$os' (Windows: use install.ps1; others: build from source)" ;;
esac

case "$arch" in
    x86_64 | amd64) arch_part="x86_64" ;;
    arm64 | aarch64) arch_part="aarch64" ;;
    *) err "unsupported CPU architecture '$arch' (build from source instead)" ;;
esac

target="${arch_part}-${os_part}"
case "$target" in
    x86_64-unknown-linux-gnu | aarch64-apple-darwin | x86_64-apple-darwin) ;;
    *) err "no prebuilt binary for $target yet (build from source: see the README)" ;;
esac

asset="glide-${target}.tar.gz"
version="${GLIDE_VERSION:-latest}"
case "$version" in
    latest) ;;
    v[0-9]*)
        case "$version" in
            *[!A-Za-z0-9.+-]*) err "invalid GLIDE_VERSION '$version' (expected a tag like v0.2.0)" ;;
        esac
        ;;
    *) err "invalid GLIDE_VERSION '$version' (expected a tag like v0.2.0, or 'latest')" ;;
esac
if [ "$version" = "latest" ]; then
    base_url="https://github.com/${REPO}/releases/latest/download"
else
    base_url="https://github.com/${REPO}/releases/download/${version}"
fi
install_dir="${GLIDE_INSTALL_DIR:-${HOME}/.local/bin}"

if [ "$dry_run" = "1" ]; then
    say "target:      $target"
    say "download:    ${base_url}/${asset}"
    say "checksums:   ${base_url}/SHA256SUMS"
    say "install to:  ${install_dir}/glide"
    exit 0
fi

if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL --proto '=https' --tlsv1.2 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q --https-only -O "$2" "$1"; }
else
    err "need curl or wget"
fi

if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
    err "need sha256sum or shasum to verify the download"
fi

tmp="$(mktemp -d 2>/dev/null || mktemp -d -t glide-install)"
staged=""
cleanup() {
    rm -rf "$tmp"
    if [ -n "$staged" ]; then rm -f "$staged"; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

say "Downloading ${asset} ..."
fetch "${base_url}/${asset}" "${tmp}/${asset}" || err "download failed: ${base_url}/${asset} (has a release been published yet?)"
fetch "${base_url}/SHA256SUMS" "${tmp}/SHA256SUMS" || err "download failed: ${base_url}/SHA256SUMS"

expected="$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1 }' "${tmp}/SHA256SUMS")"
[ -n "$expected" ] || err "${asset} is not listed in SHA256SUMS"
actual="$(sha256 "${tmp}/${asset}")"
[ "$expected" = "$actual" ] || err "checksum mismatch for ${asset}: expected ${expected}, got ${actual}"
say "Checksum OK."

tar -xzf "${tmp}/${asset}" -C "$tmp"
mkdir -p "$install_dir"
# Copy to a temp name then rename, so a running glide is never half-overwritten.
staged="${install_dir}/.glide.tmp.$$"
cp "${tmp}/glide-${target}/glide" "$staged"
chmod 755 "$staged"
mv -f "$staged" "${install_dir}/glide"
staged=""

say "Installed glide to ${install_dir}/glide"
"${install_dir}/glide" --version 2>/dev/null || true

case ":${PATH}:" in
    *":${install_dir}:"*) ;;
    *)
        say ""
        say "${install_dir} is not on your PATH. Add it, e.g.:"
        say "  echo 'export PATH=\"${install_dir}:\$PATH\"' >> ~/.profile   # then open a new shell"
        ;;
esac

if [ "$os_part" = "unknown-linux-gnu" ]; then
    say ""
    say "Linux notes: the binary is built on Ubuntu 24.04 (glibc 2.39+) and links libxdo,"
    say "libpipewire-0.3, libgbm, libwayland-client and libxcb. If it fails to start, install them"
    say "(Debian/Ubuntu: libxdo3 libpipewire-0.3-0t64 libgbm1 libwayland-client0 libxcb1) or build"
    say "from source. glide mcp confirmations need zenity. Wayland: https://github.com/${REPO}#wayland"
fi
