# Security

## Reporting a vulnerability

Use GitHub's private vulnerability reporting: open the **Security** tab of this repository and choose **Report a vulnerability**. Do not open a public issue or pull request for a security problem. Give the version or commit, what you did, what you expected and what happened. Please do not include real tokens or keys; describe where they would appear instead.

Nexus is alpha software with no released version yet. Only the current `master` is supported. There is no bounty.

## What Nexus protects, and against whom

The adversary is a **coding agent running as the same user, with shell access**. An agent can be wrong, prompt-injected or malicious. Nexus is built so that an agent which goes through Nexus can use a service only as far as you allowed, and never obtains the key.

Nexus promises three things:

1. **An agent cannot extract a provider credential by calling Nexus.** Tokens are read inside the server process only. There is no tool, command or helper that prints one.
2. **An agent can only do what the account's mode allows.** Every refusal happens before any tool call to the provider.
3. **No secret appears in tool output, errors or the audit log.**

It does **not** promise: protection from a process that skips Nexus (a provider's own CLI, a browser, an MCP server the agent starts itself), protection from a same-user process that reads the keychain or edits Nexus's files (see "Accepted risks"), or any sandboxing of the file system.

## How the pieces work

**The local server (`nexus serve`).**

- It listens on `127.0.0.1` only. The port is random (20000 to 31999), chosen at first run and kept. No environment variable changes the address.
- Every route checks, in order: the `Host` header must be present, appear once and name `127.0.0.1`, `localhost` or `[::1]`; any `Origin` header is refused, even an empty one or `null`; then a random 256-bit bearer token, compared in constant time, must be in `Authorization: Bearer`. A token in the URL is not accepted. This stops web pages (including DNS rebinding) and unrelated local processes. It does not stop an agent that can read its own config, which is acceptable because that agent is allowed to use Nexus.
- `GET /healthz` is the one route that needs no token. It returns a fixed body and nothing about the user.
- The port and token are in `local-server.json` in the config folder, mode `0600` in a `0700` folder (Linux and macOS). Request bodies are capped at 1 MiB. The server says "401, Bearer" and never points agents at an OAuth server.

**Agents never hold keys.** Provider tokens are stored in the operating system's keychain under `account:<service>:<account_id>` and read inside the server for one call. A tool result has any string equal to the token replaced with `[redacted]`. Types that hold a secret print nothing useful in `Debug` or `Display`; a compile-time test checks it. Nexus's own error text (it could not connect, the service did not answer in time, the service answered with HTTP status N, its reply was not valid, it rejected the sign-in, a protocol error with its code) is fixed wording chosen by case: it never repeats the service's address or query, the client library's words or a path. What a provider's tool returns, including its own tool error text (an `isError` result), is the tool's output: it is passed on to the agent with the token redacted. Only Nexus's own transport and protocol errors are fixed wording; a JSON-RPC error from the service shows its code, not its message.

**Allow or block, before the provider.** The decision comes from `nexus-core` (`policy`, `gateway`): an unknown or ambiguous account, or `connection_id` or `workspace_path` in the arguments, blocks first. A read allows. A non-destructive write runs only when the account is in `safe-writes` mode, which is set in the control panel and read again on every call, and a damaged mode file means `read-only`. A destructive or unannotated tool never runs, in any mode. Supabase and GitHub use fixed read lists (14 and 19 tools). A service with no address is never contacted. There are no approvals: every refusal is a `block` with a reason.

**Upstream traffic.** https only, no redirects, a fresh MCP session per call. An agent cannot choose the address; it comes from the catalog.

**The audit log.** `audit.jsonl` (`0600`, size-capped, rotated) has one line per decision with `ts`, `agent`, `service`, `account`, `operation`, `decision`, `reason`. It never has an argument or a token. The allow line is written before the provider is called; if it cannot be written, the call does not run.

**Sign-in.** OAuth endpoints must be https, on a host whose name looks public (checked by its shape, see "Accepted risks"), on the issuer's host and default port; the advertised `resource` must equal the service's address; redirects are off; bodies are capped; every request has a timeout. The loopback page for the browser flow accepts one valid callback and ignores strays, and never echoes the code or state. Nexus requests only scopes whose names say read or view, and refuses a scope that names a write-like word (`write`, `update`, `merge`, `pay`, `admin` and a longer list) or holds a wildcard. Scope names are the provider's own, so this is best effort and not a security boundary: look at the consent screen before you approve it. A stored token record's endpoint is checked again before a refresh, so a tampered record cannot redirect a refresh token.

**Agent settings.** Nexus edits an agent's settings file only when you press Connect or Replace, writes a `0600` backup first, touches only the `nexus` entry, writes the file `0600`, and never prints the token. It never edits a project's own `.mcp.json`.

**Updates.** The app only checks for a newer version: a release manifest with a detached Ed25519 signature, a version strictly newer than the running one, and a link to the release page. Nothing is downloaded or run. No update key or address is set yet, so the check is off.

## Accepted risks

These are known and chosen, not bugs. Each is also a place a future change could improve.

- **Nexus trusts an upstream service's tool annotations.** For the 24 built-in remote services and for any service you add yourself (which can be any public https address you type), whether a tool is a read, a safe write or destructive comes from the service's own `readOnlyHint` and `destructiveHint`. A hostile or mislabelled service can mark a delete as read-only, and Nexus will run it for an agent that is allowed to read. A service you add yourself gets a sign-in for the address you typed, and Nexus refuses to use that sign-in for any other address (see the next point). Nexus asks only for scopes whose names say read or view at sign-in, which may limit what such a tool can do where the provider honours scopes, but scope names are a best effort (see "Scope names are the provider's" below), and the annotation rule is the boundary Nexus itself enforces. Native Supabase and GitHub use fixed allowlists instead.
- **Address checks look at the shape of the name, not where it points.** An address must be https, on the normal port, with no user name, password or fragment, and a host that is not an IP address, `localhost`, a name with no dot or one with a private suffix (`.local`, `.internal`, `.lan` and so on). Nothing resolves DNS, so a name that points at a private or loopback address (for example `127-0-0-1.nip.io`) passes. This is accepted because only the control panel can add a service, a sign-in is needed before anything is sent to it, and `fits_address` stops a saved sign-in being re-pointed to another address. No agent can write `added-services.json` through Nexus.
- **Redaction replaces the exact token string only.** Any string in a tool result equal to the token (or to its secret fields) becomes `[redacted]`. A token the service echoes back base64-encoded, URL-encoded, in another case or split across two strings is not recognised. It would take an upstream tool that returns the `Authorization` header in a changed form, and such a service already holds the token.
- **The agent name in Activity and the audit log is self-reported.** It is the name the agent sends at `initialize`, and all agents share one bearer token, so an agent can send another's name. The audit log and Activity would then show the wrong agent, and the panel's "has called" check, which matches that name, can be fooled. The decision itself does not depend on the name.
- **Scope names are the provider's, so the read-scope filter is best effort.** Nexus picks scopes from what the service advertises, keeping only those whose names say read or view and none that name a write-like word or hold a wildcard. A provider can name a scope that reads and also writes (`read_merge` is refused only because "merge" is on the list), or one with no read word at all that Nexus then never asks for. The filter is a deny-list and cannot be complete. A token with more reach than read is still stored only in the keychain and still cannot be used for a write through Nexus (the gateway's annotation rule decides), but a process that reads the keychain could use it. The check that counts is the provider's consent screen.
- **`safe-writes` does not expire.** An account switched to `safe-writes` stays there until the person switches it back in the control panel; there is no timer. The panel shows the state, and a damaged mode file means `read-only`.
- **The OS keychain does not protect against a hostile process of the same user on Linux and Windows.** The Secret Service on Linux and the Credential Manager on Windows have no per-application access control, so any process of the same user can read Nexus's entries directly, without going through Nexus. The keychain protects against other users and stolen disks. An agent with shell access that is determined to read a token can.
- **On macOS the keychain access list depends on the signature of the `nexus` binary staying stable.** A signed build keeps its access across updates. An unsigned build, or a rebuild, prompts again, and choosing "Always Allow" lets any program of that user read the entry.
- **Nexus's own files can be edited by a same-user process.** The account, mode and audit files, `added-services.json` and `local-server.json` are in the user's config folder. An agent that edits `modes.json` can switch an account to `safe-writes` without going through Nexus, one that edits `added-services.json` can point a new service name at an address of its choosing (a sign-in is still needed before anything is sent to it). It cannot make Nexus send an existing account's sign-in to a new address: every saved sign-in records the address it was made for, and a call is refused, with nothing sent, when the service's address no longer matches (a sign-in with no recorded address is refused for a service you added), and one that reads `local-server.json` has the server token. The rules bind agents that call Nexus, not one that edits files. Only Unix file modes (`0600`, `0700`) are set; on Windows the files inherit the folder's permissions.
- **The token sits in plain text in each connected agent's settings file.** That is how those agents authenticate to an HTTP MCP server. It protects against browsers and unrelated processes, not against anything that can read that agent's config.
- **A port squatter could receive the token.** If `nexus serve` is not running, another process of the same user could bind the saved port and receive the `Authorization` header. A process of the same user could read the token from the config anyway.
- **Refreshing a rotating token from two processes at once.** The refresh lock is per process; `nexus serve` and the panel could refresh the same account together, and one would then ask you to sign in again. This costs convenience, not secrecy.
- **Secrets are not zeroed in memory,** and a crash dump could contain one.
- **Unsigned builds.** Until signing identities exist, bundles are unsigned and macOS and Windows will warn.
- **The old Node app's tracked `.mcp.json` is still in other checkouts.** The previous app wrote a `nexus` entry with its address, port 3939 and a workspace path into a repository's `.mcp.json`, and this repository tracked its own. Removing that file from `master` does not clean copies in existing git worktrees or in other clones; delete them by hand. Claude Code lets a project's entry shadow the user-level one, so the Agents screen names any such folder it finds under `projects` in `~/.claude.json`.
- **Not hardened yet:** keyboard access and screen readers in the control panel (iced 0.14 gives focus to text inputs only); the unverified behaviour of real providers listed in `docs/v1-rust-plan.md` under "Not verified".

## Supply chain

The workspace builds from `nexus-rs/Cargo.lock`. `rmcp` is pinned to an exact version because it sits on the security boundary. CI actions are pinned to full commit SHAs. Dependabot opens weekly update pull requests. `unsafe` code is forbidden in the workspace. The release workflow and signing are not set up yet (`docs/release-workflow-draft.md`).
