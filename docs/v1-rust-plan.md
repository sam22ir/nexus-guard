# Nexus v1: account bucket, rebuilt in Rust

Status: built through M6, alpha (2026-12-19). M1 to M5 are merged; M6 (open-source preparation) is on branch `rust-oss-m6`. This plan describes v1, which replaced the project-based model of the old Node and Tauri app; `CONTEXT.md` and `docs/DECISIONS.md` now describe v1 (the old ones are in `docs/old-app/`). Where this plan and the code disagree, the code and its tests are right.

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

Local access: the server listens on 127.0.0.1 on a random high port chosen at first run (not a fixed 3939), refuses foreign Host headers and any Origin header, and requires a random bearer token that the app writes into each agent's config. This stops browsers and unrelated processes. It does not stop an agent that can read its own config, which is acceptable because that agent is allowed to use Nexus anyway. Checked in M2: Claude Code, Codex, OpenCode and Gemini CLI can send a custom `Authorization` header to an HTTP MCP server; Cursor is documented to but could not be confirmed from an official source (table under "M2 decisions"). The server reads the token from `Authorization: Bearer` only, never from the URL.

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

- Native Supabase and GitHub: fixed read allowlists (14 and 19 tools). Everything else blocks. Supabase was forwarded with a pinned `project_ref` and `read_only=true`; v1 drops the pin and forwards at account scope (`https://mcp.supabase.com/mcp?read_only=true`), with four account-level read tools added to the old ten so an agent can find a project id (decision and evidence under "M2 decisions"). Most project tools take `project_id`; `get_project` and `get_organization` take `id`.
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

The workspace root is `nexus-rs/` at the top of the repository and is self-contained. The old `src-tauri/`, `mcp/` and `src/` folders were removed in M6 (see "M6 decisions"); the spike folder named in M0 is not in the tree. Parts of this plan still name them as the place something was ported from.

```text
nexus-rs/
  Cargo.toml            workspace
  crates/
    nexus-core/         accounts, policy, audit, config dir, keychain, the refresh hook (no network code)
      data/services.json  the 24-service catalog (the old `mcp/services.json`, copied here; M6 removed the original), bundled with include_str!
    nexus-mcp/          MCP server (HTTP) and upstream MCP client; depends on nexus-core
    nexus-auth/         sign-in: generic MCP OAuth, Supabase, GitHub device flow, token refresh; depends on nexus-core
    nexus-app/          one binary, `nexus`: `nexus serve` (MCP server, built in M2) and the iced control panel (M4); M5 adds agent connect, the login service and update checking
  packaging/            unsigned bundle and smoke-test scripts (M5)
```

`services.json` lives inside `nexus-core` (not at the workspace root) so the crate has no path dependency on the repository layout. Other crates read the catalog through `nexus_core::catalog`.

Process model (decided 2026-12-18): the Nexus server runs as a login service, not embedded in the app. One binary with two modes: `nexus serve` runs the MCP server and is registered as a login service, so agents keep working when the control panel is closed. The iced control panel is the second mode of the same binary. The two share state only through the config files, the keychain and the audit file (the server already reads the account mode on every call, so no IPC is needed). Using one binary keeps the macOS keychain access list working for both modes and avoids a tray icon, which on Linux pulls in GTK. Embedding the server in the app was rejected: it is simpler, but closing the window would stop every agent, which fails the "smooth" goal.

**Server stack (decided in M2).** `rmcp` 3.16.0 for the MCP protocol on both sides, `axum` for the HTTP shell, `reqwest` with `rustls` on the `ring` provider. See "M2 decisions".

## M2 decisions (2026-12-18)

### SDK: `rmcp` 3.16.0, hand-written handler

All three requirements hold in `rmcp` 3.16.0 (read in the crate source, not the docs):

| Need | Where it is |
|---|---|
| Streamable HTTP as a server | feature `transport-streamable-http-server`: `StreamableHttpService`, a tower service, with `LocalSessionManager` |
| Tool annotations | `model::ToolAnnotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) on `Tool` |
| HTTP client with a Bearer header | feature `transport-streamable-http-client-reqwest`: `StreamableHttpClientTransportConfig::auth_header` (sent with `bearer_auth`), and `StreamableHttpClientTransport::with_client` to pass our own `reqwest::Client` |

Chosen, with these terms:

- Resolved and pinned: `rmcp = "=3.16.0"` (3.12.1 to 3.16.0 shipped in about two weeks, so no floating version for a security boundary). Features: `server`, `client`, `transport-streamable-http-server`, `transport-streamable-http-client-reqwest`, `reqwest-tls-no-provider`; default features off. MSRV is 1.89, the same as the workspace (it was 1.88 until the final review found that `aes 0.9.3`, in the Linux keychain build, needs 1.89; CI now checks the declared minimum).
- TLS is `rustls` on the `ring` provider, installed once at start (`reqwest` 0.13 `rustls-no-provider`). The default `aws-lc-rs` provider is not in the tree, so no build needs NASM or CMake on Windows. `ring`'s default provider is marked deprecated by `rustls` because it lacks post-quantum key exchange; acceptable for now, revisit when `rustls` offers a supported `ring` path.
- The handler is hand-written (`ServerHandler::list_tools` and `call_tool`), not the `#[tool_router]` macro, so `tools/list` returns exactly the three dotted tools while the underscore and `<service>__<tool>` names stay callable.
- `nexus-core`'s `Gateway` and `Provider` stay synchronous (no change to M1's tests). The server runs each call with `spawn_blocking`; `UpstreamProvider` runs the async client with `Handle::block_on`, which is allowed on a blocking-pool thread.
- Each provider call opens a fresh MCP session to the service and closes it, so the tool list is read again on every call (a tool the service stopped offering blocks at once). A remote `execute` therefore makes two sessions (one to list tools, one to call) and a native one makes one, about six round trips for a remote call; session reuse is a possible later optimisation.
- Both protocol generations are covered by tests: the 2025 handshake with sessions, and the 2026-07-28 form with no `initialize`, no session and the client's name in each request's `_meta` (the audit log names the agent either way). The server reads the name with `RequestContext::client_info()`, which takes the request's `_meta` first and the `initialize` name second. In rmcp 3.16.0 with legacy session mode on, `peer_info()` also carries the name for a 2026-07-28 request, so the test pins the audit behaviour and cannot tell the two accessors apart; `client_info()` stays because it is the documented one for both protocol generations. Older client versions are exercised through the pinned fake service; no real 2025 agent was run against the server. On the client side a service that answers `initialize` with 2025-06-18, 2025-03-26 or 2024-11-05 still works.
- Redirects are off, so a service that moves its address would break. Checked 2026-12-18: an unauthenticated `POST` of a JSON-RPC `ping` to all 26 addresses (24 catalog, 2 native) returned no 3xx: 24 answered `401`, one `200` and one `400`. So none needs a different stored URL today.
- Redirects are off (`Policy::none()`), the production client is https only, and a tool result has any string equal to the token replaced with `[redacted]`.
- A 401 from the service, with or without a `WWW-Authenticate` challenge, becomes `block { revoked: true }`. The unchallenged case arrives from `rmcp` as the text `HTTP 401 ...`; a test pins that format so an upgrade that changes it fails loudly.
- Not relied on: `rmcp`'s own Host and Origin validation. Nexus's guard runs first on every route (it also covers `/healthz` and the 403 bodies the Node server had).

### Local access

