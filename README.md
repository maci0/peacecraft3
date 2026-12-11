<p align="center">
  <img src="docs/branding/peacecraft3-logo.png" alt="PeaceCraft III" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/maci0/peacecraft3/actions/workflows/desktop-builds.yml"><img src="https://github.com/maci0/peacecraft3/actions/workflows/desktop-builds.yml/badge.svg" alt="Desktop builds" /></a>
</p>

# PeaceCraft III

PeaceCraft III targets **Warcraft III: The Frozen Throne 1.29b**
(executable version `1.29.2.9231`). It uses Rust and Bevy and reads original
assets from the user's MPQ archives.

- **[PLAN.md](PLAN.md)** for the technical plan, milestones, risks, definition of faithful
- **[TRACKER.md](TRACKER.md)** for the live task tracker, open unknowns, fidelity log
- **[docs/re-notes/](docs/re-notes/)** for reverse-engineering notes, cited by REA evidence id
- **[tools/rea.sh](tools/rea.sh)** runs Reverse Engineer Anything (REA) with
  per-target snapshots
- **[tools/craft.sh](tools/craft.sh)** runs a pinned Craft Anything CLI for
  quick lookups without Ghidra (see PLAN.md §2.1)

No Blizzard assets are committed. The game reads them from your own install at runtime.
Set `PEACECRAFT3_INSTALL` to choose the installation. If it is unset or
unrecognized, the app tries `PEACECRAFT3_LEGACY_DIR`, then host-specific
paths. The final fallback is the relative path `wc3/game/app`.

## Screenshots

Captured from PeaceCraft III 0.19.0's Bevy renderer on 2026-11-18 using
locally supplied Legacy 1.29.2.9231 game assets. These captures were not
compared with the original client.

**Main menu**

![PeaceCraft III rendering the Reign of Chaos main menu](docs/screenshots/main-menu.png)

**Campaign and chapter selection**

![PeaceCraft III campaign and chapter selection](docs/screenshots/chapter-selection.png)

**Campaign world and command card**

![Prologue02 campaign world and command card](docs/screenshots/campaign.png)

**Hero skill menu**

![PeaceCraft III hero skill menu](docs/screenshots/research-menu.png)

**Quest dialog**

![PeaceCraft III populated quest dialog](docs/screenshots/quest-log.png)

[Capture details and rendering limits](docs/screenshots/README.md).

## Status

Current release: [0.25.0](docs/releases/0.25.0.md) (unreleased; see
[Unreleased](docs/releases/unreleased.md) for the pending notes).
Previous release: [0.24.0](docs/releases/0.24.0.md).

The 0.6.0 runs reached authored Victory in Human01 and Human02. See the
[tracker](TRACKER.md) for those run scopes. The
[0.16.0 startup sweep](docs/releases/0.16.0.md) separately covered all 97 shipped
campaign, credits and sub-maps against Legacy 1.29.2.9231. The 0.19.0 release
validates bounded startup and diagnostic replays.
Play beyond startup, continuation, full Save/Load and rendering fidelity remain
in progress.

## Quick start

Requirements (machine-readable where the ecosystem has a file for it):

- **Rust**: edition 2024, `rust-version = 1.99` (`Cargo.toml`).
  [`rust-toolchain.toml`](rust-toolchain.toml) pins Rust `1.99.0`
  with `rustfmt` + `clippy` and the `wasm32-unknown-unknown` /
  `wasm32-wasip1` targets, so `rustup` selects them on a fresh clone
  instead of failing with `feature edition2024 is required` on an older
  default toolchain. Warnings are denied (`[workspace.lints]`).
- **Linux only** (Bevy `x11`/`wayland` + ALSA link at build time; discovered
  only through linker errors otherwise):

  ```sh
  sudo apt install pkg-config libasound2-dev libwayland-dev libxkbcommon-dev libudev-dev libx11-dev
  ```

  Windows needs the MSVC build tools / Windows SDK and macOS needs
  `xcode-select --install` (see [docs/build-desktop.md](docs/build-desktop.md)).
- **`ffmpeg` on `PATH`** for the startup cinematic only; the game menu opens
  without it. **`wasmtime`** only for `cargo test --target wasm32-wasip1`
  (`.cargo/config.toml`); native tests do not need it.
