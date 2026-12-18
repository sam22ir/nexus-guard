# nexus-rs

The Rust rebuild of Nexus (v1): a local bucket of services, each with several signed-in accounts. See `docs/v1-rust-plan.md` for the plan. This folder is its own Cargo workspace and does not touch `src-tauri/`, `mcp/` or `src/`.

Status: **M1 (`nexus-core`) and M2 (`nexus-mcp`, `nexus serve`)**.

```sh
cd nexus-rs
cargo test                       # core + mcp; 1 more test needs a real keychain
cargo test -- --ignored          # the live keychain round trip
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo run -p nexus-app -- serve  # the MCP server, in the foreground (Ctrl-C to stop)
```

`nexus serve` listens on 127.0.0.1 on a random port chosen at first run. The port and a random bearer token are kept in `local-server.json` in the config folder (`0600`); the token is never printed.

## Built (`crates/nexus-core`)

| Module | What it does |
|---|---|
| `config_dir` | Config folder per OS (`NEXUS_CONFIG_DIR` overrides) and the file names in it |
| `fsutil` | The one atomic, `0600` file writer; `0700` folders |
| `catalog` | The 24 remote services (`data/services.json`), native Supabase and GitHub with their read allowlists, user-added services in memory, `is_safe_service_url` |
| `accounts` | Account model, JSON store (`accounts.json` + `modes.json`), add / rename / set mode / remove, and resolution to exactly one account or a block listing the valid choices |
| `policy` | `classify`, tool kinds from MCP annotations, and `decide`: only `allow` or `block`, with a reason an agent can relay |
| `audit` | `audit.jsonl` writer (`0600`, size cap, one rotated generation) and reader |
| `secrets` | `SecretStore` trait, in-memory fake, OS keychain (`keyring`), `Secret` with redacted `Debug`, key `account:<service>:<account_id>` |
| `gateway` | The order of checks: `preflight` (no secrets, no provider) then credential, tool list, decision, audit, call; against a `Provider` trait |

## Built (`crates/nexus-mcp`, `crates/nexus-app`)

| Module | What it does |
|---|---|
| `local` | Host and Origin refusal on every route, the bearer token (constant-time compare), and the random port and token kept in `local-server.json` |
| `surface` | The three tools (`nexus.accounts`, `nexus.request_access`, `nexus.execute`), their hidden underscore and `<service>__<tool>` aliases, and what each does, as pure functions over `nexus-core`'s gateway |
| `upstream` | `UpstreamProvider`: a fresh MCP session per call to the service (https only, no redirects), the account's token as `Authorization: Bearer`, tool kinds from the service's annotations, results scrubbed of the token |
| `server` | The `axum` app: `/healthz`, `/mcp` (Streamable HTTP via `rmcp`), the guard in front of both |
| `nexus-app` (`nexus serve`) | The binary: config folder, keychain, provider and gateway wired together |

The SDK choice, the Supabase allowlist evidence and the per-agent header table are in `docs/v1-rust-plan.md`, section "M2 decisions".

## Not built

- Registering `nexus serve` as a login service (M5). It runs in the foreground only.
- Reusing an upstream session between calls: each call does its own handshake.
- OAuth discovery, PKCE, GitHub device flow, Supabase key flow, token refresh (M3). The gateway only maps an auth failure to `block { revoked: true }`.
- The iced app, agent connect and packaging (M4, M5).
- Loading or saving user-added services (`custom-services.json` has a path but no reader or writer).
- Per-account resource limits, environments, Guard overrides and the cost axis (out of v1).
- Zeroizing secrets in memory.
- Windows file ACLs: `0600` only applies on Unix; elsewhere files inherit the folder's permissions.

Known limit (for `SECURITY.md`): the account, mode and audit files are in the user's config folder, so a same-user process with shell access, such as a coding agent, can edit them. The rules bind agents that go through Nexus, not one that edits files.

## Tests

Tests are in `crates/nexus-core/tests/`. Each test ported from `mcp/*.test.mjs` has a `/// Node:` doc comment naming its source and whether it was kept as is (KEEP), re-keyed from workspace to account (ADAPT) or is new (NEW). The gateway tests run against a fake provider and a spying secret store that share one event log, so they can prove what was contacted, and in which order.

Tests are in `crates/nexus-mcp/tests/`: `e2e.rs` (a JSON-RPC session over HTTP against a fake upstream MCP server and a fake secret store), `http_surface.rs` (the nine `local-origin` behaviours, token, healthz, bad bodies), `local_access.rs` and `upstream.rs`. The shared fakes are in `tests/common/mod.rs`.

Only Linux has been run so far; permission tests are `cfg(unix)`. CI now runs fmt, clippy and the tests of this workspace on Linux, macOS and Windows.
