# Windows and macOS builds

The desktop matrix builds the actual `peacecraft3` game executable with the
pinned Rust 1.101.0 compiler (`Cargo.toml` `rust-version`, the workflow's
`PCX_RUST_TOOLCHAIN`, and `tools/build-desktop.py`'s shipped toolchain —
bump all three together) and committed `Cargo.lock`. An ambient
`PCX_RUST_TOOLCHAIN` naming anything else makes the helper refuse, so a
shipped binary is never silently built by a drifting `stable`. Build and test commands
treat warnings as errors, including when `RUSTFLAGS` is already set. Workspace
crates apply the same policy to local Cargo commands. Linux runners build all
four targets, verify each executable's header, and upload an archive with a
SHA-256 checksum. No test runs before that upload; see
[What is checked](#what-is-checked-before-and-after-publishing). Upload runs even when the build step fails
(`if: always()`, `if-no-files-found: warn`, `overwrite: true`) so partial
`dist/` output survives for diagnosis; a separate success-only step
before the upload requires exactly one archive for the job's target and
checks its checksum pair, so a truncated or stale `.sha256` fails the job
before it is published as an artifact. The helper writes
both files by staging + rename for the same reason.

Every shipped build pins `-C target-cpu=generic` — the shipped
instruction-set level for all four targets — so a binary tested on a build
runner cannot require that runner's CPU. An ambient `RUSTFLAGS` or
`CARGO_ENCODED_RUSTFLAGS` naming any other target-cpu (for example
`native`), or enabling any target feature above the generic baseline
(for example `+avx2`, `+fma`, `+simd128`), makes the build helper
refuse rather than silently raise the shipped level: features compose
around the generic pin instead of being shadowed by it.

| OS | CPU | Rust target | Runner for tests | Download |
| --- | --- | --- | --- | --- |
| Windows | Intel / AMD x64 | `x86_64-pc-windows-msvc` | `windows-2025` | `.zip` |
| Windows | ARM64 | `aarch64-pc-windows-msvc` | `windows-11-arm` | `.zip` |
| macOS | Intel x64 | `x86_64-apple-darwin` | `macos-15-intel` | `.tar.gz` |
| macOS | Apple Silicon | `aarch64-apple-darwin` | `macos-15` | `.tar.gz` |

These explicit runner labels match the architectures documented in
[GitHub's runner reference](https://docs.github.com/en/actions/reference/runners/github-hosted-runners).
A native Windows build uses the
[MSVC targets](https://doc.rust-lang.org/rustc/platform-support/windows-msvc.html)
and Visual Studio's C++ tools and Windows SDK; a native macOS build uses the
[Darwin targets](https://doc.rust-lang.org/rustc/platform-support/apple-darwin.html)
and Xcode's SDK. The local Python helper uses only the standard library.
[upload-artifact v6](https://github.com/actions/upload-artifact/tree/v6) requires
Actions runner 2.327.1 or newer, as provided by the hosted runners.

## Build on Linux

An x86_64 Linux machine with `clang`, LLVM and rustup builds every target:

```sh
rustup toolchain install 1.101.0 --profile minimal --target aarch64-apple-darwin
tools/setup-desktop-cross.sh aarch64-apple-darwin .scratch/cross-mac
cargo fetch --locked
python3 tools/build-desktop.py --cross .scratch/cross-mac aarch64-apple-darwin
```

Set `LLVM_BIN` if the LLVM tools are not on `PATH`. Use one tools directory per
target. All targets link with the LLD in the pinned Rust toolchain, and need a C
compiler only for the hashing code in `blake3`.

- **Windows** uses Microsoft's C runtime and Windows SDK. The setup script
  downloads them with [xwin](https://github.com/Jake-Shadle/xwin) and accepts
  Microsoft's licence. `/Brepro` replaces the link time in the header with a
  hash, and `/DEBUG:NONE` leaves out the ID of a debug file that is not shipped,
  so that repeated builds match.
- **macOS** uses no Apple SDK.
  [`tools/apple-stubs`](../tools/apple-stubs/README.md) writes the linker stubs
  from the bindings in the crates being linked, plus the libSystem export list
  that ships with Zig. The executable records SDK 15.5, as the Xcode builds did,
  because AppKit picks its behaviour from that number.

## What is checked before and after publishing

| When | Job | What it checks |
| --- | --- | --- |
| Before the upload | `desktop` | Format and CPU header, archive checksum; on macOS also that every import has a known origin, and the arm64 signature |
| After the upload | `native-tests` | The unit tests on the target OS, from a separate native build |
| After the upload | `native-start` | The published executable starts on the target OS, finds every library and symbol, and keeps its window open for 20 seconds |

An archive can therefore appear before its tests finish, and a failed test does
not withdraw it. It turns the workflow run red. The tests cover the same source
built by the native toolchain, not the published executable. Before using an
archive in a release, wait for all three jobs.

## Build and test on the target OS

On a Windows or macOS machine of the matching architecture, install Python 3,
Rust through rustup, and the platform compiler. Use Visual Studio C++ build
tools on Windows or `xcode-select --install` on macOS. Substitute the target from the table:

```sh
rustup toolchain install 1.101.0-aarch64-apple-darwin --profile minimal
python3 tools/build-desktop.py aarch64-apple-darwin
```

On Windows use `python` instead of `python3`, for example:

```powershell
rustup toolchain install 1.101.0-aarch64-pc-windows-msvc --profile minimal
python tools/build-desktop.py aarch64-pc-windows-msvc
```

The helper rejects a different compiler host, builds release binaries, runs unit
tests in that same release profile, checks PE / Mach-O OS and CPU headers, reads
the version and licence from the workspace manifest, and packages into `dist/`.
Tests reuse the built dependencies instead of compiling
Bevy again in a second profile. `--test-only` runs just the tests.
macOS tar archives preserve executable permissions during artifact download.
The workflow `.github/workflows/desktop-builds.yml` runs this same helper on
Linux with `--cross`, and on the target OS with `--test-only`, for
pushes / pull requests affecting the build, and offers a manual **Desktop builds**
action. Download the target archive and SHA-256 checksum from its successful job.
Artifacts are retained for 14 days. A failure on one target does not cancel the
others.

## Run the packaged game

Archives are named `peacecraft3-<version>-<target>` (the version is read
from the workspace `Cargo.toml`) and contain the executable, `README.txt`
(run notes), `LICENSE-MIT.txt` / `LICENSE-APACHE.txt` (the workspace
`MIT OR Apache-2.0` licence), `FONT-LICENSE.txt` (the embedded DejaVu,
Grenze and Grenze Gotisch fonts) and `LICENSE-MPL-2.0.txt` (the Symphonia MP3 decoder linked into
the binary). Players supply their own Warcraft III assets. Point
`PEACECRAFT3_INSTALL` at a directory containing the original MPQs:

```powershell
$env:PEACECRAFT3_INSTALL = 'C:\Games\Warcraft III'
.\peacecraft3.exe
```

```sh
PEACECRAFT3_INSTALL='/path/to/Warcraft III' ./peacecraft3
```

The startup cinematic uses `ffmpeg` on `PATH`. The game menu can open
without it. Staging a retail installer image (ISO/exe/cab/bin/7z/zip)
additionally needs `innoextract` on `PATH`; extracted directories and
Battle.net folders do not.

## Validation status

The [0.19.0 desktop run](https://github.com/maci0/peacecraft3/actions/runs/44262745099)
passed both Windows jobs. Its macOS ARM64 job failed in the
`audio_wall_sample_declares_its_actual_platform_origin` test. The macOS code
path returns an unsupported-clock error before supplying a boot-relative
sample. The macOS Intel job was cancelled after hitting its 90-minute timeout.
The run did not produce verified macOS artifacts.

In October 2026, four-target runs passed at
[`3055771`](https://github.com/maci0/peacecraft3/actions/runs/38419274743)
and [`d31dc67`](https://github.com/maci0/peacecraft3/actions/runs/38439725394).
All four archives from each run passed independent SHA-256 and executable
header checks. The macOS archives preserved execute permissions. An
[earlier run](https://github.com/maci0/peacecraft3/actions/runs/38409132391)
found a test that depended on a local installation. That test is now ignored by
default. Billing blocked the later October run at
[`122ecd0`](https://github.com/maci0/peacecraft3/actions/runs/38456169192)
before its jobs started.

In December 2026 the four archives were first built on Linux, from the sources
of 0.26.1:

- **Imports**: both macOS executables import the same symbols from the same
  libraries as the last Xcode builds (388 on ARM64, 398 on Intel). Windows ARM64
  matches its Visual Studio build; Windows x64 adds two `KERNEL32` functions.
- **Start**: all four archives started on GitHub's runners and kept the game
  window open for 20 seconds, with software Direct3D 12 on Windows and Metal on
  macOS 15. The macOS loader found every import, and `codesign` accepted the
  ARM64 signature.
- **Repeatability**: separate runs produced identical executables for each
  target. This holds for one checkout and Cargo directory, because
  dependency paths are part of the executable.

The packaging self-test covers all four executable headers and rejects
malformed or wrong-architecture inputs. A historical Linux cross-check with
Rust 1.99.0 checked the Windows x64 Rust code and built Blake3 assembly without
linking a Windows executable. The ARM64 cross-check stopped at missing
Microsoft CRT headers, which the setup script now supplies.

The runners do not supply original game assets. Tests that need them are
ignored or return early without exercising those paths. Native rendering and
audio behavior remain unverified.
The executables ship without installers or notarization. Windows and Intel Mac
executables are unsigned; Apple Silicon ones carry only an ad-hoc signature.
Compatibility with macOS versions older than the macOS 15 runners is unverified.
