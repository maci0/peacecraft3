#!/usr/bin/env python3
"""Compile the game executable for a desktop OS and package it.

On the target OS this also runs the unit tests before packaging. With
`--cross DIR` a Linux host builds and packages it instead, using the tools that
`tools/setup-desktop-cross.sh` put in DIR; the tests cannot run there, so
`--test-only` runs them on the target OS separately.

The archive ships the executable plus the licence texts and run notes its
recipients need: the workspace licence (`MIT OR Apache-2.0`), the embedded
DejaVu font licence, the MPL-2.0 text covering the Symphonia MP3 decoder
linked into the binary, a CycloneDX SBOM generated from the committed
`Cargo.lock`, and a README naming the project version, the
target, and the `PEACECRAFT3_INSTALL` / `ffmpeg` runtime requirements.
Version and licence are read from the workspace `Cargo.toml`, never
restated here.
"""

import argparse
import datetime
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import time
import tomllib
import zipfile


TARGETS = (
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
)

# Shipped instruction-set level: each target's generic CPU. Without an
# explicit target-cpu these builds inherit whatever RUSTFLAGS or a runner
# default sets (native on a host toolchain), so a release binary measured
# and tested on the build runner can fault on an older shipped CPU.
# Pinning `generic` names one level for every job; the level's default
# features come from rustc, never hard-coded here.
SHIPPED_TARGET_CPU = "generic"

# Pinned compiler, matching Cargo.toml rust-version and the workflow's
# PCX_RUST_TOOLCHAIN. The environment may name the same toolchain for a
# local build; a different one is refused so a shipped binary is never
# silently built by an ambient `stable` that drifted.
SHIPPED_RUST_TOOLCHAIN = "1.101.0"

# SDK version recorded in macOS executables linked on Linux. AppKit picks its
# behaviour from it, so keep the one Xcode recorded in the native builds.
SHIPPED_MACOS_SDK = "15.5"

# Symbols whose Rust binding names an umbrella framework, with the framework
# that owns them (from the import tables of the native Xcode builds). Intel
# builds support macOS 10.12, where ColorSync is still inside the umbrella
# framework ApplicationServices, so they keep the binding's name.
MACOS_SYMBOL_OWNERS = {
    "x86_64-apple-darwin": (
        "UCKeyTranslate=CoreServices",
        "CFStringGetCStringPtr=CoreFoundation",
    ),
    "aarch64-apple-darwin": (
        "UCKeyTranslate=CoreServices",
        "CFStringGetCStringPtr=CoreFoundation",
        "CGDisplayCreateUUIDFromDisplayID=ColorSync",
        "CGDisplayGetDisplayIDFromUUID=ColorSync",
    ),
}

# Archive timestamps honour SOURCE_DATE_EPOCH (reproducible-builds.org):
# CI sets it from the commit time; unset, the ZIP epoch floor applies, so
# two builds of one source differ only by the executable bytes. Clamped
# to the ZIP range (1980..2107) and to ZIP's 2-second resolution.
_ZIP_EPOCH_FLOOR = 315532800  # 1980-01-01T00:00:00Z
SDE_MAX = 4354819198


def source_date_epoch(environment):
    raw = environment.get("SOURCE_DATE_EPOCH", "").strip()
    if not raw:
        return _ZIP_EPOCH_FLOOR
    try:
        value = int(raw)
    except ValueError:
        raise RuntimeError("SOURCE_DATE_EPOCH=" + repr(raw) + " is not an integer epoch") from None
    return min(max(value, _ZIP_EPOCH_FLOOR), SDE_MAX) // 2 * 2


def shipped_build_env(environment, root):
    env = dict(environment)
    env["SOURCE_DATE_EPOCH"] = str(source_date_epoch(env))
    env["LC_ALL"] = "C"
    env["TZ"] = "UTC"
    prior = env.get("BUILD_PATH_PREFIX_MAP", "")
    mapping = _prefix_map_encode(str(root)) + "=."
    env["BUILD_PATH_PREFIX_MAP"] = mapping + (":" + prior if prior else "")
    return env


def _prefix_map_encode(path):
    """BUILD_PATH_PREFIX_MAP escaping, so a Windows drive colon does not split the pair."""
    return path.replace("%", "%#").replace("=", "%+").replace(":", "%.")


def deterministic_member(name, size, mode, epoch):
    member = tarfile.TarInfo(name)
    member.size = size
    member.mode = mode
    member.mtime = epoch
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    return member


def shipped_toolchain(environment):
    """Pinned toolchain for a shipped build, refusing ambient drift."""
    requested = environment.get("PCX_RUST_TOOLCHAIN", "").strip()
    if requested and requested != SHIPPED_RUST_TOOLCHAIN:
        raise RuntimeError(
            f"PCX_RUST_TOOLCHAIN={requested}; shipped builds pin "
            f"{SHIPPED_RUST_TOOLCHAIN} (see Cargo.toml rust-version)"
        )
    return SHIPPED_RUST_TOOLCHAIN


