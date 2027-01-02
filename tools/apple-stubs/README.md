# Link macOS programs on Linux without Apple's SDK

To link a Mac program, a linker needs each system library's install name and
exported symbols, not the library itself. `apple_stubs.py generate` writes both
as text stubs (`.tbd`) in the directory layout of an SDK. It needs Python 3.11
and nothing else, and it knows nothing about PeaceCraft III.

| Library | Source of its symbols |
| --- | --- |
| libSystem | the export list in [Zig](https://ziglang.org/download/) at `lib/libc/darwin/libSystem.tbd` |
| Frameworks, libobjc, libiconv and others | `extern` declarations and link attributes in the Rust or Zig sources you link |

No Apple SDK is downloaded or copied. Zig is MIT licensed; Zig does not state a
separate licence for that one file.

## Use with Cargo

```sh
python3 apple_stubs.py generate --arch arm64 --out stubs \
  --libsystem ZIG/lib/libc/darwin/libSystem.tbd --cargo-manifest Cargo.toml
SDKROOT=$PWD/stubs CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER=rust-lld \
  RUSTFLAGS='-C linker-flavor=ld64.lld' \
  cargo build --release --target aarch64-apple-darwin
python3 apple_stubs.py check target/aarch64-apple-darwin/release/NAME --stubs stubs
```

Use `--arch x86_64` and `x86_64-apple-darwin` for Intel. The linker is LLVM's
`ld64.lld` from the Rust toolchain, which signs arm64 programs ad hoc.
`rustc` records the oldest supported macOS as the SDK version, and AppKit picks
behaviour by that number. To set it, add
`-C link-args="-platform_version macos MINIMUM SDK"`.

## Use with Zig or other sources

`--source DIR` scans a directory instead of Cargo packages. Zig's
`extern "Metal" fn` names the framework; `extern "c" fn` does not, so name it:

```sh
python3 apple_stubs.py generate --arch arm64 --out stubs \
  --libsystem ZIG/lib/libc/darwin/libSystem.tbd --source src \
  --framework Metal --framework Foundation --framework Accelerate \
  --owner MTLCreateSystemDefaultDevice=Metal --owner cblas_sgemm=Accelerate
```

Pass the directory to the linker as its `-syslibroot`. Linking through Zig's own
build system is untested.

## When a link fails

- **Undefined symbol**: no source names its library. Add `--owner SYMBOL=LIBRARY`.
  `apple-stubs.json` in the output lists every such declaration.
- **Framework or library not found**: add `--framework NAME` or `--library NAME`.
  A dylib the tool has no install name for also needs `--install-name NAME=PATH`.
- **Symbol owned by another framework** than the binding says, such as Carbon's
  `UCKeyTranslate`, which CoreServices owns: `--owner` handles that too.

## What a successful link does not prove

A binding can name a symbol that macOS does not export. The program then links
and fails at launch. Two commands narrow that down:

- `check PROGRAM --reference NATIVE_PROGRAM` compares imports with the same
  program linked by Apple's linker, and verifies the arm64 signature.
- `probe PROGRAM`, on a Mac, asks the loader for every library and symbol.

Starting the program on the oldest macOS you support is the real test.

## Limits

- No framework or Objective-C headers. `usr/include` has only a small `assert.h`
  and `string.h`, so most C, C++ and Objective-C files will not compile.
- When two sources name different libraries for one symbol, both stubs export it.
  `check` fails if the program imports such a symbol; `--owner` settles it.
- Library names that reach a link attribute through a macro argument are not seen.
- Objective-C classes referenced at link time (`OBJC_CLASS_$_NAME`) need `--owner`.
  Classes looked up at run time need nothing.
- No Swift, and no private frameworks.
- Install names follow the public framework layout. Only AppKit and Foundation
  are known to use `Versions/C`; other exceptions need `--install-name`.

Run the tests with `python3 test_apple_stubs.py`. `example/start.rs` uses a
symbol from each of 17 system libraries, for a start test on a Mac.
