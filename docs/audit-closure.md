# Audit closure: the 2026-12-17 audit of the old app

The audit is the artifact "Nexus Guard audit" (17 December 2026, branch `global-agent-entry`, 91 findings: 3 High, 38 Medium, 45 Low and 5 Unconfirmed). M6 read it in full. This file closes every **High** and **Medium** finding with one line: fixed in v1 (where, which test), not applicable to v1 (why), accepted (why, who decides) or still open (what, who). A short list of Low and Unconfirmed findings that touch v1 follows.

The audit's own threat model is v1's: the adversary is a coding agent running as the same user, with shell access. Finding numbers are the audit's, counted in the order the page lists them (F1 is "Workspace identity is asserted by the caller").

Test names are in `nexus-rs/crates/`; `core` is `nexus-core/tests`, `mcp` is `nexus-mcp/tests`, `auth` is `nexus-auth` (`src/tests.rs` or `tests/`).

**Result:** no High or Medium finding is both in v1 scope and unfixed, except the release workflow (F84, F85), which M6 was told not to edit and which the user must replace before any tag. M6 fixed one finding in code (F58, the read-scope filter) and one in the website worker (F79). Five findings are accepted risks, recorded in `SECURITY.md`. Three need the user: F84, F85 and the website part of F87.

## High

| # | Finding | Status |
|---|---|---|
| F1 | Workspace identity is asserted by the caller | **Not applicable, replaced.** v1 has no workspaces, manifests or project ids. Every route needs the bearer token (`mcp` `every_route_but_healthz_needs_the_bearer_token`), and an agent can only name an account the person added (`core` `unknown_account_blocks_and_lists_the_valid_labels`, `two_accounts_of_one_service_never_share_a_credential`). An agent that holds the token may use any added account; that is the design |
| F2 | `nexus-keyring` prints stored tokens to any caller | **Fixed by deletion.** There is no helper binary. `cli.rs` knows only the panel and `serve` (`cli.rs` test `no_arguments_opens_the_panel_and_serve_serves`), and the manual sign-in example prints no token. The keychain can still be read directly by a same-user process on Linux and Windows: accepted, in `SECURITY.md` |
| F84 | Release actions pinned to mutable tags and hold the signing key | **`ci.yml` fixed, `release.yml` still open.** `ci.yml` pins every action to a full SHA and has `contents: read`. `release.yml` is unchanged (M6 was told not to touch it), still pins by tag, still holds the old Tauri signing key, and fails on the removed stack. **The user must replace or delete it before any `v*` tag is pushed.** What the replacement needs: `release-workflow-draft.md` |

## Medium

