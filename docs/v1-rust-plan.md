# Nexus v1: account bucket, rebuilt in Rust

Status: proposed, 2026-12-17. Nothing here is built yet. This plan replaces the project-based model in `CONTEXT.md` for v1 only; `CONTEXT.md` and `docs/DECISIONS.md` stay as they are until this plan is accepted.

## What v1 is

Nexus is a local bucket of services, each with several signed-in accounts. A coding agent connects to Nexus once. On every call the agent names the service and the account. Nexus uses that account's credentials, enforces the rules below, and the agent never holds a key. The user never logs out and back in to switch accounts.

Decisions already made:

- No projects, workspaces, environments or topology. The agent chooses the account on each call.
- The whole app is Rust: core, MCP server, OAuth, keychain and a pure-Rust UI (no Tauri, no webview, no Node).
- Open source from the start.

Out of v1: "limit this account to one project/site" (binding scopes), the Guard overrides and cost axis, per-project anything, the topology canvas, per-call approval prompts, system tray.

## Threat model

The adversary is a coding agent running as the same user, with shell access. v1 promises:

1. An agent can never extract a provider credential by calling Nexus. Tokens are read in-process only. The separate `nexus-keyring` tool that prints tokens is deleted.
2. An agent can only do what the account's mode allows, and everything refused is refused before any provider call.
3. Secrets never appear in tool output, errors or the audit log.

v1 does not promise protection from a same-user process reading the OS keychain directly. Linux (Secret Service) and Windows (Credential Manager) have no per-app access control, so any process of the same user can read the entries. macOS limits access to the Nexus binary only while its code signature stays stable; an unsigned rebuild re-prompts, and "Always allow" opens it up. State this plainly in `SECURITY.md`: the keychain protects against other users and stolen disks, not against a hostile same-user process.

Local access: the server listens on 127.0.0.1 on a random high port chosen at first run (not a fixed 3939), refuses foreign Host headers and any Origin header, and requires a random bearer token that the app writes into each agent's config. This stops browsers and unrelated processes. It does not stop an agent that can read its own config, which is acceptable because that agent is allowed to use Nexus anyway. Before committing, verify that each target agent can send a custom `Authorization` header to an HTTP MCP server (Claude Code, Codex `config.toml`, OpenCode, Cursor, Gemini CLI). An agent that cannot needs another route (for example the token in the URL path) or is dropped from the connect list.

## Behavior spec

Tools (dotted names canonical, underscore aliases hidden for clients that dislike dots):

- `nexus.accounts`: lists services and account labels with mode and status. No secrets. For a service with no account it says so and tells the user to open Nexus and add one; the agent can never add or sign in an account itself, so agents cannot grant themselves access. Optionally a later tool can open the app's add-account screen for a service; the user still completes sign-in.
- `nexus.request_access`: `service`, `account`, `operation` → `allow | block`. Never returns a credential.
- `nexus.execute`: `service`, `account`, `operation`, `arguments` → the provider's result, or `{decision: "block", reason}`.
- Hidden aliases `<service>__<tool>` take the same path and require an `account` argument.

There is no approval step in v1: nothing could resolve one. Every refusal is `block` with a reason the agent can relay, for example "This account is read-only. Switch it to safe-writes in Nexus." Agents must not wait or retry on a state nothing resolves.

Resolution, all before any provider call:

- Unknown service, unknown account, or no account named when the service has more than one → block and list the valid choices. With exactly one account, use it.
- The arguments `connection_id` and `workspace_path` are refused: they are Nexus internals, and an agent cannot steer which credentials are used. Provider arguments such as `project_id`, `project_ref`, `projectId` pass through, because inside an account choosing a project is the agent's job. Check the Supabase, Vercel and Neon tool schemas for this before M2.
- `account` is checked at top level and inside `arguments` separately; a mismatch blocks.

Decision rules (ported from `mcp/guard-policy.mjs` and `mcp/providers.mjs`, minus the environment axis):

- Native Supabase and GitHub: fixed read allowlists (10 and 19 tools). Everything else blocks. Today Supabase is forwarded with a pinned `project_ref` and `read_only=true`; v1 drops the pin and forwards at account scope, so re-check that the 10-tool allowlist still makes sense there (project tools then take `project_id`).
- Remote services (24 in `mcp/services.json`): kind comes from the service's tool annotations. No annotations → destructive. `readOnlyHint` true → read. `destructiveHint` false → write. The tool must be in the service's current tool list.
- Reads allow. Writes allow only when the account's mode is `safe-writes`. Destructive and unannotated tools never run.
- Account mode replaces both the write grant and production gating: `read-only` (default) or `safe-writes`, set only in the app, stored in the user config folder, never in anything an agent can write.
- Curated or self-added services with no address: always `block`, never contacted.

Credentials and audit:

- Keychain key `account:<service>:<account_id>`, value the existing token JSON. `account_id` is a random stable id created when the account is added, so renaming a label never orphans a token. The agent selects the account by its label, which is unique per service.
- On an auth failure refresh once and retry; a second failure returns `block` with `revoked: true`. Supabase moves onto the generic OAuth token shape, which fixes today's gap where Supabase tokens are never refreshed.
- One global audit file `audit.jsonl` in the config folder, created `0600`, size-capped with rotation. Fields: `ts`, `agent`, `service`, `account`, `operation`, `decision`, `reason`. Never arguments or tokens. Each call also writes its decision before the provider call, so a crash cannot hide a write.
- Removing an account revokes where the provider supports it and always deletes the keychain entry (today's UI only filters state).

## Workspace layout

The workspace root is `nexus-rs/` at the top of the repository, self-contained and separate from `src-tauri/`, `mcp/`, `src/` and `spike/`.

```text
nexus-rs/
  Cargo.toml            workspace
  crates/
    nexus-core/         accounts, policy, audit, config dir, keychain, OAuth, GitHub device flow
      data/services.json  the 24-service catalog (a copy of mcp/services.json), bundled with include_str!
    nexus-mcp/          MCP server (HTTP) and upstream MCP client; depends on nexus-core
    nexus-app/          one binary: `nexus serve` (MCP server) and the iced control panel
```

`services.json` lives inside `nexus-core` (not at the workspace root) so the crate has no path dependency on the repository layout. Other crates read the catalog through `nexus_core::catalog`.

Process model (decided 2026-12-18): the Nexus server runs as a login service, not embedded in the app. One binary with two modes: `nexus serve` runs the MCP server and is registered as a login service, so agents keep working when the control panel is closed. The iced control panel is the second mode of the same binary. The two share state only through the config files, the keychain and the audit file (the server already reads the account mode on every call, so no IPC is needed). Using one binary keeps the macOS keychain access list working for both modes and avoids a tray icon, which on Linux pulls in GTK. Embedding the server in the app was rejected: it is simpler, but closing the window would stop every agent, which fails the "smooth" goal.

**M2 prerequisites.** The account-scope Supabase allowlist needs read tools that let an agent find a `project_id` once the `project_ref` pin is dropped: `list_projects` and `get_project`, and probably `list_organizations`. None of the 10 tools in `SUPABASE_READ_TOOLS` does this, so today `list_projects` blocks. Before adding them, M2 must check their names, annotations and argument names (`project_id` against `projectId`) against the real Supabase MCP tool schemas, and update `SUPABASE_READ_TOOLS` and its test in `nexus-core`.

Evaluate the official Rust MCP SDK (`rmcp`) first. It must support Streamable HTTP as a server, tool annotations, and a client with a Bearer header. If not, hand-roll the small JSON-RPC surface (three tools).

## What moves from today's Rust

| Move into `nexus-core` | Source (src-tauri/src) |
|---|---|
| Generic MCP OAuth: discovery, DCR, PKCE, exchange, refresh | `mcp_oauth.rs` (whole file) |
| GitHub device flow and refresh | `github_auth.rs` |
| Keychain helpers, config dir, atomic write, backups | `lib.rs` 608-649, 663-670, 1875-1909 |
| Token refresh on read | `lib.rs` 3106-3118 and `bin/nexus-keyring.rs` |
| Generic sign-in callback (state check, deadline, cancel) | `lib.rs` 3229-3331 |
| Supabase verify and list | `lib.rs` 768-811, 1508-1576 |
| Custom services | `lib.rs` 3471-3562 (replace the `include_str!` of `mcp/services.json`) |
| Approvals logic if ever needed | `tray_spike.rs` (not wired today) |

Fix while moving: add `max_redirects(0)` and https/host checks for the issuer, registration, authorization and token endpoints discovered from a service (audit finding on `mcp_oauth.rs`); validate the `resource`; cap response bodies; make one atomic-write helper that creates files `0600`; remove `Debug` from token structs.

Dropped: the Tauri shell and plugins, all project/workspace commands, agent wiring for project folders, the Node server launcher, `nexus-oauth` (folded into the generic flow), and `nexus-keyring`.

## Tests

Today's 162 Node tests are the spec. Classified by a read of the titles: 62 port as they are, 49 are the same rule re-keyed from workspace to account, 51 are dropped (roots, ancestor walk, sessions, fingerprint, symlinked `.nexus`, project limits).

Write these first, against a fake provider so no network is needed:

1. A call naming an unknown or ambiguous account, or carrying `connection_id` or `workspace_path`, blocks before any provider contact.
2. Writes and unknown tools refuse before forwarding.
3. An unlabelled tool is destructive; switching writes on never lets destructive or unlabelled through.
4. Writes are off by default; the mode file is read from the user config only, and anything unclear means off.
5. Not signed in, or a different service, never contacts anything.
6. Audit lines never contain a token, secret or password.
7. Two agents using different accounts never share a target.
8. Account labels scope approvals; a bare service name never selects an account.
9. Host and Origin refusals on every route; healthz answers.
10. Config dir resolution per OS.

`crates/nexus-core` also gets the Rust-only gaps: keychain key format, OAuth refresh, atomic write permissions, audit reader.

## UI (iced)

Screens:

- Services: catalog with search, accounts per service, add and remove account, mode toggle per account.
- Agents: detect, connect globally, show whether the agent has called.
- Activity: decision log with allow/block filter and search.
- Settings: theme, config folder, reset.
- First run: pick agents, add the first account.

Add-account flows: browser sign-in with waiting and cancel (24 services), GitHub device code, Supabase pasted publishable key (the only paste flow today).

Agent connect, global only: Claude Code via `claude mcp add --scope user`; Codex by editing `~/.codex/config.toml` (new writer, none exists today); OpenCode by editing `~/.config/opencode/opencode.json` (verify the key is `mcp.nexus.url` versus `mcp.servers.nexus`, the code disagrees with itself); Cursor and Gemini CLI as copyable snippets.

Native needs: lists, secret text input, modal confirms, open browser, clipboard, light/dark, file-free (no folder picker once projects are gone).

## Milestones

| | Milestone | Done when |
|---|---|---|
| M0 | iced spike | see below |
| M1 | `nexus-core`: policy, accounts, audit, keychain, config, with ported tests | `cargo test` green on Linux, macOS, Windows |
| M2 | `nexus-mcp`: server and upstream client | an MCP client lists tools and a fake provider call is allowed or refused per the spec |
| M3 | OAuth, GitHub, Supabase flows end to end | one real account per flow connected and used |
| M4 | `nexus-app` screens | all v1 flows work without a terminal |
| M5 | Agent connect, packaging, signing, auto-update | installers for 3 OSes pass a smoke test |
| M6 | Open-source prep | licence chosen, local files scrubbed, `SECURITY.md`, CI actions pinned to SHAs |

## Spike (M0)

Goal: judge look, speed and feel before committing to iced. Build `spike/iced-accounts/` as a standalone crate (not touching the Tauri app) with fake data:

- Services list with search; accounts under a service; an add-account dialog with a secret input; a read-only/safe-writes toggle per account; an activity list with a filter; light and dark theme.
- Pin one exact iced version and work from that version's docs.rs only, since the API changed a lot between 0.12 and 0.13.
- Measure cold start, idle memory and release binary size, and record which renderer was active (wgpu or tiny-skia) next to the memory number, since idle memory depends mostly on it. Check text input, HiDPI and clipboard on this Linux machine.
- Pass if it starts in about a second, idles under about 150 MB, and the user likes the look. If not, try Slint (check its licence) or fall back to Tauri with a small web UI.

Result (2026-12-18): passed on the software renderer (tiny-skia), iced 0.14.0: first `view` call at 31 ms, 20 MB resident after 3 s, 16.5 MB stripped binary. The wgpu renderer panics on this machine's old Intel GPU (shader needs `SHADER_FLOAT16_IN_FLOAT32`), and iced's fallback only covers clean errors, not panics.

Decision: build the UI on iced 0.14.0 with the software renderer only (default features off, tiny-skia on). This also drops the 7-minute wgpu build and removes the GPU-driver risk.

Not yet checked: typing in the search boxes, the filter buttons, save and remove, the write toggles, secure-input masking, Tab focus order, scrolling, HiDPI. Visual fixes noted: low-contrast green and muted text in dark mode, the Activity operation column wrapping, the disabled style of the Save button. Spike code is uncommitted in `spike/iced-accounts/` on worktree branch `worktree-agent-a0792f8d63c9b2741`.

## Open questions

1. Licence. MIT or Apache-2.0 is simplest. Slint's free licence is GPLv3, which would force the app to be GPL.
2. Existing keychain entries are keyed by project. Plan: no migration; this is alpha, users re-add accounts. Confirm.
3. Reinstate "limit to one resource" in v1.1 as a per-account scope. 9 existing tests cover the idea.
4. Is the bearer token plus a random port enough for local access, or should the server use a Unix socket where the agent supports it?
5. Windows and macOS keychain behaviour with a single signed binary needs a real test before M5.
6. ~~Daemon (`nexus serve` as a login service) or server embedded in the app.~~ Resolved 2026-12-18: the server runs as a login service (`nexus serve`); the control panel is the second mode of the same binary (see Workspace layout).

## Risks

- Leaving Tauri means owning installers, signing and auto-update (`cargo-packager` or `cargo-dist` plus a self-update crate).
- iced and egui have weaker screen-reader support than a webview. Track it and revisit.
- `rmcp` or any MCP crate may lag the MCP spec; the surface we need is small enough to hand-roll.
- Each of the 24 remote services signs in differently; budget time per service, and treat services outside `services.json` as display-only until added.
