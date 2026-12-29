# Contributing

The runnable path is: fresh clone → `make doctor` → edit → `make test`
→ `make verify` → push. This file only names that path and links to the
detail; it does not restate PLAN.md, TRACKER.md, or the re-notes.

## Setup

```sh
make doctor   # names any missing toolchain component, sysdep or tool
```

- Rust: `rust-version = 1.101`, edition 2024. `rust-toolchain.toml` pins
  Rust `1.101.0` (rustfmt + clippy, `wasm32-unknown-unknown` and
  `wasm32-wasip1` targets) via rustup. Warnings are denied workspace-wide.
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
the ignore message, and run with `-- --ignored` once it is set. See
[local-input tests](#local-input-tests).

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

### Local-input tests

`cargo test -p pcx-mpq` runs the archive tests. Some of them read local game
files, at these paths and independently of `PEACECRAFT3_INSTALL`. A test that
skips because its input is absent is not coverage.

- Header and table checks skip if `wc3/game/app` is absent. A present tree
  must contain the four archives the checks name: `war3.mpq`,
  `War3x.mpq`, `War3xlocal.mpq` and `War3Patch.mpq`.
- The decryption check skips if `wc3/game/app/war3.mpq` is absent.
- The Legacy identity check skips if `PEACECRAFT3_LEGACY_DIR` is unset, or
  if the `War3.mpq` it names there is missing or isn't a regular file.
- The file-backed and in-memory archive comparison skips if
  `PEACECRAFT3_LEGACY_DIR` is unset or doesn't name a directory. If the
  directory exists, it fails if `War3.mpq` can't be read from it.

The Legacy target (`1.29.2.9231`) and the extracted compatibility tree are
separate inputs. The compatibility tree contains a `1.26.0.6401` Game.dll and
serves parser cross-checks. These versions identify the executables. See the
[artifact evidence](docs/re-notes/glue-coordinate-runtime.md#exact-artifacts)
for archive and installer scope.

The optional `pcx-blp` `wasm_smoke` example uses `--features local-fixtures` and
embeds `SelectionCircleLarge.blp`, `Footman.mdx` and `misc.tga` from
`crates/pcx-blp/tests/fixtures/`. Keep the original inputs and compiled example
local.

### Analysis tools

- [`tools/rea.sh`](tools/rea.sh) runs Reverse Engineer Anything (REA) with
  per-target snapshots; `tools/rea.sh doctor` checks the local setup.
- [`tools/craft.sh`](tools/craft.sh) runs a pinned Craft Anything CLI for quick
  lookups without Ghidra (see PLAN.md §2.1).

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