| # | Finding | Status |
|---|---|---|
| F3 | Symlinked `.nexus` accepted | **Not applicable.** No `.nexus` project folder is read. The one place v1 follows a symlink, an agent settings file that is a dotfile link, writes through the link on purpose (`nexus-app` `connect` test `a_symlinked_settings_file_is_written_through_the_link`) |
| F4 | Session fingerprint omits `connection_id` and `project_ref` | **Not applicable.** No fingerprint or pinned session context; the account is resolved from the call and the mode is read again on every call (`core` `the_mode_is_read_again_on_every_call`) |
| F5 | Keyring binary fallback to `src-tauri/target/debug` | **Not applicable.** No helper is run. The server reads tokens in-process (`core/src/secrets.rs`) |
| F6 | GitHub repo binding bypassed by search queries | **Not applicable as written** (no repo binding). The same property holds by design: inside an account the agent may read anything the account can. Limiting an account to one resource is out of v1 (plan, open question 3) |
| F7 | `<provider>__<tool>` alias skips the project-switch check | **Fixed.** Aliases take the same path as `nexus.execute` and need an account (`mcp` `no_account_named_blocks_and_aliases_always_need_one`, `nexus_internals_are_refused_and_provider_arguments_pass_through`; `core` `nexus_internal_argument_keys_are_refused_in_any_case`) |
| F8 | Remote tool kind trusts upstream annotations | **Accepted.** Same rule as before (no annotation means destructive; only `readOnlyHint` reads; `destructiveHint: false` is a safe write). Nexus cannot know that a service mislabelled a tool. Recorded as the first accepted risk in `SECURITY.md`. Decider: the owner (the alternative is a per-service tool allowlist, which is a product change) |
| F9 | Audit log stores the raw session token | **Fixed.** A line has exactly seven fields plus `check`; no session token, argument or credential (`core` `a_line_has_exactly_the_seven_fields`, `audit_lines_never_contain_a_credential_or_the_call_arguments`; `mcp` `the_token_never_appears_in_output_errors_or_audit`) |
| F11 | Binding scope fails open on a read or parse error | **Not applicable** (binding scopes dropped). The v1 equivalent, the mode file, fails closed (`core` `a_damaged_mode_file_means_read_only`, `only_an_exact_safe_writes_entry_turns_writes_on`) |
| F12 | Write grants never expire | **Accepted, by design.** `safe-writes` stays on until the person switches the account back in the panel; there is no timer. The panel shows the state. A timed mode is a product choice for the owner |
| F13 | Ancestor walk continues past an unreadable project file | **Not applicable.** No folder walk |
| F14 | Missing environment becomes development | **Not applicable.** No environments. The v1 default is the stricter one: anything unclear blocks (`core` `a_tool_not_in_the_services_list_is_blocked`) |
| F15 | Account check skipped when no account is configured | **Fixed.** `account` is checked at the top level and inside `arguments` separately, a wrong name blocks even with one account, and a provider's own `account_id` argument is not a Nexus account name (`core` `account_is_checked_at_the_top_level_and_inside_arguments_separately`, `a_single_account_is_used_unnamed_but_a_wrong_name_still_blocks`, `a_provider_account_id_argument_is_not_a_nexus_account_name`) |
| F16 | `roots/list_changed` can be cleared during a re-check | **Not applicable.** No roots handling |
| F17 | Session-to-workspace match enforced only for roots-bound servers | **Not applicable.** No workspaces |
| F18 | Remote path skips the `SAFE_ID` checks; `:` collides keychain keys | **Fixed.** The account id is random hex made by Nexus; a label is trimmed, unique per service and sensible; the key is `account:<service>:<id>` (`core` `account_ids_are_random_and_not_derived_from_the_label`, `a_label_with_a_colon_never_changes_the_keychain_key`, `labels_are_trimmed_and_must_be_sensible`, `custom_service_ids_must_be_plain`) |
| F23 | Server runs without sessions and trusts Host and Origin only | **Fixed.** A bearer token is required on every route except `/healthz` (`mcp` `every_route_but_healthz_needs_the_bearer_token`, `the_bearer_scheme_is_case_insensitive`, `any_origin_header_is_refused_on_mcp_even_with_the_token`) |
| F24 | Listen address from an unvalidated environment variable | **Fixed.** The address is the constant `127.0.0.1`; no environment variable reads it (`mcp` `local_access.rs` `the_server_listens_on_loopback_only`) |
| F25 | Fixed port 3939, no server identity check | **Fixed in part, rest accepted.** The port is random and kept, and a taken port is an error that names the fix (`mcp` `first_run_makes_a_port_and_a_token_and_later_runs_keep_them`, `a_taken_port_is_reported_not_silently_changed`). A same-user process could still bind the saved port while Nexus is down and read the `Authorization` header: it could read the token from the config instead, so this is accepted (`SECURITY.md`) |
| F26 | `POST /session` mints tokens with no auth or limit | **Not applicable** (no such route). MCP sessions belong to the SDK and need the bearer token. **Not verified:** whether `rmcp`'s session manager bounds how many sessions an authenticated caller opens; Nexus sets no cap. An authenticated same-user caller can already disrupt the server by other means |
| F27 | Workspace value returned without `path.resolve` | **Not applicable.** No workspace parameter |
| F38 | Supabase tokens are returned to the webview | **Fixed.** No webview. Sign-in happens in `nexus-auth` and the token goes from `finish_sign_in` to the keychain; the panel's messages carry only `Hidden` text (`nexus-app` `tests/logic.rs` `nothing_secret_shows_in_debug_output`, which scans every message and effect `Debug` output for a link, a code or a token; `flows` `adding_an_account_saves_it_and_its_token`) |
| F39 | Keychain commands take any key and any value | **Not applicable.** No IPC commands. Keys are built only by `secrets::keychain_key` (`core` `the_keychain_key_is_account_service_id`) |
| F40 | Production CSP allows the dev server origins | **Not applicable.** No webview, no CSP. The loopback sign-in page sends its own strict CSP (`auth/src/callback.rs`) |
| F41 | `compact_json` slices bytes and can panic | **Not applicable; checked again.** The function is gone. A search of `nexus-rs/crates/*/src` found no byte slicing of text: the audit text caps count characters (`core/src/audit.rs`, `MAX_FIELD_CHARS`) and the two slices in `nexus-auth` start at a `find` result. No profile sets `panic = "abort"` |
| F42 | Fixed temp filename follows symlinks | **Fixed.** One writer: a random-named `0600` temp file made with `create_new` in the target folder, flushed, then renamed; a failed write changes nothing (`core` `fsutil.rs` `a_failed_write_changes_nothing_and_leaves_no_temporary_files`, `it_replaces_the_file_and_leaves_no_temporary_files`, `a_new_file_is_created_0600`) |
| F43 | Agent setup commands accept any folder | **Fixed.** No command takes a folder. Each writer's path comes from the home folder and the agent's own variables; with no home nothing is written (`nexus-app` `connect` test `without_a_home_folder_nothing_is_written`) |
| F54 | Discovered issuer and endpoints are not validated | **Fixed** (M3). https, public host, default port, no userinfo, on the issuer's host; redirects off (`auth/tests/discovery.rs` `http_and_unlisted_origins_are_refused`, the sink-server redirect test) |
| F55 | Authorization, token and registration endpoints skip the https check | **Fixed** (M3), same checks, and the link is opened only if it is https (`nexus-app` `flows` `only_https_links_are_ever_opened`) |
| F56 | `resource` is not checked against the server URL | **Fixed** (M3). The advertised resource must equal the service address (`auth/tests/discovery.rs`) |
| F57 | Loopback listener aborts on a stray connection | **Fixed** (M3). Strays, wrong paths, wrong state and half-open connections are ignored; one valid callback ends it (`auth/tests/browser_flow.rs`, `src/tests.rs`) |
| F58 | Read-scope filter and granted scope are not checked | **Fixed in part (M6), rest accepted.** The filter let `issues:read_update` through because "update" was not a write word. M6 added 27 more words (`update`, `create`, `edit`, `modify`, `send`, `post`, `put`, `patch`, `execute`, `push`, `publish`, `upload`, `insert`, `remove`, `change`, `owner`, `root`, `grant`, `revoke`, `invite`, `deploy`, `import` and plurals) in `auth/src/discovery.rs`; the test `asks_only_for_read_scopes` has the exact string. The granted scope is stored but still not compared with the requested one: providers return different formats, and a strict check would refuse good sign-ins. Nexus's own tool-kind rule is the boundary whatever the token's scope. Decider: the owner, after the real sign-in run |
| F69 | Policy table duplicated in the UI | **Fixed.** The panel has no policy copy; services, modes and decisions come from `nexus-core` (`nexus-app` `viewmodel.rs` and `backend.rs` call the catalog and store) |
| F70 | Delete failures are swallowed and success is shown | **Fixed.** Removal deletes the keychain entry first; a failure keeps the account and tells the person. Reset stops before deleting files if the keychain refuses (`nexus-app` `flows` `if_the_keychain_refuses_the_account_stays_and_the_user_is_told`, `a_reset_stops_before_deleting_files_if_the_keychain_refuses`; `core` `if_the_keychain_entry_cannot_be_deleted_the_account_stays`) |
| F71 | Copy says approval-required calls are "denied" | **Fixed.** There is no approval state; Activity says Allowed, Blocked or Checked (`nexus-app` `viewmodel.rs`; `flows` `activity_reads_the_real_audit_file`) |
| F72 | Folder inspection results race | **Not applicable.** No folder inspection. The v1 equivalent, a late sign-in result, is dropped by request number (`nexus-app` `tests/logic.rs` `a_late_result_from_a_cancelled_attempt_never_touches_the_next_one`) |
| F79 | Waitlist reveals which emails are registered | **Fixed in the worker (M6), not deployed.** `nexus guard website/worker/index.ts` now answers a duplicate with the same body as a new address; the page's "already on the list" message can no longer appear. Not built or deployed here. Decider for deploying: the user |
| F85 | Any `v*` tag or manual run reaches the signing secrets | **Still open (`release.yml`).** The replacement needs an environment with required reviewers and tag protection (`release-workflow-draft.md`). The user |
| F87 | Shipped dependencies have advisories | **Desktop: not applicable** (the npm tree is gone). **Rust: run in M7 (2026-12-19); the five vulnerabilities are fixed and five warnings remain.** See "F87 detail" below. **Website: still open;** read-only `npm audit` found 9 (1 critical), none fixed, because the website is stale and not mine to change. The user |