def _target_cpu_flags(value):
    """Yield every -C target-cpu value named by a rustflags string/sequence."""
    if value is None:
        return
    if isinstance(value, (list, tuple)):
        items = [str(item) for item in value]
    else:
        items = str(value).split()
    items = [item for part in items for item in part.split("\x1f") if item]
    index = 0
    while index < len(items):
        item = items[index]
        if item in ("-C", "--codegen") and index + 1 < len(items):
            if items[index + 1].startswith("target-cpu="):
                yield items[index + 1].split("=", 1)[1]
            index += 2
            continue
        # rustc also accepts --codegen=<opt>=<value> (and -C<opt>=<value>).
        option = item
        if option.startswith("--codegen="):
            option = option[len("--codegen="):]
        elif option.startswith("-C") and option not in ("-C",):
            option = option[2:]
        if option.startswith("target-cpu="):
            yield option.split("=", 1)[1]
        index += 1


def _target_feature_enables(value):
    """Yield every `+feature` named by a -C target-feature=... flag."""
    if value is None:
        return
    if isinstance(value, (list, tuple)):
        items = [str(item) for item in value]
    else:
        items = str(value).split()
    items = [item for part in items for item in part.split("\x1f") if item]
    index = 0
    while index < len(items):
        item = items[index]
        features = None
        if item in ("-C", "--codegen") and index + 1 < len(items):
            if items[index + 1].startswith("target-feature="):
                features = items[index + 1].split("=", 1)[1]
            index += 2
        else:
            # rustc also accepts --codegen=<opt>=<value> (and -C<opt>=<value>).
            option = item
            if option.startswith("--codegen="):
                option = option[len("--codegen="):]
            elif option.startswith("-C") and option not in ("-C",):
                option = option[2:]
            if option.startswith("target-feature="):
                features = option.split("=", 1)[1]
            index += 1
        if features:
            for feature in features.split(","):
                if feature.startswith("+"):
                    yield feature[1:]


# Wasm features a generic wasm32 build must not gain from ambient flags:
# simd128/atomics would fault in browsers without those proposals, and a
# later -C target-cpu=generic pin shadows but does not refuse them.
SHIPPED_WASM_FORBIDDEN_FEATURES = ("simd128", "atomics")

# Features a generic build must not gain from ambient flags on any target.
# `-C target-feature=+avx2` (or +fma) survives the appended
# `-C target-cpu=generic` pin -- features compose, they do not shadow --
# so the pin alone raises the shipped level and widens auto-vectorized
# lanes (and turns on FMA contraction) on builds that claim to ship
# generic. Refuse every enable above the generic baseline; the pin
# stays the only statement of the shipped level.
SHIPPED_FORBIDDEN_FEATURES = SHIPPED_WASM_FORBIDDEN_FEATURES

# Features already enabled by `target-cpu=generic` on every shipped
# target family where the name parses. An ambient enable naming one
# cannot widen the shipped level; anything else (+avx2, +fma,
# +simd128, +neon, ...) can, so it is refused. When in doubt, refuse:
# a redundant enable rejected costs a rebuild flag, a widened level
# faults on older shipped CPUs.
_GENERIC_BASELINE = {
    "x86_64": frozenset({"fxsr", "sse", "sse2"}),
    "wasm32": frozenset({"bulk-memory", "multivalue", "mutable-globals", "sign-ext"}),
}
_WIDENING_FEATURES = frozenset({
    "aes", "atomics", "avx", "avx2", "avx512bw", "avx512f", "bmi", "bmi2",
    "crc", "fma", "fp", "lzcnt", "neon", "popcnt", "sha2", "simd128",
    "sse3", "sse4.1", "sse4.2", "ssse3",
})


def _is_generic_baseline_feature(feature):
    if feature in _WIDENING_FEATURES:
        return False
    return any(feature in feats for feats in _GENERIC_BASELINE.values())


def shipped_rustflags(environment, root=None):
    """Rustflags for a shipped build: -Dwarnings plus the pinned level.

    Any ambient target-cpu other than the shipped level (native, a named
    host CPU) would silently raise the shipped level, so refuse it
    instead of appending a second, shadowed flag. Ambient enables of
    shipped-forbidden features (`+simd128`, `+atomics`, and on native
    targets any `+feature` above the generic baseline such as `+avx2`
    or `+fma`) are refused the same way: appending the generic pin
    afterwards would leave the wider feature in force.
    """
    for source, value in (
        ("CARGO_ENCODED_RUSTFLAGS", environment.get("CARGO_ENCODED_RUSTFLAGS")),
        ("RUSTFLAGS", environment.get("RUSTFLAGS")),
    ):
        for cpu in _target_cpu_flags(value):
            if cpu != SHIPPED_TARGET_CPU:
                raise RuntimeError(
                    f"{source} sets -C target-cpu={cpu}; shipped builds pin "
                    f"target-cpu={SHIPPED_TARGET_CPU}"
                )
        for feature in _target_feature_enables(value):
            if feature in SHIPPED_FORBIDDEN_FEATURES or not _is_generic_baseline_feature(feature):
                raise RuntimeError(
                    f"{source} enables -C target-feature=+{feature}; shipped "
                    f"builds pin target-cpu={SHIPPED_TARGET_CPU} without it"
                )
    pin = f"-C target-cpu={SHIPPED_TARGET_CPU}"
    remap = f"--remap-path-prefix={root}=." if root is not None else None
    encoded = environment.get("CARGO_ENCODED_RUSTFLAGS")
    if encoded is not None:
        flags = encoded + "\x1f-Dwarnings\x1f" + pin
        return flags + ("\x1f" + remap if remap else "")
    flags = environment.get("RUSTFLAGS", "") + " -Dwarnings " + pin
    return flags + (" " + remap if remap else "")


