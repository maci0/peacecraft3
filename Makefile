# Contributor entry points. Every target wraps a command that already
# exists in CI (tools/build-desktop.py) or the release gates recorded in
# TRACKER.md / PLAN.md; this file only enumerates them in one place.
# Run `make` (or `make help`) to list targets.
#
# Test isolation (AGENTS.md): run tests headless and muted. The Rust test
# harness itself needs no display/audio server (`--offline` avoids network
# fetches); do not run the game binary from `make test`.

CARGO ?= cargo
LOCKED := --locked --offline
# Workspace gate recorded in PLAN.md §Tier C workspace-tests block /
# TRACKER merged-tree runs: inventory/ECS fixtures plus the
# session-server tests. The narrower
# `test` target below covers the common edit loop; `test-full` is the
# pre-push check.
FULL_FEATURES := pcx-play/test-fixtures,peacecraft3/test-fixtures,pcx-net/session-server
# Feature each feature-gated package needs for its own tests, so
# `make test PKG=...` runs the same tests `test-full` runs for that
# package instead of silently compiling them out (`#[cfg(feature =
# "test-fixtures")]` / `required-features = ["session-server"]`).
# Leaf crates define none of these features, so passing FULL_FEATURES
# with PKG=<crate> errors (`does not contain this feature`); a caller
# `FEATURES=` still wins over this default.
PKG_FEATURES_pcx_play := test-fixtures
PKG_FEATURES_peacecraft3 := test-fixtures
PKG_FEATURES_pcx_net := session-server
# `make test` with no PKG/FEATURES is the workspace loop: use the full
# gate features so a plain run cannot pass while skipping gated tests.
# Empty result (leaf crate) omits `--features` entirely: cargo rejects
# a bare `--features` with no value.
DEFAULT_FEATURES := $(if $(PKG),$(PKG_FEATURES_$(subst -,_,$(PKG))),$(FULL_FEATURES))
EFFECTIVE_FEATURES := $(if $(FEATURES),$(FEATURES),$(DEFAULT_FEATURES))

# Deterministic local builds: pin locale/timezone; shipped builds set
# SOURCE_DATE_EPOCH from the commit time (tools/build-desktop.py clamps
# it to the ZIP range). Local cargo runs inherit these via export.
export LC_ALL := C
export TZ := UTC
export SOURCE_DATE_EPOCH ?= 315532800
# Remap the checkout path out of local artifacts too (debug info / panic
# locations embed it; a build in another directory must not differ).
# Shipped builds add the same remap via tools/build-desktop.py.
ROOT_ABS := $(CURDIR)
REMAP := --remap-path-prefix=$(ROOT_ABS)=.
export RUSTFLAGS ?= -Dwarnings $(REMAP)

.DEFAULT_GOAL := help

.PHONY: help doctor fmt fmt-check clippy clippy-wasm check check-wasm test test-full test-py test-py-ref verify build-desktop-selftest build-wasm build-pages test-shipped-level

help: ## List these targets
	@grep -E '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) | sort | awk 'BEGIN {FS = ":.*?## "}; {printf "  %-22s %s\n", $$1, $$2}'

doctor: ## Preflight: toolchain channel, components, sysdeps, ffmpeg (names the fix)
	@printf 'toolchain: '; rustup show active-toolchain 2>/dev/null || echo MISSING-rustup
	@printf 'rustc:     '; rustc --version 2>/dev/null || echo MISSING-rustc
	@printf 'cargo:     '; cargo --version 2>/dev/null || echo MISSING-cargo
	@rustup component list --installed 2>/dev/null | grep -qx 'rustfmt-.*' || echo 'MISSING component rustfmt: run `rustup component add rustfmt clippy`'
	@rustup component list --installed 2>/dev/null | grep -qx 'clippy-.*' || echo 'MISSING component clippy: run `rustup component add rustfmt clippy`'
	@command -v ffmpeg >/dev/null 2>&1 || echo 'MISSING ffmpeg on PATH: the startup cinematic needs it (game menu opens without it); install ffmpeg to enable playback'
	@command -v wasmtime >/dev/null 2>&1 || echo 'MISSING wasmtime on PATH: needed only for `cargo test --target wasm32-wasip1` (see .cargo/config.toml); native tests do not need it'
	@ver=$$(wasm-bindgen --version 2>/dev/null | awk '{print $$2}'); lock=$$(awk '/^name = "wasm-bindgen"/{getline; sub(/version = "/,""); sub(/"/,""); print; exit}' Cargo.lock 2>/dev/null); [ -n "$$ver" ] && [ -n "$$lock" ] && [ "$$ver" != "$$lock" ] && echo "MISMATCH wasm-bindgen CLI $$ver vs Cargo.lock $$lock: install the CLI matching Cargo.lock (a mismatch emits incompatible glue)" || true
	@command -v wasm-bindgen >/dev/null 2>&1 || echo 'MISSING wasm-bindgen on PATH: needed only for `make build-wasm`/`build-pages`; install the CLI version matching Cargo.lock (wasm-bindgen crate) — a version mismatch emits incompatible glue'
	@command -v wasm-opt >/dev/null 2>&1 || echo 'MISSING wasm-opt on PATH: needed only for `make build-wasm`/`build-pages` (binaryen); install it to enable the shipped size optimization'
	@python3 -c 'import jsonschema' 2>/dev/null || echo 'MISSING python jsonschema: needed only for `make test-py-ref` (original-game-reference); create the pinned venv: python3 -m venv .scratch/reference-test-env && .scratch/reference-test-env/bin/pip install -r tools/original-game-reference/requirements.txt'
	@command -v pkg-config >/dev/null 2>&1 || echo 'MISSING pkg-config on PATH: the Linux sysdep checks below cannot run; sudo apt install pkg-config (plus libasound2-dev libwayland-dev libxkbcommon-dev libudev-dev libx11-dev)'
	@command -v emcc >/dev/null 2>&1 || echo 'MISSING emcc on PATH: needed only for `make build-pages` (tools/freearc-codec/build.sh wasm); install Emscripten to build the codec WASM'
	@command -v clang >/dev/null 2>&1 || echo 'MISSING clang/clang++ on PATH: needed only for `tools/freearc-codec/build.sh test` (native codec tests); install clang to run them'
	@command -v bun >/dev/null 2>&1 || echo 'MISSING bun on PATH: needed only for `tools/freearc-codec/build.sh test` (codec JS tests); install Bun to run them'
	@for p in alsa wayland-client xkbcommon libudev x11; do pkg-config --exists $$p 2>/dev/null || echo "MISSING pkg-config $$p: see README 'Quick start' for the Linux packages (libasound2-dev libwayland-dev libxkbcommon-dev libudev-dev libx11-dev)"; done
	@echo 'doctor: done (lines above name missing pieces; silence means preflight passed)'

