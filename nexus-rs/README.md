# nexus-rs

The Rust rebuild of Nexus (v1): a local bucket of services, each with several signed-in accounts. See `docs/v1-rust-plan.md` for the plan and `../README.md` for how to build and run it. This folder is its own Cargo workspace; the earlier Node and Tauri app that it replaced was removed in M6 and lives only in Git history.

Status: **M1 to M7 are built** (`nexus-core`, `nexus-mcp`, `nexus-auth`, the iced control panel, agent connect, the login service, unsigned packaging scripts, update checking, the open-source preparation in M6, and in M7 user-added services, revoking at the provider when an account is removed, and the app icon). Everything is tested against fakes and temporary folders; nothing has yet been run against a real provider account, a real agent or a real service manager (`docs/m3-manual-test.md`, `docs/m5-manual-test.md`).

```sh
cd nexus-rs
cargo test --workspace           # core, mcp, auth and the app; the live keychain test is #[ignore]
cargo test -- --ignored          # the live keychain round trip
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo run -p nexus-app           # the control panel (no arguments)
cargo run -p nexus-app -- serve  # the MCP server, in the foreground (Ctrl-C to stop); a developer's way in
```

A person does not need a terminal: open the panel, press "Set up the Nexus server" (it registers a login service and starts it), then tick or press Connect for each agent. `nexus serve` in the foreground is only for development; the panel's "Start" refuses while another server already answers.

`nexus serve` listens on 127.0.0.1 on a random port chosen at first run. The port and a random bearer token are kept in `local-server.json` in the config folder (`0600`); the token is never printed.

The config folder is `~/.config/nexus-guard/v1` on Linux (`~/Library/Application Support/nexus-guard/v1` on macOS, `%APPDATA%\nexus-guard\v1` on Windows), a subfolder of the old Node/Tauri app's folder so the two never share a file. `NEXUS_CONFIG_DIR` overrides it, used as given.

## Built (`crates/nexus-core`)

| Module | What it does |
|---|---|
| `config_dir` | Config folder per OS (`NEXUS_CONFIG_DIR` overrides) and the file names in it |
| `fsutil` | The one atomic, `0600` file writer; `0700` folders |
| `catalog` | The 24 remote services (`data/services.json`), native Supabase and GitHub with their read allowlists, user-added services in memory, `is_safe_service_url` (and `is_safe_custom_url`: also no query, at most 512 characters) |
| `custom_services` | `added-services.json`: load, save, add and remove user-added services (strict: one bad entry makes the whole file damaged and it is never overwritten), and `CatalogSource`, which re-reads the file on every use so `nexus serve` sees a service the panel just added |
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

## Built (`crates/nexus-auth`)

