#!/usr/bin/env python3
"""Compile and test on the target OS, then package only the game executable."""

import argparse
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tarfile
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


def shipped_rustflags(environment):
    """Rustflags for a shipped build: -Dwarnings plus the pinned level.

    Any ambient target-cpu other than the shipped level (native, a named
    host CPU) would silently raise the shipped level, so refuse it
    instead of appending a second, shadowed flag. Ambient enables of
    shipped-forbidden wasm features (`+simd128`, `+atomics`) are refused
    the same way: appending the generic pin afterwards would leave the
    wider feature in force.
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
            if feature in SHIPPED_WASM_FORBIDDEN_FEATURES:
                raise RuntimeError(
                    f"{source} enables -C target-feature=+{feature}; shipped "
                    f"builds pin target-cpu={SHIPPED_TARGET_CPU} without it"
                )
    pin = f"-C target-cpu={SHIPPED_TARGET_CPU}"
    encoded = environment.get("CARGO_ENCODED_RUSTFLAGS")
    if encoded is not None:
        return encoded + "\x1f-Dwarnings\x1f" + pin
    return environment.get("RUSTFLAGS", "") + " -Dwarnings " + pin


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
    # Shipped level: pinned generic, ambient native/host CPUs refused.
    probe = shipped_rustflags({})
    assert "target-cpu=generic" in probe and "-Dwarnings" in probe, probe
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
    ):
        try:
            shipped_rustflags(hostile)
        except RuntimeError:
            pass
        else:
            raise AssertionError("accepted a non-generic shipped target-cpu: " + repr(hostile))
    print("All four executable formats checked; wrong architecture and truncated inputs rejected.")


def build(target):
    root = Path(__file__).resolve().parent.parent
    os.chdir(root)
    toolchain = "stable-" + target
    version = subprocess.check_output(["rustup", "run", toolchain, "rustc", "-Vv"], text=True)
    if "host: " + target not in version.splitlines():
        raise RuntimeError("build on the target OS with its native Rust toolchain")
    print(version, flush=True)
    cargo = ["rustup", "run", toolchain, "cargo"]
    args = ["--locked", "-p", "peacecraft3", "--bin", "peacecraft3", "--target", target]
    environment = os.environ.copy()
    encoded = environment.get("CARGO_ENCODED_RUSTFLAGS")
    if encoded is not None:
        environment["CARGO_ENCODED_RUSTFLAGS"] = shipped_rustflags(environment)
    else:
        environment["RUSTFLAGS"] = shipped_rustflags(environment)
    environment["RUSTDOCFLAGS"] = environment.get("RUSTDOCFLAGS", "") + " -Dwarnings"
    subprocess.run(cargo + ["build", "--release"] + args, check=True, env=environment)
    subprocess.run(cargo + ["test", "--release"] + args, check=True, env=environment)
    binary_name = "peacecraft3.exe" if "windows" in target else "peacecraft3"
    binary = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / target / "release" / binary_name
    verify_header(binary.read_bytes(), target)
    dist = root / "dist"
    dist.mkdir(exist_ok=True)
    basename = "peacecraft3-" + target
    if "windows" in target:
        archive = dist / (basename + ".zip")
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
            bundle.write(binary, binary_name)
    else:
        archive = dist / (basename + ".tar.gz")
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.add(binary, arcname=binary_name)
    checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_name(archive.name + ".sha256").write_text(checksum + "  " + archive.name + "\n")
    print("Built, tested, and verified " + str(archive), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TARGETS, nargs="?")
    parser.add_argument("--self-test", action="store_true")
    options = parser.parse_args()
    if options.self_test:
        self_test()
    elif options.target:
        build(options.target)
    else:
        parser.error("supply a target or --self-test")
