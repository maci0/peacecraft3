#!/usr/bin/env python3
"""Generate macOS linker stubs from a program's own bindings, without Apple's SDK.

A linker needs two facts about each system library: its install name and the
symbols it exports. `generate` writes them as text stubs (`.tbd`), laid out like
an SDK so any linker can use the directory as its `-syslibroot`:

* libSystem: the export list that ships with Zig (`lib/libc/darwin/libSystem.tbd`).
* Everything else: the `extern` declarations and link attributes in the sources
  the program links. A symbol whose library the sources do not name is left out,
  so the link fails instead of producing a program that cannot start.

The bindings are evidence, not proof, that macOS exports a symbol. `check`
reports what a linked program imports and where each claim comes from. `probe`
runs on a Mac and asks its dynamic loader for every import.

Exit codes: 0 success, 1 a check failed, 2 bad arguments or unreadable input.
stdout carries the result; diagnostics go to stderr.
"""

import argparse
import ctypes
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys

ARCHES = {"arm64": 0x0100000C, "x86_64": 0x01000007}
FRAMEWORKS = "/System/Library/Frameworks"

# Every other public framework keeps its binary in Versions/A.
FRAMEWORK_VERSIONS = {"AppKit": "C", "Foundation": "C"}

# Names that the SDK also resolves to libSystem.
SYSTEM_ALIASES = ("System", "c", "m", "dl", "pthread", "info", "proc", "dbm", "poll")

DYLIBS = {
    "bz2": "/usr/lib/libbz2.1.0.dylib",
    "c++": "/usr/lib/libc++.1.dylib",
    "iconv": "/usr/lib/libiconv.2.dylib",
    "objc": "/usr/lib/libobjc.A.dylib",
    "resolv": "/usr/lib/libresolv.9.dylib",
    "sqlite3": "/usr/lib/libsqlite3.dylib",
    "xml2": "/usr/lib/libxml2.2.dylib",
    "z": "/usr/lib/libz.1.dylib",
}

# The Objective-C runtime names every function after the thing it acts on.
OBJC_RUNTIME = re.compile(
    r"_?objc_|(?:class|imp|ivar|method|object|property|protocol|sel)_[a-z]"
)


class StubError(Exception):
    """Bad input: reported without a traceback, exit code 2."""


# --- reading declarations ---------------------------------------------------

_LEXEMES = re.compile(
    r'r(#+)".*?"\1|r"[^"]*"|"(?:\\.|[^"\\])*"|\'(?:\\.[^\']*|[^\'\\])\'|//[^\n]*|/\*.*?\*/',
    re.S,
)
_RUST_BLOCK = re.compile(r'\bextern\s*(?:"[^"]*"\s*)?\{|\bextern_c(?:_unwind)?!\s*\{')
_RUST_ITEM = re.compile(
    r'#\[\s*link_name\s*=\s*"([^"]+)"\s*\]|\b(?:fn|static(?:\s+mut)?)\s+(?:r#)?(\w+)'
)
_BUILD_LINK = re.compile(r"cargo::?rustc-link-lib=(?:(framework|dylib)(?::[^=]*)?=)?([\w+]+)")
_ZIG_ITEM = re.compile(r'\bextern\s+(?:"([^"]+)"\s+)?(?:threadlocal\s+)?(?:fn|var|const)\s+(?:@"([^"]+)"|(\w+))')


def strip_comments(text):
    def keep(match):
        value = match.group(0)
        return "\n" * value.count("\n") if value.startswith(("//", "/*")) else value
    return _LEXEMES.sub(keep, text)


def matching(text, start, opening, closing):
    """Index just past the bracket that closes the one at `start`."""
    depth = 0
    for index in range(start, len(text)):
        if text[index] == opening:
            depth += 1
        elif text[index] == closing:
            depth -= 1
            if depth == 0:
                return index + 1
    return len(text)


