# Contributing

Thanks for helping. Nexus guards access to people's accounts, so the bar for changes that touch policy, sign-in or storage is "proved by a test". Read `AGENTS.md` (layout and rules), `CONTEXT.md` (words) and `SECURITY.md` (threat model) first.

Do not report a vulnerability in an issue or pull request. Use the private route in `SECURITY.md`.

## Build and test

You need [Rust](https://rustup.rs) 1.88 or newer. Everything is under `nexus-rs/`.

```sh
cd nexus-rs
cargo build --workspace
cargo test --workspace
```

Before you open a pull request, run exactly what CI runs. Windows CI denies warnings too, so unix-only code and imports go inside `#[cfg(unix)]`.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features nexus-app/demo -- -D warnings
cargo test --workspace
```

A full build takes several GB of disk. If you keep more than one checkout, share the build with `CARGO_TARGET_DIR=<a folder outside the checkout>`.

Linux needs `pkg-config` and the X11 and xkbcommon development files to build (Debian and Ubuntu: `sudo apt-get install pkg-config libx11-dev libxkbcommon-dev`), and a running Secret Service when you run the program. One test, the real keychain round trip, is ignored by default: `cargo test -p nexus-core -- --ignored` runs it against your real keychain under a test service name.

## Run the control panel without real accounts

The `demo` feature gives the panel an in-memory keychain and a pretend sign-in, so you can click through every screen without touching your keychain, a provider or an agent's settings. It is off in release builds and refuses to start unless `NEXUS_CONFIG_DIR` points at a folder of your choice:

```sh
mkdir /tmp/nexus-demo
NEXUS_CONFIG_DIR=/tmp/nexus-demo cargo run -p nexus-app --features demo -- --demo
NEXUS_CONFIG_DIR=/tmp/nexus-demo cargo run -p nexus-app --features demo -- --demo --tour /tmp/nexus-shots   # saves a picture of each screen
```

Run `nexus serve` with a throwaway folder in the same way:

```sh
NEXUS_CONFIG_DIR=/tmp/nexus-serve cargo run -p nexus-app -- serve
```

## Rules for changes

- **No secrets in tests, fixtures, snapshots, logs or docs.** Use obvious fakes (`test-token-not-real`). Never paste a real token, key, personal address or home path.
- **Tests never touch your machine.** Use temporary folders, `MemorySecretStore`, fake providers on `127.0.0.1` and the fake service manager. A test must not read or write your real home, agent settings, config folder, login service or keychain. The `guard` module panics in tests if one tries.
- **Policy lives in one place.** Decisions are made in `nexus-core` (and sign-in rules in `nexus-auth`). The panel shows them; it does not decide. Decisions are `allow` or `block`.
- **Fail closed.** Anything unclear, damaged or unknown means the safer answer (read-only, block, not signed in).
- **Add the test beside the change.** Isolation, refusal before any provider call, write blocking, and secret-free output each need one when you touch them.
- **iced stays at 0.14.0 with the software renderer.** Do not enable `wgpu`.
- Keep documentation true. If behaviour changes, change the doc in the same pull request. `docs/old-app/` is history; leave it alone.
- Commit messages: a short imperative subject (`Block unapproved provider writes`), then why in a few lines. Pull requests list the commands you ran and include screenshots for UI changes.

## Licence of contributions

Unless you say otherwise, a contribution you submit is licensed under `MIT OR Apache-2.0`, like the rest of the project, with no extra terms (see the README).