- **`make doctor`** runs the preflight above and names each missing piece
  instead of letting it surface as a linker or toolchain error.

Set the path to your own Legacy 1.29.2.9231 installation, then run the app:

```sh
export PEACECRAFT3_INSTALL="/path/to/Warcraft III (Legacy)"
cargo run --locked --offline -p peacecraft3
```

The PeaceCraft settings screen opens first. Choose **Main menu** to play the
skippable startup cinematic and enter the game menu. The cinematic uses
`ffmpeg` on `PATH`. If playback cannot start, the app opens the game menu directly.

## Builds and browser demo

- The [Windows and macOS build guide](docs/build-desktop.md) explains the native build
  matrix, packaging and target validation.
- The [browser demo](https://maci0.github.io/peacecraft3-demo/) offers partial
  menus and fullscreen. Import your own local assets. See the
  [import and packaging guide](docs/pages-demo.md) for support limits.

## Contributor notes

The Legacy target and the extracted compatibility tree are separate inputs.
The compatibility tree contains a `1.26.0.6401` Game.dll and serves parser
cross-checks. These versions identify the executables. See the
[artifact evidence](docs/re-notes/glue-coordinate-runtime.md#exact-artifacts)
for archive and installer scope.

### Tests (no original assets needed)

`make` lists every contributor target (`make help`). The common edit loop
and the pre-push gate are:

```sh
make doctor                              # preflight: toolchain, sysdeps, ffmpeg
make test PKG=pcx-mpq TEST=header        # one package, one name filter
cargo test -p pcx-mdl --test pose_sampling --locked --offline  # one integration-test file
make test-full                           # workspace gate (PLAN.md features)
make verify                              # fmt --check + strict clippy + test-full + test-py
```

Run tests headless and muted (AGENTS.md). `--locked --offline` avoids
network fetches; no display or audio server is needed for the Rust harness.
On a fresh clone with an empty Cargo cache the first `--offline` run fails
`failed to download` — run `cargo fetch --locked` once (network) to populate
the shared cache (the `vendor/` patches are local; everything else comes
from the registry cache), then `--offline` works. `make test` with no
`PKG=` runs the workspace with the full gate features, and `PKG=pcx-play` /
`PKG=peacecraft3` / `PKG=pcx-net` auto-enable that package's gated tests
(`TEST=…` is a name filter; pass `FEATURES=…` to override). `make test-py`
runs the stdlib-only Python tool tests; `make test-py-ref` runs the
original-reference suites and refuses with the pinned-venv recipe when
`jsonschema` is missing (see `make doctor`).
Tests that need your own install are `#[ignore]`d by default and name their
env var in the ignore message (`PEACECRAFT3_INSTALL`,
`PEACECRAFT3_LEGACY_DIR`, `PCX_WC3_INSTALL`, …); run one with
`-- --ignored` once you have set it. A test that skips because its local
input is absent is not coverage — see the local-input notes below.

Regeneration: `Cargo.lock` is committed (`--locked` everywhere); refresh it
only via cargo (`cargo update`), never by hand. `cargo fmt` reformats;
`cargo fmt -- --check` is the gate above.

Run `cargo test -p pcx-mpq` for archive tests. Local-input checks use these
paths independently of `PEACECRAFT3_INSTALL`.

- Header and table checks skip if `wc3/game/app` is absent. A present tree
  must contain the four archives the checks name: `war3.mpq`,
  `War3x.mpq`, `War3xlocal.mpq` and `War3Patch.mpq`.
- The decryption check skips if `wc3/game/app/war3.mpq` is absent.
- The Legacy identity check skips if `PEACECRAFT3_LEGACY_DIR` is unset, or
  if the `War3.mpq` it names there is missing or isn't a regular file.
- The file-backed and in-memory archive comparison skips if
  `PEACECRAFT3_LEGACY_DIR` is unset or doesn't name a directory. If the
  directory exists, it fails if `War3.mpq` can't be read from it.

Run `tools/rea.sh doctor` to check the local analysis tools. The optional
`pcx-blp` `wasm_smoke` example uses `--features local-fixtures` and embeds
`SelectionCircleLarge.blp`, `Footman.mdx` and `misc.tga` from
`crates/pcx-blp/tests/fixtures/`.
Keep the original inputs and compiled example local.