### F87 detail (M7, 2026-12-19)

**Rust.** `cargo audit` 0.23.0 against `nexus-rs/Cargo.lock` (RustSec database commit `c5d0516f`, 1663 advisories, 502 packages) found 5 vulnerabilities, all in crates that every build uses:

| Crate | Advisory | Fixed by |
|---|---|---|
| `serde_json` 1.0.151 | RUSTSEC-2026-0649, RUSTSEC-2026-0659, RUSTSEC-2026-0650 (a `RawValue` skipping validation; an error message that is not UTF-8; a stack overflow parsing a `Value` from untrusted input) | 1.0.157 |
| `url` 2.5.8 | RUSTSEC-2026-0592 (stack overflow in `Url::origin()` on nested `blob:` URLs) | 2.5.9, with `form_urlencoded` 1.2.3 |
| `ctutils` 0.4.2 | RUSTSEC-2026-0385 (non-constant-time mask generation), reached through `digest`, `hmac` and `hkdf` from `secret-service` and `sha2` | 0.4.9 |

`cargo update -p serde_json -p url -p ctutils` made the fix (four packages, all semver-compatible, no `Cargo.toml` change). The whole workspace test run passes on the new lock, and a second `cargo audit` finds **no vulnerability**.

Five warnings remain. None has a fix to apply:

| Crate | Warning | Why it stays |
|---|---|---|
| `ttf-parser` 0.25.1 | RUSTSEC-2026-0192, unmaintained | iced's text layout (`cosmic-text`) uses it; waits for iced |
| `zbus_names` 4.3.5, `zvariant` 5.15.1, `zvariant_derive` 5.15.1 | RUSTSEC-2026-0371, -0370, -0372, unmaintained | `zbus` comes in through iced (`mundy`) and through `keyring` (`secret-service`); waits for those |
| `lru` 0.16.4 | RUSTSEC-2026-0253, unsound (use-after-free if `LruCache::pop` panics) | In the lock only under `cryoglyph`, the wgpu text renderer, which this build does not enable (iced is pinned to the software renderer); `cargo tree -i lru` finds no path from `nexus-app`. No compatible newer version exists in the lock |

`cargo-audit` is not in CI: the user asked for that. To run it: `cargo install cargo-audit --locked`, then `cargo audit` from `nexus-rs/`. Dependabot (cargo) is on and will propose the updates when upstream ships them.

**Website** (`nexus guard website/package-lock.json`). `npm audit --package-lock-only` (npm 11.16.0, nothing installed, no file changed): 9 vulnerabilities, 1 critical, 7 high, 1 moderate, every one with a fix that needs no major-version change. With `--omit=dev`: 2 (1 critical, 1 high), both in production dependencies as npm counts them. **Nothing was fixed**: the website is stale (see M6 decisions) and changing its lock file is the owner's call.