def add_rustflags(environment, flags):
    """Append flags to whichever variable shipped_rustflags() filled."""
    if "CARGO_ENCODED_RUSTFLAGS" in environment:
        environment["CARGO_ENCODED_RUSTFLAGS"] += "".join("\x1f" + flag for flag in flags)
    else:
        environment["RUSTFLAGS"] += "".join(" " + flag for flag in flags)


def cross_environment(environment, target, tools, deployment_target):
    """Compiler, linker and library settings to build `target` on Linux."""
    env = dict(environment)
    name = target.replace("-", "_")
    env["PATH"] = str(tools / "bin") + os.pathsep + env.get("PATH", "")
    # The pinned Rust toolchain ships the linker, so its version is pinned too.
    env[f"CARGO_TARGET_{name.upper()}_LINKER"] = "rust-lld"
    if "windows" in target:
        arch = target.split("-")[0]
        crt, sdk = tools / "windows" / "crt", tools / "windows" / "sdk"
        env["LIB"] = ";".join(str(path) for path in (
            crt / "lib" / arch, sdk / "lib" / "um" / arch, sdk / "lib" / "ucrt" / arch))
        env["INCLUDE"] = ";".join(str(path) for path in (
            crt / "include", *(sdk / "include" / part for part in ("ucrt", "um", "shared"))))
        env[f"CC_{name}"], env[f"AR_{name}"] = "clang-cl", "llvm-lib"
        # Without /Brepro the header holds the link time, so no two builds match.
        # The PDB is not shipped, but its ID, which changes with every link, is
        # copied into the executable.
        add_rustflags(env, ["-Clink-arg=/Brepro", "-Clink-arg=/DEBUG:NONE"])
    else:
        env["SDKROOT"] = str(tools / "macos-stubs")
        env[f"CC_{name}"], env[f"AR_{name}"] = "clang", "llvm-ar"
        # rustc would record the oldest supported macOS as the SDK version.
        add_rustflags(env, ["-Clinker-flavor=ld64.lld"] + [
            "-Clink-arg=" + value for value in
            ("-platform_version", "macos", deployment_target, SHIPPED_MACOS_SDK)])
    return env


def verify_header(data, target):
    """Reject an executable for the wrong OS or CPU before naming its archive."""
    arm = target.startswith("aarch64")
    if "windows" in target:
        if data[:2] != b"MZ" or len(data) < 64:
            raise ValueError("expected a Windows PE executable")
        offset = struct.unpack_from("<I", data, 60)[0]
        if data[offset:offset + 4] != b"PE\0\0" or len(data) < offset + 26:
            raise ValueError("invalid PE header")
        machine = struct.unpack_from("<H", data, offset + 4)[0]
        expected = 0xAA64 if arm else 0x8664
        if machine != expected or struct.unpack_from("<H", data, offset + 24)[0] != 0x20B:
            raise ValueError("expected a 64-bit PE executable for " + target)
    else:
        if data[:4] != b"\xcf\xfa\xed\xfe" or len(data) < 32:
            raise ValueError("expected a 64-bit Mach-O executable")
        cpu, _, filetype = struct.unpack_from("<III", data, 4)
        if cpu != (0x0100000C if arm else 0x01000007) or filetype != 2:
            raise ValueError("expected a Mach-O executable for " + target)


