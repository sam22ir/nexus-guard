# Repository Guidelines

Read first: `README.md`, `CONTEXT.md` (words and rules), `SECURITY.md` (threat model), `docs/DECISIONS.md` and `docs/v1-rust-plan.md` (plan, what is and is not verified). Where a doc and the code disagree, the code and its tests are right and the doc is a bug to fix.

## Project structure

- `nexus-rs/` is the product: one Cargo workspace.
  - `crates/nexus-core`: accounts, policy, audit log, config folder, secrets (keychain), the service catalog. No network code.
  - `crates/nexus-mcp`: the local MCP server (`axum` and `rmcp`) and the upstream client.
  - `crates/nexus-auth`: sign-in flows and token refresh.
  - `crates/nexus-app`: the one `nexus` binary. `nexus serve` is the server; no arguments opens the iced control panel. Also agent connect, the login service and update checks.
  - `packaging/`: unsigned bundle and smoke-test scripts, icons.
- `docs/`: plan, decisions, manual tests, screenshots. `docs/old-app/` is history of the earlier Node and Tauri app; do not update it.
- `nexus guard website/`: a separate Vite and Cloudflare site with its own `package.json`.
- `.github/`: CI and Dependabot. `release.yml` is stale and is replaced by hand (see `docs/release-workflow-draft.md`).

`.nexus/` and any local config are ignored by Git. Never commit keys, tokens, passwords or audit data.

## Build, test and run

Run from `nexus-rs/`:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features nexus-app/demo -- -D warnings
cargo test --workspace
cargo run -p nexus-app                     # control panel
cargo run -p nexus-app -- serve            # server in the foreground
NEXUS_CONFIG_DIR=/tmp/nexus-demo cargo run -p nexus-app --features demo -- --demo   # panel with fakes
```

Set `CARGO_TARGET_DIR` to a folder outside the repository if you share builds; a build takes several GB. Do not create `target/` inside a worktree you will clean up.

CI (`.github/workflows/ci.yml`) runs fmt, clippy with warnings denied, and the tests on Linux, macOS and Windows. Windows treats warnings as errors too: put unix-only items and imports inside `#[cfg(unix)]`.

## Coding style

- Rust 2024, `rust-version` 1.88, `unsafe_code = "forbid"` for the whole workspace. Use the existing `rustfmt` style; two spaces in Markdown; kebab-case for new documentation files.
- iced is pinned to 0.14.0 with the software renderer (`tiny-skia`) only. Do not enable `wgpu`.
- Keep security decisions in `nexus-core` (`policy`, `gateway`) and `nexus-auth` (`policy`). The UI shows decisions; it never makes them or copies the rules.
- Decisions are `allow` or `block`. There is no approval step.
- No secret-holding type prints its value: the types in `nexus-auth` have neither `Debug` nor `Display` (a compile-time test enforces it), and `Secret` in `nexus-core` prints `[redacted]`. Nexus's own error text (transport and protocol errors) is fixed wording chosen by case that never repeats a path, a token, the client library's words or an address with a query; a provider's tool output, including its own tool error text (`isError`), is passed on with the token redacted.

## Testing rules

- Tests use temporary folders, the in-memory secret store, fake providers on 127.0.0.1 and fake service managers. A test must never write to, or read from, the real home, `~/.claude*`, `~/.codex`, `~/.config/opencode`, `~/.cursor`, `~/.gemini`, `~/.config/systemd`, `~/Library/LaunchAgents`, the real config folder or the real keychain. `nexus-app`'s `guard` module panics in tests if one tries.
- Put tests beside the code they cover (`src/tests/` in `nexus-app`, `tests/` in the other crates). Cover isolation, write blocking, refusal before any provider call, and secret-free output whenever you touch those areas.
- Test secrets are obvious fakes. No real token, key or personal address in a test, snapshot, doc or log.
- Tests that need something real (a real keychain, a real provider) are `#[ignore]` or are manual steps in `docs/m3-manual-test.md` and `docs/m5-manual-test.md`.

## Commits and pull requests

Use short imperative subjects, for example `Block unapproved provider writes`. A pull request explains the user-visible change, lists the verification commands you ran, links the related docs or issues, and includes screenshots (`docs/ui-screenshots`) for UI changes. Call out any security or configuration impact clearly. Do not change `.github/workflows/release.yml` or add signing keys, tags or releases in an ordinary change.