fmt: ## Format the workspace (cargo fmt)
	$(CARGO) fmt --all

fmt-check: ## Fail if formatting drifts (cargo fmt --check)
	$(CARGO) fmt --all -- --check

clippy: ## Strict native clippy, warnings denied (workspace, all targets)
	$(CARGO) clippy --workspace --all-targets $(LOCKED) --features $(FULL_FEATURES) -- -D warnings

clippy-wasm: ## Strict WASM clippy for the browser-testable crates
	$(CARGO) clippy -p pcx-play -p pcx-sim -p pcx-mpq --lib --target wasm32-unknown-unknown $(LOCKED) -- -D warnings

check: ## Fast native type-check of the workspace
	$(CARGO) check --workspace --all-targets $(LOCKED) --features $(FULL_FEATURES)

check-wasm: ## WASM library check (browser target)
	$(CARGO) check -p pcx-play -p pcx-sim --lib --target wasm32-unknown-unknown $(LOCKED)

test: ## Common loop: test one package (gated features auto-on), e.g. `make test PKG=pcx-mpq TEST=header`
	@out=$$(mktemp); trap 'rm -f "$$out"' EXIT; \
	$(CARGO) test $(if $(PKG),-p $(PKG),--workspace) $(LOCKED) $(if $(EFFECTIVE_FEATURES),--features $(EFFECTIVE_FEATURES),) $(if $(TEST),-- $(TEST),) >"$$out" 2>&1 || { cat "$$out"; exit 1; }; \
	cat "$$out"; \
	if [ -n "$(TEST)" ] && ! grep -Eq '[1-9][0-9]* passed' "$$out"; then \
		echo "make test: TEST='$(TEST)' matched 0 tests (typo?); refusing a vacuous pass" >&2; exit 1; \
	fi
# For an integration-test file, use cargo directly so the file is selected:
#   cargo test -p pcx-mdl --test pose_sampling --locked --offline
# TEST above is a name filter for lib/bin/integration harnesses alike.

test-full: ## Full workspace gate (PLAN.md): features + all tests, local-input gates ignored
	$(CARGO) test --workspace $(LOCKED) --features $(FULL_FEATURES)

test-py: ## Python tool tests: profile helpers, rea driver, macOS stubs (stdlib only)
	python3 -m unittest discover -s tools -p 'test_profile*.py'
	python3 -m unittest discover -s tests/tools -p 'test_*.py'
	python3 tools/apple-stubs/test_apple_stubs.py
	@printf 'test-py: not running tools/test_wasm_gate.py here (32-bit WASM gate guard; run manually: python3 -m unittest discover -s tools -t tools -p test_wasm_gate.py; see docs/re-notes/wasm-test-gate.md)\n'
# Pinned venv per tools/original-game-reference/README.md; plain
# python3 without jsonschema skips/fails those suites with a bare
# ImportError instead of naming the venv. Refuse loudly here.
test-py-ref: ## Original-reference Python tests (needs pinned venv, see doctor)
	@PY=$$( [ -x .scratch/reference-test-env/bin/python ] && echo .scratch/reference-test-env/bin/python || command -v python3 ); \
	$$PY -c 'import jsonschema' 2>/dev/null || { echo "test-py-ref: jsonschema missing for $$PY; run: python3 -m venv .scratch/reference-test-env && .scratch/reference-test-env/bin/pip install -r tools/original-game-reference/requirements.txt"; exit 1; }; \
	$$PY -m unittest discover -s tools/original-game-reference -p 'test_*.py'

