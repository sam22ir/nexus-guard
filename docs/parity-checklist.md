# Parity checklist: the old stack against v1

Written for M6, before the old stack (`src/`, `src-tauri/`, `mcp/`, the root Node files) was removed. It lists every user-visible feature and security behaviour of the old Node, Tauri and React app and says where v1 (`nexus-rs/`) stands.

Status words:

- **Replaced**: v1 has it. The crate, file and test are named.
- **Dropped**: left out of v1 on purpose. The reason is given and is in `docs/v1-rust-plan.md` (the plan).
- **MISSING**: in v1 scope, or a plan promise, and not built. Each has a size estimate and an owner. None is a security gap.

Result: **no unexplained MISSING row.** Three MISSING rows remain (M-3, M-5 and M-6) and each is explained at the end of this file. M-1, M-2 and M-4 were built in M7 and are Replaced below. Paths are inside `nexus-rs/crates/` unless they start with `docs/`.

The old tests are the spec the plan used: 162 Node tests (62 ported as they were, 49 re-keyed from workspace to account, 51 dropped with the project model) and 92 Rust tests. The Node test titles are mapped one by one in the Node test table below.

## 1. What an agent sees (MCP surface)

| Old behaviour | Status | Where in v1 |
|---|---|---|
| Three dotted tools `nexus.context`, `nexus.request_access`, `nexus.execute`; nothing else listed | Replaced, with `nexus.context` becoming `nexus.accounts` (no project to describe) | `nexus-mcp/src/surface.rs`; `nexus-mcp/tests/e2e.rs` `underscore_and_service_aliases_are_callable_but_never_listed`, `accounts_lists_labels_modes_and_status_and_sends_the_user_to_nexus` |
| Underscore spellings (`nexus_execute`) hidden but callable | Replaced | same test |
| Legacy `nexus_get_project_context`, `nexus_check_target` | Dropped: deprecated for one release in the old app, and there is no project to get | none |
| `supabase__*` and `github__*` usability aliases, same policy path as `nexus.execute` | Replaced, now `<service>__<tool>` for every service, and the alias must name an account | `e2e.rs` `no_account_named_blocks_and_aliases_always_need_one` |
| Any other `<provider>__*` through the "self-added" passthrough, `approval_required`, no provider contact | Dropped: v1 has no approval step, so a service with no address blocks and is never contacted | `nexus-core/tests/gateway.rs` `a_service_with_no_address_blocks_and_is_never_contacted` |
| `request_access` returns allow or block, never a credential | Replaced | `e2e.rs` `request_access_answers_allow_or_block_and_runs_nothing`; `gateway.rs` `request_access_agrees_with_execute_about_a_missing_sign_in` |
| `execute` forwards a read through Nexus and blocks writes and project-switch arguments | Replaced | `gateway.rs` `a_read_is_forwarded_with_this_accounts_own_credential_and_nothing_leaks`, `nexus_internal_argument_keys_are_refused_in_any_case` |
| Decisions `allow`, `approval_required`, `block` | Dropped to `allow \| block`: nothing could resolve an approval | `nexus-core/src/policy.rs`; `policy.rs` test `verdicts_and_modes_have_stable_wire_names` |
| Plain-JSON `POST /mcp` fallback returning the `nexus.context` shape | Dropped: v1 serves Streamable HTTP only, through `rmcp` | `nexus-mcp/src/server.rs` |
| `POST /session`, `GET /context`, `DELETE /session` and `X-Nexus-Session` tokens | Dropped: the whole server is behind one bearer token, and sessions are the MCP SDK's own | `nexus-mcp/src/local.rs` |
| stdio transport behind `NEXUS_ALLOW_STDIO` | Dropped: HTTP only (plan, "Decisions already made") | none |
| Workspace pinned per request (`X-Nexus-Workspace`, `?workspace=`, MCP roots fallback) | Dropped: no projects or workspaces; the agent names the account on each call | plan, "What v1 is" |
| Two agents never share a target | Replaced as "two accounts of one service never share a credential" | `gateway.rs` `two_accounts_of_one_service_never_share_a_credential`; `e2e.rs` `two_agents_with_different_accounts_never_share_a_target` |
| Agent name recorded on each audit line | Replaced | `e2e.rs` `a_2026_07_28_client_with_no_session_gets_the_same_answers_and_is_named_in_the_audit` |
| Caller cannot switch project through a tool argument (`workspace_path`, `connection_id`, `project_ref`) | Replaced for `connection_id` and `workspace_path`; provider arguments such as `project_id` pass through on purpose | `gateway.rs` `nexus_internal_argument_keys_are_refused_in_any_case`, `provider_arguments_like_project_id_pass_through_untouched` |
| Account named at top level and in arguments checked separately | Replaced | `gateway.rs` `account_is_checked_at_the_top_level_and_inside_arguments_separately` |