- One file, `local-server.json` in the config folder (`0600`, folder `0700`): `{ version, port, token }`. Made at first run: a random free port in 20000 to 31999 (below the OS's dynamic range, so a later start does not collide with an outgoing socket) and a 32-byte random token (64 hex characters). Later runs reuse both. A damaged file is an error and is never overwritten; a taken port is an error that names the fix, never a silent move (agent configs hold the old port).
- Every route checks, in this order: `Host` (must be present, appear once, and name 127.0.0.1, localhost or [::1], any valid port), any `Origin` header (even empty or `null`), then the bearer token compared in constant time. `GET /healthz` is the one route that needs no token, so the app and the login service can ask whether the server is up; it returns only `{"ok":true,"service":"nexus-http","transport":"streamable-http"}`.
- A missing or wrong token is `401` with `WWW-Authenticate: Bearer realm="nexus"` and no `resource_metadata`, so agents do not start looking for an OAuth server. The token in the URL is not accepted.
- The body is capped at 1 MiB. The server listens on 127.0.0.1 only.
- Agents are told apart in the audit log by the name they send at `initialize` (`clientInfo.name`), kept per MCP session; an agent that sends no name is logged as `unknown agent`. A call that names a session the server does not know (for example after a restart) is refused with a 4xx, and a spec-following client then starts a new session.

### Native Supabase allowlist

Source read: `supabase-community/supabase-mcp` at commit `5dbac220a82bc3c625db19a8da40fbf84d3178ac` (2026-12-17), `packages/mcp-server-supabase/src/tools/account-tools.ts` checked by hand; the rest from a research summary. The live tool list could not be fetched: `POST https://mcp.supabase.com/mcp` answers `401` with an OAuth challenge ("No access token provided"), so a real `tools/list` needs a signed-in account (M3). Treat the evidence as the source at that commit, not a live capture.

Without a `project_ref` the hosted server exposes the account tools: `list_organizations`, `get_organization`, `list_projects`, `get_project`, `get_cost`, `confirm_cost`, `create_project`, `pause_project`, `restore_project`. With `read_only=true` it hides the tools whose `readOnlyHint` is false.

| Tool | Annotations (read-only, destructive) | Argument | In the allowlist |
|---|---|---|---|
| `list_organizations` | true, false | none | added |
| `get_organization` | true, false | `id` | added |
| `list_projects` | true, false | none | added |
| `get_project` | true, false | `id` (not `project_id`) | added |
| `get_cost`, `confirm_cost` | true, false | cost-flow arguments | no: not needed to find a project |
| `create_project`, `pause_project`, `restore_project` | false, false | `project_id` / create fields | no: writes (note `pause_project` and `restore_project` are annotated non-destructive upstream, so annotations alone would not have stopped them) |
| `get_publishable_keys` | true, false | `project_id` | no: returns keys; Nexus never hands a credential-like value to an agent |
| `list_branches`, `get_issues`, `list_storage_buckets` and other read tools | true, false | `project_id` | no: not needed to find a project; add on request |

Decision: `SUPABASE_READ_TOOLS` goes from 10 to 14 with the first four rows. Everything else in the table, and every tool not named, blocks in every mode. Project-level tools keep `project_id` as a pass-through argument; the agent now chooses the project. Not checked in M2: whether Vercel and Neon use `project_id` or `projectId` (the plan asked for it; only Supabase was read).

GitHub: `GITHUB_READ_TOOLS` (19) was not re-verified. The current `github-mcp-server` may have consolidated some `get_*` tools into other names; a stale name fails upstream rather than opening a hole. Check against the live list in M3.

### How each agent sends the Nexus token

Checked 2026-12-18 against the agents' own docs (the pages were fetched and the keys read in them), except Cursor. In every row the value written is `Authorization: Bearer <token>` with the token from `local-server.json` and the URL from the same file (`http://127.0.0.1:<port>/mcp`).

| Agent | Config key or command | Source | Notes |
|---|---|---|---|
| Claude Code | `claude mcp add --scope user --transport http nexus http://127.0.0.1:PORT/mcp --header "Authorization: Bearer TOKEN"`; in JSON: `"nexus": {"type":"http","url":"...","headers":{"Authorization":"Bearer TOKEN"}}` | https://code.claude.com/docs/en/mcp | Header values may be literal or `${VAR}`. Running the command puts the token on the process command line for a moment; the app should write the config file itself instead. A rejected token does not fall back to OAuth. |
| Codex CLI | `~/.codex/config.toml`: `[mcp_servers.nexus]` with `url = "http://127.0.0.1:PORT/mcp"` and `http_headers = { "Authorization" = "Bearer TOKEN" }`. Alternative: `bearer_token_env_var = "NAME"` (env only) or `env_http_headers`. | https://developers.openai.com/codex/mcp and `.../codex/config-reference` (both now redirect to learn.chatgpt.com) | `url` is "streamable HTTP". A literal `http_headers` value works without an environment variable, which a login service could not set. |
| OpenCode | `~/.config/opencode/opencode.json`: `"mcp": {"servers": {"nexus": {"type":"remote","url":"...","oauth":false,"headers":{"Authorization":"Bearer TOKEN"}}}}` | https://opencode.ai/docs/mcp-servers/, and the repo's own working `opencode.json` | `oauth: false` is required or OpenCode tries OAuth against Nexus. Header values accept `{env:NAME}` or a literal. This settles the old `mcp.nexus` vs `mcp.servers.nexus` question: `mcp.servers.nexus`. |
| Cursor | `~/.cursor/mcp.json`: `{"mcpServers":{"nexus":{"url":"...","headers":{"Authorization":"Bearer TOKEN"}}}}` (`${env:NAME}` also accepted) | NOT CONFIRMED: `cursor.com/docs/mcp` now redirects to another product's docs (Grok Build), so the shape is from search snippets and earlier knowledge | Verify against Cursor's current docs or a real install before M5. Forum reports say headers are read at connection time only. |
| Gemini CLI | `~/.gemini/settings.json`: `{"mcpServers":{"nexus":{"httpUrl":"...","headers":{"Authorization":"Bearer TOKEN"}}}}` | https://raw.githubusercontent.com/google-gemini/gemini-cli/main/docs/tools/mcp-server.md | `httpUrl` selects Streamable HTTP; `url` selects SSE, which Nexus does not serve. |

No agent was found that cannot send a header. If one turns up (Cursor is the only open question), the fallback is the token as the first URL path segment, `http://127.0.0.1:PORT/mcp/<token>`. It is not built and should stay a last resort: URLs end up in logs, process lists and crash reports far more often than headers do.

### Not verified in M2

- macOS and Windows CI: the new steps ran on Linux only when this was written. Since then the three-system matrix has run: it passed on PR #33 (head `c167534`).
- Cursor's header config (see the table).
- The GitHub read allowlist (19) was not re-checked against the live `tools/list`; GitHub's and Supabase's live lists need an authenticated session; `docs/m3-manual-test.md` section E does the comparison (`m3 tools`).
- Supabase's live `tools/list` (401 without OAuth). The 14-tool allowlist rests on the source at the pinned commit and on the tool annotations there.
- Vercel and Neon argument names (`project_id` or similar): not checked.
- A real agent over the wire: Claude Code, Codex, OpenCode and Gemini CLI were not run against `nexus serve`; only the HTTP and JSON-RPC session was (curl and the end-to-end tests).

### Rules in this plan that proved wrong or thin

- "Check the Supabase, Vercel and Neon tool schemas for `project_id`": only Supabase was checked, and the answer is mixed (`get_project` and `get_organization` take `id`).
- "Project tools then take `project_id`": true except for those two.
- The Supabase allowlist of 10 could not find a project (known from M1); now 14.
- "Everything refused is refused before any provider call" cannot hold for remote services (their tool kinds come from their own `tools/list`); read it as "before any tool call" (from M1, still true).
- Installing the agent config through a command (`claude mcp add ... --header`) exposes the token on a command line; write the config file directly.
- `Secret::redact` (nexus-core) treated every string of 8 or more characters inside the stored token JSON as secret, so scope, client id and a resource URL would show as `[redacted]`. Fixed in M3: it masks `access_token`, `refresh_token` and `client_secret` only (plus the whole value).
- `nexus.execute` is annotated `readOnlyHint: false`, so some clients will ask the user to approve every execute call, reads included. That is a client choice; the alternative (annotating it read-only) would be a false statement.
- `nexus.request_access` writes an `allow` line to the audit log (the gateway audits every decision) although nothing runs; the log cannot tell a check from a run. Either add a field or stop auditing checks.

## M3 decisions (2026-12-18)

Built in a new crate, `nexus-auth`, so `nexus-core` keeps no network code. Core only gained the refresh hook (`gateway::CredentialRefresher`), the redact fix, the shared constant-time compare (`secrets::constant_time_eq`) and `AccountStore::check_new` (so an app can reject a taken label before sending the user to a browser).

### What was built

- **Generic MCP OAuth** (`discovery`, `exchange`, `refresh`, `client`): RFC 9728 protected-resource metadata, RFC 8414 server metadata, dynamic client registration (RFC 7591), PKCE S256, `resource` (RFC 8707) on the authorization, exchange and refresh requests. Scopes whose names say read or view, picked from what the server advertises (best effort: a deny-list of write-like words plus a wildcard refusal, not a boundary; see `SECURITY.md`); `offline_access` is added when it is advertised.
- **Loopback listener** (`callback`): 127.0.0.1, ephemeral port, path `/oauth/callback`. Anything that is not a `GET` with the right path, a loopback `Host` and the right `state` is answered and ignored, and the wait continues; a stray or half-open connection cannot end it. One use: the port closes on the first valid callback. Fixed response text, `no-store`, `no-referrer`, a CSP; the code and state are never echoed.
- **GitHub device code** (`device`): the server's interval, +5 s for good on `slow_down` (or the server's larger interval), the code's lifetime, three failed polls in a row end it, cancel at once. The verification address must be on github.com.
- **Token storage and refresh** (`tokens`, `refresh`, `finish`): one JSON record under `account:<service>:<account_id>` (`access_token`, `refresh_token`, `expires_at`, `token_endpoint`, `client_id`, `auth_method`, `resource`, `scope`), the shape `nexus_mcp::upstream::bearer_token` already reads. `TokenRefresher` implements the gateway hook: refresh when due (120 s margin), refresh once on a 401 and retry once, and a second failure is `block { revoked: true }`. A per-key lock plus a keychain re-read inside it means two calls that hit a 401 together refresh once (the refresh token rotates, so a second use would fail). `invalid_grant` and its relatives are `Revoked`; a network error or a 5xx is `Failed` and is not reported as a revoked sign-in.
- **Public API for M4**: `AuthClient::begin_sign_in` (link plus handle), `BrowserSignIn::wait(deadline)` and `cancel_handle()`, `begin_device_sign_in` and `DeviceSignIn::wait`, `finish_sign_in(store, catalog, secrets, signed_in, AccountTarget::{New, Existing})`. No UI and no browser launching in the library; the app opens the link.

