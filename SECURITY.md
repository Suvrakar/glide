# Security Policy

Glide controls your real mouse and keyboard and sends screenshots to the model you choose, so we take security reports seriously.

## Reporting a vulnerability

**Please do not open a public issue.** Report privately through GitHub Security Advisories:

1. Go to <https://github.com/Suvrakar/glide/security/advisories/new> (repository **Security** tab → **Report a vulnerability**).
2. Describe the issue, the affected version or commit, your platform, and steps to reproduce.

Glide is maintained by volunteers; we try to acknowledge reports within a few days and will keep you updated while we work on a fix. We are happy to credit you in the advisory unless you prefer otherwise.

## Scope

Examples of what we consider vulnerabilities:

- A way for a model, an MCP client or on-screen content to make Glide perform a risky action **without** the confirmation the documentation promises (e.g. bypassing the confirmation dialog, the decline lockout or the action caps).
- API keys sent to hosts other than documented (for example `OPENAI_API_KEY` leaving `api.openai.com`).
- The Wayland portal restore token or the audit log being written with weaker permissions than documented.
- Problems in the installers or release artifacts (e.g. checksum verification that can be bypassed).

Known limitations are documented in the threat model and are not vulnerabilities by themselves: the risk heuristic is incomplete, and steps that don't match it run without asking. Better ideas for closing those gaps are very welcome as regular issues.

## Threat model

See the [Safety & threat model](https://suvrakar.github.io/glide/safety.html) page (after the docs site's first deploy) or the threat model section of the [design spec](docs/superpowers/specs/2026-12-18-glide-design.md#threat-model-v02).

## Supported versions

Glide is pre-1.0. Fixes go into `main` and the next release; older releases are not patched.
