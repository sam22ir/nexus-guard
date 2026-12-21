# Nexus Guard: decisions log (v1)

Decisions for the Rust rebuild. The reasons and the evidence are in `docs/v1-rust-plan.md`, in the section named in the last column. The decisions of the earlier project-based app are in `docs/old-app/DECISIONS.md` and are history; where the two differ, this file wins.

| Date | Decision | Status | Plan section |
| --- | --- | --- | --- |
| 2026-12-17 | v1 is an account bucket: a service has several signed-in accounts and the agent names the account on each call. No projects, workspaces, environments or topology | Locked | What v1 is |
| 2026-12-17 | The whole app is Rust (core, MCP server, sign-in, keychain, iced UI). No Tauri, no webview, no Node | Locked | What v1 is |
| 2026-12-17 | Open source from the start | Locked; licence choice awaits the owner | What v1 is |
| 2026-12-17 | The agent is the adversary: same user, shell access. v1 promises no credential extraction through Nexus, only what the account's mode allows, and no secret in output or log. It does not promise protection from a same-user reader of the keychain | Locked | Threat model |
| 2026-12-17 | Account mode `read-only` (default) or `safe-writes` replaces write grants and production gating; set only in the app | Locked | Behavior spec |
| 2026-12-17 | Decisions are `allow` or `block`; there is no approval step | Locked | Behavior spec |
| 2026-12-18 | UI: iced 0.14.0, software renderer only | Locked | Spike (M0) |
| 2026-12-18 | The server runs as a login service (`nexus serve`); the control panel is the second mode of the same binary | Locked | Workspace layout |
| 2026-12-18 | MCP SDK: `rmcp` 3.16.0 pinned, hand-written handler, `reqwest` with `rustls` on the `ring` provider, https only and no redirects upstream | Locked | M2 decisions |
| 2026-12-18 | Local access: random port (20000 to 31999) and a random bearer token in `local-server.json` (`0600`); Host and Origin refused on every route; token never in the URL | Locked | M2 decisions |
| 2026-12-18 | Supabase uses the generic OAuth code and renews; the publishable-key paste flow is dropped | Locked | M3 decisions |
| 2026-12-18 | OAuth endpoints must be https, public and on the issuer's host; `resource` must equal the service address; no redirects, 1 MiB body cap, timeouts | Locked | M3 decisions |
| 2026-12-19 | The default config folder is `<old folder>/v1`; user-added services go in `added-services.json`; Reset deletes a fixed list of names only | Locked | M5 decisions |
| 2026-12-19 | Agent settings files are edited directly (never `claude mcp add --header`), with a `0600` backup, only the `nexus` entry, and a confirmed replace of a foreign one | Locked | M5 decisions |
| 2026-12-19 | `request_access` stays in the audit log, marked `check: true` | Locked | M5 decisions |
| 2026-12-19 | Update checking only: a signed manifest, a strictly newer version, a link to the release page. Nothing is downloaded or run | Locked | M5 decisions |
| 2026-12-19 | The old Node, Tauri and React stack is removed from the tree; history keeps it. Nothing in history is rewritten | Locked | M6 decisions |
| 2026-12-19 | Licence `MIT OR Apache-2.0`, copyright holder "Nexus Guard contributors" | Proposed: the owner must confirm before the repo goes public | M6 decisions |
| 2026-12-19 | Security reports go through GitHub private vulnerability reporting | Proposed: the maintainer must enable it | M6 decisions |
| 2026-12-19 | Removing an account deletes its keychain entry first and never waits on a provider; asking the provider to revoke (RFC 7009) is a best-effort second step with a short limit and no retry, and the panel says per account what happened | Locked | M7 decisions |
| 2026-12-19 | GitHub accounts are revoked by hand (revoking needs the app's client secret, which Nexus does not hold); Supabase advertises no revocation endpoint | Locked | M7 decisions |
| 2026-12-19 | `added-services.json` is read strictly (one bad entry makes the whole file damaged and it is never overwritten); a service may not take a built-in's name or id | Locked | M7 decisions |
| 2026-12-21 | Licence Apache-2.0 only, replacing the proposed `MIT OR Apache-2.0`. The project is no longer maintained: no updates, fixes or releases; Dependabot removed | Locked | — |

## Standing rules

- Only the person using the control panel can add or remove an account, switch a mode or connect an agent. Agents cannot grant themselves access.
- Nexus does not sandbox the filesystem or stop direct provider use; rollback belongs to the provider.
- No agent settings file is changed except by a button the person pressed, and every change leaves a backup.
- Nexus trusts a service's own tool annotations (an accepted risk, in `SECURITY.md`).
