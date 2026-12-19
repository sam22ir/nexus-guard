# M3 manual test: real sign-in, per flow

The automated tests use fake providers on 127.0.0.1. They cannot show that a real service accepts what Nexus sends. These checks do, one flow at a time. Run them once before M3 is called done, and again whenever sign-in code changes.

Nothing here needs the iced app (M4). A small command-line harness stands in for it: `nexus-rs/crates/nexus-auth/examples/manual_sign_in.rs`. It is a test aid, not part of the product.

## Before you start

- Use throwaway or low-stakes accounts. Sign-in asks only for scopes whose names say read or view (best effort: scope names are the provider's), but a bug could still send a token somewhere it should not go.
- The harness refuses to run unless `NEXUS_CONFIG_DIR` is set, and it keeps credentials in its own keychain service, `com.nexusguard.m3-manual-test`. It does not touch your real Nexus accounts or the `com.nexusguard.app` keychain entries used by `nexus serve`.
- It prints addresses, account names, expiry times and tool names. It never prints a token, code or verifier. If you ever see one in its output, that is a bug: stop and report it.
- Linux needs a running secret service (GNOME Keyring or KWallet) for the keychain. macOS and Windows use the system keychain.

```sh
cd nexus-rs
export NEXUS_CONFIG_DIR=/tmp/nexus-m3          # empty folder, deleted at the end
alias m3='cargo run -q -p nexus-auth --example manual_sign_in --'
m3 list                                          # "No accounts in /tmp/nexus-m3"
```

Commands: `sign-in <service> <label>`, `device <label>`, `list`, `refresh <service> <label>`, `tools <service> <label>`, `remove <service> <label>`.

## A. Generic MCP OAuth (a remote service)

Pick one service that supports dynamic client registration. Linear (`https://mcp.linear.app/mcp`) and Notion are the usual first tries; any of the 24 in the catalog works.

1. `m3 sign-in linear work`
2. The harness prints an address and waits. Open it in a browser and approve.
3. The browser lands on a plain Nexus page ("Nexus received the sign-in. You can close this tab and go back to Nexus."). The page must not show the code or state, and the address bar will show `http://127.0.0.1:<port>/oauth/callback?...`.
4. The harness prints `Signed in: linear/work (id acc_...)` and a token line: expiry, `refresh token: yes|no`, scope, token endpoint.
5. **Note which scopes were requested at sign-in.** Write down, for each service you try, the `scope=` in the address from step 2 (what Nexus asked for) and the `scope` in the token line (what the provider granted), and compare them with the service's own consent page. Keep both with the service's name in your notes (and in `docs/v1-rust-plan.md` if a service surprises you). Every scope Nexus asked for must be one whose name says read or view; a write-like word in either one means `read_scopes` (`nexus-auth/src/discovery.rs`) needs the word added, not something to accept. Read the provider's consent screen too: scope names are the provider's and the filter cannot be complete.

Look for:

| What | Good | If not |
|---|---|---|
| Sign-in address | starts with the service's own https auth host; has `code_challenge_method=S256`, a `resource=` equal to the service's MCP address, a `state` | A different host, no `S256`, or no `resource` means discovery or the URL builder is wrong |
| Scope shown | only scopes whose names say read or view (`read`, or the service's read scope), and what the consent screen says matches | A write scope was requested: the scope choice in `nexus-auth/src/client.rs` is wrong; remove the account at the provider |
| Page after approval | Nexus page, status 200 | "This is not the sign-in Nexus is waiting for" or blank: the callback listener or redirect URI is wrong; check the provider accepted `http://127.0.0.1:<port>/oauth/callback` as a redirect |
| `refresh token: no` | acceptable only if the service never issues one (Nexus then asks you to sign in again at expiry) | If the service documents refresh tokens, `offline_access` was not requested or not granted |
| Refused with "address" or "host" text | The service's discovery named an auth server on another host. Nexus refuses that on purpose (every endpoint must be on the issuer's host). Record the service and what it returned; this is the design question noted in the plan, not a crash | |

6. Cancel and deadline: run `m3 sign-in linear second`, open nothing, press Ctrl-C. It must stop within a second and report cancelled. Then try the address in a browser: the loopback page must be gone (connection refused).
7. Strays: run it again, and while it waits open `http://127.0.0.1:<port>/` and `http://127.0.0.1:<port>/oauth/callback?code=x&state=y` in a browser. Both must show an error page ("Not found." and "This is not the sign-in Nexus is waiting for.") and the harness must keep waiting. Then complete the real sign-in.
8. Replay: after step 4 completes, reload the callback address from the browser history. The connection must be refused.

## B. GitHub device code

Needs the Nexus GitHub App's client id (see `docs/github-app-setup.md`; Device Flow enabled, no client secret).

1. `export NEXUS_GITHUB_CLIENT_ID=<the app's client id>`
2. `m3 device me`
3. It prints `https://github.com/login/device` and a code like `ABCD-1234`. Open the address, type the code, approve.
4. After approving, the harness prints `Signed in: github/me`.

Look for:

| What | Good | If not |
|---|---|---|
| Verification address | exactly `https://github.com/login/device` | Anything else is refused by Nexus; if GitHub changed it, update the host check |
| Poll timing | no "slow down" complaint from GitHub; sign-in completes within a few seconds of approving | Repeated polling errors mean the interval is too short; check `slow_down` handling |
| Token line | `refresh token: yes`, expiry about 8 hours, token endpoint `https://github.com/login/oauth/access_token` | `refresh token: no`: the app was registered with token expiry turned off. Nexus then cannot renew and will ask to sign in again |
| Expired code | wait out the code's lifetime (15 minutes) on a second run without approving: it ends with "The code ran out before it was approved" | Hangs forever: expiry is not being enforced |
| Denied | on a third run press Cancel on GitHub's page: "The sign-in was declined or did not complete" | |
| Cancel | Ctrl-C during the wait stops within a second | |

## C. Supabase

Supabase uses the same code as A with fixed addresses. The pasted publishable key flow was dropped (see the plan): there is no key to paste.

1. `m3 sign-in supabase personal`
2. Open the address, pick an organization, approve.
3. Check the sign-in address host is `api.supabase.com`, the scope is `organizations:read projects:read database:read`, and the `resource` is `https://mcp.supabase.com/mcp`.
4. `m3 list` must show `refresh token: yes`. If Supabase returns no refresh token, Supabase accounts will not renew and the user signs in again at expiry; write that down.

If the registration step fails (`/platform/oauth/apps/register`), Supabase may have closed or moved dynamic registration. That endpoint and the scope names were copied from the old Tauri app and are the least verified part of this milestone.

## D. Refresh

For each account from A, B and C:

1. `m3 refresh <service> <label>`: it prints `Refreshed and saved.` and a new expiry.
2. Run `m3 refresh` a second time straight away. With rotating refresh tokens this also succeeds because the saved record was updated; if it fails with "sign in again" the new refresh token was not saved.
3. `m3 tools <service> <label>` still works after the refresh (the new access token is accepted).

**GitHub needs a close look here.** GitHub's documentation lists `client_secret` among the parameters of the refresh request, and `docs/github-app-setup.md` says device-flow tokens renew without one. Only a real account settles it. If `m3 refresh github me` prints "The service no longer accepts this sign-in. Sign in again." straight after a fresh sign-in (GitHub answers `incorrect_client_credentials`; the harness does not show the code), then GitHub App user tokens cannot be renewed without a client secret. That is not a crash: Nexus treats it as a revoked sign-in, so the user signs in again every 8 hours. Record it in the plan; the fixes are an app without token expiry (the setting "Expire user authorization tokens" off, then there is nothing to renew) or shipping a client secret, which the plan avoids.

A failure to refresh means one of: the provider rejected the token (`Revoked`, sign in again), the token endpoint was not reachable (`Failed`, retry), or the stored endpoint no longer passes the address check.

Forcing a real expiry (optional): GitHub's access tokens last 8 hours. Leave an account overnight, run `m3 tools github me`, and check it still answers. The harness reads the stored expiry, so it will refresh before using a token that is about to lapse.

## E. Tool lists against the allowlists

These close the two "not verified in M2" items in the plan.

1. `m3 tools github me` lists GitHub's tools and compares them with `GITHUB_READ_TOOLS` (19 names). Every allowlisted name should be offered. Names reported as "NOT offered" are stale: harmless (an unknown name just fails upstream) but fix the list.
2. `m3 tools supabase personal` does the same for `SUPABASE_READ_TOOLS` (14 names). Also read the full listing: any tool that looks read-only but is missing from the allowlist, or any allowlisted name that actually writes, is a finding.
3. `m3 tools linear work` (or the service from A): the kinds shown (`read`, `write`, `destructive/unlabelled`) come from the service's own annotations. Check a few against what the tool really does. `destructive/unlabelled` means the service did not say, and Nexus blocks it.

Copy the output of 1 and 2 into `docs/v1-rust-plan.md` under the allowlist notes, with the date.

## E2. Long tokens on a Windows keychain

The Windows Credential Manager refuses a value over 1280 UTF-16 characters (2560 bytes), and a real token record (JWT access and refresh tokens as JSON) is about 1500. Nexus saves a record that big as several keychain entries (`nexus-core/src/secrets.rs`, `ChunkedSecretStore`). Linux and macOS tests cannot show that the real Windows store accepts the chunks, so a Windows tester must:

1. Sign in to a service whose tokens are long (any of the 24 that issues JWTs; try more than one). Sign-in must finish with "Signed in", not "The system keychain refused the request."
2. Run `m3 tools <service> <label>`: the tool list must come back (the token was read back whole).
3. Run `m3 refresh <service> <label>` and `m3 tools` again: the replaced record must read back too.
4. Open Credential Manager, Windows Credentials: under `com.nexusguard.m3-manual-test` there are entries named `account:<service>:<id>` plus `…#a1`, `…#a2`, and so on (or `#b1`, `#b2` after a refresh). Never `#a` and `#b` entries together for one account.
5. `m3 remove <service> <label>`: every one of those entries must be gone.
6. Run the ignored keychain test once: `cargo test -p nexus-core --test secrets -- --ignored` (it writes 2 KB and 4 KB records to the `nexus-core-test` service and deletes them).

## F. After

```sh
m3 remove linear work
m3 remove github me
m3 remove supabase personal
rm -rf /tmp/nexus-m3
```

Then revoke each app at the provider (GitHub: Settings, Applications, Authorized GitHub Apps; Supabase: Account, Authorized apps; the service's own connected-apps page). The harness's `remove` deletes the local keychain entry but does not ask the provider to revoke; the panel's Remove does (next section).

## G. Revoke at the provider, from the panel

The harness's keychain is not the panel's, so this runs in the real panel (`cargo run -p nexus-app`), with a throwaway account on each service you try. Nothing has been run against a real provider yet: only fakes (`nexus-auth/tests/revoke.rs`).

1. Add an account to a service whose sign-in advertises a revocation address (any of the 24 that does; the panel does not say which, so try more than one). Before removing it, open the service's connected-apps page and confirm Nexus is listed.
2. Press Remove on that account and confirm. The account must disappear from the list at once, and the notice must say "Asking <service> to revoke it too…", then one of: "<service> revoked it too", "has no way to revoke it from here", "did not answer in time", or "from this computer only".
3. Open the connected-apps page again. After "revoked it too" Nexus must be gone from it. After any other answer it may still be listed: say so in your notes and revoke it by hand.
4. GitHub: remove a GitHub account. The notice must say how to revoke it at GitHub and offer an "Open GitHub" button that opens `https://github.com/settings/apps/authorized`; Nexus must still be listed there until you revoke it by hand. Supabase: the notice must say it has no way to revoke from here (its metadata lists no revocation endpoint; checked 2026-12-19).
5. Take the network down (or point the service at an address that never answers) and remove an account. The account must still go at once, and the notice must say the provider did not answer, within about five seconds.
6. Confirm nothing in the panel, the terminal output or `audit.jsonl` shows a token.

## What a passing run proves, and what it does not

Proves: a real provider accepts Nexus's discovery, registration, PKCE exchange and refresh; the loopback page behaves with real browsers; tokens land in the keychain in the shape `nexus serve` reads; allowlists match the live tool lists.

Does not prove: the iced screens (M4); agents calling through `nexus serve` with these accounts (the harness uses its own keychain service, so `nexus serve` will not see them; that check waits for M4's add-account screen); behaviour on macOS and Windows keychains unless you run it there.