## 2. Decision rules

| Old behaviour | Status | Where in v1 |
|---|---|---|
| Native Supabase and GitHub read allowlists; everything else blocks | Replaced (14 and 19 tools; Supabase gained four account-level reads) | `nexus-core/src/catalog.rs`; `policy.rs` `the_native_read_lists_are_fourteen_and_nineteen`, `an_agent_can_find_a_supabase_project_id_in_any_mode` |
| Remote service: only a tool that says it is read-only goes through; no annotation means destructive | Replaced | `policy.rs` `an_unlabelled_tool_is_destructive`, `only_a_read_goes_through_in_read_only_mode` |
| Tool must be in the service's current tool list | Replaced | `gateway.rs` `a_tool_not_in_the_services_list_is_blocked`; `nexus-mcp/tests/upstream.rs` `every_call_reads_the_tool_list_again` |
| Write grant per binding, off by default, read from the app only | Replaced by the account mode `read-only` (default) or `safe-writes`, read again on every call | `gateway.rs` `a_safe_write_is_refused_by_default_and_the_reason_says_how_to_allow_it`, `the_mode_is_read_again_on_every_call`, `a_damaged_mode_file_means_read_only`, `nothing_in_the_call_can_grant_writes` |
| A grant for one binding does not apply to another | Replaced | `gateway.rs` `safe_writes_on_one_account_does_not_apply_to_another` |
| Switching writes on never lets destructive or unlabelled tools through | Replaced | `gateway.rs` `safe_writes_never_lets_destructive_or_unlabelled_tools_through` |
| "Never writes in production" | Dropped: no environments. The account mode is the gate (plan, "Decision rules") | none |
| Binding scope: limit an account to one project or site, with `applyResourceScope` | Dropped from v1 (plan, "Out of v1"; open question 3 plans it for v1.1). The nine Node tests for it are the spec when it returns | none |
| Guard: overrides (`auto-approve`, `review-each-time`, `always-block`), cost axis, escape hatch, central table | Dropped: post-MVP and out of v1 | none |
| Unknown tools and unknown services fail closed | Replaced | `gateway.rs` `unknown_service_blocks_and_lists_the_choices`, `writes_and_unlabelled_tools_never_reach_the_provider` |
| Not signed in, or a different service, never contacts anything | Replaced | `gateway.rs` `an_account_that_is_not_signed_in_never_contacts_the_provider` |
| Services added by the user are signed in to and held to the read-only rule; only public https addresses; cannot redefine a built-in | Replaced (M-1, built in M7): the panel adds and removes them, and `nexus serve` reads the same file | `nexus-core/tests/catalog.rs` `a_custom_service_with_a_safe_address_is_remote`, `a_custom_service_can_never_redefine_a_built_in_or_native_one`; `nexus-core/tests/custom_services.rs` `an_added_service_can_never_take_a_built_in_name_or_id`, `a_hand_edited_file_cannot_shadow_a_built_in_either` |

## 3. Local access

| Old behaviour | Status | Where in v1 |
|---|---|---|
| Host header must be `127.0.0.1`, `localhost` or `[::1]`; any `Origin` header refused; 403 on every route | Replaced, the nine `local-origin` tests ported | `nexus-mcp/src/local.rs`; `nexus-mcp/tests/http_surface.rs` `foreign_or_lookalike_hosts_are_refused`, `any_origin_header_is_refused_including_null_and_loopback`, `a_foreign_host_is_refused_with_403_on_every_route` |
| Fixed port 3939 (`NEXUS_HTTP_PORT`) | Replaced by a random port chosen at first run; no environment variable can change the listen address | `nexus-mcp/tests/local_access.rs` `first_run_makes_a_port_and_a_token_and_later_runs_keep_them`, `the_server_listens_on_loopback_only`, `a_taken_port_is_reported_not_silently_changed` |
| No authentication on the local server | Replaced by a random bearer token in `local-server.json` (`0600`), compared in constant time, never read from the URL | `http_surface.rs` `every_route_but_healthz_needs_the_bearer_token`; `local_access.rs` `the_settings_file_and_folder_are_private`, `the_token_compares_exactly_and_never_prints` |
| `GET /healthz` | Replaced, the one route with no token | `http_surface.rs` `healthz_answers_without_a_token` |
| 1 MiB body limit, bad bodies and wrong methods refused | Replaced | `http_surface.rs` `bad_bodies_and_wrong_methods_are_refused_and_the_server_stays_up` |
| Server runs only while the desktop app is open | Replaced and improved: a login service runs `nexus serve`, so agents keep working with the panel closed | `nexus-app/src/service.rs`; `nexus-app/src/tests/service.rs` |
| Node server, bundled as a Node single-executable plus a keychain sidecar | Replaced by one Rust binary, `nexus` | `nexus-app/src/main.rs`, `cli.rs`, `serve.rs` |

