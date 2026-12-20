## What and why

<!-- What does this change, and why? Link the issue: "Closes #123". -->

## How it was tested

<!-- Commands you ran, platforms you tried (Linux X11 / Wayland, Windows, macOS). -->

## Checklist

- [ ] `cargo fmt --all`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] Docs updated (README, `docs/book`, CHANGELOG) if behaviour changed
- [ ] If this touches safety (confirmations, limits, audit log, MCP, portal token): explained the impact above and updated the threat model if needed
- [ ] OS-specific code stays inside the `glide-capture` / `glide-input` backends