| Package (locked version) | Severity | What | Fix |
|---|---|---|---|
| `vite` 8.3.1 (a direct dependency) | critical | seven advisories for 8.3.0 to 8.3.6, mostly the dev server (a network-exposed dev server can run code) and `launch-editor` | 8.3.7 or later; `package.json` already allows it (`^8.0.16`) |
| `source-map-js` 1.2.1 (through `vite`) | high | event-loop denial of service, GHSA-68fv-2mgg-jv7q | 1.2.2 |
| `wrangler` 4.139.0, `@cloudflare/vite-plugin` 1.60.0, `miniflare` 5.20260923.0-alpha | high | through `sharp`, `undici` and `ws` (dev dependencies only) | newer releases |
| `sharp` 0.35.4, `undici` 7.29.0, `ws` 8.21.0 | high | `sharp`: GHSA-wq5f-xc86-pv6w; `undici`: seventeen advisories up to 7.30.0; `ws`: GHSA-37g9-w4hg-h9qr, memory exhaustion (all dev only) | `sharp` 0.35.5, `ws` 8.23.0, `undici` later than 7.30.0 |
| `semver` 7.8.5 | moderate | ReDoS, GHSA-rfgr-cjwv-66j6 (dev only) | 7.8.6 |

npm counts `vite` as production because it is listed under `dependencies`, but the critical advisories are about its dev server; whether the built site ships vite at all was not checked. The fix is `npm audit fix` in `nexus guard website/` (no `--force`), then a build and a look at the site. The user.

## Low and Unconfirmed findings that touch v1

- **Fixed or gone with the old stack:** F10 (no git remote is read), F19 to F22 (no scope table, no keyring helper), F28 to F37 (no `/session`, no Node bundle script), F44 to F51 and F53 (no webview or Tauri commands, `tray_spike.rs` deleted), F60 (secret types print nothing: a compile-time test), F61 and F64 (timeouts and a 1 MiB body cap on every sign-in request), F62 (`expires_in` saturates and is clamped), F63 (state compared in constant time), F67 (device flow handles `slow_down`, expiry and denial), F68 (the generic sign-in listener was rewritten and tested in M3), F73 to F78 (no webview), F88 to F91 (`opencode.json`, the tracked local config, duplicate files and stale docs are removed or moved to `docs/old-app/`).
- **Accepted and listed in `SECURITY.md`:** F59 (cross-process refresh race), F65 (a missing auth-method list is read as a public client; the failure is a refused exchange, not a leak).
- **Still open, small, not security:** F66 (`NEXUS_GITHUB_CLIENT_ID` can be set in the environment; it is a public client id, and the run-time value is documented in `github-app-setup.md`), F80 to F83 (website waitlist rate limit and marketing wording: the website still describes the old project-bound product and needs a rewrite for v1; the user), F86 (Apple secrets in `GITHUB_ENV`, gone with `release.yml`; the draft says to import into a temporary keychain instead).

## What this audit did not cover

The audit said so itself and v1 inherits the gaps: Windows `.cmd` argument escaping (nothing in v1 runs a `.cmd`; the Windows login task is a scheduled-task XML import: `windows_register_imports_a_utf16_task_file_then_deletes` is a fake-runner test only), `cargo audit` (not run), and any real provider (everything in v1 is tested against fakes: `docs/m3-manual-test.md`, `docs/m5-manual-test.md`).