def split_arguments(text):
    parts, depth, start, quoted = [], 0, 0, False
    for index, char in enumerate(text):
        if char == '"':
            quoted = not quoted
        elif not quoted and char == "(":
            depth += 1
        elif not quoted and char == ")":
            depth -= 1
        elif not quoted and char == "," and depth == 0:
            parts.append(text[start:index].strip())
            start = index + 1
    parts.append(text[start:].strip())
    return [part for part in parts if part]


def cfg_holds(predicate, arch, features):
    """Evaluate a Rust cfg predicate for macOS. `features` None means unknown: assume on."""
    call = re.fullmatch(r"(all|any|not)\s*\((.*)\)", predicate.strip(), re.S)
    if call:
        results = [cfg_holds(part, arch, features) for part in split_arguments(call.group(2))]
        return {"all": all(results), "any": any(results), "not": not any(results)}[call.group(1)]
    pair = re.fullmatch(r'(\w+)\s*=\s*"([^"]*)"', predicate.strip())
    if not pair:
        return predicate.strip() == "unix"
    key, value = pair.groups()
    if key == "feature":
        return features is None or value in features
    return value == {
        "target_vendor": "apple", "target_os": "macos", "target_family": "unix",
        "target_arch": "aarch64" if arch == "arm64" else arch,
        "target_pointer_width": "64", "target_endian": "little",
    }.get(key)


def attributes_before(text, position):
    """The `#[...]` attributes directly in front of `position`, plus their start."""
    found = []
    while True:
        head = text[:position].rstrip()
        if head.endswith("unsafe"):
            head = head[:-len("unsafe")].rstrip()
        if not head.endswith("]"):
            return found
        depth, index = 0, len(head) - 1
        while index >= 0:
            depth += {"]": 1, "[": -1}.get(head[index], 0)
            if depth == 0:
                break
            index -= 1
        if index < 1 or head[index - 1] != "#":
            return found
        found.append(head[index + 1:-1].strip())
        position = index - 1


def linked_libraries(attributes, arch, features):
    """(kind, name) from `link` attributes, or None when a `cfg` disables the block."""
    links = []
    for attribute in attributes:
        call = re.fullmatch(r"(cfg_attr|cfg|link)\s*\((.*)\)", attribute, re.S)
        if not call:
            continue
        parts = split_arguments(call.group(2))
        if call.group(1) == "cfg":
            if not cfg_holds(call.group(2), arch, features):
                return None
            continue
        if call.group(1) == "cfg_attr":
            if not cfg_holds(parts[0], arch, features):
                continue
            inner = [re.fullmatch(r"link\s*\((.*)\)", part, re.S) for part in parts[1:]]
            groups = [split_arguments(match.group(1)) for match in inner if match]
        else:
            groups = [parts]
        for group in groups:
            values = dict(re.findall(r'(\w+)\s*=\s*"([^"]*)"', ",".join(group)))
            if "name" in values and values.get("kind") != "static":
                links.append((values.get("kind", "dylib"), values["name"]))
    return links


