# Nexus Guard

One-line pitch: Connect your agents once. Link your services once.

Nexus is a local bucket of services, each with one or more signed-in accounts. A coding agent connects to Nexus once and names the service and the account on every call. Nexus uses that account's credentials, applies the rules below and writes the decision to a log. The agent never holds a key. You do not sign out and back in to switch accounts.

This file is the vocabulary and the standing rules. How it is built is in `docs/v1-rust-plan.md`; why each choice was made is in `docs/DECISIONS.md`; threats are in `SECURITY.md`.

## Language

**Service**:
A provider Nexus can talk to, such as Supabase or GitHub. Two are native (Supabase and GitHub, with fixed read lists); 24 are remote services in the bundled catalog (`nexus-rs/crates/nexus-core/data/services.json`); a person may add one by name and https address (the panel's Services screen, "Add a service").
_Avoid_: Account, resource

**Account**:
One signed-in identity at a service, such as a personal GitHub login or a work Supabase organization. It has a label that is unique within its service, a random stable id, and a mode. Its credentials are in the keychain under `account:<service>:<account_id>`. Several accounts of one service can exist at once.
_Avoid_: Connection, binding, project

**Label**:
The name a person gives an account. The agent picks the account by label. Renaming a label never moves the keychain entry, because the key uses the id.

**Mode**:
`read-only` (the default) or `safe-writes`, per account. Set only in the control panel and stored in the config folder; nothing an agent sends can change it. Anything unclear means `read-only`.

**Agent**:
A coding agent that connects to the local Nexus server: Claude Code, Codex, OpenCode, Cursor or Gemini CLI. It is a same-user process with shell access, and it is the adversary the rules are written against.

**Decision**:
`allow` or `block`, with a reason an agent can relay. There is no third state: nothing could resolve an approval, so there is none.

**Tool kind**:
Read, write, destructive or unlabelled. For a remote service it comes from the service's own tool annotations (`readOnlyHint`, `destructiveHint`) in its current tool list. No annotation means destructive. Native services use fixed read allowlists instead.

**Local server** (`nexus serve`):
The MCP server on 127.0.0.1, on a random port chosen at first run, behind a random bearer token. Port and token are in `local-server.json` in the config folder.

**Login service**:
The operating system's way of starting `nexus serve` at login (systemd user unit, launchd agent, Windows scheduled task), so agents keep working when the control panel is closed. It runs the same binary as the panel.

**Control panel**:
The iced window you get by running `nexus` with no arguments: Services, Activity, Agents, Settings and a first-run guide.

**Activity log** (`audit.jsonl`):
One line per decision: `ts`, `agent`, `service`, `account`, `operation`, `decision`, `reason`, and `check` when the line records a "may I?" question that ran nothing. It never holds a token, a secret or the call's arguments. The line for an allowed call is written before the provider is called.

**Config folder**:
`~/.config/nexus-guard/v1` on Linux, `~/Library/Application Support/nexus-guard/v1` on macOS, `%APPDATA%\nexus-guard\v1` on Windows, or `NEXUS_CONFIG_DIR` as given. Holds `accounts.json`, `modes.json`, `audit.jsonl`, `local-server.json`, `app-settings.json`, `added-services.json` (the services a person added; the panel and `nexus serve` read it on every call) and, on macOS, `serve.log`. No secret is stored here.

**Unmanaged action**:
Anything that does not go through Nexus, such as an agent running a provider's own CLI. Nexus cannot promise it saw or stopped it.

## What Nexus is not

- Not a vault or secrets manager: credentials sit in the OS keychain, which protects against other users and stolen disks, not against a hostile process of the same user on Linux and Windows.
- Not an enterprise governance or compliance platform.
- Not a sandbox: it does not stop an agent from reading files, running commands or calling providers directly.
- Not a project router. v1 has no projects, workspaces or environments: the agent chooses the account on each call.

## Standing rules

- Agents never hold provider keys. A token is read inside the server only and never appears in tool output, errors or the audit log.
- Only the person using the control panel can add or remove an account, switch its mode, or connect an agent. An agent can neither add an account nor grant itself writes; `nexus.accounts` tells it to ask the person.
- Every refusal happens before any tool call to the provider. (For a remote service the tool list is read first, so "before any tool call" is the exact promise.)
- A call that names no account, an unknown account, or an ambiguous one is blocked with the list of valid labels. With exactly one account, that account is used. A bare service name never selects an account.
- `connection_id` and `workspace_path` are Nexus internals and are refused as arguments. Provider arguments such as `project_id` pass through.
- Reads allow. Safe writes run only in `safe-writes` mode. Destructive and unannotated tools never run in any mode.
- Upstream traffic is https only, with no redirects. The local server answers only to loopback Host values, refuses any `Origin` header, and needs the bearer token on every route except `GET /healthz`.
- Agent settings files are edited only when the person presses Connect or Replace. Each change makes a `0600` backup, touches only the `nexus` entry, and never prints the token.
- Updates are checked, never downloaded or run: a signed manifest, a version strictly newer than this one, a link to the release page.
- No signing key, update key or provider secret is ever in the repository, a test, a log or a screenshot.

## Visual identity

- Two themes, dark and light, following the system setting by default with a manual choice in Settings. Flat rounded cards, small uppercase section labels, system type, colour used sparingly.
- No brand accent colour. Green means allowed or running, red means blocked or failed, amber means warning. Tests require 4.5:1 contrast for text and 3:1 for status dots on every surface they are drawn on, in both themes.
- iced 0.14.0 with the software renderer. In iced 0.14 only text inputs take keyboard focus; this is a known accessibility limit.
- Every screen is checked in both themes before it counts as done (`docs/ui-screenshots`).
