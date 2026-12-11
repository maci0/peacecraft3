# Contributing

The runnable path is: fresh clone → `make doctor` → edit → `make test`
→ `make verify` → push. This file only names that path and links to the
detail; it does not restate PLAN.md, TRACKER.md, or the re-notes.

## Setup

```sh
make doctor   # names any missing toolchain component, sysdep or tool
```

- Rust: `rust-version = 1.99`, edition 2024. `rust-toolchain.toml` pins
  Rust `1.99.0` (rustfmt + clippy, wasm32 targets) via rustup.
  Warnings are denied workspace-wide.
- Linux sysdeps for the Bevy native build: `pkg-config`, `libasound2-dev`,
  `libwayland-dev`, `libxkbcommon-dev`, `libudev-dev`, `libx11-dev`
  (`sudo apt install …`). Windows: MSVC build tools / SDK. macOS:
  `xcode-select --install`. See README “Quick start” and
  `docs/build-desktop.md`.
- `ffmpeg` on `PATH` is needed only for the startup cinematic (the menu
  opens without it). `wasmtime` is needed only for
  `cargo test --target wasm32-wasip1`.

No Blizzard assets are committed. Set `PEACECRAFT3_INSTALL` (or
`PEACECRAFT3_LEGACY_DIR`) to your own install to run the game. Tests that
need original assets are `#[ignore]`d by default, name their env var in
the ignore message, and run with `-- --ignored` once it is set. Local-input
skip behaviour is documented in README “Contributor notes”.

## Edit–test loop

`make help` lists every target. The common loop:

```sh
make test PKG=pcx-mpq TEST=header        # one package, name filter
cargo test -p pcx-mdl --test pose_sampling --locked --offline
make fmt                                  # cargo fmt --all
make test-py                              # Python tool tests (stdlib only)
```

`make test` with no `PKG=` runs the workspace at the full gate features;
`PKG=pcx-play` / `PKG=peacecraft3` / `PKG=pcx-net` auto-enable that
package's feature-gated tests (pass `FEATURES=…` to override). On a fresh
clone the first `--offline` run needs `cargo fetch --locked` once to fill
the Cargo cache. `make test-py-ref` additionally needs the pinned venv
`make doctor` names.

Run tests headless and muted (AGENTS.md “Test isolation”); use a
dedicated `CARGO_TARGET_DIR` per checkout/worktree (AGENTS.md “Rust and
build policy”) so parallel worktrees do not share a target directory.

## Before pushing

```sh
make verify                              # fmt --check + strict clippy + full tests
make build-desktop-selftest              # what CI runs before packaging
```

`make verify` is the single step that reproduces the gates CI and the
release notes check: `cargo fmt --check`, strict clippy
(`-D warnings`, workspace, all targets, full features), the stdlib Python
tool tests (`make test-py`), the desktop
packaging self-test CI runs before packaging
(`tools/build-desktop.py --self-test`), and the workspace
test gate
(`--features pcx-play/test-fixtures,peacecraft3/test-fixtures,pcx-net/session-server`,
per PLAN.md). The desktop CI job additionally builds/packages per target
via `tools/build-desktop.py` (see `docs/build-desktop.md`); there is no
separate lint/test workflow to diverge from.

## Mechanics

- Branches/PRs: open against the default branch; CI is the
  `Desktop builds` workflow (`.github/workflows/desktop-builds.yml`),
  triggered on changes to `Cargo.toml`/`Cargo.lock`/`rust-toolchain.toml`/
  `Makefile`/`.cargo/**`/`crates/**`/`vendor/**`/`tests/play/**`/
  `tools/build-desktop.py`/the workflow itself. A change outside that
  list creates no CI run; `make verify` is the gate for it.
- Generated files: `Cargo.lock` is committed — refresh only via
  `cargo update`, never hand-edit. `web/pkg/` is generated (gitignored)
  by the wasm-bindgen commands in `docs/pages-demo.md`.
- Adding a test: follow the crate's existing test layout; synthetic
  fixtures only (no original assets committed). Original-input tests
  follow the `#[ignore]` + env-var pattern above.
- Read `PLAN.md`, `TRACKER.md` and `docs/re-notes/` before changing
  original-game behaviour, and derive values from the supplied assets at
  runtime/build time rather than hard-coding them (AGENTS.md).

Analyzer strictness is owned by lint-review; CI structure by infra-review.
This file owns only that the documented path runs.