class Declarations:
    """Every external symbol a set of sources declares, and the libraries they name."""

    def __init__(self, arch):
        self.arch = arch
        self.libraries = set()   # (kind, name)
        self.symbols = {}        # name -> {library or None: origin}
        self.inferred = set()    # (name, library) taken from the crate, not the block

    def add(self, symbol, library, origin):
        self.symbols.setdefault(symbol, {}).setdefault(library, origin)

    def scan(self, directory, features=None, label=None):
        directory = Path(directory)
        if not directory.is_dir():
            raise StubError(f"source directory not found: {directory}")
        label = label or directory.name
        crate_links, unnamed, explicit = set(), [], set()
        for path in sorted(directory.rglob("*")):
            if path.suffix not in (".rs", ".zig") or not path.is_file():
                continue
            relative = path.relative_to(directory)
            if any(part in ("target", ".git", ".zig-cache", "zig-out") for part in relative.parts):
                continue
            # Cargo builds these as separate programs, with their own links.
            if features is not None and relative.parts[0] in ("tests", "benches", "examples"):
                continue
            raw = path.read_text(encoding="utf-8", errors="replace")
            if "extern" not in raw and "rustc-link-lib" not in raw:
                continue
            text = strip_comments(raw)
            origin = f"{label}/{relative.as_posix()}"
            if path.suffix == ".zig":
                for match in _ZIG_ITEM.finditer(text):
                    library = match.group(1)
                    kind = None
                    if library and library.lower() not in ("c", "system"):
                        kind = "framework" if library[0].isupper() else "dylib"
                        self.libraries.add((kind, library))
                    line = text.count("\n", 0, match.start()) + 1
                    self.add(match.group(2) or match.group(3),
                             (kind, library) if kind else None, f"{origin}:{line}")
                continue
            for kind, name in _BUILD_LINK.findall(raw):
                crate_links.add((kind or "dylib", name))
            file_links, file_unnamed = set(), []
            for block in _RUST_BLOCK.finditer(text):
                links = linked_libraries(attributes_before(text, block.start()), self.arch, features)
                if links is None:
                    continue
                explicit.update(links)
                opening = block.end() - 1
                body = text[opening:matching(text, opening, "{", "}")]
                items, renamed = [], None
                for item in _RUST_ITEM.finditer(body):
                    if item.group(1):
                        renamed = item.group(1).removeprefix("\\x01")
                        continue
                    line = text.count("\n", 0, opening + item.start()) + 1
                    items.append((renamed or item.group(2), f"{origin}:{line}"))
                    renamed = None
                if not items:
                    file_links.update(links)
                for symbol, place in items:
                    if links:
                        for library in links:
                            self.add(symbol, library, place)
                    else:
                        file_unnamed.append((symbol, place))
            unnamed.append((file_links, file_unnamed))
        self.libraries.update(crate_links | explicit)
        # An empty `#[link]` block names the library for the other blocks in its
        # file. Failing that, a binding crate names its one framework once and
        # declares symbols in other files. Several candidates are no hint at all.
        # That is only an inference, so an Objective-C runtime name outranks it:
        # objc2 names Foundation at crate level but declares libobjc's functions.
        for file_links, items in unnamed:
            named = {link for link in file_links or crate_links | explicit
                     if link[0] == "framework" or link[1] not in (*SYSTEM_ALIASES, "objc")}
            for symbol, place in items:
                inferred = len(named) == 1 and not OBJC_RUNTIME.match(symbol)
                library = next(iter(named)) if inferred else None
                self.add(symbol, library, place)
                if library:
                    self.inferred.add((symbol, library))


def cargo_packages(manifest, target):
    """(directory, features, label) for each package cargo resolves for `target`."""
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--offline",
               "--filter-platform", target, "--manifest-path", str(manifest)]
    result = subprocess.run(command, capture_output=True, text=True, timeout=300)
    if result.returncode:
        raise StubError("cargo metadata failed: " + result.stderr.strip())
    metadata = json.loads(result.stdout)
    packages = {package["id"]: package for package in metadata["packages"]}
    for node in metadata["resolve"]["nodes"]:
        package = packages[node["id"]]
        yield (Path(package["manifest_path"]).parent, set(node["features"]),
               f"{package['name']}-{package['version']}")