## 4. Credentials, sign-in and refresh

| Old behaviour | Status | Where in v1 |
|---|---|---|
| Keychain storage of service logins; no app password | Replaced, key `account:<service>:<account_id>` | `nexus-core/src/secrets.rs`; `secrets.rs` test `the_keychain_key_is_account_service_id`; `accounts.rs` `a_label_with_a_colon_never_changes_the_keychain_key` |
| Generic MCP OAuth: discovery, dynamic registration, PKCE, `resource` | Replaced and hardened | `nexus-auth/src/discovery.rs`, `exchange.rs`, `client.rs`; `nexus-auth/tests/discovery.rs`, `browser_flow.rs` |
| Supabase sign-in on its fixed endpoints, read scopes | Replaced through the generic code; now renewable | `nexus-auth/src/client.rs`; `nexus-auth/tests/browser_flow.rs` |
| Supabase publishable-key paste form | Dropped: nothing in v1 uses a project key; `get_publishable_keys` is not on the allowlist (plan, "Supabase and the publishable key") | none |
| GitHub device flow (code, polling, `slow_down`, expiry) and refresh | Replaced | `nexus-auth/src/device.rs`; `nexus-auth/tests/device_flow.rs` |
| Token refresh once on a 401, then a revoked marker | Replaced, with a per-key lock so two calls refresh once | `nexus-auth/src/refresh.rs`; `nexus-core/tests/refresh_hook.rs`; `nexus-auth/tests/gateway_refresh.rs` |
| Supabase tokens never refreshed (a known old gap) | Fixed | `nexus-auth/tests/refresh.rs` |
| Sign-in callback: state check, deadline, cancel | Replaced and hardened (strays ignored, one use) | `nexus-auth/src/callback.rs`, `browser.rs`; `nexus-auth/tests/browser_flow.rs` |
| `nexus-keyring` helper that prints a stored token | Deleted on purpose: it let any same-user process read a token (audit finding F2) | none |
| `nexus-oauth` helper binary | Dropped: folded into the library | none |
| Atomic write plus `0600` for settings files | Replaced by one helper | `nexus-core/src/fsutil.rs`; `nexus-core/tests/fsutil.rs` |
| Config folder per OS, `NEXUS_CONFIG_DIR` override | Replaced (`<old folder>/v1`) | `nexus-core/src/config_dir.rs`; `nexus-core/tests/config_dir.rs` |
| Revoke the token at the provider when an account is removed | Replaced (M-2, built in M7), not run against a real provider. Removal deletes the keychain entry first and never waits on the provider; then it asks the provider to revoke where the service advertises an RFC 7009 address. GitHub shows manual steps and a link; Supabase advertises none | `nexus-auth/tests/revoke.rs` `sign_in_keeps_the_address_and_the_refresh_token_is_what_is_revoked`, `a_2xx_is_revoked_a_400_or_401_is_refused_and_a_5xx_is_no_answer`, `a_provider_that_never_answers_is_no_answer_after_the_short_limit`, `a_redirect_is_refused_and_the_target_gets_nothing`, `a_hostile_address_in_a_saved_record_is_refused_and_nothing_is_sent`; `nexus-app/src/tests/revoke.rs` `a_provider_that_never_answers_does_not_hold_up_the_removal`, `github_gets_manual_steps_and_a_link_and_is_never_asked`, `no_message_or_effect_carries_the_sign_in` |

## 5. Audit