def self_test():
    for target in TARGETS:
        arm = target.startswith("aarch64")
        if "windows" in target:
            data = bytearray(128)
            data[:2] = b"MZ"
            struct.pack_into("<I", data, 60, 64)
            data[64:68] = b"PE\0\0"
            struct.pack_into("<H", data, 68, 0xAA64 if arm else 0x8664)
            struct.pack_into("<H", data, 88, 0x20B)
        else:
            data = bytearray(32)
            data[:4] = b"\xcf\xfa\xed\xfe"
            struct.pack_into("<III", data, 4, 0x0100000C if arm else 0x01000007, 0, 2)
        verify_header(data, target)
        wrong_arch = target.replace("aarch64", "x86_64") if arm else target.replace("x86_64", "aarch64")
        for other in (wrong_arch, TARGETS[2] if "windows" in target else TARGETS[0]):
            try:
                verify_header(data, other)
            except ValueError:
                pass
            else:
                raise AssertionError("accepted an executable for " + other)
        for malformed in (b"", data[:10], b"\0" * 128):
            try:
                verify_header(malformed, target)
            except ValueError:
                pass
            else:
                raise AssertionError("accepted a malformed executable")
    # Pinned compiler: the environment may restate it, never drift it.
    assert shipped_toolchain({}) == SHIPPED_RUST_TOOLCHAIN
    assert shipped_toolchain({"PCX_RUST_TOOLCHAIN": SHIPPED_RUST_TOOLCHAIN}) == SHIPPED_RUST_TOOLCHAIN
    for hostile_toolchain in ({"PCX_RUST_TOOLCHAIN": "stable"}, {"PCX_RUST_TOOLCHAIN": "1.100.1"}):
        try:
            shipped_toolchain(hostile_toolchain)
        except RuntimeError:
            pass
        else:
            raise AssertionError("accepted a drifting toolchain: " + repr(hostile_toolchain))
    probe = shipped_rustflags({})
    assert "target-cpu=generic" in probe and "-Dwarnings" in probe, probe
    # Reproducibility: SDE clamped to the ZIP range, even seconds; locale,
    # timezone, path remap, and archive members carry no build-host state.
    assert source_date_epoch({}) == _ZIP_EPOCH_FLOOR
    assert source_date_epoch({"SOURCE_DATE_EPOCH": "1700000001"}) == 1700000000
    assert source_date_epoch({"SOURCE_DATE_EPOCH": "1"}) == _ZIP_EPOCH_FLOOR
    assert source_date_epoch({"SOURCE_DATE_EPOCH": "99999999999"}) == SDE_MAX
    for bad_sde in ("soon", "1.5", "2026-01-01"):
        try:
            source_date_epoch({"SOURCE_DATE_EPOCH": bad_sde})
        except RuntimeError:
            pass
        else:
            raise AssertionError("accepted non-integer SOURCE_DATE_EPOCH: " + bad_sde)
    # PurePosixPath keeps the probe root spelled the same on Windows runners.
    env_probe = shipped_build_env({"SOURCE_DATE_EPOCH": "1700000001"}, PurePosixPath("/some/checkout"))
    assert env_probe["SOURCE_DATE_EPOCH"] == "1700000000"
    assert env_probe["LC_ALL"] == "C" and env_probe["TZ"] == "UTC"
    assert "/some/checkout=." in env_probe["BUILD_PATH_PREFIX_MAP"]
    assert shipped_build_env({}, PurePosixPath("C:/a=b%c"))["BUILD_PATH_PREFIX_MAP"] == "C%./a%+b%#c=."
    assert "--remap-path-prefix=/some/checkout=." in shipped_rustflags({}, PurePosixPath("/some/checkout"))
    assert "--remap-path-prefix=/some/checkout=." in shipped_rustflags({"CARGO_ENCODED_RUSTFLAGS": "-C\x1ftarget-cpu=generic"}, PurePosixPath("/some/checkout"))
    # Cross builds: settings are per target, appended after the shipped pins.
    windows = cross_environment(
        {"RUSTFLAGS": "-Dwarnings", "PATH": "/bin"}, TARGETS[1], PurePosixPath("/t"), None)
    assert windows["RUSTFLAGS"] == "-Dwarnings -Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE"
    assert windows["CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_LINKER"] == "rust-lld"
    assert windows["LIB"].split(";")[0] == "/t/windows/crt/lib/aarch64"
    assert windows["PATH"].startswith("/t/bin")
    mac = cross_environment({"CARGO_ENCODED_RUSTFLAGS": "-Dwarnings"}, TARGETS[2], PurePosixPath("/t"), "10.12")
    assert mac["SDKROOT"] == "/t/macos-stubs" and mac["CC_x86_64_apple_darwin"] == "clang"
    assert mac["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")[-2:] == [
        "-Clink-arg=10.12", "-Clink-arg=" + SHIPPED_MACOS_SDK]
    member = deterministic_member("x", 3, 0o755, _ZIP_EPOCH_FLOOR)
    assert (member.mtime, member.uid, member.gid, member.uname, member.gname) == (_ZIP_EPOCH_FLOOR, 0, 0, "", "")
    # Baseline enables cannot widen the level and stay accepted.
    assert "+sse2" in shipped_rustflags({"RUSTFLAGS": "-C target-feature=+sse2"})
    assert shipped_rustflags({"RUSTFLAGS": "-C target-cpu=generic"}).count(
        "target-cpu=generic") == 2
    for hostile in (
        {"RUSTFLAGS": "-C target-cpu=native"},
        {"RUSTFLAGS": "-Ctarget-cpu=x86-64-v3 -Dwarnings"},
        {"CARGO_ENCODED_RUSTFLAGS": "-C\x1ftarget-cpu=native"},
        {"CARGO_ENCODED_RUSTFLAGS": "--codegen\x1ftarget-cpu=haswell", "RUSTFLAGS": "-C target-cpu=generic"},
        {"RUSTFLAGS": "-C target-feature=+simd128"},
        {"RUSTFLAGS": "-Ctarget-feature=+atomics"},
        {"CARGO_ENCODED_RUSTFLAGS": "-C\x1ftarget-feature=+simd128"},
        {"RUSTFLAGS": "-C target-feature=+bulk-memory,+simd128"},
        {"RUSTFLAGS": "--codegen=target-cpu=native"},
        {"CARGO_ENCODED_RUSTFLAGS": "--codegen\x1ftarget-cpu=native"},
        {"RUSTFLAGS": "--codegen=target-feature=+simd128"},
        {"RUSTFLAGS": "--codegen target-feature=+atomics"},
        # Compose-around-the-pin bypass: features survive a later generic
        # pin, so +avx2/+fma would raise the shipped level despite it.
        {"RUSTFLAGS": "-C target-feature=+avx2"},
        {"RUSTFLAGS": "-C target-feature=+fma"},
        {"RUSTFLAGS": "-C target-feature=+avx2,+fma"},
        {"CARGO_ENCODED_RUSTFLAGS": "-C\x1ftarget-feature=+avx512f"},
        {"RUSTFLAGS": "--codegen=target-feature=+sse4.2"},
    ):
        try:
            shipped_rustflags(hostile)
        except RuntimeError:
            pass
        else:
            raise AssertionError("accepted a non-generic shipped target-cpu: " + repr(hostile))
    # Shipped sidecars: version/licence derived from the workspace manifest,
    # licence texts copied verbatim from their in-tree sources.
    root = Path(__file__).resolve().parent.parent
    version, license_expr = workspace_metadata(root)
    assert version and license_expr == "MIT OR Apache-2.0", (version, license_expr)
    sidecars = license_files(root)
    assert [name for name, _ in sidecars] == [
        "LICENSE-MIT.txt", "LICENSE-APACHE.txt", "FONT-LICENSE.txt",
        "LICENSE-MPL-2.0.txt"]
    assert all(data for _, data in sidecars)
    assert b"MIT License" in sidecars[0][1]
    assert b"Apache License" in sidecars[1][1]
    assert b"Mozilla Public License Version 2.0" in sidecars[3][1]
    # Toolchain triple-pin (rust-toolchain.toml channel, workflow
    # PCX_RUST_TOOLCHAIN, SHIPPED_RUST_TOOLCHAIN) must agree; a drifted
    # pin ships binaries built by a different compiler than CI/local
    # builds use, and the self-test gates every shipped build.
    toolchain_text = (root / "rust-toolchain.toml").read_text(encoding="utf-8")
    channel_match = re.search(r'^\s*channel\s*=\s*"([^"]+)"', toolchain_text, re.M)
    assert channel_match and channel_match.group(1) == SHIPPED_RUST_TOOLCHAIN, (
        channel_match.group(1) if channel_match else None, SHIPPED_RUST_TOOLCHAIN)
    workflow_text = (root / ".github" / "workflows" / "desktop-builds.yml").read_text(encoding="utf-8")
    assert f"PCX_RUST_TOOLCHAIN: '{SHIPPED_RUST_TOOLCHAIN}'" in workflow_text, (
        "workflow PCX_RUST_TOOLCHAIN drifted from SHIPPED_RUST_TOOLCHAIN")
    readme = archive_readme(version, license_expr, TARGETS[0]).decode("utf-8")
    assert readme.startswith(f"PeaceCraft III {version} ({TARGETS[0]})")
    assert "PEACECRAFT3_INSTALL" in readme and "ffmpeg" in readme
    assert "innoextract" in readme
    assert "sbom.cyclonedx.json" in readme
    # SBOM: synthetic lock entries cover registry/local/git origins,
    # duplicate versions stay distinct, order is deterministic, and
    # malformed entries are refused instead of silently dropped.
    fixture = [
        {"name": "zeta", "version": "1.0.0", "source": "registry+https://github.com/rust-lang/crates.io-index",
         "checksum": "a" * 64},
        {"name": "alpha", "version": "2.0.0"},
        {"name": "zeta", "version": "1.1.0", "source": "registry+https://github.com/rust-lang/crates.io-index",
         "checksum": "b" * 64},
        {"name": "gitty", "version": "0.1.0", "source": "git+https://example.invalid/repo?rev=abc#abc"},
    ]
    doc = sbom_document(fixture, version, license_expr)
    assert doc["bomFormat"] == "CycloneDX" and doc["specVersion"] == "1.5"
    assert [c["name"] for c in doc["components"]] == ["gitty", "alpha", "zeta", "zeta"]
    assert doc["components"][1]["purl"] == "pkg:cargo/alpha@2.0.0"
    assert "hashes" not in doc["components"][1]
    assert doc["components"][3]["hashes"] == [{"alg": "SHA-256", "content": "b" * 64}]
    assert doc["components"][0]["externalReferences"][0]["type"] == "vcs"
    assert sbom_document(list(reversed(fixture)), version, license_expr) == doc
    for bad in (
        [{"version": "1.0.0"}],
        [{"name": "x", "version": "1.0.0", "checksum": "short"}],
        [{"name": "x", "version": "1.0.0"}, {"name": "x", "version": "1.0.0"}],
        ["not-a-table"],
    ):
        try:
            sbom_document(bad, version, license_expr)
        except RuntimeError:
            pass
        else:
            raise AssertionError("accepted a malformed SBOM entry: " + repr(bad))
    sbom_name, sbom_bytes = sbom_file(root)
    assert sbom_name == "sbom.cyclonedx.json" and sbom_bytes.endswith(b"\n")
    real = json.loads(sbom_bytes)
    lock_packages = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    assert len(real["components"]) == len(lock_packages)
    assert real["serialNumber"].startswith("urn:uuid:")
    assert sbom_file(root)[1] == sbom_bytes
    by_purl = {c.get("purl"): c for c in real["components"]}
    assert by_purl["pkg:cargo/symphonia@0.6.1"]["properties"][0]["value"] == "registry"
    registry = [c for c in real["components"]
                if c["properties"][0]["value"] == "registry"]
    assert registry and all("hashes" in c for c in registry)
    # Checksum publish: staged rename leaves a complete pair, overwrites a
    # stale pair atomically, and never truncates the target in place.
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        archive = Path(tmp) / "peacecraft3-fixture.zip"
        archive.write_bytes(b"synthetic archive")
        target = write_checksum(archive)
        digest = hashlib.sha256(b"synthetic archive").hexdigest()
        assert target.read_text() == f"{digest}  {archive.name}\n", target.read_text()
        assert not list(Path(tmp).glob(".*.staging-*"))
        archive.write_bytes(b"synthetic archive v2")
        write_checksum(archive)
        digest2 = hashlib.sha256(b"synthetic archive v2").hexdigest()
        assert target.read_text() == f"{digest2}  {archive.name}\n"
    print("All four executable formats checked; wrong architecture and truncated inputs rejected.")