### Audit findings, and how each was closed

| Finding | Now |
|---|---|
| No https or host check on discovered endpoints | Every endpoint (issuer, authorization, token, registration) must be https, a public host, default port, no userinfo or fragment, and on the issuer's host and port. The issuer may be any public host. A stored record's token endpoint is checked again before a refresh. |
| Redirects followed | Off on every request; a redirect is an error and nothing is sent to its target (tested with a sink server). |
| `resource` not validated | The advertised resource must equal the service's address (origin plus path prefix). |
| No body cap | 1 MiB, enforced chunk by chunk, at every step. |
| No timeouts | Every request has one. |
| `expires_in` overflow | Saturating; clamped to ten years; negative, non-numeric or missing means "no expiry known". |
| `state` compared with `==` | Constant time. |
| `Debug` on token structs | None of the secret-holding types implement `Debug` or `Display`, enforced by a compile-time test that fails if one gains it. Nexus's own error text is fixed wording by case (never the address or query, never a path); a provider's tool output, including its own tool error text, is passed on with the token redacted, and a JSON-RPC error from the service shows its code only. |
| Listener ended by the first request | See above. |

### Supabase and the publishable key (decided)

Supabase goes through the generic code with its fixed addresses (authorization and token on `api.supabase.com`, registration at `/platform/oauth/apps/register`, resource `https://mcp.supabase.com/mcp`) and scopes `organizations:read projects:read database:read`, copied from the old app. It gets a refresh token and renews like every other service. The pasted publishable-key flow is **dropped**: nothing in v1 uses it, `get_publishable_keys` is not on the allowlist, and a key paste is a second credential type to store, refuse to leak and explain. If a later feature needs a project's key, add it then, behind its own policy decision. A stored Supabase or GitHub record whose token endpoint is not the fixed one is refused before a refresh, so a tampered record cannot redirect a refresh token.

### Decisions to look at again

- **Same-host rule.** Endpoints must share the issuer's host and port. A service whose authorization server is on another host is refused with a plain message. This is safe and may be too strict for some of the 24; the manual test records which. Loosening it means an allowlist of host pairs, not dropping the check.
- **Metadata `issuer`** is checked against the address only when the server sends one.
- **Cross-process refresh.** The lock is per process. `nexus serve` and the app could refresh the same account at the same moment; with a rotating refresh token one of them then fails and the user signs in again. The keychain re-read narrows the window but does not close it. Acceptable for v1; revisit if it shows up.
- **GitHub refresh without a client secret.** `docs/github-app-setup.md` says device-flow tokens renew with no secret; GitHub's own reference lists `client_secret` for the refresh request. Unverified. Nexus sends none, and treats GitHub's `incorrect_client_credentials` as a revoked sign-in (sign in again), so the failure is clear, not a retry loop. If a real account shows it, either turn off "Expire user authorization tokens" on the app (nothing to renew) or accept a sign-in every 8 hours; do not ship a secret in the binary.
- **`Secret::redact`** masks `access_token`, `refresh_token` and also `client_secret` (a stored record can carry one for a pre-registered app), each only when 8 or more characters, plus the whole value. The plan said only the first two; the third is a deliberate addition.

### Not verified in M3

Everything that needs a real provider: real discovery documents for the 24 services, Supabase's registration endpoint, GitHub's token lifetime and refresh, the live `tools/list` for GitHub and Supabase (the allowlist checks in M2), and a real browser landing on the loopback page. `docs/m3-manual-test.md` has the steps. CI runs fmt, clippy and the tests on Linux, macOS and Windows and is green on all three (checked in the final review, 2026-12-19; see "Final review" below).

## M4 decisions (2026-12-18)

### What was built

`nexus` with no arguments opens the control panel; `nexus serve` is unchanged and starts no UI code (`cli.rs` dispatches, `serve.rs` holds the old `main`). iced 0.14.0, software renderer only, `tokio` executor so `nexus-auth` futures run inside iced tasks. Screens: Services (search, accounts, add, remove with confirm, read-only / safe-writes switch), Activity (allow/block filter, search, full reason on selection), Agents (server status, detection, "has it called", copyable connect snippets), Settings (theme, folder, reset with a dialog that lists what goes), First run. Screenshots, light and dark, are in `docs/ui-screenshots/`.

- **Structure.** `model.rs` is `update(&mut Model, Msg, now) -> Vec<Effect>` and nothing else: no I/O, no clock, no iced. `backend.rs` has the `Backend` trait and `run_effect`, which the iced shell and the test harness both use, so tests run the real effect code. The account store, keychain, audit reader, sign-in driver, link opener and clock are injected (`Parts`); the tests use `MemorySecretStore`, `FakeSignIn`, `RecordingOpener` and `ManualClock`.
- **No secret in a message.** Sign-in handles (the link, the device code, the verifier) stay in the backend, keyed by request number. `Msg` and `Effect` carry only `Hidden` text, whose `Debug` prints `Hidden(..)`. A test checks that no message or effect `Debug` output contains a link, a code or a token. Stale request numbers are dropped from the dialog. Cancel stops the attempt; if a save had already started when Cancel was pressed, it lands, and the list is reloaded so the screen shows what is really stored.
- **Sign-in UI.** Browser sign-in: the app opens the link itself (https only), shows "Waiting", a countdown, Copy link, Open again and Cancel. The deadline is 5 minutes, plus 3 seconds of grace for the library's own deadline. GitHub: the code in large type, Copy code, Open page, Cancel. The name is checked (`check_new`) before the browser opens. Escape cancels; clicking outside does not while a sign-in is in flight. No paste flow.
- **Remove** deletes the keychain entry first, then the account; a keychain that refuses stops the removal. **Reset** removes accounts (with their keychain entries), modes, the audit log, custom services and `app-settings.json`, and keeps `local-server.json` so agents already connected keep working. It stops before deleting files if the keychain refuses.
- **Agents.** Detection looks for the program on `PATH` or the agent's own folder (`~/.claude`, `~/.codex`, `~/.config/opencode`, Cursor's app folder, `~/.gemini`). "Has called" matches the agent name in the audit log by a fragment (`claude`, `codex`, `opencode`, `cursor`, `gemini`). The Connect panel shows a snippet and which file it goes in, and writes nothing. Snippets are the config-file shape (JSON, TOML for Codex), not `claude mcp add --header`, so the token never reaches argv or shell history. The screen shows `<access token>`; the Copy button copies the real text. The token itself is shown only in a masked text input with a Copy button, with no reveal.
- **Server status** reads `local-server.json` through a new read-only `LocalAccess::load` in `nexus-mcp` (it never creates the file) and asks `/healthz`, sending no token. The Agents screen re-checks every 4 seconds.
- **`demo` feature (off by default).** `--demo` uses the in-memory keychain and `FakeSignIn`, seeds sample data, and refuses to start unless `NEXUS_CONFIG_DIR` is set; `--tour <dir>` saves the screenshots. A release build has neither flag and no environment variable can switch the fakes on.
- **Reversal of an M3 instruction.** The M3 hand-over said the app must build `TokenRefresher` as `nexus serve` does so both share one refresh path. The panel does not: it calls a provider only to sign in, so it never refreshes anything and has no use for the hook. Refresh stays in `nexus serve`. If a later screen calls a provider (for example "test this account"), build the refresher the same way then.
- **Spike fixes.** Dark-mode contrast: each theme has its own colours, and a test requires WCAG 4.5:1 for every text colour on every surface it is drawn on, in both themes. The Activity operation column is one line, clipped, in a fixed-width column (a widget test compares row heights). The disabled primary button is flat and bordered, not a dimmed copy of the enabled one.
- **Start-up and memory** (release build, software renderer, nested X server, temp `NEXUS_CONFIG_DIR`, no demo data): the window is mapped 55 ms after launch on repeat runs; the first launch of a freshly built binary took 180 ms, which is not a true cold-cache start. That is time until the window is mapped, not until the first frame is painted (the spike measured its first `view` call at 31 ms; M4 did not repeat that measurement). Resident memory is 25 MB after 4 seconds, 14 threads. The binary is 32.8 MB, 24.9 MB stripped, which includes the server, the MCP SDK and TLS. The spike reported 20 MB and 16.5 MB for an app with fake data and no network code.

### Interactions exercised in the real window

