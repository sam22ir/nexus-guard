# Nexus Guard

Connect your agents once. Link your services once.

Nexus is a local bucket of services (Supabase, GitHub and 24 more), each with one or more signed-in accounts. A coding agent such as Claude Code, Codex, OpenCode, Cursor or Gemini CLI connects to Nexus once. On every call the agent names the service and the account. Nexus uses that account's credentials, enforces the rules below, and the agent never holds a key. You never sign out and back in to switch accounts.

Status: **alpha**. Everything is built and tested against fakes and temporary folders on Linux, and the tests also run in CI on macOS and Windows. It has not yet been run against real provider accounts, real agents or a real login service on any system. The steps for that are in [docs/m3-manual-test.md](docs/m3-manual-test.md) and [docs/m5-manual-test.md](docs/m5-manual-test.md). Anything an agent does outside Nexus (direct provider CLIs, MCP servers or browsers) is unmanaged, not protected.

## What it does

- **One local server, many accounts.** `nexus serve` listens on 127.0.0.1 only, on a random port chosen at first run, and asks for a random bearer token. Agents get three tools: `nexus.accounts`, `nexus.request_access` and `nexus.execute`.
- **Read by default.** Each account is `read-only` (the default) or `safe-writes`, set only in the app. A tool runs only if the service labels it read-only, or labels it a non-destructive write and the account allows safe writes. Destructive and unlabelled tools never run. Every refusal is a plain `block` with a reason the agent can relay; nothing waits for an approval.
- **Keys stay put.** Tokens live in the operating system's keychain and are read inside the server only. They never appear in tool results, errors or the log.
- **A log you can read.** Every decision goes to `audit.jsonl` in the config folder (`ts`, `agent`, `service`, `account`, `operation`, `decision`, `reason`), before the provider is called, and never holds a token or an argument.
- **A control panel.** Add and remove accounts, flip an account between read-only and safe-writes, read Activity, connect agents, and set up the login service that keeps the server running. No terminal is needed.

Rules and threat model: [SECURITY.md](SECURITY.md). Bundled fonts and their licences: [docs/third-party.md](docs/third-party.md). Plan, decisions and what is not verified: [docs/v1-rust-plan.md](docs/v1-rust-plan.md). Domain words: [CONTEXT.md](CONTEXT.md).

## Build, test and run

You need [Rust](https://rustup.rs) 1.89 or newer. Everything is under `nexus-rs/`, one Cargo workspace; there is no Node, Tauri or web build.

```sh
cd nexus-rs
cargo build --release -p nexus-app     # the program is target/release/nexus
cargo test --workspace                 # core, mcp, auth and the panel; one test needs a real keychain and is skipped
cargo run -p nexus-app                 # open the control panel
cargo run -p nexus-app -- serve        # run the server in the foreground, for development (Ctrl-C stops it)
```

Linux: building needs no system development packages (the window and keychain libraries are loaded when the program runs). Running it needs X11 or Wayland with the xkbcommon library, and the keychain needs a running Secret Service (GNOME Keyring or KWallet). macOS and Windows need nothing beyond Rust.

Try the panel without touching a real keychain or provider, using the `demo` feature (off in release builds):

```sh
mkdir /tmp/nexus-demo
NEXUS_CONFIG_DIR=/tmp/nexus-demo cargo run -p nexus-app --features demo -- --demo
```

Your real accounts, keychain entries and agent settings are not touched when `NEXUS_CONFIG_DIR` is set and `--demo` is used. Pictures of every screen, light and dark, are in [docs/ui-screenshots](docs/ui-screenshots).

Unsigned bundles and a smoke test are in [nexus-rs/packaging](nexus-rs/packaging/README.md). There are no signed installers yet.

## Where things are

| Path | What |
|---|---|
| `nexus-rs/crates/nexus-core` | Accounts, policy (allow or block), audit log, config folder, keychain wrapper, the service catalog |
| `nexus-rs/crates/nexus-mcp` | The local MCP server and the client that talks to each service |
| `nexus-rs/crates/nexus-auth` | Sign-in: generic MCP OAuth, Supabase, GitHub device code, token refresh |
| `nexus-rs/crates/nexus-app` | The `nexus` program: `nexus serve` and the iced control panel, agent connect, login service, update check |
| `nexus-rs/packaging` | Unsigned bundle and smoke-test scripts, icons |
| `docs/` | Plan, decisions, manual tests, screenshots; `docs/old-app/` holds history of the earlier Node and Tauri build |
| `nexus guard website/` | The separate Vite and Cloudflare website |

Settings live in `~/.config/nexus-guard/v1` (Linux), `~/Library/Application Support/nexus-guard/v1` (macOS) or `%APPDATA%\nexus-guard\v1` (Windows). Set `NEXUS_CONFIG_DIR` to use another folder.

## Contributing and reporting problems

See [CONTRIBUTING.md](CONTRIBUTING.md). Report a vulnerability through GitHub's private reporting on the Security tab, as [SECURITY.md](SECURITY.md) describes, and not in a public issue.

## Licence

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT licence ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you say otherwise, any contribution you submit for inclusion is dual-licensed as above, with no extra terms.

> **For the maintainer, remove this note before publishing:** the licence choice (`MIT OR Apache-2.0`) and the copyright holder in `LICENSE-MIT` (`Nexus Guard contributors`) were picked by the M6 build session and still need your confirmation. The website folder (`nexus guard website/`) and its logos are covered by the same choice unless you decide otherwise.