def workspace_metadata(root):
    """(version, licence) from the workspace Cargo.toml `[workspace.package]`."""
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    section = re.search(r"\[workspace\.package\](.*?)(?:\n\[|\Z)", text, re.S)
    if section is None:
        raise RuntimeError("Cargo.toml has no [workspace.package] section")
    values = {}
    for key in ("version", "license"):
        match = re.search(rf'^{key}\s*=\s*"([^"]+)"', section.group(1), re.M)
        if match is None:
            raise RuntimeError(f"[workspace.package] sets no {key}")
        values[key] = match.group(1)
    return values["version"], values["license"]


def license_files(root):
    """Licence texts shipped beside the executable, as (arcname, bytes).

    The project licences are the canonical MIT / Apache-2.0 texts in
    `vendor/bevy_render/` (identical files ride with every vendored Bevy
    crate); the font text is copied verbatim from the embedded font's own
    licence file, and the MPL-2.0 text verbatim from the vendored Symphonia
    MP3 decoder, so no licence wording is authored here.
    """
    vendor = root / "vendor" / "bevy_render"
    font_license = root / "crates" / "peacecraft3" / "art" / "FONT-LICENSE.txt"
    mpl_license = root / "vendor" / "symphonia-bundle-mp3" / "LICENSE"
    return (
        ("LICENSE-MIT.txt", (vendor / "LICENSE-MIT").read_bytes()),
        ("LICENSE-APACHE.txt", (vendor / "LICENSE-APACHE").read_bytes()),
        ("FONT-LICENSE.txt", font_license.read_bytes()),
        ("LICENSE-MPL-2.0.txt", mpl_license.read_bytes()),
    )


