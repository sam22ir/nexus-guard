# M5 manual test: real agents, real login service, real machines

The automated tests use temporary folders and fakes. They cannot show that a real agent reads what Nexus writes, that a real service manager accepts the service file, or that the app works on macOS and Windows. These checks do. Run them once before M5 is called done, then whenever `connect.rs`, `service.rs` or the packaging changes.

Everything below touches your real agent settings and your real login. Nexus keeps a `0600` backup of each settings file before it changes it (`<file>.nexus-backup-<time>` next to it), and "Remove from login" and "Disconnect" undo the rest. Use a machine you can afford to tidy up.

## Before you start

- Build or unpack Nexus: `cargo run -p nexus-app` from `nexus-rs/`, or unpack a bundle from `packaging/build-bundle.sh` / `.ps1` (unsigned: macOS and Windows will warn).
- Optional, to keep the test away from your real accounts: `export NEXUS_CONFIG_DIR=/tmp/nexus-m5` before starting the panel. The login service remembers that folder, so remove the service at the end (step 8).
- If an old Nexus (the Node server on port 3939) is running, leave it; step 4 shows how the panel treats its entry.

## 1. Set up the server from the panel (no terminal)

1. Open the panel. On first run, step 1 should offer **Set up the Nexus server**; otherwise open Agents.
2. Press it. Expect: a notice saying the server is set up to start at log-in and is running, and the dot turning green ("Server running").
3. Check the system's view of it (this is the only terminal step, and it is a check, not a setup):
   - Linux: `systemctl --user status nexus-guard` (active, `ExecStart=… serve`), and `~/.config/systemd/user/nexus-guard.service` exists.
   - macOS: `launchctl print gui/$(id -u)/com.nexusguard.serve`, and `~/Library/LaunchAgents/com.nexusguard.serve.plist` exists.
   - Windows: Task Scheduler has "Nexus Guard server" with a "At log on" trigger.
4. Log out and back in (or reboot). Expect the server running without opening the panel: Agents shows green. **Record on Windows whether a console window appears at log-on** (known, not fixed).

If a step fails, the panel's notice names what was missing (for example "systemctl is not available"). Copy it into the report.

## 2. Connect Claude Code

1. Agents, Claude Code card. Expect "Not connected" (or "Points elsewhere" if an old `nexus` entry exists: that is step 4).
2. Press **Connect**. Expect a notice naming `~/.claude.json` and, if the file existed, its backup.
3. Open `~/.claude.json`: `mcpServers.nexus` has `type: http`, the `http://127.0.0.1:<port>/mcp` address and an `Authorization: Bearer …` header. Everything else in the file is unchanged. `ls -l` shows mode `-rw-------`.
4. Start a new `claude` session. `/mcp` should list `nexus` as connected. Ask it to "list my Nexus accounts" (the `nexus.accounts` tool).
5. Open Activity in the panel. Record the **agent name** on the new line (this is what the "has it called" match uses; `agents.rs` guesses `claude`). If the card on Agents does not show a call count after refreshing, the fragment is wrong: note the exact name.

## 3. Connect Codex, OpenCode, Gemini CLI, Cursor

Repeat step 2 for each agent you have. What to check in each file:

| Agent | File | Look for |
|---|---|---|
| Codex | `~/.codex/config.toml` | a `[mcp_servers.nexus]` table with `url` and `http_headers`; your comments and other tables untouched |
| OpenCode | `~/.config/opencode/opencode.json` | `mcp.servers.nexus` with `type: remote`, `oauth: false`, `headers`. If your OpenCode is an older version that expects the name directly under `mcp`, the panel refuses and says so: record the version |
| Gemini CLI | `~/.gemini/settings.json` | `mcpServers.nexus` with `httpUrl` and `headers` |
| Cursor | `~/.cursor/mcp.json` | `mcpServers.nexus` with `url` and `headers`. **Header support is unconfirmed:** after restarting Cursor, check whether its MCP panel shows `nexus` connected and whether a call reaches Activity |

For each, record: did the agent load it, did a call reach Activity, and the agent name on the Activity line (these become the real `audit_fragments` in `agents.rs`).

## 4. An old `nexus` entry

If an agent already has a `nexus` entry pointing at the old server (port 3939), its card says "Points elsewhere" and the button says **Replace…**.

1. Press it. Expect a dialog naming what it points at and where the backup goes. **Cancel** changes nothing (check the file).
2. Press it again and choose **Replace it**. Expect the entry replaced, a backup next to the file, and every other server in the file untouched.
3. Press **Disconnect**. Expect only the `nexus` entry removed. (It does not bring the old entry back; the backup has it.)

Project files: if a repository you use with Claude Code has its own `.mcp.json` with a `nexus` entry (the old server's, in this repository's root, for one), Claude Code uses that one inside that project instead of the one Nexus wrote. The Claude Code card names the folder (never the address) and says the project's entry takes priority. Open a session in that folder and run `/mcp`: record whether it shows the old `nexus`. Then remove or edit that entry yourself (Nexus never does) and check it shows the new one.

## 5. Re-running and editing

1. Press **Connect** on an already-connected agent: "already set as wanted", no new backup file.
2. Edit the file by hand to add a comment (JSONC) and press Connect: the panel should refuse with a fixed message and leave the file alone. Use **Settings** on the card to copy the snippet instead.

## 6. Service controls

1. Settings, "Login service": **Stop**. Agents' dot goes grey within a few seconds (it re-checks every 4 seconds). A Claude Code call should now fail to reach `nexus`.
2. **Start**. Green again.
3. Start the server by hand in a terminal (`nexus serve`) while the service is stopped, then press **Start** in the panel: it should refuse and say another server is running. Stop the hand-started one (Ctrl-C).
4. Move the program (rename the folder it is in): the service now points at a missing program. Put it in a new place, open the panel from there, and press **Use this copy**. Expect the service to run the new path.

## 7. Updates

Settings, "Updates", **Check for updates**. Expect "not switched on in this build yet" (there is no key or address). No network request should be made: check with `ss -tp | grep nexus` or a firewall log if you want proof.

## 8. Undo everything

1. Settings, **Remove from login**. The unit, plist or task is gone (Linux: the `.service` file is deleted; check with `systemctl --user status nexus-guard`).
2. **Disconnect** each agent, or restore the backups.
3. Delete `NEXUS_CONFIG_DIR` if you made one.

## What to send back

A short list: per agent, loaded yes/no and the Activity agent name; per OS, whether set-up, start, stop, log-on start and remove worked, the exact notice text of any failure, and whether a console window showed on Windows. Anything that printed a token anywhere (the panel, a notice, a log, `serve.log`) is a bug: stop and report it.
