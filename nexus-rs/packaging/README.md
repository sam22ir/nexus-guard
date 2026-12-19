# Packaging Nexus (unsigned, local)

These scripts make a bundle you can run and hand to a tester on the same kind of computer. They do **not** sign, notarize, upload, tag or release anything, and nothing here installs the login service: the app does that itself, from its own buttons (Agents or Settings).

## What a bundle holds

One program, `nexus` (`nexus.exe` on Windows). With no arguments it opens the control panel; `nexus serve` is the server. They are the same file on purpose: the macOS keychain's access list is per program, so the panel and the login service must be one binary.

| System | Bundle | Notes |
|---|---|---|
| Linux | `nexus-guard-<version>-linux-<arch>.tar.gz` with `nexus`, `nexus-guard.desktop`, `icons/hicolor/` (the launcher icon), `README.txt` | Needs a running Secret Service over D-Bus (GNOME Keyring or KWallet) for the keychain. No `libsecret` library is linked or needed. |
| macOS | `nexus-guard-<version>-macos-<arch>.tar.gz` with `Nexus Guard.app` (`Contents/MacOS/nexus`, `Contents/Resources/icon.icns`, `Info.plist`) | Unsigned, so Gatekeeper asks the person to allow it. |
| Windows | `nexus-guard-<version>-windows-x64.zip` with `nexus.exe`, `README.txt` | Unsigned, so SmartScreen warns. The icon is inside `nexus.exe` (a resource added by `crates/nexus-app/build.rs`). |

The login service points at the program's own path (`current_exe`). If the bundle is moved, Settings shows "Use this copy", which rewrites the service for the new place.

## Build

From `nexus-rs/`:

```sh
packaging/build-bundle.sh               # Linux or macOS: cargo build --release, then bundle
packaging/build-bundle.sh --bin PATH    # bundle a program you already built
```

```powershell
packaging\build-bundle.ps1              # Windows
packaging\build-bundle.ps1 -Bin PATH
```

Output goes to `packaging/dist/` (ignored by git) or to `$NEXUS_DIST_DIR`. A release build of the whole workspace takes several GB of disk and a few minutes; set `CARGO_TARGET_DIR` to share one build folder.

## Smoke test

```sh
packaging/smoke-test.sh path/to/nexus            # or the unpacked bundle folder
```

```powershell
packaging\smoke-test.ps1 path\to\nexus.exe
```

It starts `nexus serve` against a throwaway config folder and home, then checks that `/healthz` answers, `local-server.json` is mode `0600` in a `0700` folder (Linux and macOS), `/mcp` without the token answers 401, and the token is never printed. Everything lives in one temporary folder that is deleted afterwards.

The same checks run in `cargo test` as `crates/nexus-app/tests/serve_smoke.rs` on Linux, macOS and Windows CI, with no release build, so the scripts are for checking a *packaged* build rather than the code.

## What a real release still needs (not done, and not done here)

- A code-signing identity per system (Apple Developer ID plus notarization; a Windows certificate) and the CI secrets for them. The account and certificate steps are in `docs/old-app/code-signing.md` (written for the old workflow, so ignore its workflow variables); what a new release workflow needs is in `docs/release-workflow-draft.md`.
- The update key pair: generate an Ed25519 key offline, put the public half in `UPDATE_PUBLIC_KEY_B64` and the manifest's https address in `UPDATE_MANIFEST_URL` (both in `crates/nexus-app/src/update.rs`, both empty today), and sign each release's manifest with the private half. Until then the app's "Check for updates" says it is not switched on.
- Somewhere to host the bundles and the signed manifest.
- A decision on `.msi`, `.dmg` and `.AppImage` wrappers. These scripts stop at an archive.
- On Windows, the login task runs a console program, so a console window may appear at log-on. This has not been run on Windows; hiding it needs either a `windows`-subsystem build of `nexus serve` or a small launcher.