| Old behaviour | Status | Where in v1 |
|---|---|---|
| Per-project audit log, secret-free, session, project, environment, resource, operation, decision | Replaced by one global `audit.jsonl` (`0600`, size-capped, rotated): `ts`, `agent`, `service`, `account`, `operation`, `decision`, `reason`, plus `check` | `nexus-core/src/audit.rs`; `nexus-core/tests/audit.rs`; `gateway.rs` `audit_lines_never_contain_a_credential_or_the_call_arguments` |
| The decision is written before the provider call | Replaced | `gateway.rs` `the_allow_is_in_the_audit_file_before_the_provider_is_called`, `if_the_allow_cannot_be_written_the_call_does_not_run` |
| The audit line carried the raw session token (audit finding F9) | Fixed: there is no session token and no argument in a line | `audit.rs` `a_line_has_exactly_the_seven_fields` |
| Audit text cannot forge a second line | New | `audit.rs` `agent_supplied_text_is_capped_and_cannot_forge_a_second_line` |
| Activity screen with allowed and blocked filters and search | Replaced | `nexus-app/src/viewmodel.rs`; `nexus-app/src/tests/logic.rs`, `flows.rs` `activity_reads_the_real_audit_file` |

## 6. The desktop app

| Old screen or feature | Status | Where in v1 |
|---|---|---|
| Services: catalog, search, sign in, add and remove an account | Replaced; several accounts per service | `nexus-app/src/ui/view.rs`, `model.rs`; `flows.rs` `adding_an_account_saves_it_and_its_token`, `removing_an_account_deletes_the_account_and_its_keychain_entry` |
| Remove deleted nothing from the keychain (audit: only filtered state) | Fixed: keychain entry first, and a refusing keychain stops the removal | `flows.rs` `if_the_keychain_refuses_the_account_stays_and_the_user_is_told`; `accounts.rs` `removing_an_account_deletes_its_keychain_entry_and_its_mode` |
| Write switch per binding | Replaced by the safe-writes switch per account | `flows.rs` `the_mode_toggle_is_saved_where_the_server_reads_it` |
| Agents: detect, connect, show whether an agent has called | Replaced for Claude Code, Codex, OpenCode, Cursor, Gemini CLI | `nexus-app/src/agents.rs`, `connect.rs`; `flows.rs` `agents_are_found_by_program_or_by_their_folder`, `audit_names_are_matched_loosely_to_agents` |
| Connect writes the agent's own file; backup first; atomic; keeps other servers | Replaced, global rather than per project | `nexus-app/src/tests/connect.rs` (27 tests, for example `only_the_nexus_entry_changes_and_the_order_and_indent_are_kept`, `running_connect_twice_changes_nothing_the_second_time`) |
| A confirm step with a diff before any agent config is written (standing rule in `CONTEXT.md`) | Replaced in part: the person presses Connect, a `0600` backup is always made, and replacing a different `nexus` entry asks first and names what it replaces. No diff is shown. See M-6 | `connect.rs` `an_old_nexus_entry_is_replaced_only_after_a_yes_and_never_echoed` |
| Import or remove other ("unmanaged") MCP entries in a project's agent config | Dropped: per-project; v1 only reports a project file whose own `nexus` entry shadows the user-level one, and never edits it | `connect.rs` `a_project_mcp_json_with_an_old_nexus_entry_is_counted_and_never_touched` |
| Test an agent connection (project file, HTTP, session, approval, config) | Replaced by the server status dot (`local-server.json` plus `/healthz`) and the "has called" line | `nexus-app/src/server.rs`; `flows.rs` `the_server_status_follows_local_server_json_and_healthz` |
| Start, stop and show the Node server; "Get Node.js" prompt | Replaced by Set up, Start, Stop and Remove for the login service; no Node | `nexus-app/src/service.rs`; `flows.rs` `the_login_service_buttons_go_through_the_fake_service` |
| First-run wizard (project, agent, check connection) | Replaced (agents, first account, server) | `nexus-app/src/ui/view.rs`; `flows.rs` `first_run_connects_the_ticked_agents_and_leaves_the_rest` |
| Settings: theme, reset local data | Replaced; reset lists what goes and keeps `local-server.json` | `flows.rs` `reset_removes_what_it_says_and_keeps_the_server_settings`, `reset_never_touches_the_old_apps_files` |
| Dark and light themes following the system | Replaced (a choice stored in `app-settings.json`) | `nexus-app/src/prefs.rs`, `ui/style.rs`; `flows.rs` `the_theme_is_saved_and_a_damaged_settings_file_means_defaults` |
| Update notice with "Install and restart" (Tauri updater) | Replaced in part: a signed check that links to the release page; nothing is downloaded or run. See M-3 | `nexus-app/src/update.rs`; `nexus-app/src/tests/update.rs` |
| Projects: add, edit, switch, folder inspection, create folder, git identity | Dropped: no projects (plan) | none |
| `.nexus/project.json` and the connection registry | Dropped | none |
| Bindings view and the connection checklist | Dropped: no bindings; the agent names the account | none |
| Topology canvas (agents, projects, service accounts) | Dropped: out of v1 (plan) | none |
| Guard view, rules, overrides | Dropped: post-MVP | none |
| Home overview, project page, live sessions list | Dropped with projects. Activity and the per-agent "has called" line cover what a person needs | none |
| Scan the project's `.env` files for service keys an agent could use directly | Dropped: it scanned one project folder. A global version is possible later; nothing in v1 scans a folder | none |
| Bind a GitHub repository or a Supabase project to a project | Dropped: inside an account the agent picks the repository or project (`list_projects`, `search_repositories`) | `policy.rs` `an_agent_can_find_a_supabase_project_id_in_any_mode` |
| Add a service by name and address, remove it | Replaced (M-1, built in M7): the "Add a service" form and "Remove this service" in the panel | `nexus-app/src/tests/services.rs` `the_form_checks_then_saves_and_selects_the_new_service`, `removing_a_service_with_accounts_asks_first_then_removes_everything`, `if_the_keychain_refuses_the_service_stays_listed`; `nexus-app/src/tests/widgets.rs` `the_add_service_boxes_take_text_and_enter_submits`, `the_remove_service_question_names_the_service_and_its_accounts` |
| Window and tray icons, bundle icons | Replaced (M-4, built in M7), minus the tray (dropped, no tray in v1). The window icon and application id, the Linux `.desktop` `Icon=`, the macOS `icon.icns` and the Windows resource. Not seen on macOS or Windows | `nexus-app/src/ui/app.rs` tests `the_window_has_an_icon_of_the_size_it_says`, `the_launcher_entry_matches_the_application_id` |
| Tray quick-approve spike (`tray_spike.rs`, never wired) | Dropped: no tray and no approvals in v1 | none |