def sbom_document(packages, version, license_expr):
    """CycloneDX 1.5 inventory derived only from `Cargo.lock` entries.

    The lockfile carries name/version/source/checksum but no licence
    fields, so components carry no invented licence data: the licence
    texts shipped beside this SBOM cover the project's own terms and
    the MPL-2.0 decoder, and scanners match components by purl and
    SHA-256 (present for every registry entry). Local/vendored patch
    entries have no lock checksum and say so in their source property.
    Output is sorted and timestamp-free so archives stay reproducible.
    """
    components = []
    seen = set()
    for package in packages:
        if not isinstance(package, dict):
            raise RuntimeError("Cargo.lock package entry is not a table")
        name, pkg_version = package.get("name"), package.get("version")
        if not isinstance(name, str) or not name or not isinstance(pkg_version, str) or not pkg_version:
            raise RuntimeError("Cargo.lock package entry lacks name/version")
        source = package.get("source", "")
        checksum = package.get("checksum", "")
        if not isinstance(source, str) or not isinstance(checksum, str):
            raise RuntimeError(f"Cargo.lock entry for {name} has a non-string source/checksum")
        if checksum and re.fullmatch(r"[0-9a-f]{64}", checksum) is None:
            raise RuntimeError(f"Cargo.lock checksum for {name} {pkg_version} is not SHA-256 hex")
        if source.startswith("registry+"):
            origin, purl = "registry", f"pkg:cargo/{name}@{pkg_version}"
        elif source.startswith("git+"):
            origin, purl = "git", None
        elif source:
            origin, purl = "other", None
        else:
            origin, purl = "local", f"pkg:cargo/{name}@{pkg_version}"
        bom_ref = purl or f"{name}@{pkg_version}#{origin}"
        if bom_ref in seen:
            raise RuntimeError(f"Duplicate Cargo.lock component: {bom_ref}")
        seen.add(bom_ref)
        component = {"type": "library", "bom-ref": bom_ref, "name": name, "version": pkg_version}
        if purl:
            component["purl"] = purl
        if checksum:
            component["hashes"] = [{"alg": "SHA-256", "content": checksum}]
        properties = [{"name": "peacecraft3:source", "value": origin}]
        if source.startswith("git+"):
            component["externalReferences"] = [{"type": "vcs", "url": source}]
        elif source and origin != "registry":
            properties.append({"name": "peacecraft3:source-detail", "value": source})
        component["properties"] = properties
        components.append(component)
    components.sort(key=lambda item: item["bom-ref"])
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": "urn:uuid:00000000-0000-5000-8000-000000000000",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "bom-ref": "peacecraft3@workspace",
                "name": "peacecraft3",
                "version": version,
                "licenses": [{"expression": license_expr}],
            },
            "lifecycles": [{"phase": "build"}],
        },
        "components": components,
    }


