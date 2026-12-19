# Release workflow: what the new one needs (draft)

**`.github/workflows/release.yml` is stale and must be replaced by the maintainer before any tag is pushed.** It builds the old Tauri app (`npm ci`, `tauri-action`, a Node 26 toolchain, `src-tauri`), all of which M6 removed, so it would fail. It runs on any `v*` tag and on manual dispatch, and it hands the old Tauri updater signing key and a write-scoped token to actions pinned to mutable tags (finding F84 in `audit-closure.md`). M6 did not touch it, on purpose. Delete it or replace it with a workflow built from the points below.

This file describes the workflow. It is not a workflow, and nothing here has been run.

## What it has to produce

Per operating system, the unsigned bundle that `nexus-rs/packaging/` already makes (`README.md` there has the table), then signed:

| System | Build step | Output | Signing |
|---|---|---|---|
| Linux x86_64 (`ubuntu-22.04`) | `packaging/build-bundle.sh` | `nexus-guard-<version>-linux-x86_64.tar.gz` | None needed. Publish a `SHA256SUMS` file |
| macOS arm64 (`macos-latest`) | `packaging/build-bundle.sh` | `nexus-guard-<version>-macos-arm64.tar.gz` holding `Nexus Guard.app` | Developer ID Application certificate, then `codesign --options runtime --timestamp`, notarization with `notarytool`, `stapler staple` |
| macOS x86_64 | the same, with `--target x86_64-apple-darwin` (cross-compiled on the arm64 runner; the bundle script needs the target's `--bin` path) | `…-macos-x86_64.tar.gz` | as above |
| Windows x64 (`windows-latest`) | `packaging\build-bundle.ps1` | `nexus-guard-<version>-windows-x64.zip` | Authenticode on `nexus.exe` with `signtool` (a code-signing certificate or Azure Trusted Signing) |

After each bundle is built (and signed), run `packaging/smoke-test.sh` or `smoke-test.ps1` on the unpacked bundle. On macOS, sign before the smoke test: the keychain access list belongs to the signed binary, and an unsigned or re-signed build re-prompts.

Not in scope for the first release, and listed in the parity checklist as M-5: `.dmg`, `.msi`, `.AppImage` and `.deb` wrappers.

## Rules the workflow must follow

- Every action pinned to a full commit SHA with the version in a trailing comment, as `ci.yml` does. Dependabot (`github-actions`) keeps them current.
- Workflow-level `permissions: contents: read`. Only the final job that creates the release gets `contents: write`, and it uses the built-in `GITHUB_TOKEN` and the `gh` CLI. No third-party release action.
- Trigger on `v*` tags and manual dispatch, and put every job that can see a signing secret in a GitHub **environment** (for example `release`) with required reviewers, so a pushed tag alone never reaches a secret. Turn on tag protection for `v*` in the repository settings.
- Create the release as a **draft**. A person reads it, then publishes it.
- Do not use `actions/cache` or `rust-cache` in the release jobs; a poisoned cache must not reach a signed build.
- Set `NEXUS_GITHUB_CLIENT_ID` from a repository **variable** for the build step (see `github-app-setup.md`). Without it GitHub is unavailable in the released app.
- Never print a secret. Write the certificate to a temporary file, import it into a temporary keychain, delete both at the end.

## Secrets and variables the user must add

Nothing here exists yet. Add them in the repository settings, under the `release` environment.

| Name | Kind | What |
|---|---|---|
| `APPLE_CERTIFICATE` | secret | Developer ID Application certificate as a base64 `.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | secret | The `.p12` password |
| `APPLE_SIGNING_IDENTITY` | secret | For example `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` | secrets | For `notarytool` (or an App Store Connect API key instead) |
| `WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD` | secrets | An Authenticode certificate as base64 `.pfx` (or the Azure Trusted Signing settings instead) |
| `NEXUS_GITHUB_CLIENT_ID` | variable | The public client ID of the GitHub App |

The steps to get the Apple and Windows items (enrolment, certificate, app-specific password, Team ID) are in `old-app/code-signing.md`. They are still right; its workflow variables are not.

## The update manifest is signed offline, never in CI

`nexus-rs/crates/nexus-app/src/update.rs` checks a small JSON manifest, `{ "version": "x.y.z", "notes": "short text", "page": "https://…release page" }`, with a detached Ed25519 signature at the same address plus `.sig` (the signature as base64 of the raw 64 bytes, over the exact manifest bytes).

1. On a computer that is not a CI runner, generate an Ed25519 key pair. Keep the private key offline (a hardware key or an encrypted drive). It is never a repository secret and never in a workflow.
2. Put the public half (base64 of the 32 raw bytes) in `UPDATE_PUBLIC_KEY_B64` and the manifest's https address in `UPDATE_MANIFEST_URL`, both in `update.rs`, in a normal pull request. Both are empty today, and while either is empty the app says updates are not switched on and makes no request.
3. For each release, after the draft release exists, write the manifest by hand, sign it offline, and upload `manifest.json` and `manifest.json.sig` to the place `UPDATE_MANIFEST_URL` points at (for example the website or a release asset).
4. Losing or leaking the private key means shipping a new public key in a new release. Plan for that.

The app only compares versions and opens the release page. Nothing is downloaded or run, so there is no installer hash to sign yet (M-3 in the parity checklist).

## Before the first tag

1. Replace or delete `.github/workflows/release.yml`.
2. Confirm the licence and the copyright holder (see the README).
3. Add the secrets above, the `release` environment with reviewers, and `v*` tag protection.
4. Run the replacement workflow once by manual dispatch against a throwaway tag in a fork or a private copy, and read the draft release.
5. Run `docs/m3-manual-test.md` and `docs/m5-manual-test.md` on the signed builds.