A real release window on a nested X server (Xephyr), driven with XTEST input: typing in the search box filters the list; Tab moves focus; the mouse wheel scrolls the list; clicking a row selects it; the switch writes `modes.json` and switching back removes the entry; the add dialog takes text, Enter submits, the device-code dialog appears with its countdown, Escape cancels and nothing is saved; theme buttons switch the theme and write `app-settings.json`; Copy path puts the folder path on the clipboard (read back through the X selection). The same interactions are also tested headless with `iced_test`. A second run used the real release binary (no `demo` feature, an empty temp config folder, no provider contacted): First run and "Skip for now", the services list with GitHub shown as unavailable because the build has no GitHub App client id (the disabled primary button is the flat, bordered style), an empty Activity screen, Agents with real detection, the Reset dialog and a reset of nothing. Scaling was checked with the demo build's `--scale 200`, which draws the whole tour at 2x (two pictures are in `docs/ui-screenshots/*-2x.png`).

### Rules in this plan that proved wrong or thin

- **"Connect: Claude Code via `claude mcp add --scope user`"** cannot be shown as a command without putting the token in argv (see the M5 item). M4 shows the config-file snippet instead. M5 should write the files and drop the command.
- **"Native needs: secret text input."** There is no secret input in v1: the paste flow is gone, and every sign-in happens at the provider. The only masked field is the access-token display. The plan's check for secure-input masking is met by that field alone.
- **"Tab order."** In iced 0.14 only text inputs take keyboard focus. Buttons, the safe-writes switch, the service list and the theme buttons cannot be reached with Tab or operated with the keyboard (Enter submits the add dialog and Escape closes dialogs, nothing more). Tab on a screen with one text input alternates between that input and nothing. This is a limit of the toolkit, and it is an accessibility gap on top of the screen-reader risk already listed.
- **"Done when: all v1 flows work without a terminal."** It depends on M5. Every screen works, but the panel cannot start the server (a login service is M5's job); it shows the `nexus serve` command, and the first-run and Agents screens say so. Treat the criterion as met when M5 registers the service or the panel gets a start button.
- **The default selected service.** The spike selected the first service in catalog order, which was not the top of the list once services with accounts sort first. The detail panel now follows the top row, and the first matching row when a search hides the selected one.

### Not verified in M4

Real sign-ins with any provider (the flows run against `FakeSignIn`; `docs/m3-manual-test.md` has the real steps). Rendering on macOS and Windows (CI builds and tests there; nobody has looked at the window). HiDPI on a real HiDPI display: the nested X server has no monitor, so `WINIT_X11_SCALE_FACTOR` and `Xft.dpi` had no effect. Layout at 200% was checked only through iced's own scale factor (`--scale 200`, demo build); how winit reports a scale factor on each OS is unchecked. Screen readers. Whether real agents write the names the "has called" match expects: the fragments are guesses and are marked in `agents.rs`. Cursor's snippet, whose header support is unconfirmed (the snippet says so). Starting the server from the panel: there is no button; the panel shows the command to run until M5 registers a login service.

## M5 decisions (2026-12-19)

### What was built

Branch `rust-agents-m5`, one commit per step. All of it was run with a temporary home, temporary config folder and fakes for the service manager; no real agent settings, login service or config folder was touched (see "Not verified in M5").

- **Config folder.** The old Node and Tauri app and v1 both used `~/.config/nexus-guard`, and one file name collided (`custom-services.json`). The default folder is now `<old folder>/v1` on every OS (`NEXUS_CONFIG_DIR` is still used as given), and the hand-added services file is `added-services.json`. Reset deletes a fixed list of names only, so a test puts the old app's `custom-services.json`, `write-grants.json` and `binding-scopes.json` beside the v1 files and checks that Reset leaves them. Nothing is migrated: the old files are not read.
- **Agent connect (`connect.rs`).** Edits each agent's own settings file directly, never through `claude mcp add --header`, so the token is never in argv. Files: Claude Code `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`), Codex `~/.codex/config.toml` (or `$CODEX_HOME`), OpenCode `$XDG_CONFIG_HOME/opencode/opencode.json` (`.jsonc` only if it is the only one there), Cursor `~/.cursor/mcp.json`, Gemini CLI `~/.gemini/settings.json`. Rules, each pinned by a test: only the server named `nexus` is touched and every other key, its order and (TOML) the comments around it stay; the old bytes go to a `0600` backup (`<file>.nexus-backup-<time>`) before any change; a file that already matches is not rewritten and gets no backup; the file is written `0600` by an atomic rename, through a symlink if the settings file is one (dotfile managers); JSON with comments, broken TOML and unexpected layouts are refused with fixed wording that never quotes the file; a `nexus` entry that points at another address (the old Node server on port 3939) is replaced only after the panel asks and the user says yes; Claude Code's project scope wins over its user scope, so a project's own `nexus` entry shadows the one Nexus writes. Two places are looked at and neither is ever edited: `projects.<folder>.mcpServers.nexus` in `~/.claude.json`, and `<folder>/.mcp.json` for every absolute, existing folder listed under `projects` there (at most 100 folders, a file over 256 KiB or one that is missing, not UTF-8 or not plain JSON is skipped without an error). The old Node server's entry lives in a repository's tracked `.mcp.json`, with a workspace id in its address and a header, so the Agents card and the notice after connecting name the folder (never the address, query or header) and say in plain words that the project's entry takes priority and the person must change or remove it. Disconnect removes only the `nexus` entry. Gemini CLI and Cursor get writers: Cursor's header support is still unconfirmed, and its card says so.
- **Login service (`service.rs`).** One binary, so the service runs the same program (`current_exe() serve`) and the macOS keychain access list stays valid. A systemd user unit (`nexus-guard.service`, `Restart=on-failure`), a launchd agent (`com.nexusguard.serve`, `RunAtLoad`, output to `serve.log` in the config folder, which Reset also deletes) and a Windows scheduled task (`Nexus Guard server`, log-on trigger, UTF-16 XML imported through `schtasks`) are produced by pure generators that escape the program path (spaces, `%`, `$`, `&`, quotes) and are tested as text. Registering, starting, stopping and removing go through a `ServiceControl` trait; the real one drives `systemctl --user`, `launchctl bootstrap gui/<uid>` and `schtasks`, through a `CommandRunner` that tests replace. No token is in a service file or a command line: the server reads its own `local-server.json`. Without `systemctl` (or `launchctl`, `schtasks`) the panel says what is missing, in words that need no terminal.
- **Panel.** Agents: a card per agent with Connect, Update, Replace… (asks first, names what it replaces and where the backup goes), Disconnect, the settings file, and the old manual snippet kept under "Settings" for a file Nexus cannot edit. The server card has Set up / Start / Stop / "Use this copy" (when the service points at another copy of the program); Settings has the same plus "Remove from login". First run no longer mentions `nexus serve`: step 1 offers "Set up the Nexus server", and Finish connects the agents that were ticked (or says it could not, if there is no server). A test scans the text of `view.rs`, `model.rs`, `backend.rs`, `service.rs`, `connect.rs` and `update.rs` for "terminal" and the `nexus serve` command.
- **Update checking (`update.rs`).** A release manifest (JSON) is fetched with its detached Ed25519 signature at the same address plus `.sig`; `ring` verifies the signature over the exact fetched bytes before the manifest is read as JSON; the version must be strictly newer than this program's (equal or older is "up to date", so an old signed manifest cannot cause a downgrade); versions are strict `MAJOR.MINOR.PATCH`; the release page must be https. It only ever links to the release page: nothing is downloaded or run, and nothing is checked until the user presses "Check for updates". The key (`UPDATE_PUBLIC_KEY_B64`) and the address (`UPDATE_MANIFEST_URL`) are empty constants marked NOT SET; while either is empty the card says updates are not switched on and no request is made. Tests use keys generated in the test and a fake fetcher: accept, equal and older version, tampered manifest, tampered signature, wrong key, missing or garbled signature, bad key, http address, bad manifest shapes.
- **Packaging (`nexus-rs/packaging/`).** `build-bundle.sh` (Linux tar.gz with a `.desktop` file; macOS `.app` in a tar.gz) and `build-bundle.ps1` (Windows zip), all unsigned; `smoke-test.sh` and `smoke-test.ps1` start `nexus serve` against a throwaway folder and home and check `/healthz`, `0600` on `local-server.json` and `0700` on the folder (Unix), a 401 from `/mcp` without the token, and that the token is never printed. The same checks run as `crates/nexus-app/tests/serve_smoke.rs` inside `cargo test`, which CI already runs on all three systems, so `ci.yml` is unchanged and `release.yml` was not touched.
- **M4 carry-forward.** The server dot in the light theme used the dark text green, which reads as black at 10 px; dots now have their own colours with a 3:1 contrast test against every surface in both themes. The notice banner is an overlay at the bottom of the window (a test proves the page does not move when one appears and that clicks reach the page under it), and scrolling pages get empty room at the end while one shows. Tab focus reaching only text inputs is an iced 0.14 limit and stays recorded below.

### Decisions

- **`request_access` keeps writing an audit line, marked as a check.** The log is where a person looks to see what an agent did, and an agent asking "may I?" is worth seeing, but it is not a run. The line carries `check: true` (absent when false, so old logs read as before), and Activity shows "Checked" and says nothing was run. Nothing else about the gateway changed: decisions are still `allow | block`.
- **Check-only updates.** Downloading and installing an update needs a hash inside a verified manifest, a place to put the file and a signed installer; none exist, and the rule is never to download and run without verifying. The seam is there (a verified `Release`), not the installer.
- **The service starts only if nothing answers.** "Set up" registers and starts the service unless `/healthz` already answers, in which case it registers without starting (a second copy could not take the port). "Start" is refused with an explanation while another server answers.
- **OpenCode layout.** The writer writes `mcp.servers.<name>` (what OpenCode's current docs call V2) and refuses a file that already has V1-style entries directly under `mcp`, rather than mix the two.
- **Backups are kept.** Each change makes a new `0600` backup next to the file and Nexus never deletes one. They accumulate; a person can delete them.
- **The Windows login task runs a console program.** A console window may appear at log-on. A `windows`-subsystem build of `nexus serve`, or a tiny launcher, would hide it; neither is built and it has not been seen on Windows.

### Audit-name fragments (`agents.rs`)

| Agent | Fragment | Status |
|---|---|---|
| Gemini CLI | `gemini` (the client name is `gemini-cli-mcp-client`) | Confirmed from the CLI's source (`mcp-client.ts`) |
| OpenCode | `opencode` | Third-party write-ups only |
| Claude Code, Codex, Cursor | `claude`, `codex`, `cursor` | Guesses: no source was found that names the client name they send |

The match is loose (a fragment inside the name), so a guess that is a substring of the real name still works. What each real agent sends is only known by connecting one and reading `audit.jsonl`; `docs/m5-manual-test.md` has the step.

### Rules in this plan that proved wrong or thin

- **M4's "done when: all v1 flows work without a terminal" is met in the code only.** The panel can now set up and start the server and connect agents, with no terminal step. It has not been run against a real systemd, launchd or Task Scheduler, a real agent, or on macOS or Windows.
- **The M5 row asked for "installers for 3 OSes pass a smoke test", signing and auto-update.** What exists is unsigned archives and a smoke test that ran on Linux (a bundle from a debug binary, then unpacked and checked), plus the same checks in `cargo test` for all three CI systems. The macOS `.app` path and both PowerShell scripts have never run. Signing needs certificates and accounts, installers (`.msi`, `.dmg`) were not attempted, and auto-update is a signature-checked "is there a newer version", not a self-updater.
- **M2's OpenCode row (`mcp.servers.nexus`) is the newer layout only.** OpenCode's docs now say "V2"; older versions put server names directly under `mcp`. See "Decisions".
- **"The old `nexus` entry is in `~/.claude.json`"** was an assumption (the user-level file had none). It is in the repository's `.mcp.json`, a project-scope file, which beats user scope; M5 first only counted `projects.*` entries inside `~/.claude.json` and would have said "Connected" under a shadowing project file. It now reads the listed projects' `.mcp.json` too (see "What was built").
- **The M4 note that the banner pushes the page down** is closed (overlay).
- **"Connect via `claude mcp add`" is gone.** The panel writes files only.

### Not verified in M5

- That a real Claude Code really lets a project's `.mcp.json` `nexus` entry shadow the user-level one, and how it treats a folder that is not in its `projects` list (a repository it has never opened): the precedence is taken from the review of this branch and Claude Code's documented scopes, not run. Folders not listed under `projects` are not looked at, so such a repository would not be named.
- On Windows the login task runs a console-subsystem `nexus serve` (`windows_subsystem` is not set), which may show a console window at every login. Not checked on a real Windows machine.
- `tests/serve_smoke.rs` runs on macOS and Windows CI for the first time in this PR; its Unix mode assertions are inside `#[cfg(unix)]`, but nothing has run on those systems yet.
- Any real agent (Claude Code, Codex, OpenCode, Cursor, Gemini CLI) reading what Nexus wrote, calling `nexus serve`, and the audit name it sends. This is the step the user must do (`docs/m5-manual-test.md`).
- Real service registration on any system: systemd user units on Linux (needs a running user manager), launchd on macOS, Task Scheduler on Windows. The generators are tested as text; the commands run against a fake. `launchctl bootstrap gui/<uid>` and the `schtasks /XML` import path in particular have not been run.
- macOS and Windows: CI runs `cargo test` there (including the serve smoke test); nobody has looked at the window, the `.app`, the scripts or the console window the log-on task would open.
- The bundle from a release build: the Linux bundle was made from a debug binary.
- A real update endpoint and key: neither exists; the signature check is tested with keys made in the tests only.
- Whether a Linux machine without a Secret Service, or with a locked keyring, behaves well when the server needs a token: the smoke test does not read a token from the keychain.
- Tab reaches only text inputs (iced 0.14); screen readers. Unchanged from M4.

## M6 decisions (2026-12-19)

### What was built

Branch `rust-oss-m6`, one commit per step. Nothing here touched a real home folder, keychain, agent settings, login service or config folder, and nothing was signed, tagged, released or made public.

- **Parity checklist (`docs/parity-checklist.md`).** Every old Tauri command, Node tool, UI label and Node test title is mapped to a v1 feature and test, or to a reason it was dropped. Six rows are MISSING, each explained: **M-1** user-added services in the panel (`Catalog::add_custom` exists, `added-services.json` has no reader or writer; about a day), **M-2** revoke at the provider when an account is removed (needs per-provider work, after the real sign-in run), **M-3** download and install an update (needs the user: key, host, signed installer), **M-4** wiring the app icon (about two hours), **M-5** installers, signing and the release workflow (the user), **M-6** the diff view before first connect (about three hours; the user decides).
- **Old stack removed with `git rm`.** `src/`, `src-tauri/` (its icons moved to `nexus-rs/packaging/icons/`), `mcp/`, `prototype/`, `scripts/`, `public/`, the Node and Vite files (`package.json`, lock file, `vite.config.ts`, `tsconfig*.json`, `index.html`), `nexus-guard-desktop.sh`, and agent-tool state: `agent/`, `.agents/`, `.claude/`, `.codex/`, `.freebuff/`, `.vscode/`, `opencode.json`, `skills-lock.json`, `.mcp.json`. The old design history moved to `docs/old-app/` with a one-line "History:" note on each file.
- **Docs rewritten for v1.** `README.md`, `AGENTS.md`, `CONTEXT.md`, `docs/DECISIONS.md` (a new v1 log; the old one is `docs/old-app/DECISIONS.md`), `docs/github-app-setup.md`, `docs/launch-services.md`, `nexus-rs/README.md` and `nexus-rs/packaging/README.md`. `.gitignore` covers build output, local config, audit logs and worktrees.
- **CI.** `.github/workflows/ci.yml` runs only the Rust jobs on Linux, macOS and Windows: `cargo fmt --all --check`, clippy with warnings denied (default features and `nexus-app/demo`), and `cargo test --workspace`. Every action is pinned to a full commit SHA with its version in a comment, the workflow has `permissions: contents: read`, and checkout does not keep credentials. `.github/dependabot.yml` covers cargo, GitHub Actions and the website's npm. `docs/release-workflow-draft.md` says what a new release workflow needs.
- **Licence.** `LICENSE-MIT` and `LICENSE-APACHE`, and `license = "MIT OR Apache-2.0"` in the workspace (all four crates inherit it). The dependency tree was read: every licence is permissive; the `GPL`/`LGPL` hits (`r-efi`, `self_cell`) are `OR` alternatives.
- **`SECURITY.md`, `CONTRIBUTING.md`.** `SECURITY.md` gives the threat model and the accepted risks, and asks for reports through GitHub private vulnerability reporting (no email address is invented). `CONTRIBUTING.md` has the build, test and style rules, including that tests never touch the machine and never hold a real secret.
- **Scrub.** The owner's first name in the demo data and tests became "Alex" (seven places); the four Activity screenshots that showed it were regenerated with the demo tour. Real project names in the old docs became Project A to D and a country name became "the owner's country".
- **Audit closure (`docs/audit-closure.md`).** One line per High and Medium finding of the earlier audit (3 High, 38 Medium, 45 Low, 5 unconfirmed): fixed where, accepted why, or open for the user. Two fixes came out of it: `read_scopes` in `nexus-auth/src/discovery.rs` now refuses any scope whose words include a write word (a longer list: update, create, edit, send, post, push, delete, admin, owner and others), with tests for `issues:read_update` and similar; and the website worker answers a duplicate waitlist email the same way as a new one, so the form cannot be used to find out who signed up (not built or deployed).
- **Clean-checkout test.** A fresh clone of the branch, on Linux, with only what `README.md` says: `cargo build --release -p nexus-app` (about 9 minutes), `cargo test --workspace` (every test binary passed), `nexus serve` against a temporary config folder (a 401 without the token, a private token file), `packaging/build-bundle.sh` from that release binary and `packaging/smoke-test.sh` on the unpacked bundle (passed), and the `--demo` panel from the README (the program was still running after 8 seconds and had written its demo data to the temporary folder; nobody looked at the window). The real config folder was not created or changed.

### Decisions

- **Licence: MIT OR Apache-2.0, proposed.** It is what the Rust ecosystem uses and iced is MIT. It is not final until the owner confirms both the licence and the copyright holder; `LICENSE-MIT` says "Nexus Guard contributors" as a placeholder, and the README has a maintainer note to remove before publishing.
- **Personal and agent-tool files are removed, not kept.** They describe one person's machine (`.mcp.json`, `.codex`, `opencode.json`, `.freebuff`, the launcher script) or are third-party agent-skill copies whose licence is unclear (the HeroUI and taste skills).
- **No Linux package step in CI.** The windowing and probing crates build with no dev packages and an empty `pkg-config` path (tested), so the apt step was dropped; the README says what a Linux machine needs at run time (X11 or Wayland, `xkbcommon`, a Secret Service).
- **The CI job keeps the id `test`**, so a branch-protection rule that names the check keeps matching.
- **`dtolnay/rust-toolchain` is pinned by the commit of its `stable` branch** with `toolchain: stable`, because it has no release tags. It moves only when someone updates the pin.
- **The npm ecosystem for the website was added to Dependabot** (not asked for), because the website has its own `package.json` and open advisories.
- **`nexus guard website/` stays, flagged stale.** It describes the old project-bound product, its `release.json` points at old v0.2.0 installers, a screenshot and `App.tsx` show real project names and an old repository address, and `wrangler.jsonc` holds a D1 `database_id` (an identifier, not a secret). Deleting a site the owner may still deploy was not mine to decide.
- **`release.yml` is untouched and stale** (it builds the old Tauri app). It must be replaced by hand before any tag (`docs/release-workflow-draft.md`).
- **History is not rewritten.** See "What stays in git history".

### What stays in git history

113 commits when the history was scanned. No token, key or password pattern was found in any of them. What is there: files that once held one person's machine paths or ids (`.mcp.json`, `.codex/config.toml`, `opencode.json`, `.freebuff/project-id`, `nexus-guard-desktop.sh`, `.claude/launch.json`), absolute `/home/...` paths in old files, the author name and email on every commit (three spellings of one name), the old Node and Tauri source, and the old project names. Making the repository public publishes all of it. Rewriting history is the owner's call (a new repository from a squash of the current tree is the simplest way); nothing here did it.

### Rules in this plan that proved wrong or thin

- **The M6 row said "licence chosen, local files scrubbed".** The licence is only proposed, and the tree is scrubbed but history is not (above).
- **"CI actions pinned to SHAs" covers `ci.yml` only.** `release.yml` still uses unpinned actions and a stale build, and may not be edited in an ordinary change.
- **The README said a Linux machine needs development packages to build.** It does not; the claim came from the old Tauri build.
- **"Local files scrubbed" cannot cover other worktrees.** An old tracked `.mcp.json` may sit in a worktree made before M6; `SECURITY.md` lists it as an accepted risk.

### Not verified in M6

- The new `ci.yml` has not run on GitHub: a push of a feature branch does not trigger it, so the first run is the pull request. The SHAs were resolved with `gh api`, not by running the workflow on three systems.
- GitHub has not validated `dependabot.yml` (the website entry's path, `/nexus guard website`, has a space in it).
- The README steps were exercised on Linux only. The clean checkout used the local crate registry and the shared build folder, so it shows that the tracked files are complete, not that a fresh machine can download and build every dependency.
- Only 4 of the 30 pictures in `docs/ui-screenshots` were regenerated; the other 26 were looked at and left.
- The website worker change is not built, tested or deployed.
- `cargo audit` was not run and the website's npm advisories are open (`docs/audit-closure.md`, F87).
- Private vulnerability reporting is not enabled (a setting only the owner can change).

## M7 decisions (2026-12-19)

### What was built

Branch `rust-gaps-m7`, one commit per step, on top of `rust-oss-m6`. Nothing here touched a real home folder, keychain, agent settings, login service or config folder, and nothing was signed, tagged, released or made public. Three of the six MISSING rows of `docs/parity-checklist.md` are now Replaced (M-1, M-2, M-4); M-3, M-5 and M-6 stay.

- **M-1, user-added services.** `nexus-core/src/custom_services.rs` loads, saves, adds and removes the services in `added-services.json`; `CatalogSource` re-reads the file on every use, so `nexus serve` knows a service the panel added a moment ago, and `Gateway::with_added_services()` is what `serve` uses. The panel has an "Add a service" form (a name and an https address) and a "Remove this service" button on a service the user added; with accounts it asks first, and removes the accounts and their keychain entries before it removes the service. Tests: `nexus-core/tests/custom_services.rs` (15), `nexus-app/src/tests/services.rs` (9), three widget tests, and `nexus-mcp/tests/e2e.rs` `a_service_added_while_the_server_runs_is_known_to_the_next_call`. Light and dark screenshots: `docs/ui-screenshots/add-service-form-*.png`, `service-added-*.png` and a regenerated `services-*.png`.
- **M-2, revoke at the provider.** Removing an account still deletes the keychain entry first and returns at once. The saved sign-in is read before it is deleted and kept in the backend's memory under a ticket (a number); a second step, `Effect::Revoke`, sends the RFC 7009 request and the panel then says what happened. `nexus-auth` keeps the service's `revocation_endpoint` in the token record at sign-in (a record from before M7 has none). Tests: `nexus-auth/tests/revoke.rs` (13, against the fake provider: success, 400 and 401, 5xx, timeout, redirect, hostile address, dropped at sign-in, not offered, GitHub and Supabase, the client secret in Basic and in the body, the record round trip and refresh keeping the address) and `nexus-app/src/tests/revoke.rs` (17).
- **M-4, the app icon.** A 64 by 64 window icon as raw pixels (`crates/nexus-app/assets/window-icon-64.rgba`), the application id `nexus-guard`, the Linux launcher entry's `Icon=` and `StartupWMClass=`, a hicolor icon tree in the Linux bundle, `Contents/Resources/icon.icns` and `CFBundleIconFile` in the macOS bundle, and on Windows a resource in `nexus.exe` from `crates/nexus-app/build.rs` through `winresource`. Two commits: the first for everything except Windows, the second (`build.rs` and `Cargo.toml`) alone, so it can be reverted alone.
- **Audits (F87, `docs/audit-closure.md`).** `cargo audit` found five vulnerabilities (`serde_json`, `url`, `ctutils`); `cargo update -p serde_json -p url -p ctutils` fixed all five in one small commit. Five warnings (unmaintained or unsound crates under iced and `keyring`, one lock-only) have no fix and are recorded. `npm audit` on the website was read-only: 9 vulnerabilities (1 critical), recorded and not fixed. `cargo-audit` is not in CI, as asked.
- **Docs.** The README feature list and Not built list, the note that the "ported from `mcp/...`" and `src-tauri/...` files were removed in M6, the parity checklist, `docs/m3-manual-test.md` (the scopes note, and a new section G for revoking from the panel) and `packaging/README.md`.

### Verified facts, with where and when (2026-12-19)

- **GitHub cannot be revoked without a client secret.** `DELETE /applications/{client_id}/token` and `/grant` say "This endpoint requires Basic authentication" with the client id and client secret (<https://docs.github.com/en/rest/apps/oauth-applications>). Nexus's GitHub sign-in is a public device-flow client with no secret and none is embedded. The refresh docs likewise list `client_secret` as "required unless the user access token was generated using the device flow". The manual way is profile picture, Settings, Integrations, Applications, the **Authorized GitHub Apps** tab, Revoke (<https://docs.github.com/en/apps/using-github-apps/reviewing-and-revoking-authorization-of-github-apps>). The panel's "Open GitHub" button opens `https://github.com/settings/apps/authorized`. It is a GitHub App, not an OAuth app, so the other tab ("Authorized OAuth Apps") is the wrong one.
- **Supabase advertises no revocation endpoint.** `https://api.supabase.com/.well-known/oauth-authorization-server` lists grant types, `client_secret_basic` and `client_secret_post`, S256 and plain, and scopes, but no `revocation_endpoint`; `https://mcp.supabase.com/.well-known/oauth-protected-resource` returned 404. So Supabase is "not offered". No `revocation` field was added to `SupabaseEndpoints`; a stored address on a Supabase or GitHub record is never used (both are fixed services).

### Decisions

- **`added-services.json` is read strictly.** One invalid entry, a duplicate, a name that clashes with a built-in, an unknown field, more than 50 entries or more than 64 KiB makes the whole file damaged: the panel shows built-in services only and says why, and the file is never overwritten, so a hand edit is not lost and nothing half-valid is used.
- **A service name that equals a built-in's name or id is refused, never renamed.** The comparison ignores case and punctuation ("Git-Hub" is "GitHub"); the id `nexus` is reserved; a name that makes an empty id gets a stable `custom-<hex>` id. A hand-edited file cannot shadow a built-in either (the loader applies the same rule).
- **Custom addresses may not carry a query and are at most 512 characters** (`is_safe_custom_url`). `is_safe_service_url` is unchanged: discovered endpoints go through the same check and may legitimately have one.
- **A saved sign-in is used only for the address it was made for.** `added-services.json` can be edited by any process of the same user, and at call time nothing used to tie a stored token to the address it was issued for, so editing the `mcp_url` of a service that already had a signed-in account would have made Nexus send that token to the new address. Now `Gateway::clear` (`nexus-core/src/gateway.rs`, `fits_address`) reads the token record's `resource` and requires it to match the service's current address with `resource_matches`, the rule `nexus-auth` applies at sign-in (moved to `nexus-core::catalog` so both use one copy; `nexus-auth` calls it). This happens before the credential is renewed and before any connection, for `execute` and `request_access` alike. A mismatch is a `block` with the fixed words `WRONG_ADDRESS` ("This account was signed in for a different address than the one this service has now. Sign in again."), which carry no token and no address. A record with no `resource` is refused for a service the user added (`Catalog::is_added`) and allowed for a shipped one (compiled-in addresses; older records predate the field). Native Supabase and GitHub are not checked: their addresses are fixed. Tests: `nexus-core/tests/custom_services.rs` (edit the file and nothing reaches the provider; the original address works again; parent and trailing-slash resources match, other hosts, ports, schemes and paths do not; a record with no address is blocked for an added service; built-ins unchanged) and `nexus-mcp/tests/e2e.rs` (`editing_a_services_address_does_not_send_its_token_to_the_new_one`, with the fake upstream as the spy).
- **The file is re-read on every use, not cached by modification time and size.** A same-size replacement within a second would be missed by a cache; the file is at most 64 KiB. Each request takes one catalog snapshot, so a request never sees two catalogs.
- **There is no "no address" option in the Add dialog:** an address is required, and a service with no address would be a row that can never sign in.
- **Removing a service stops at the first account the keychain refuses to delete** and keeps the service listed, so the user can retry.
- **Revoking is best effort and never part of removal.** The keychain entry goes first; the provider is asked afterwards, once, with a 5 second limit (`Timing::revoke_request`; 400 ms in tests) and no retry. A provider that is down costs the notice a few seconds, never the removal. If the keychain read fails, the account is still removed and the notice says "from this computer only".
- **What is sent.** The refresh token if there is one (hint `refresh_token`), else the access token (hint `access_token`), and the `client_id`; the client authenticates the way it does at the token address (Basic or in the body). The address passes the same checks as the others (https, public host, the issuer's host and port, no redirect) at sign-in and again just before use.
- **A revocation address that fails the checks at sign-in is dropped, not a sign-in failure.** The sign-in is fine and the record simply has none; removing that account then says "not offered". (A hostile address in a stored record is refused before anything is sent: `Refused`.)
- **Four answers become the panel's plain sentences.** Revoked ("... revoked it too"); not offered ("has no way to revoke it from here"); no answer in time (a timeout, no connection, a 5xx or 429); removed from this computer only (a 400 or 401, a redirect, an address that failed its checks, an unreadable keychain entry, a record Nexus cannot parse). All but the first say the sign-in may still be valid at the provider. With several accounts (removing a service) there is one notice that names each account with its own outcome. When a service could not be removed completely (the keychain refused part-way), the error stays on screen and the revocation words go after it, never in its place.
- **Reset does not revoke.** "Reset everything" removes accounts and keychain entries directly and asks no provider; the notice does not claim otherwise. It is a known limitation, listed under Not built in `nexus-rs/README.md`.
- **The audit line fields did not change.** Removal and revocation write no audit line.
- **The icon is raw pixels, not a PNG.** `png` is only a dev dependency (through `iced_test`) and `image` is not in the tree, so a PNG would add a decoder to the program; 16 KiB of pixels does not. The stripped release program grew from 25 964 744 to 25 982 920 bytes (+18 176, +0.07%), measured on Linux x86_64 from release builds of `1694129` and `633f3ed` with `strip`. The Windows resource adds `icon.ico` (37 710 bytes) and was not measured.
- **`winresource` is a Windows-only build dependency.** The script is empty on Linux and macOS, so those builds do not compile the crate. `Cargo.lock` gained `winresource` 0.1.34, `toml` 1.2.3 and `serde_spanned` 1.1.3 and their small dependencies (all on every platform's lock, built on Windows only); `toml` and `serde_spanned` declare Rust 1.85, `winresource` declares none. If the icon cannot be added the build warns and carries on.
- **The Linux launcher entry looks the icon up by name.** `Icon=nexus-guard` needs the picture in the icon theme, so the bundle ships a hicolor tree and its README says which folder to copy it to. On Wayland the icon applies only if the application id equals the entry's file name, so both are `nexus-guard` and a test keeps them in step.

### Rules in this plan that proved wrong or thin

- **The checklist said M-1 "needs a real sign-in against one self-added service to be worth shipping".** It was built and tested with fakes (a fake service signs in like a built-in); the real run is still open (below).
- **The checklist said M-2 "needs real accounts to test".** The code and its fake-server tests did not; only the claim that a real provider revokes does.
- **`Gateway::catalog()` returns `Arc<Catalog>`, not `&Catalog`,** because the catalog can change under a running server.
- **"`is_safe_service_url` is the one address rule" was thin.** Custom addresses need two more rules (no query, a length cap) that discovered endpoints must not get.
- **The M4 and M5 lists said the panel never calls a provider except to sign in.** It now also asks one to revoke, once, on removal.

### Not verified in M7

- **No revocation against a real provider.** Only the fake server (`nexus-auth/tests/revoke.rs`) ran. Which of the 24 services advertise a revocation address, and whether each accepts a public client's request with only a `client_id`, is unknown; section G of `docs/m3-manual-test.md` is the way to find out.
- **Accounts signed in before M7 have no saved revocation address,** so removing one says "not offered" until the user signs in again (a refresh keeps the address; it does not add one).
- **No add-service run against a real service,** and no real sign-in to one.
- **The icon:** seen only as X11 properties on Linux (`WM_CLASS` `nexus-guard` and a 64 by 64 `_NET_WM_ICON`, in a nested X server). Not seen on Wayland, in a real launcher with the entry installed, on macOS (the `.icns` copy and `CFBundleIconFile` were not run on a Mac) or on Windows (`build.rs` was type-checked against `winresource` on Linux but never built on Windows, so the resource, its warning path and the MSRV of the new dependencies are unconfirmed; CI on Windows will be the first run).
- **The screenshots came from the demo build in a nested X server** (software renderer), the same as before; no macOS or Windows rendering was seen. The revoke notices have no screenshots.
- **`cargo audit` was run once, by hand,** against a database dated 2026-12-19; five warnings remain open. The website's npm advisories are open and the site was not built.
- **`the_theme_is_saved_and_a_damaged_settings_file_means_defaults` failed in two full `cargo test --workspace` runs** on a busy machine (and passed alone). It waited a fixed 250 ms for a save that runs on a blocking thread. M7 changed that one test to wait for the file instead; nothing else about it changed. Other tests that `settle()` after an effect that sends no message back may have the same weakness; none was seen failing.

## What moves from today's Rust

History: the source named in this table (`src-tauri/src`, `mcp/`) was removed in M6. Read it in git history before the M6 commits.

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

`crates/nexus-core` also gets the Rust-only gaps: keychain key format, the credential-refresh hook, atomic write permissions, audit reader. OAuth itself lives in `nexus-auth`.

## UI (iced)

Screens:

- Services: catalog with search, accounts per service, add and remove account, mode toggle per account.
- Agents: detect, connect globally, show whether the agent has called.
- Activity: decision log with allow/block filter and search.
- Settings: theme, config folder, reset.
- First run: pick agents, add the first account.

Add-account flows: browser sign-in with waiting and cancel (24 services, and Supabase through the same flow), GitHub device code. There is no paste flow in v1 (Supabase's publishable-key paste was dropped in M3, see "M3 decisions").

Agent connect, global only: Claude Code via `claude mcp add --scope user`; Codex by editing `~/.codex/config.toml` (new writer, none exists today); OpenCode by editing `~/.config/opencode/opencode.json` (key is `mcp.servers.nexus`, checked in M2; see the header table); Cursor and Gemini CLI as copyable snippets.

Native needs: lists, secret text input, modal confirms, open browser, clipboard, light/dark, file-free (no folder picker once projects are gone).

## Milestones

| | Milestone | Done when |
|---|---|---|
| M0 | iced spike | see below |
| M1 | `nexus-core`: policy, accounts, audit, keychain, config, with ported tests | `cargo test` green on Linux, macOS, Windows |
| M2 | `nexus-mcp`: server and upstream client (done, Linux only so far) | an MCP client lists tools and a fake provider call is allowed or refused per the spec |
| M3 | OAuth, GitHub, Supabase flows end to end (built and tested with fakes; the real-account run is `docs/m3-manual-test.md`) | one real account per flow connected and used |
| M4 | `nexus-app` screens (built, tested with fakes and driven in a real window; no real sign-in yet, see "M4 decisions") | all v1 flows work without a terminal: met in the code by M5 (the panel sets up and starts the server); not yet run on a real service manager, agent, macOS or Windows |
| M5 | Agent connect, login service, unsigned packaging scripts, update checking (check-only); see "M5 decisions" | a bundle passes the serve smoke test (Linux run by hand; all three in `cargo test`). **Not done:** signing, installers, downloading an update, real agent and real service runs |
| M6 | Open-source prep; see "M6 decisions" | built on branch `rust-oss-m6`: old stack removed, CI pinned, licence files, `SECURITY.md`, audit closed, clean checkout builds and passes. **Not done (the owner):** confirm the licence and holder, enable private vulnerability reporting, replace `release.yml`, decide on history, make the repository public |
| M7 | Gaps from the parity checklist: M-1 user-added services, M-2 revoke at the provider, M-4 app icon, and the dependency audits; see "M7 decisions" | built on branch `rust-gaps-m7`, tested with fakes. **Not done:** a real revoke at any provider, an add-service run against a real service, the icon on macOS and Windows, the website's npm advisories, M-3, M-5 and M-6 |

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

1. Licence. Proposed in M6: MIT OR Apache-2.0 (files and Cargo in place; iced is MIT, so nothing forces a copyleft licence). The owner confirms the licence and the copyright holder before the repository goes public.
2. Existing keychain entries are keyed by project. Plan: no migration; this is alpha, users re-add accounts. Confirm.
3. Reinstate "limit to one resource" in v1.1 as a per-account scope. 9 existing tests cover the idea.
4. Is the bearer token plus a random port enough for local access, or should the server use a Unix socket where the agent supports it? (M2 built the token and port; the token sits in plain text in each agent's own config file, so it protects against browsers and unrelated processes, not against a reader of that file. A Unix socket would not change that.)
5. Windows and macOS keychain behaviour with a single signed binary needs a real test before M5.
6. ~~Daemon (`nexus serve` as a login service) or server embedded in the app.~~ Resolved 2026-12-18: the server runs as a login service (`nexus serve`); the control panel is the second mode of the same binary (see Workspace layout).

## Risks

- Leaving Tauri means owning installers, signing and auto-update (`cargo-packager` or `cargo-dist` plus a self-update crate).
- iced and egui have weaker screen-reader support than a webview. Track it and revisit.
- `rmcp` or any MCP crate may lag the MCP spec; the surface we need is small enough to hand-roll.
- Each of the 24 remote services signs in differently; budget time per service, and treat services outside `services.json` as display-only until added.

## Final review (2026-12-19)

A fresh-eyes review of master `bfaf9ac` found 0 High, 2 Medium and 10 Low (R1 to R12; the table is in `docs/audit-closure.md`, "Final review"). CI was green on Linux, macOS and Windows. Fixed on the branch `rust-review-fixes`; decisions that shape later work:

- **Provider words (R2).** Nexus's own transport and protocol errors use fixed wording by case and never the address, the query or the client library's text. What a provider's tool returns, including its own tool error text (`isError`), is the tool's output and is passed on with the token redacted. A JSON-RPC error shows its code only.
- **Scopes (R1).** The read-scope filter is a deny-list. The claim is now "scopes whose names say read or view, minus write-like names and wildcards", best effort. The boundary is the gateway's annotation rule and the keychain; the person reads the consent screen.
- **Keychain records (R3).** The Windows credential store refuses a value over 1280 UTF-16 characters and a real token record is about 1500. `ChunkedSecretStore` (`nexus-core/src/secrets.rs`) keeps a record that fits in one entry exactly as before and stores a bigger one as chunks of at most 1000 characters: a header `nexus-chunked-v1:<set>:<chunks>:<length>` at the key, chunks at `key#a1`, `key#a2`, ... or `key#b1`, ... A new record goes to the set the header does not use and the header is switched last, so a write that fails part way leaves the old record whole and readable; a read with a missing chunk or the wrong length is an error, never part of a secret.
- **Accepted, documented in `SECURITY.md`:** address checks look at the shape of the name (R5), redaction is exact-string (R6), the agent name in Activity is self-reported (R8), `safe-writes` does not expire (audit F12).
- **MSRV (R4).** 1.89, with a CI job on the declared minimum.

On PR #33 (head `c167534`) the `msrv` job ran rustc 1.89.0 and passed, and the test jobs on Linux, macOS and Windows (fmt, clippy and tests) passed. Not verified: the chunked keychain on a real Windows machine (`docs/m3-manual-test.md`, E2), and anything committed after `c167534` until CI runs on it.

## Open items carried forward

Each milestone runs in a fresh session, so anything not written here is lost. Update this list as items close.

- **M3 (closed in code, open in the field):** the redact fix, the OAuth audit findings, Supabase on the generic token shape and the refresh hook are built and tested with fakes (see "M3 decisions"). Still open: run `docs/m3-manual-test.md` with real accounts, one per flow, and record which of the 24 services refuse the same-host rule.
- **M3 → M4 (closed):** the panel calls `AuthClient::begin_sign_in`, opens the link itself, shows waiting with a cancel button, runs `check_new` before the browser opens and `finish_sign_in` afterwards; "Sign in again" is `AccountTarget::Existing`. The panel never calls a provider except to sign in, so it needs no `TokenRefresher`: only `nexus serve` refreshes. Revoking at the provider on account removal was built in M7 (see "M7 decisions").
- **M3 → M5:** `NEXUS_GITHUB_CLIENT_ID` must be set (run time or build time) for GitHub to appear; release builds need the repository variable, as in `docs/github-app-setup.md`.
- **M4 (closed):** the spike fixes and the interactions are done (see "M4 decisions"). Still open from it: HiDPI on a real HiDPI display, macOS and Windows rendering, a first look at the real window on each OS.
- **M4 → M5 (closed in code):** the panel writes the agent files (Claude Code, Codex, OpenCode, Cursor, Gemini CLI), sets up and starts the login service, and no longer shows `nexus serve`. Still open: connect a real agent and read the audit name it sends (`agents.rs` fragments: only Gemini's is confirmed from source), and run the service on a real systemd, launchd and Task Scheduler (`docs/m5-manual-test.md`).
- **M4 → later:** keyboard access (iced 0.14 gives focus to text inputs only) and screen readers. Revisit when iced adds focusable buttons, or if a custom focus layer is cheap. (The banner that pushed the page down is fixed.)
- **M5 (closed):** `claude mcp add --header` is not used: files are written directly. `nexus serve` is in the single `nexus-app` binary and the service runs that same program. `request_access` keeps its audit line, marked `check: true` (see "M5 decisions").
- **M5 → M6 (still needs the user; M6 changed none of it):** a signing identity per system and the CI secrets; the update key pair (generate offline, put the public half in `UPDATE_PUBLIC_KEY_B64` and the address in `UPDATE_MANIFEST_URL`, both in `update.rs`) and somewhere to host bundles and the signed manifest; `.msi`/`.dmg`/`.AppImage` wrappers if wanted; an optional CI smoke step that builds the unsigned bundle (it needs no secrets but a release build per OS is slow); hiding the Windows console window at log-on; downloading an update (needs the hash from a verified manifest and a signed installer). Cursor's header support is still unconfirmed.
- **M5 → later:** a person who set the server up by hand and then presses "Set up" gets a service that is registered but not started, so after a reboot the service starts and the hand-started copy is gone; that is the intended end state but the panel does not explain it beyond "The server is running now, but it was not started by this service". Backups next to agent files accumulate.
- **M6 (closed in the repository):** `SECURITY.md` records that Nexus trusts an upstream service's tool annotations as an accepted risk, and that the keychain does not protect against a hostile process of the same user on Linux and Windows.
- **M6 → the owner (nothing here can do these):** confirm the licence and the copyright holder (`LICENSE-MIT`, README maintainer note); enable GitHub private vulnerability reporting (`SECURITY.md` points at it); replace `.github/workflows/release.yml` before any tag (`docs/release-workflow-draft.md`) and set up signing identities and the update key pair; decide whether to rewrite or squash history before making the repository public; make it public; run `docs/m3-manual-test.md` (real sign-ins) and `docs/m5-manual-test.md` (real agents and services).
- **M6 → next code work:** the MISSING rows of `docs/parity-checklist.md` still open after M7: M-3 update download, M-5 installers and signing, M-6 diff view. Also the website: rewrite it for v1, remove the stale `release.json` and real project names, redeploy, confirm the worker change, and fix its npm advisories (`docs/audit-closure.md`, F87).
- **M7 (closed in code, open in the field):** user-added services, revoking at the provider and the icon are built and tested with fakes (see "M7 decisions"). Still open: run section G of `docs/m3-manual-test.md` with real accounts to find which services really revoke; add a service against a real MCP server and sign in; see the icon on Wayland, macOS and Windows and build `build.rs` on Windows (CI is the first run); the five `cargo audit` warnings wait for iced and `keyring`. Not built, small: Reset does not revoke; accounts signed in before M7 have no saved revocation address until they sign in again; the revoke notices have no screenshots.
- **Anytime:** a remote `execute` opens two upstream sessions per call; reuse them if it shows up in practice.
- **Final review (closed in code, open in the field):** R1 to R12 are fixed or accepted (see "Final review"). Still open: a Windows tester signs in to a service with long tokens (`docs/m3-manual-test.md`, E2) and the first CI run of the `msrv` job.