def sbom_file(root):
    """(`sbom.cyclonedx.json`, bytes) generated from the committed lockfile."""
    version, license_expr = workspace_metadata(root)
    lock_bytes = (root / "Cargo.lock").read_bytes()
    try:
        lock = tomllib.loads(lock_bytes.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise RuntimeError(f"Cargo.lock is not valid TOML: {error}") from error
    if not isinstance(lock.get("package"), list) or not lock["package"]:
        raise RuntimeError("Cargo.lock has no package entries")
    document = sbom_document(lock["package"], version, license_expr)
    # Deterministic serial derived from the inventory itself, not the clock.
    digest = hashlib.sha256(
        json.dumps(document["components"], sort_keys=True, separators=(",", ":")).encode()
    ).digest()
    serial = bytearray(digest[:16])
    serial[6] = (serial[6] & 0x0F) | 0x50
    serial[8] = (serial[8] & 0x3F) | 0x80
    hexed = serial.hex()
    document["serialNumber"] = (
        f"urn:uuid:{hexed[:8]}-{hexed[8:12]}-{hexed[12:16]}-{hexed[16:20]}-{hexed[20:]}"
    )
    return (
        "sbom.cyclonedx.json",
        (json.dumps(document, indent=2, sort_keys=True) + "\n").encode("utf-8"),
    )


def archive_readme(version, license_expr, target):
    return (
        f"PeaceCraft III {version} ({target})\n"
        f"{license_expr}\n"
        "\n"
        "Run the executable with PEACECRAFT3_INSTALL pointing at a directory\n"
        "containing your own Warcraft III MPQ archives (no game assets are\n"
        "included in this archive):\n"
        "\n"
        "  PEACECRAFT3_INSTALL='/path/to/Warcraft III' ./peacecraft3\n"
        "\n"
        "The startup cinematic uses ffmpeg on PATH when available; the game\n"
        "menu opens without it. Staging a retail installer image (ISO/exe/\n"
        "cab/bin/7z/zip source) additionally needs innoextract on PATH;\n"
        "extracted directories and Battle.net folders do not. See\n"
        "LICENSE-MIT.txt, LICENSE-APACHE.txt, FONT-LICENSE.txt and\n"
        "LICENSE-MPL-2.0.txt for the licences covering this build.\n"
        "sbom.cyclonedx.json lists every Cargo.lock component in this\n"
        "build for vulnerability scanning.\n"
    ).encode("utf-8")


def write_checksum(archive):
    """Publish ``<archive>.sha256`` by staging + rename, like the archive.

    A crash after the archive is renamed but during an in-place checksum
    write left a new archive paired with a truncated or stale ``.sha256``,
    which CI then uploaded as a verified pair. The verify step in the
    workflow (and any consumer) must fail on a split pair, not pass on a
    half-written one, so the checksum itself is staged beside its target
    and renamed over it atomically.
    """
    checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
    checksum_target = archive.with_name(archive.name + ".sha256")
    checksum_staging = archive.parent / f".{checksum_target.name}.staging-{os.getpid()}"
    try:
        checksum_staging.write_text(checksum + "  " + archive.name + "\n")
        os.replace(checksum_staging, checksum_target)
    except BaseException:
        checksum_staging.unlink(missing_ok=True)
        raise
    return checksum_target


def build(target, cross=None, test_only=False):
    root = Path(__file__).resolve().parent.parent
    os.chdir(root)
    toolchain = shipped_toolchain(os.environ) + ("" if cross else "-" + target)
    version = subprocess.check_output(["rustup", "run", toolchain, "rustc", "-Vv"], text=True)
    if cross:
        cross = Path(cross).resolve()
        if "host: x86_64-unknown-linux-gnu" not in version.splitlines():
            raise RuntimeError("--cross needs an x86_64 Linux host")
        if not (cross / "bin").is_dir():
            raise RuntimeError(f"{cross} has no cross tools; run tools/setup-desktop-cross.sh {target} {cross}")
    elif "host: " + target not in version.splitlines():
        raise RuntimeError("build on the target OS with its native Rust toolchain")
    print(version, flush=True)
    cargo = ["rustup", "run", toolchain, "cargo"]
    # --offline: a shipped build must honor the committed lockfile +
    # vendored patches exactly, never fetch whatever the registry
    # serves that day. CI restores the registry cache and runs `cargo fetch
    # --locked` before this; a cache miss fails loudly instead of drifting.
    args = ["--locked", "--offline", "-p", "peacecraft3", "--bin", "peacecraft3", "--target", target]
    environment = shipped_build_env(os.environ, root)
    encoded = environment.get("CARGO_ENCODED_RUSTFLAGS")
    if encoded is not None:
        environment["CARGO_ENCODED_RUSTFLAGS"] = shipped_rustflags(environment, root)
    else:
        environment["RUSTFLAGS"] = shipped_rustflags(environment, root)
    environment["RUSTDOCFLAGS"] = environment.get("RUSTDOCFLAGS", "") + " -Dwarnings"
    # Step timings go to stderr so a reader can tell build from test from
    # package on the chain that ends last; stdout stays the build's own.
    def timed(label, fn):
        started = time.monotonic()
        result = fn()
        print(f"build-desktop: {label} {time.monotonic() - started:.1f}s", file=sys.stderr, flush=True)
        return result

    stubs_tool = [sys.executable, str(root / "tools" / "apple-stubs" / "apple_stubs.py")]
    if cross:
        deployment_target = None
        if "apple" in target:
            deployment_target = subprocess.check_output(
                ["rustup", "run", toolchain, "rustc", "--print", "deployment-target", "--target", target],
                text=True).strip().partition("=")[2]
            generate = [*stubs_tool, "generate", "--arch", "arm64" if target.startswith("aarch64") else "x86_64",
                        "--out", str(cross / "macos-stubs"), "--libsystem", str(cross / "libSystem.tbd"),
                        "--cargo-manifest", str(root / "Cargo.toml")]
            for owner in MACOS_SYMBOL_OWNERS[target]:
                generate += ["--owner", owner]
            timed("macOS stubs", lambda: subprocess.run(generate, check=True))
        environment = cross_environment(environment, target, cross, deployment_target)
        for tool in ("clang", "clang-cl", "llvm-ar", "llvm-lib"):
            if shutil.which(tool, path=environment["PATH"]) is None:
                raise RuntimeError(f"{tool} not found; run tools/setup-desktop-cross.sh")
    if not test_only:
        timed("build --release", lambda: subprocess.run(cargo + ["build", "--release"] + args, check=True, env=environment))
    if not cross:
        timed("test --release", lambda: subprocess.run(cargo + ["test", "--release"] + args, check=True, env=environment))
    if test_only:
        print("Tested " + target + "; nothing packaged", flush=True)
        return
    binary_name = "peacecraft3.exe" if "windows" in target else "peacecraft3"
    binary = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / target / "release" / binary_name
    verify_header(binary.read_bytes(), target)
    if cross and "apple" in target:
        subprocess.run([*stubs_tool, "check", str(binary), "--stubs", str(cross / "macos-stubs")], check=True)
    dist = root / "dist"
    dist.mkdir(exist_ok=True)
    version, license_expr = workspace_metadata(root)
    basename = f"peacecraft3-{version}-" + target
    suffix = ".zip" if "windows" in target else ".tar.gz"
    sidecars = license_files(root) + (
        ("README.txt", archive_readme(version, license_expr, target)),
        sbom_file(root),
    )
    # Stage next to the destination and rename over it: writing the archive
    # in place truncates the previous good archive, so a crash mid-packaging
    # (or a rerun killed there) destroys it and its checksum pair diverges.
    staging = dist / f".{basename}.staging-{os.getpid()}{suffix}"
    epoch = source_date_epoch(environment)
    zip_time = datetime.datetime.fromtimestamp(
        epoch, datetime.timezone.utc).timetuple()[:6]
    try:
        if "windows" in target:
            with zipfile.ZipFile(staging, "w", zipfile.ZIP_DEFLATED) as bundle:
                binary_info = zipfile.ZipInfo(binary_name, zip_time)
                binary_info.create_system = 0
                binary_info.compress_type = zipfile.ZIP_DEFLATED
                binary_info.external_attr = 0o755 << 16
                bundle.writestr(binary_info, binary.read_bytes())
                for arcname, data in sidecars:
                    info = zipfile.ZipInfo(arcname, zip_time)
                    info.create_system = 0
                    info.compress_type = zipfile.ZIP_DEFLATED
                    info.external_attr = 0o644 << 16
                    bundle.writestr(info, data)
        else:
            binary_mode = 0o755 if os.name != "nt" else 0o644
            with open(staging, "wb") as raw:
                with gzip.GzipFile(filename="", mode="wb",
                                     fileobj=raw, mtime=epoch) as gz:
                    # Pin USTAR: tarfile's default (PAX) changed across
                    # Python versions (3.8/gnu -> 3.10/pax), so an unpinned
                    # format makes the same source archive differently
                    # under a newer interpreter.
                    with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as bundle:
                        binary_info = deterministic_member(
                            binary_name, binary.stat().st_size, binary_mode, epoch)
                        with open(binary, "rb") as stream:
                            bundle.addfile(binary_info, stream)
                        for arcname, data in sidecars:
                            bundle.addfile(
                                deterministic_member(arcname, len(data), 0o644, epoch),
                                io.BytesIO(data))
        archive = dist / (basename + suffix)
        os.replace(staging, archive)
    except BaseException:
        staging.unlink(missing_ok=True)
        raise
    write_checksum(archive)
    outcome = "Built on Linux, NOT tested, and packaged " if cross else "Built, tested, and verified "
    print(outcome + str(archive), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TARGETS, nargs="?")
    parser.add_argument("--self-test", action="store_true")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--cross", metavar="DIR", help="build on Linux with the tools in DIR; tests do not run")
    mode.add_argument("--test-only", action="store_true", help="run the tests on the target OS; package nothing")
    options = parser.parse_args()
    if options.self_test:
        self_test()
    elif options.target:
        build(options.target, options.cross, options.test_only)
    else:
        parser.error("supply a target or --self-test")
