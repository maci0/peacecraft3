# PeaceCraft III agent instructions

## Derive data from the original assets

Never hard-code a value that can be read or derived from the supplied asset files,
whether at compile time or runtime. Parse assets at runtime, or generate data from
them during the build. Copying a measured asset value into a constant is still
hard-coding it.

This includes UI frame definitions and anchor chains, dimensions, insets, colors,
fonts, text, texture paths and sampler flags, edition mappings, animation tracks,
sequence durations, material properties, sound settings and game rules.

Keep provenance and edition/version of the input explicit. Preserve authored
relationships and behavior when scaling or translating data into Bevy components.
Do not replace authored data with screenshot fits or assumed defaults. If an asset
is missing, malformed or unsupported, report that state instead of inventing its
contents. Test parsers and derivations with synthetic fixtures; keep tests against
locally supplied original assets explicit about their requirements.

Existing hard-coded asset data is debt, not precedent. When touching it, move the
relevant values to the asset-derived path. Format identifiers and independently
established format invariants may be constants; they must not conceal values
that belong to an asset record.

Original game assets and generated copies of their contents must not be committed
or uploaded to public repositories, third-party services, or shared hosts.
Staging them onto user-owned `sortie` VMs for isolated builds, test sweeps, and
headless verification is explicitly permitted; keep them out of git and remove
temporary copies when tearing down VMs. Runtime imports, including browser ISO
imports, stay local.

## Collaboration and fidelity

PeaceCraft III is a recreation, not a full decompilation or recompilation.
Target: 100% fidelity to the source material's appearance, sound, feel and
observable behavior. Internal architecture, algorithms, data structures and
engine conventions may differ when they preserve that experience. Do not require
proof of identical native internals before implementing a faithful recreation;
label implementation choices and remaining fidelity questions honestly. This
does not relax the asset-derived data rule or authorize invented game content.

Read `PLAN.md`, `TRACKER.md` and relevant `docs/re-notes/` before changing original
game behavior — by section/search, never whole-file: `TRACKER.md` is ~8,000 lines
and `PLAN.md` ~1,500. Label evidence shipped-byte, native-code, runtime observation, or
unverified inference. Parser tests do not prove rendered or native behavior.

Coordinate file ownership with other agents before editing shared files. Keep UI
layout relative so it scales across resolutions. Follow the `Cargo.toml`-pinned
Bevy 0.20.x APIs and preserve
the original game's behavior. Performance regression gates must use deterministic
work measurements rather than elapsed-time or FPS thresholds affected by unrelated
machine load; report live timing and FPS separately.

Do not credit automated tools or agents in source, documentation, commit
messages or pull requests.

## Test isolation

Run all automated game, menu, browser and original-client tests fully headless
and muted. Isolate display and audio before launch — private offscreen display
(e.g. `Xvfb :N -screen 0 WxHx24 -r -nolisten tcp`), null audio sink, no socket
to the user's session. Never open test windows on the user's desktop, steal
focus, move their pointer, or play audio through their speakers. Visible or
audible testing requires an explicit user request for that run.

## CLI contracts

Follow [The CLI Spec](https://clispec.dev/) when creating or changing command-line
interfaces. Provide explicit structured output and errors, discoverable offline
schema introspection, accurate exit codes, and separate stdout data from stderr
diagnostics/progress. Non-interactive calls must complete or refuse safely.
Declare what happens when a command is retried. Document and enforce the
collection and streaming limits appropriate to each command.
Preserve existing flags, output formats, exit semantics and binary/artifact
streams; use `--format` when `--output` already names a destination. Do not add
inert flags or new confirmation gates merely to satisfy a checklist.

Check the [version policy](https://clispec.dev/versions/) before implementing
schemas. Verify the checksum of the pinned published schema, then validate
emitted schemas against the pin for their declared version. Use process-level
tests for parsing, stream separation, failure, retries, and output limits.
The original-reference CLI is the worked example: schema pin
`tools/original-game-reference/schema/clispec-v0.3.json`, checksum manifest
`tools/original-game-reference/schema/CHECKSUMS.txt` (v0.3 is `candidate` there;
verify by hand with `sha256sum` against the manifest line — CHECKSUMS.txt's
`make checksums` targets do not exist in the root `Makefile`).
Offline validation: `CliSpecSchemaTest.test_published_schema_and_checksum`
(`test_reference.py`) and `test_schema_matches_pinned_clispec`
(`test_campaign_agent.py`) — the pinned schema validated with
`jsonschema.Draft202012Validator`, checksum recomputed. Run via
`make test-py-ref` (pinned venv per that CLI's README:
`python3 -m venv .scratch/reference-test-env && .scratch/reference-test-env/bin/pip install -r tools/original-game-reference/requirements.txt`;
plain `python3` without `jsonschema` fails on the import).
Do not claim conformance before those checks pass. Existing CLI gaps are tracked
debt, not permission to copy incompatible behavior.

## Rust and build policy

Toolchain is pinned, not floating `stable`: `rust-toolchain.toml` pins Rust
`1.101.0` (rustfmt + clippy, wasm32 targets), matching workspace
`rust-version = "1.101"` / `edition = "2024"` in `Cargo.toml` and
`PCX_RUST_TOOLCHAIN` in `.github/workflows/desktop-builds.yml` and
`SHIPPED_RUST_TOOLCHAIN` in `tools/build-desktop.py` — bump the three pins together.
Keep direct dependencies at their latest stable releases and refresh compatible
transitive dependencies in the lockfiles (`Cargo.lock` is committed; refresh only
via `cargo update`, never hand-edit); verify API changes with the affected
targets and features.

Compiler warnings are build errors: `[workspace.lints.rust] warnings = "deny"` in
`Cargo.toml`, applied via `[lints] workspace = true` in each crate. Fix the
underlying issue, keep test-only helpers out of production builds, and avoid
blanket lint suppression. Preserve useful format and runtime APIs rather than
deleting needed behavior to silence a diagnostic. Use stable standard-library
APIs when they improve ownership, error handling or clarity; keep `unsafe`
narrowly scoped with explicit safety contracts (`unsafe_code = "deny"` workspace-wide;
the few `#[allow(unsafe_code)]` sites — counting allocator, platform clocks — are
the precedent, not a loophole). Validate asset sizes and offsets before allocation
or indexing, and propagate errors with asset/source context.

Before recording a change complete, run targeted tests and strict compile checks,
plus affected native/WASM builds. Entry points: `make doctor` (preflight),
`make test` (common loop), `make verify` (fmt-check + strict clippy +
desktop-packaging self-test + full gate + `test-py`). Full-workspace gate
(PLAN.md §Tier C workspace-tests block; `make test-full`):
`cargo test --workspace --locked --offline --features pcx-play/test-fixtures,peacecraft3/test-fixtures,pcx-net/session-server`.
Shipped builds pin `-C target-cpu=generic` via `tools/build-desktop.py`
(`shipped_rustflags()` refuses ambient `RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS` that
raise the level). Pass it via `RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS`, never as a
`cargo -C …` argument (cargo rejects `-C`); `docs/build-desktop.md` and
`docs/pages-demo.md` show the correct form. Evaluate newly stabilized Rust
features against the actual code; apply relevant improvements without
unnecessary `unsafe` or semantic change.

Use a dedicated `CARGO_TARGET_DIR` per checkout/worktree. Serialized
cross-worktree reuse can still link stale path dependencies through mtime-based
freshness checks. Acceptance receipts must identify the linked local dependency
sources and artifacts, toolchain, features and Rust flags; a root executable hash
alone does not prove the dependency closure. See
[build provenance](docs/re-notes/build-provenance.md).
