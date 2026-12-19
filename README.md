# Nexus Guard

Connect your agents once. Link your services once.

Nexus Guard is a project-aware scaffold (not yet MVP) for developers who run
several coding agents across several projects. The MVP catalog is about 50
services: Supabase and GitHub are native adapters, the rest go through generic
MCP forwarding. Source of truth: the Notion paper “Nexus — Product & Technical
Strategy”.
Agents reach one persistent local Nexus over HTTP-only
(`http://localhost:<port>/mcp`, `NEXUS_HTTP_PORT` default 3939) with the
workspace pinned per request. Anything an agent does outside Nexus is
unmanaged, not protected — direct provider CLI/MCP/browser use bypasses Nexus.

## Quick start

You need one coding agent (Claude Code, Codex or OpenCode). The installed desktop app ships its local server as a standalone program, so **you do not need Node.js installed** to use it.

Building an installer from source needs **Node.js 25.5 or newer** (the build packs the server into a Node executable). `npm run tauri dev` also works with Node.js 20 or newer; the app then runs the server with your Node and shows a "Get Node.js" prompt if it is missing or too old.

**Installer:** download the build for your system from the project's GitHub Releases. Builds are unsigned for now, so your OS will ask you to confirm opening it:

- **macOS:** the first time, right-click the app and choose Open (or allow it in System Settings → Privacy & Security).
- **Windows:** SmartScreen may say it protected your PC; choose More info, then Run anyway.
- **Linux:** use the `.deb`, or make the `.AppImage` executable and run it.

**Updates:** installed builds from 0.2 check for updates when the app starts and offer "Install and restart" when a newer version exists. AppImage, macOS and Windows installs update this way; `.deb` and `.rpm` installs update by hand. Updates are signed, and the app only installs one whose signature matches the public key built into it.

Settings live in `~/.config/nexus-guard` (Linux), `~/Library/Application Support/nexus-guard` (macOS) or `%APPDATA%\nexus-guard` (Windows).

**From source:** also install Rust (via [rustup](https://rustup.rs)) and the [Tauri desktop libraries](https://tauri.app/start/prerequisites/) for your OS, then:

```sh
npm install
npm run tauri dev
```

The app starts the local Nexus server for you (`http://localhost:3939/mcp`; set `NEXUS_HTTP_PORT` to change the port) and stops it when you close the window. The wizard header shows whether it is running. Without the desktop app you can still run it yourself with `node mcp/nexus-http-server.mjs`.

On first launch the setup wizard takes about two minutes:

1. **Agent:** pick your agent and press Connect. For Claude Code and OpenCode you can connect once for all projects (a user-level entry); other agents get one entry in the project's own config. Nexus keeps your other servers and saves a backup first.
2. **Project:** pick the folder your agent works in.
3. **Check the connection:** restart the agent in that folder and use it as usual. The wizard shows the first call when it arrives, and "Which Nexus project am I in?" is a quick way to trigger one.

Binding Supabase or GitHub to the project is optional (GitHub needs the Nexus GitHub App to be set up; see [docs/github-app-setup.md](docs/github-app-setup.md)) and can be done at the end or later from the Project page (Bindings). Skipped setup resumes from Home ("Finish setup") or the Status checklist on the Project page.

### How the installer is built

`npm run tauri build` first runs `scripts/prepare-bundle.mjs`, which bundles the MCP server into one file (`src-tauri/resources/mcp/`) and builds the `nexus-keyring` helper as a Tauri sidecar (`src-tauri/binaries/`). Both are generated and git-ignored. The `Release installers` workflow does this on Linux, macOS (Apple silicon and Intel) and Windows and uploads a draft release.

## Current state

The desktop interface (dark and light themes, following the system setting) is now scaffolded with:

- a project overview;
- project switching;
- agent sessions;
- service connections;
- routing status (Guard is post-MVP);
- activity history;
- a desktop approval-store setup screen (service logins and typed keys in the OS keychain);
- a Supabase publishable-key form in the desktop app.

The ~50-service catalog (paper §13) is bundled offline; its final list is
pending review. Guard is out of the MVP (paper §14).

The app starts with example projects. You can add projects and service names; these non-secret details are saved locally in the app. No project or agent has been verified or connected to a real service yet.

The desktop version uses the computer's secure keychain for **Supabase publishable keys and MCP approvals**. The browser preview cannot accept keys. Never enter a Supabase secret key, service-role key, database password, or personal access token in this interface. A saved key has not yet been checked against Supabase, and coding agents cannot use it yet.

## Run the interface

```sh
npm install
npm run dev
```

## Build the interface

```sh
npm run build
```

## Run the desktop app

Tauri also needs the desktop libraries for your operating system. After installing them:

```sh
npm run tauri dev
```

The app is being built with Tauri, React, TypeScript, Vite, and Rust.

## Approval-store limits

The desktop app stores service logins and typed keys in the operating system's secure keychain (Linux secret service, macOS Keychain, Windows Credential Manager). There is no app password and no lock. The local Nexus server runs only while the desktop app is open; the app starts and stops it.

The app shows saved project/service names, but never displays the key values. The stdio bridge is archived (see [mcp/README](mcp/README.md) appendix): the persistent HTTP endpoint is the only supported transport.

The browser preview (`npm run dev`) does not use the keychain or accept keys. This is an early approval store, not a finished credential broker. Nexus cannot yet verify which Supabase project owns a key, connect a coding agent, or protect commands run outside Nexus.

The Linux desktop app has built and opened successfully on Linux Mint 22. macOS and Windows have platform code paths (settings folder, keychain, finding Node and agents) and a CI workflow (`.github/workflows/ci.yml`) runs the same tests on them, but neither app has been opened and used by a person yet. `npm run build` checks the web interface only; `npm run tauri dev` opens the desktop app.

## Codex bridge (early)

Codex can discover selected **real provider MCP tools through Nexus**. Nexus forwards approved, read-only Supabase MCP calls instead of building a replacement tool for each provider action. See [the bridge setup and limits](mcp/README.md). This is still a test-stage bridge: approvals do not refresh yet, and an agent with local shell access is not isolated from the keychain helper.

```sh
npm run test:mcp
```