def tbd_exports(path, arch):
    """Every symbol a text stub exports for macOS on `arch`, sub-libraries included."""
    text = Path(path).read_text(encoding="utf-8")
    if not text.startswith("--- !tapi-tbd"):
        raise StubError(f"{path} is not a version 4 text stub")
    symbols, active = set(), False
    for key, value in re.findall(r"^[ -]*([\w-]+):[ \t]*(\[[^\]]*\]|[^\n]*)", text, re.M):
        items = [item.strip().strip("'\"") for item in value.strip("[]").split(",")]
        if key == "targets":
            # arm64e libraries serve arm64 programs: same calls, same symbols.
            active = any(item.endswith("-macos") and
                         (item == "x86_64-macos" if arch == "x86_64" else item.startswith("arm64"))
                         for item in items)
        elif active and key in ("symbols", "weak-symbols", "thread-local-symbols"):
            symbols.update(item for item in items if item and not item.startswith("$ld$"))
        elif active and key == "objc-classes":
            for item in filter(None, items):
                symbols.update((f"_OBJC_CLASS_$_{item}", f"_OBJC_METACLASS_$_{item}"))
    if "dyld_stub_binder" not in symbols:
        raise StubError(f"{path} exports no dyld_stub_binder for {arch}; not a libSystem stub")
    return symbols


# --- writing stubs ----------------------------------------------------------

def parse_library(text):
    """`Metal` or `framework:Metal` is a framework; `lib:objc` or a known dylib is a dylib."""
    if text.startswith("framework:"):
        return ("framework", text.removeprefix("framework:"))
    if text.startswith("lib:"):
        return ("dylib", text.removeprefix("lib:"))
    return ("dylib" if text in DYLIBS or text in SYSTEM_ALIASES else "framework", text)


def install_name(library, overrides):
    kind, name = library
    if library in overrides:
        return overrides[library]
    if kind == "framework":
        version = FRAMEWORK_VERSIONS.get(name, "A")
        return f"{FRAMEWORKS}/{name}.framework/Versions/{version}/{name}"
    return DYLIBS.get(name)


def stub_text(install, arch, symbols, reexports=()):
    def listing(values):
        return "[ " + ", ".join("'" + value.replace("'", "''") + "'" for value in sorted(values)) + " ]"
    lines = ["--- !tapi-tbd", "tbd-version: 4", f"targets: [ {arch}-macos ]", f"install-name: '{install}'"]
    if reexports:
        lines += ["reexported-libraries:", f"  - targets: [ {arch}-macos ]",
                  f"    libraries: {listing(reexports)}"]
    if symbols:
        lines += ["exports:", f"  - targets: [ {arch}-macos ]", f"    symbols: {listing(symbols)}"]
    return "\n".join(lines + ["...", ""])