| Module | What it does |
|---|---|
| `policy` | Which sign-in addresses are acceptable (https, public host, issuer's host, `resource` match); the one place that decides |
| `http` | The one HTTP client: redirects off, 1 MiB body cap, timeouts, `ring` TLS provider |
| `discovery`, `exchange`, `client` | MCP OAuth: metadata, dynamic registration, PKCE, authorization link, code exchange; Supabase's fixed endpoints |
| `callback`, `browser` | The loopback page (one use, ignores strays, never echoes) and the browser sign-in handle with `wait(deadline)` and cancel |
| `device` | GitHub device code: interval, `slow_down`, expiry, cancel |
| `tokens`, `refresh` | The stored token record (it also keeps the service's `revocation_endpoint`, when the metadata named one that passed the address checks); `TokenRefresher`, the gateway's refresh hook (before expiry, and once on a 401) |
| `revoke` | `AuthClient::revoke`: asks the provider to revoke a removed account's sign-in (RFC 7009), best effort, one short try, never an error; answers `Revoked`, `NotOffered`, `NoAnswer` or `Refused` |
| `finish` | Saves a finished sign-in as an account plus its keychain entry |

No secret-holding type has `Debug` or `Display`; a compile-time test keeps it that way. Manual real-account checks: `docs/m3-manual-test.md`, with `cargo run -p nexus-auth --example manual_sign_in` (needs `NEXUS_CONFIG_DIR`; it uses its own keychain service).

The SDK choice, the Supabase allowlist evidence and the per-agent header table are in `docs/v1-rust-plan.md`, section "M2 decisions".

## Built (`nexus-app` control panel, M4)

`nexus` with no arguments opens the window (iced 0.14.0, software renderer only). `nexus serve` is the same binary and never starts any UI code.

| Module | What it does |
|---|---|
| `model` | `Model`, `Msg`, `Effect` and `update`: every screen's logic as one pure function, tested without a window |
| `viewmodel` | What each screen lists: service search and ordering, activity filter and search, agent rows |
| `backend` | The `Backend` trait and `run_effect`; `RealBackend` over `nexus-core` (accounts, audit, keychain) and `nexus-auth` (sign-in), with the clock, link opener and secret store injected |
| `signin` | `SignInDriver`, `Attempt` and `Completed`: the real driver wraps `AuthClient` and `finish_sign_in`; sign-in handles stay in the backend, so no message carries a token, code or verifier |
| `server`, `agents` | Server status (`local-server.json` plus `/healthz`), installed-agent detection, whether each agent has called, and the copy-paste connect snippets |
| `prefs` | Theme and first-run, in `app-settings.json` |
| `ui` | The iced shell (`app`), the widgets (`view`), colours with a contrast test (`style`) |
| `fake` (tests and `demo` only) | `FakeSignIn`, `RecordingOpener`, `ManualClock`, and the sample data for `--demo` |

Tests: `src/tests/` (`logic` for the model, `flows` for the backend with a temp config folder and the in-memory keychain, `widgets` for the drawn widgets driven by `iced_test`).

Screenshots of every screen, light and dark, are in `docs/ui-screenshots/`. To regenerate them, and to try the panel without touching a real keychain or provider:

```sh
mkdir /tmp/nexus-demo
NEXUS_CONFIG_DIR=/tmp/nexus-demo ICED_BACKEND=tiny-skia \
  cargo run -p nexus-app --features demo -- --demo               # fake sign-ins, in-memory keychain
NEXUS_CONFIG_DIR=/tmp/nexus-demo ICED_BACKEND=tiny-skia \
  cargo run -p nexus-app --features demo -- --demo --tour out    # save the screenshots to out/
```

`--demo`, `--tour` and `--scale <percent>` (draw at 200% to check a HiDPI layout) exist only when built with `--features demo`, and `--demo` refuses to start unless `NEXUS_CONFIG_DIR` is set. Nothing in a release build can switch the fakes on.

## Built (`nexus-app`, M5)

| Module | What it does |
|---|---|
| `connect` | Writes and removes the `nexus` entry in each agent's own settings file (Claude Code, Codex, OpenCode, Cursor, Gemini CLI): direct edit, `0600` backup, replace-old-entry only after the user says so, idempotent, other entries untouched |
| `service` | The login service: pure generators for a systemd user unit, a launchd agent and a Windows scheduled task; `ServiceControl` (set up, start, stop, remove) over a `CommandRunner` that tests fake |
| `update` | Update checking: a signed release manifest, `ring` Ed25519, newer-only, link to the release page, nothing downloaded. The key and address are empty constants, NOT SET |
| `guard` | In tests, any write to a path outside the temp folder, and any real command, panics |
| `packaging/` | Unsigned bundle and smoke-test scripts for Linux, macOS and Windows (`packaging/README.md`) |

Manual checks that need a real agent or service manager: `docs/m5-manual-test.md`.

## Built in M7

- **User-added services.** The panel's Services screen has "Add a service" (a name and an https address) and, for a service you added, "Remove this service" (it asks first when the service has accounts, and removes the accounts and their keychain entries before the service). `nexus serve` reads the same `added-services.json` on every call, so a service added while it runs is known to the next call. Tests: `nexus-core/tests/custom_services.rs`, `nexus-app/src/tests/services.rs`, `nexus-mcp/tests/e2e.rs` `a_service_added_while_the_server_runs_is_known_to_the_next_call`.
- **Revoke at the provider.** Removing an account deletes its keychain entry first and returns at once; then, best effort, the provider is asked to revoke the sign-in, and the panel says what happened: revoked, not offered, no answer in time, or removed from this computer only. Tests: `nexus-auth/tests/revoke.rs`, `nexus-app/src/tests/revoke.rs`.
- **The app icon.** The window icon and application id (`nexus-guard`), the Linux launcher entry's `Icon=` and `StartupWMClass=`, the macOS bundle's `icon.icns`, and on Windows a resource in `nexus.exe` (`crates/nexus-app/build.rs`, not run on Windows here).

## Not built

- Reusing an upstream session between calls: each call does its own handshake.
- A real sign-in against a real provider: only fakes were used (`docs/m3-manual-test.md` has the steps). The Supabase publishable-key paste flow was dropped on purpose.
- Revoking at GitHub (revoking needs the app's client secret, which a public device-flow client does not have, so removing a GitHub account shows manual steps and a link) and at Supabase (its metadata lists no revocation endpoint). For every other service the revoke code runs only against fakes, never a real provider. "Reset everything" removes accounts here only; it asks no provider to revoke.
- Sharing a refresh between the app and `nexus serve` at the same instant (the lock is per process).
- Installers (`.msi`, `.dmg`, `.AppImage`), code signing, and downloading or installing an update: the app only checks for one and links to its page. No signing key or update key exists yet (M5 leftovers, listed in `packaging/README.md`).
- Any run against a real agent, a real systemd, launchd or Task Scheduler, or on macOS or Windows (M5 wrote it and tested it against fakes and temp folders).
- Per-account resource limits, environments, Guard overrides and the cost axis (out of v1).
- Zeroizing secrets in memory.
- Windows file ACLs: `0600` only applies on Unix; elsewhere files inherit the folder's permissions.

Known limit (for `SECURITY.md`): the account, mode and audit files are in the user's config folder, so a same-user process with shell access, such as a coding agent, can edit them. The rules bind agents that go through Nexus, not one that edits files.

## Tests

Some doc comments and test notes below say a file was "ported from `mcp/...`" or `src-tauri/...`. Those old Node and Tauri files were removed in M6 and live in git history, before the M6 merge.

Tests are in `crates/nexus-core/tests/`. Each test ported from `mcp/*.test.mjs` has a `/// Node:` doc comment naming its source and whether it was kept as is (KEEP), re-keyed from workspace to account (ADAPT) or is new (NEW). The gateway tests run against a fake provider and a spying secret store that share one event log, so they can prove what was contacted, and in which order.

Tests are in `crates/nexus-auth/` (`src/tests.rs` for units, `tests/` for flows against a fake provider on 127.0.0.1: `browser_flow`, `discovery`, `device_flow`, `refresh`, `gateway_refresh`, `finish`; the fake is `tests/common/mod.rs`).

Old Rust tests (`src-tauri/src/mcp_oauth.rs`, `github_auth.rs`) and where each went:

| Old test | Now |
|---|---|
| `only_public_https_service_addresses_are_accepted` | `src/tests.rs` `only_public_https_addresses_are_accepted_by_a_production_policy`, `discovery.rs` `http_and_unlisted_origins_are_refused` (ADAPT: also host, port, userinfo) |
| `finds_the_metadata_address_in_a_challenge` | `src/tests.rs` same name (KEEP) |
| `asks_only_for_read_scopes` | `src/tests.rs` same name (KEEP) |
| `discovery_needs_registration_and_pkce` | `discovery.rs` `a_service_without_pkce_or_registration_is_not_used` (ADAPT: against the fake) |
| `the_sign_in_link_carries_pkce_state_and_the_resource` | `browser_flow.rs` `a_sign_in_runs_end_to_end_and_saves_a_usable_account` (ADAPT: the provider also checks the verifier against the challenge) |
| `token_answers_become_a_renewable_record` | `src/tests.rs` `a_token_answer_becomes_a_renewable_record` (KEEP) |
| `stored_records_round_trip_and_other_entries_are_ignored` | `src/tests.rs` `stored_records_round_trip_and_refresh_shortly_before_expiry`; the "other entries" half is dropped: the old file held every service's record, the new keychain holds one record per account key |
| `device_start_needs_all_three_fields` | `device_flow.rs` `a_start_answer_missing_a_field_is_refused` (KEEP) |
| `token_answers_map_to_poll_states` | `device_flow.rs` `expired_denied_and_misconfigured_end_the_sign_in`, `slow_down_*`, `a_failed_poll_is_retried_but_not_forever` (ADAPT: through a fake server) |
| `tokens_that_never_expire_have_no_deadline_and_no_refresh` | `src/tests.rs` `a_record_that_never_expires_has_no_deadline`, `refresh.rs` `nothing_to_renew_is_unchanged_and_contacts_nothing` |
| `refresh_happens_shortly_before_expiry_only_with_a_refresh_token` | `src/tests.rs` `stored_records_round_trip_and_refresh_shortly_before_expiry`, `gateway_refresh.rs` (ADAPT: end to end) |
| `stored_json_uses_the_field_names_the_server_reads` | `browser_flow.rs` and `device_flow.rs`: `nexus_mcp::upstream::bearer_token` reads the saved record (ADAPT) |

New in M3 (no old equivalent): wrong state, strays, replay, cancel and deadline on the loopback page; redirects refused with nothing sent on; oversize bodies; request timeouts; `expires_in` shapes; two calls refreshing once; no secret in any error or `Debug`; a stored record cannot redirect a refresh token; the gateway's refresh hook (`nexus-core/tests/refresh_hook.rs`); `Secret::redact` field masking.

Tests are in `crates/nexus-mcp/tests/`: `e2e.rs` (a JSON-RPC session over HTTP against a fake upstream MCP server and a fake secret store), `http_surface.rs` (the nine `local-origin` behaviours, token, healthz, bad bodies), `local_access.rs` and `upstream.rs`. The shared fakes are in `tests/common/mod.rs`.

M5 tests: `src/tests/connect.rs` (config writers: replace, backup, `0600`, idempotent re-run, symlinks, JSON that cannot be edited), `src/tests/service.rs` (service files as text, fake service manager and runner), `src/tests/update.rs` (accept, tampered, wrong key, older version, not configured), the flows and widgets for the new screens, and `tests/serve_smoke.rs`, which starts the real `nexus serve` against a temp folder.

Permission tests are `cfg(unix)`. CI runs fmt, clippy with warnings denied and the tests of this workspace on Linux, macOS and Windows.
