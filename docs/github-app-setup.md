# GitHub App setup

Each person connects Nexus to their own GitHub account. Nexus does this with one
GitHub App that you register once; every user approves it with their own login.
Nothing is shared, and tokens stay in each user's OS keychain.

## Register the app (once, by the project owner)

1. GitHub → Settings → Developer settings → GitHub Apps → New GitHub App.
2. Name: for example "Nexus Guard". Homepage URL: your site.
3. Turn **off** Webhook.
4. Repository permissions, all **Read-only**: Contents, Metadata, Issues, Pull requests.
5. Check **Enable Device Flow**.
6. "Where can this app be installed?": **Any account**, so other people can use it.
7. Create the app. Copy the **Client ID** (public, not a secret).
8. Do not generate a client secret. Nexus does not use one, and no secret may be built into the program.

## Give the build the client ID

The app reads `NEXUS_GITHUB_CLIENT_ID` from the environment when it runs, or the value baked in when it was built (`option_env!` in `nexus-rs/crates/nexus-auth/src/device.rs`). The run-time value wins. Without either, GitHub shows as unavailable in Services.

For release builds, add the client ID as a repository **variable** (not a secret) and export it as `NEXUS_GITHUB_CLIENT_ID` in the build step of the release workflow (see `release-workflow-draft.md`).

## What a user sees

1. Services → GitHub → Add account. Nexus shows a short code and opens github.com.
2. They enter the code and approve.
3. The Nexus account gets the label the user typed in the dialog (several GitHub accounts can be added, each with its own label).

## Details worth knowing

- Tokens come from device flow. Whether they renew without a client secret is not settled: GitHub's own reference lists `client_secret` for the refresh request. Nexus sends none and treats GitHub's `incorrect_client_credentials` as a revoked sign-in, so a person signs in again (see "Decisions to look at again" in `v1-rust-plan.md`, section M3). If a real account shows it, turn off "Expire user authorization tokens" on the app.
- The server sends the token to the GitHub MCP server at `https://api.githubcopilot.com/mcp`. GitHub's docs do not say which token types that server accepts, so test a real connection before releasing (`m3-manual-test.md`).
- Reads only: Nexus allows only its GitHub read list itself (19 tools), and the app's permissions are read-only as well.