def generate(options):
    arch = options.arch
    declared = Declarations(arch)
    if options.cargo_manifest:
        target = ("aarch64" if arch == "arm64" else arch) + "-apple-darwin"
        for directory, features, label in cargo_packages(options.cargo_manifest, target):
            declared.scan(directory, features, label)
    for source in options.source:
        declared.scan(source)
    overrides = {}
    for value in options.install_name:
        name, _, path = value.partition("=")
        if not path.startswith("/"):
            raise StubError(f"--install-name needs LIBRARY=/absolute/path, got {value!r}")
        overrides[parse_library(name)] = path
    owners = {}
    for value in options.owner:
        symbol, _, name = value.partition("=")
        if not symbol or not name:
            raise StubError(f"--owner needs SYMBOL=LIBRARY, got {value!r}")
        owners[symbol] = parse_library(name)
    libraries = declared.libraries | set(owners.values())
    libraries |= {("framework", name) for name in options.framework}
    libraries |= {("dylib", name) for name in options.library}

    system = tbd_exports(options.libsystem, arch)
    exports, reexports, origins, unassigned, conflicts = {}, {}, {}, {}, {}

    def export(library, symbol, origin):
        exports.setdefault(library, set()).add(symbol)
        origins.setdefault("_" + symbol, {})[":".join(library)] = origin

    for symbol, claims in declared.symbols.items():
        named = {library: place for library, place in claims.items()
                 if library and library[1] not in SYSTEM_ALIASES}
        stated = {library: place for library, place in named.items()
                  if (symbol, library) not in declared.inferred}
        named = stated or named
        if symbol in owners:
            export(owners[symbol], symbol, "--owner")
            # The program asks for the declared library, which passes the owner through.
            for library in named:
                if library != owners[symbol]:
                    reexports.setdefault(library, set()).add(owners[symbol])
        elif "_" + symbol in system:
            continue
        elif named:
            if len(named) > 1:
                conflicts["_" + symbol] = {":".join(library): place for library, place in named.items()}
            for library, place in named.items():
                export(library, symbol, place)
        elif OBJC_RUNTIME.match(symbol):
            export(("dylib", "objc"), symbol, next(iter(claims.values())))
        else:
            unassigned[symbol] = next(iter(claims.values()))
    for symbol, library in owners.items():
        if symbol not in declared.symbols:
            export(library, symbol, "--owner")
    libraries |= set(exports)

    out = Path(options.out)
    if out.exists() and any(out.iterdir()) and not (out / "apple-stubs.json").is_file():
        raise StubError(f"{out} is not empty and was not written by this tool")
    shutil.rmtree(out, ignore_errors=True)
    lib = out / "usr" / "lib"
    lib.mkdir(parents=True)
    shutil.copytree(Path(__file__).resolve().parent / "include", out / "usr" / "include")
    (lib / "libSystem.tbd").write_text(
        stub_text("/usr/lib/libSystem.B.dylib", arch, system), encoding="utf-8")
    for alias in SYSTEM_ALIASES[1:]:
        (lib / f"lib{alias}.tbd").symlink_to("libSystem.tbd")
    skipped = []
    for library in sorted(libraries):
        kind, name = library
        if kind == "dylib" and name in SYSTEM_ALIASES:
            continue
        install = install_name(library, overrides)
        if install is None:
            skipped.append(name)
            continue
        names = [install_name(other, overrides) for other in reexports.get(library, ())]
        text = stub_text(install, arch, {"_" + symbol for symbol in exports.get(library, ())}, names)
        if kind == "framework":
            path = out / (install.removeprefix("/") + ".tbd")
            top = out / FRAMEWORKS.removeprefix("/") / f"{name}.framework"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
            if not (top / f"{name}.tbd").exists():
                (top / f"{name}.tbd").symlink_to(path.relative_to(top))
        else:
            (lib / f"lib{name}.tbd").write_text(text, encoding="utf-8")
            # The linker looks a re-exported library up by its install name.
            versioned = out / (install.removeprefix("/").removesuffix(".dylib") + ".tbd")
            if not versioned.exists():
                versioned.parent.mkdir(parents=True, exist_ok=True)
                versioned.write_text(text, encoding="utf-8")
    manifest = {
        "arch": arch,
        "libsystem_sha256": hashlib.sha256(Path(options.libsystem).read_bytes()).hexdigest(),
        "origins": origins, "conflicts": conflicts, "unassigned": unassigned, "unknown_libraries": sorted(skipped),
    }
    (out / "apple-stubs.json").write_text(json.dumps(manifest, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    print(f"apple-stubs: {len(system)} libSystem symbols, {len(origins)} from bindings; "
          f"{len(unassigned)} declared symbols name no library and are not exported",
          file=sys.stderr)
    if skipped:
        print("apple-stubs: no install name known for: " + ", ".join(sorted(skipped)) +
              " (add --install-name if the link asks for one)", file=sys.stderr)
    print(out)
    return 0


# --- inspecting a linked program --------------------------------------------

def read_program(path):
    data = Path(path).read_bytes()
    if len(data) < 32 or data[:4] != b"\xcf\xfa\xed\xfe":
        raise StubError(f"{path} is not a 64-bit Mach-O file")
    cpu, _, _, count = struct.unpack_from("<4I", data, 4)
    arch = next((name for name, value in ARCHES.items() if value == cpu), None)
    if arch is None:
        raise StubError(f"{path} has an unsupported CPU type {cpu:#x}")
    program = {"arch": arch, "libraries": [], "imports": {}, "signature": None,
               "minos": None, "sdk": None}
    symtab, position = None, 32
    for _ in range(count):
        command, size = struct.unpack_from("<2I", data, position)
        if size < 8 or position + size > len(data):
            raise StubError(f"{path} has a malformed load command")
        if command in (0x0C, 0x80000018, 0x8000001F, 0x80000023):
            offset = struct.unpack_from("<I", data, position + 8)[0]
            program["libraries"].append(data[position + offset:position + size].split(b"\0")[0].decode())
        elif command == 0x02:
            symtab = struct.unpack_from("<4I", data, position + 8)
        elif command == 0x1D:
            offset, length = struct.unpack_from("<2I", data, position + 8)
            program["signature"] = signature(data, offset, length)
        elif command in (0x32, 0x24):
            first = position + (12 if command == 0x32 else 8)
            program["minos"], program["sdk"] = (
                f"{value >> 16}.{value >> 8 & 255}" for value in struct.unpack_from("<2I", data, first))
        position += size
    if symtab:
        table, entries, strings, _ = symtab
        for index in range(entries):
            name, kind, _, info, _ = struct.unpack_from("<IBBHQ", data, table + 16 * index)
            if kind & 0xE0 or kind & 0x0E or not kind & 1:
                continue
            start = strings + name
            symbol = data[start:data.index(b"\0", start)].decode()
            ordinal = info >> 8
            known = 1 <= ordinal <= len(program["libraries"])
            program["imports"][symbol] = program["libraries"][ordinal - 1] if known else None
    return program


def signature(data, offset, length):
    """Check every page hash of an embedded signature: 'valid' or the reason it is not."""
    blob = data[offset:offset + length]
    if len(blob) < 12 or struct.unpack_from(">I", blob)[0] != 0xFADE0CC0:
        return "malformed"
    for index in range(struct.unpack_from(">I", blob, 8)[0]):
        kind, start = struct.unpack_from(">2I", blob, 12 + 8 * index)
        if kind != 0:
            continue
        directory = blob[start:]
        hashes, _, _, slots, limit = struct.unpack_from(">5I", directory, 16)
        width, algorithm, _, shift = struct.unpack_from("4B", directory, 36)
        if algorithm != 2 or width != 32 or limit != offset:
            return "unsupported"
        page = 1 << shift
        if slots != (limit + page - 1) // page:
            return "wrong page count"
        for slot in range(slots):
            digest = hashlib.sha256(data[slot * page:min((slot + 1) * page, limit)]).digest()
            if digest != directory[hashes + 32 * slot:hashes + 32 * (slot + 1)]:
                return f"page {slot} does not match its hash"
        return "valid"
    return "no code directory"


def check(options):
    program = read_program(options.program)
    problems, origins = [], {}
    if program["arch"] == "arm64" and program["signature"] != "valid":
        problems.append(f"arm64 programs need a valid signature, found: {program['signature']}")
    unbound = sorted(symbol for symbol, library in program["imports"].items() if library is None)
    if unbound:
        problems.append("imports bound to no library: " + ", ".join(unbound))
    if options.stubs:
        manifest = json.loads((Path(options.stubs) / "apple-stubs.json").read_text(encoding="utf-8"))
        origins = manifest["origins"]
        system = "/usr/lib/libSystem.B.dylib"
        for symbol, library in program["imports"].items():
            if library != system and symbol not in origins:
                problems.append(f"{symbol} ({library}) has no recorded origin")
            elif library != system and symbol in manifest["conflicts"]:
                problems.append(f"{symbol} was bound to {library}, but the sources name " +
                                " and ".join(sorted(manifest["conflicts"][symbol])) + "; add --owner")
    different = {}
    if options.reference:
        reference = read_program(options.reference)
        if reference["arch"] != program["arch"]:
            raise StubError("the reference program is for another CPU")
        for symbol in sorted(program["imports"].keys() | reference["imports"].keys()):
            pair = [source["imports"].get(symbol, "not imported") for source in (program, reference)]
            if pair[0] != pair[1]:
                different[symbol] = pair
        missing = sorted(set(reference["libraries"]) - set(program["libraries"]))
        if missing:
            problems.append("libraries only the reference loads: " + ", ".join(missing))
    result = {**program, "origins": {symbol: origins[symbol] for symbol in sorted(program["imports"])
                                     if symbol in origins},
              "different_from_reference": different, "problems": problems}
    if options.format == "json":
        print(json.dumps(result, indent=1, sort_keys=True))
    else:
        print(f"{options.program}: {program['arch']}, macOS {program['minos']}, SDK {program['sdk']}, "
              f"signature {program['signature']}, {len(program['imports'])} imports "
              f"from {len(program['libraries'])} libraries")
        for symbol, (ours, theirs) in different.items():
            print(f"  {symbol}: {ours}; reference: {theirs}")
    for problem in problems:
        print("apple-stubs: " + problem, file=sys.stderr)
    return 1 if problems else 0


def probe(options):
    if sys.platform != "darwin":
        raise StubError("probe asks the macOS loader about each import; run it on a Mac")
    program = read_program(options.program)
    loader = ctypes.CDLL(None, use_errno=True)
    loader.dlopen.restype = loader.dlsym.restype = ctypes.c_void_p
    loader.dlopen.argtypes = [ctypes.c_char_p, ctypes.c_int]
    loader.dlsym.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    problems, handles = [], {}
    for library in program["libraries"]:
        # RTLD_LAZY | RTLD_FIRST: look in this library, not in its dependencies.
        handles[library] = loader.dlopen(library.encode(), 0x1 | 0x100)
        if not handles[library]:
            problems.append(f"cannot load {library}")
    for symbol, library in sorted(program["imports"].items()):
        if symbol == "dyld_stub_binder":
            continue  # bound by the loader itself, not visible to dlsym
        handle = handles.get(library)
        if handle and not loader.dlsym(handle, symbol.removeprefix("_").encode()):
            problems.append(f"{library} does not provide {symbol}")
    print(json.dumps({"imports": len(program["imports"]), "libraries": len(program["libraries"]),
                      "problems": problems}, indent=1))
    return 1 if problems else 0


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    make = commands.add_parser("generate", help="write an SDK-shaped directory of stubs")
    make.add_argument("--arch", choices=ARCHES, required=True)
    make.add_argument("--out", required=True, help="directory to (re)create")
    make.add_argument("--libsystem", required=True, help="Zig's lib/libc/darwin/libSystem.tbd")
    make.add_argument("--cargo-manifest", help="scan every package this Cargo.toml resolves for macOS")
    make.add_argument("--source", action="append", default=[], help="scan a directory of Rust or Zig sources")
    make.add_argument("--framework", action="append", default=[], help="also write a stub for this framework")
    make.add_argument("--library", action="append", default=[], help="also write a stub for this dylib")
    make.add_argument("--owner", action="append", default=[], metavar="SYMBOL=LIBRARY",
                      help="name a symbol's library when the bindings do not, or name another one")
    make.add_argument("--install-name", action="append", default=[], metavar="LIBRARY=PATH")
    look = commands.add_parser("check", help="report a linked program's imports and signature")
    look.add_argument("program")
    look.add_argument("--stubs", help="stub directory the program was linked with")
    look.add_argument("--reference", help="the same program linked by Apple's linker")
    look.add_argument("--format", choices=("text", "json"), default="text")
    ask = commands.add_parser("probe", help="on a Mac: ask the loader for every import")
    ask.add_argument("program")
    options = parser.parse_args(arguments)
    try:
        return {"generate": generate, "check": check, "probe": probe}[options.command](options)
    except (StubError, OSError, struct.error, ValueError, subprocess.SubprocessError) as error:
        print(f"apple-stubs: error: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