## 7. Build, release and tests

| Old behaviour | Status | Where in v1 |
|---|---|---|
| Tauri installers: macOS `.dmg`, Windows NSIS, Linux `.deb` and `.AppImage` | MISSING. v1 makes unsigned archives only. See M-5 | `nexus-rs/packaging/` |
| Signed update bundles and a signing key in CI | MISSING by design until the user supplies keys. See M-5 | `docs/release-workflow-draft.md` |
| `scripts/smoke-server.mjs`, `scripts/smoke-installer.mjs` | Replaced | `nexus-rs/packaging/smoke-test.sh`, `smoke-test.ps1`; `nexus-app/tests/serve_smoke.rs` |
| CI: Node tests, web build, Tauri tests on three systems | Replaced by fmt, clippy `-D warnings` and `cargo test` on three systems | `.github/workflows/ci.yml` |
| Website (`nexus guard website/`) | Kept untouched except where noted in `docs/audit-closure.md` | `nexus guard website/` |

## Node test titles

The plan counted 162 Node tests (62 ported as they were, 49 re-keyed from workspace to account, 51 dropped). Ported tests carry a `/// Node:` doc comment in `nexus-core/tests/*.rs` naming the source test and whether it was kept (KEEP), re-keyed (ADAPT) or is new (NEW). The 51 dropped tests are the ones about project manifests (`edge-cases`, `http-edge` workspace and symlink cases), roots (`roots-fallback`), session tokens and fingerprints (`nexus-server`, `nexus-http-server`), write grants and binding scopes for a binding (`remote-service` limit rules), the environment axis, Guard overrides and the cost axis (`guard-policy`), and the `.nexus` ancestor walk. Their v1 equivalents, where the rule survives with an account in place of a workspace, are the rows above.

## MISSING rows, explained

Nothing here weakens a security rule. M-1 (user-added services), M-2 (revoke at the provider) and M-4 (the app icon) were built in M7: see "M7 decisions" in `docs/v1-rust-plan.md`. The rest are larger than a small fix or need the user.

| # | Missing | Why it is not built now | Size | Who |
|---|---|---|---|---|
| M-3 | Download and install an update, and "Install and restart" | Needs a hash in a verified manifest, a place to put the file and a signed installer; none exists. Nothing is downloaded without verification | Days, and depends on the signing setup | The user (keys, hosting), then a milestone |
| M-5 | Installers (`.dmg`, `.msi`, `.AppImage`, `.deb`), signing and notarization, a release workflow | Needs signing identities, secrets and a hosting place from the user. `docs/release-workflow-draft.md` says what the workflow needs | Days | The user, then the lead |
| M-6 | A diff view before a first connect writes an agent file | The old rule asked for a confirm step with a diff. v1 asks only before replacing a different entry; a backup is always made. Whether to add a diff is a product choice | About 3 hours | The user decides |