verify: ## Everything CI/gates check, in one step (pre-push)
	@start=$$(date +%s); $(MAKE) --no-print-directory fmt-check || exit 1; \
	end=$$(date +%s); printf 'verify: fmt-check %ss\n' "$$((end - start))"
	@start=$$(date +%s); $(MAKE) --no-print-directory clippy || exit 1; \
	end=$$(date +%s); printf 'verify: clippy %ss\n' "$$((end - start))"
	@start=$$(date +%s); $(MAKE) --no-print-directory build-desktop-selftest || exit 1; \
	end=$$(date +%s); printf 'verify: build-desktop-selftest %ss\n' "$$((end - start))"
	@start=$$(date +%s); $(MAKE) --no-print-directory test-full || exit 1; \
	end=$$(date +%s); printf 'verify: test-full %ss\n' "$$((end - start))"
	@start=$$(date +%s); $(MAKE) --no-print-directory test-py || exit 1; \
	end=$$(date +%s); printf 'verify: test-py %ss\n' "$$((end - start))"

build-desktop-selftest: ## Packaging-helper self-test (the CI desktop job runs this first)
	python3 tools/build-desktop.py --self-test

# Shipped browser level (docs/pages-demo.md): generic wasm32, locked +
# offline, checkout path remapped. Ambient raises refused by the self-test.
WASM_ENCODED := -Dwarnings$(shell printf '\037')-C$(shell printf '\037')target-cpu=generic$(shell printf '\037')$(REMAP)
NATIVE_ENCODED := -Dwarnings$(shell printf '\037')-C$(shell printf '\037')target-cpu=generic$(shell printf '\037')$(REMAP)

# Lane/banded exactness at the shipped instruction-set level
# (-C target-cpu=generic, docs/build-desktop.md): the ordinary test
# targets build for the host CPU, so compiler-autovectorized code and
# compile-time feature gates there say nothing about the level that
# ships. Runtime-dispatched lanes still run here, which is the point:
# the same scalar-referenced byte checks must pass with generic codegen.
test-shipped-level: ## Lane/banded exactness tests at shipped generic native level
	@CARGO_ENCODED_RUSTFLAGS="$(NATIVE_ENCODED)" $(CARGO) test $(LOCKED) -p pcx-blp --test jpeg_banded_output
	@CARGO_ENCODED_RUSTFLAGS="$(NATIVE_ENCODED)" $(CARGO) test $(LOCKED) -p pcx-mpq --test sparse_zlib -- lane_boundaries
	@CARGO_ENCODED_RUSTFLAGS="$(NATIVE_ENCODED)" $(CARGO) test $(LOCKED) -p pcx-net --lib -- lane_boundaries

build-wasm: ## Reproducible shipped WASM (generic, locked, remapped) into web/pkg/
	@lockver=$$(awk '/^name = "wasm-bindgen"$$/ {getline; sub(/version = "/,""); sub(/"/,""); print; exit}' Cargo.lock); \
	CLIVER=$$(wasm-bindgen --version 2>/dev/null | awk '{print $$2}'); \
	if [ -z "$$CLIVER" ]; then echo "build-wasm: wasm-bindgen CLI missing; install version $$lockver (Cargo.lock)" >&2; exit 1; fi; \
	if [ "$$CLIVER" != "$$lockver" ]; then echo "build-wasm: wasm-bindgen CLI $$CLIVER != Cargo.lock $$lockver; install the matching CLI (glue would be incompatible)" >&2; exit 1; fi; \
	echo "build-wasm: wasm-bindgen $$CLIVER matches Cargo.lock"
	@CARGO_ENCODED_RUSTFLAGS="$(WASM_ENCODED)" $(CARGO) build $(LOCKED) --release -p peacecraft3 --target wasm32-unknown-unknown
	wasm-bindgen --target web --remove-name-section --remove-producers-section --out-dir web/pkg target/wasm32-unknown-unknown/release/peacecraft3.wasm
	wasm-opt web/pkg/peacecraft3_bg.wasm -Oz -o web/pkg/peacecraft3_bg.optimized.wasm && mv web/pkg/peacecraft3_bg.optimized.wasm web/pkg/peacecraft3_bg.wasm

build-pages: ## Full demo package (codec + WASM + package-pages.py) into .scratch/pages-release/
	tools/freearc-codec/build.sh wasm
	@mkdir -p web/pkg/freearc && cp tools/freearc-codec/build/freearc-codec.mjs tools/freearc-codec/build/freearc-codec.wasm web/pkg/freearc/
	$(MAKE) --no-print-directory build-wasm
	python3 tools/package-pages.py --self-test
	python3 tools/package-pages.py --output .scratch/pages-release
