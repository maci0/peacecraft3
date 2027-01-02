#!/usr/bin/env python3
"""Tests for apple_stubs.py, on synthetic sources, stubs and programs."""

import contextlib
import hashlib
import io
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import apple_stubs as stubs

LIBSYSTEM = """--- !tapi-tbd
tbd-version:     4
targets:         [ x86_64-macos, arm64e-macos ]
install-name:    '/usr/lib/libSystem.B.dylib'
--- !tapi-tbd
targets:         [ x86_64-macos, arm64e-macos ]
install-name:    '/usr/lib/system/libone.dylib'
exports:
  - targets:         [ x86_64-macos ]
    symbols:         [ _intel_only, '_open$INODE64' ]
  - targets:         [ arm64e-macos, arm64e.x1-macos ]
    symbols:         [ _arm_only ]
  - targets:         [ x86_64-maccatalyst ]
    symbols:         [ _catalyst_only ]
  - targets:         [ x86_64-macos, arm64e-macos ]
    symbols:         [ _malloc, '$ld$hide$_x',
                       dyld_stub_binder ]
...
"""


# One code directory (40-byte header, 4 bytes of padding, one hash) in a superblob.
SIGNATURE_SIZE = 20 + 44 + 32


def run(*arguments):
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = stubs.main([str(argument) for argument in arguments])
    return code, out.getvalue(), err.getvalue()


def program(imports, libraries, signed=True, arch="arm64"):
    """A Mach-O with only the load commands and symbol table that `check` reads."""
    commands = b""
    for library in libraries:
        name = library.encode() + b"\0"
        name += b"\0" * (-len(name) % 8)
        commands += struct.pack("<6I", 0x0C, 24 + len(name), 24, 0, 0, 0) + name
    commands += struct.pack("<6I", 0x32, 24, 1, 11 << 16, 15 << 16 | 5 << 8, 0)
    names, entries = b"\0", b""
    for symbol, ordinal in imports:
        entries += struct.pack("<IBBHQ", len(names), 1, 0, ordinal << 8, 0)
        names += symbol.encode() + b"\0"
    table = 32 + len(commands) + 24 + (16 if signed else 0)
    end = table + len(entries) + len(names)
    commands += struct.pack("<6I", 0x02, 24, table, len(imports), table + len(entries), len(names))
    if signed:
        commands += struct.pack("<4I", 0x1D, 16, end, SIGNATURE_SIZE)
    header = struct.pack("<8I", 0xFEEDFACF, stubs.ARCHES[arch], 0, 2,
                         len(libraries) + 2 + signed, len(commands), 0, 0)
    data = header + commands + entries + names
    if signed:
        digest = hashlib.sha256(data).digest()
        directory = struct.pack(">9I4B", 0xFADE0C02, 76, 0, 2, 44, 0, 0, 1, len(data), 32, 2, 0, 12)
        directory += b"\0" * 4 + digest
        data += struct.pack(">5I", 0xFADE0CC0, 20 + len(directory), 1, 0, 20) + directory
    return data


class Generate(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.system = self.root / "libSystem.tbd"
        self.system.write_text(LIBSYSTEM)
        self.source = self.root / "source"
        self.source.mkdir()
        self.out = self.root / "sdk"

    def generate(self, *extra, arch="arm64"):
        code, _, err = run("generate", "--arch", arch, "--out", self.out,
                           "--libsystem", self.system, "--source", self.source, *extra)
        self.assertEqual(code, 0, err)
        return json.loads((self.out / "apple-stubs.json").read_text())

    def framework(self, name):
        return (self.out / f"System/Library/Frameworks/{name}.framework/{name}.tbd").read_text()

    def test_libsystem_keeps_only_this_cpu_and_macos(self):
        self.generate()
        arm = (self.out / "usr/lib/libSystem.tbd").read_text()
        self.assertIn("'_arm_only'", arm)
        self.assertIn("targets: [ arm64-macos ]", arm)
        for absent in ("_intel_only", "_catalyst_only", "$ld$"):
            self.assertNotIn(absent, arm)
        self.assertEqual((self.out / "usr/lib/libc.tbd").read_text(), arm)
        self.generate(arch="x86_64")
        intel = (self.out / "usr/lib/libSystem.tbd").read_text()
        self.assertIn("'_open$INODE64'", intel)
        self.assertNotIn("_arm_only", intel)

    def test_rust_symbols_go_to_the_library_their_block_names(self):
        (self.source / "a.rs").write_text('''
            // #[link(name = "Commented", kind = "framework")]
            const URL: &str = "https://example.invalid";
            #[cfg_attr(all(target_vendor = "apple", not(target_os = "ios")),
                       link(name = "Metal", kind = "framework"))]
            unsafe extern "C" {
                pub fn MTLCopyAllDevices(callback: extern "C" fn(i32)) -> *mut u8;
                #[link_name = "\\x01_renamed"] fn local();
            }
            #[link(name = "AppKit", kind = "framework")]
            extern "C" { static NSAppKitVersionNumber: f64; fn malloc(); }
            #[cfg(target_os = "linux")]
            #[link(name = "asound")]
            extern "C" { fn snd_open(); }
            extern "C" { fn nobody_names_me(); fn objc_msgSend(); }
        ''')
        manifest = self.generate()
        metal, appkit = self.framework("Metal"), self.framework("AppKit")
        self.assertIn("Metal.framework/Versions/A/Metal'", metal)
        self.assertIn("'_MTLCopyAllDevices'", metal)
        self.assertIn("AppKit.framework/Versions/C/AppKit'", appkit)
        self.assertIn("'_NSAppKitVersionNumber'", appkit)
        self.assertNotIn("malloc", appkit)
        self.assertIn("'_objc_msgSend'", (self.out / "usr/lib/libobjc.tbd").read_text())
        self.assertEqual(list(manifest["unassigned"]), ["nobody_names_me"])
        self.assertFalse(list(self.out.rglob("*Commented*")))
        self.assertFalse((self.out / "usr/lib/libasound.tbd").exists())

    def test_binding_crate_names_its_framework_once(self):
        (self.source / "lib.rs").write_text(
            '#[link(name = "CoreAudio", kind = "framework")]\nextern "C" {}\n')
        (self.source / "device.rs").write_text(
            'extern "C-unwind" { fn AudioObjectGetPropertyData(); }\n')
        self.generate()
        self.assertIn("'_AudioObjectGetPropertyData'", self.framework("CoreAudio"))
        (self.source / "more.rs").write_text(
            '#[link(name = "CoreMIDI", kind = "framework")]\nextern "C" {}\n')
        self.assertIn("AudioObjectGetPropertyData", self.generate()["unassigned"])

    def test_empty_link_block_speaks_for_its_file_not_a_crate_with_several(self):
        (self.source / "ffi.rs").write_text(
            '#[link(name = "CoreVideo", kind = "framework")]\nextern "C" {}\n'
            '#[link(name = "Carbon", kind = "framework")]\nextern "C" { fn LMGetKbdType(); }\n'
            'extern "C" { fn CVDisplayLinkRelease(); }\n')
        (self.source / "loop.rs").write_text('extern "C" { fn CFRunLoopPerformBlock(); }\n')
        manifest = self.generate()
        self.assertIn("CFRunLoopPerformBlock", manifest["unassigned"])
        self.assertNotIn("CFRunLoopPerformBlock", self.framework("CoreVideo"))
        self.assertIn("'_CVDisplayLinkRelease'", self.framework("CoreVideo"))

    def test_two_named_libraries_conflict_until_an_owner_is_given(self):
        for name in ("One", "Two"):
            (self.source / f"{name}.rs").write_text(
                f'#[link(name = "{name}", kind = "framework")]\nextern "C" {{ fn shared(); }}\n')
        self.assertEqual(list(self.generate()["conflicts"]), ["_shared"])
        manifest = self.generate("--owner", "shared=Two")
        self.assertEqual(manifest["conflicts"], {})
        self.assertNotIn("_shared", self.framework("One"))

    def test_runtime_functions_belong_to_libobjc_not_the_crates_framework(self):
        (self.source / "lib.rs").write_text(
            '#[link(name = "objc")]\nextern "C" {}\n'
            '#[link(name = "Foundation", kind = "framework")]\nextern "C" {}\n'
            'extern_c! { pub fn class_addIvar(); pub fn sel_getName(); }\n'
            'extern "C" { fn NSLog(); }\n'
            '#[link(name = "Named", kind = "framework")]\nextern "C" { fn object_create(); }\n')
        self.generate()
        runtime, foundation = (self.out / "usr/lib/libobjc.tbd").read_text(), self.framework("Foundation")
        for symbol in ("'_class_addIvar'", "'_sel_getName'"):
            self.assertIn(symbol, runtime)
            self.assertNotIn(symbol, foundation)
        self.assertIn("'_NSLog'", foundation)
        self.assertIn("'_object_create'", self.framework("Named"))

    def test_zig_sources_and_named_owners(self):
        (self.source / "a.zig").write_text(
            'extern "c" fn objc_getClass(name: [*:0]const u8) ?*anyopaque;\n'
            'pub extern "c" fn MTLCreateSystemDefaultDevice() ?*anyopaque;\n'
            'extern "Accelerate" fn cblas_sgemm() void;\n')
        self.assertIn("MTLCreateSystemDefaultDevice", self.generate()["unassigned"])
        self.generate("--owner", "MTLCreateSystemDefaultDevice=Metal", "--framework", "Foundation")
        self.assertIn("'_MTLCreateSystemDefaultDevice'", self.framework("Metal"))
        self.assertIn("'_cblas_sgemm'", self.framework("Accelerate"))
        self.assertIn("Versions/C/Foundation", self.framework("Foundation"))

    def test_owner_is_reexported_by_the_declared_library(self):
        (self.source / "a.rs").write_text(
            '#[link(name = "Carbon", kind = "framework")]\nextern "C" { fn UCKeyTranslate(); }\n')
        self.generate("--owner", "UCKeyTranslate=CoreServices")
        carbon = self.framework("Carbon")
        self.assertIn("CoreServices.framework/Versions/A/CoreServices'", carbon)
        self.assertNotIn("UCKeyTranslate", carbon)
        self.assertIn("'_UCKeyTranslate'", self.framework("CoreServices"))

    def test_reexported_dylib_has_a_stub_at_its_install_name(self):
        (self.source / "a.rs").write_text(
            '#[link(name = "Foundation", kind = "framework")]\nextern "C" { fn objc_retain(); }\n')
        self.generate("--owner", "objc_retain=objc")
        self.assertIn("'/usr/lib/libobjc.A.dylib'", self.framework("Foundation"))
        self.assertIn("'_objc_retain'", (self.out / "usr/lib/libobjc.A.tbd").read_text())

    def test_refuses_to_replace_a_directory_it_did_not_write(self):
        self.out.mkdir()
        (self.out / "keep").write_text("mine")
        code, _, err = run("generate", "--arch", "arm64", "--out", self.out, "--libsystem", self.system)
        self.assertEqual(code, 2)
        self.assertIn("not written by this tool", err)
        self.assertTrue((self.out / "keep").exists())

    def test_rejects_a_file_that_is_not_a_stub(self):
        self.system.write_text("<html>")
        code, _, err = run("generate", "--arch", "arm64", "--out", self.out, "--libsystem", self.system)
        self.assertEqual((code, "not a version 4 text stub" in err), (2, True), err)


class Check(unittest.TestCase):
    LIBRARIES = ["/usr/lib/libSystem.B.dylib", "/usr/lib/libobjc.A.dylib"]

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.path = Path(temporary.name) / "program"

    def check(self, data, *extra):
        self.path.write_bytes(data)
        return run("check", self.path, "--format", "json", *extra)

    def test_valid_program(self):
        code, out, err = self.check(program([("_malloc", 1), ("_objc_msgSend", 2)], self.LIBRARIES))
        self.assertEqual(code, 0, err)
        result = json.loads(out)
        self.assertEqual(result["imports"]["_objc_msgSend"], "/usr/lib/libobjc.A.dylib")
        self.assertEqual((result["minos"], result["sdk"], result["signature"]), ("11.0", "15.5", "valid"))

    def test_changed_byte_breaks_the_signature(self):
        data = bytearray(program([("_malloc", 1)], self.LIBRARIES))
        data[60] ^= 1
        code, _, err = self.check(bytes(data))
        self.assertEqual(code, 1)
        self.assertIn("page 0", err)

    def test_unsigned_is_a_problem_only_for_arm64(self):
        self.assertEqual(self.check(program([], self.LIBRARIES, signed=False))[0], 1)
        self.assertEqual(self.check(program([], self.LIBRARIES, signed=False, arch="x86_64"))[0], 0)

    def test_flat_lookup_is_reported(self):
        code, _, err = self.check(program([("_malloc", 0xFE)], self.LIBRARIES))
        self.assertEqual(code, 1)
        self.assertIn("bound to no library: _malloc", err)

    def test_reference_differences(self):
        reference = self.path.with_name("reference")
        reference.write_bytes(program([("_a", 2), ("_b", 1)], self.LIBRARIES))
        code, out, _ = self.check(program([("_a", 1)], self.LIBRARIES), "--reference", reference)
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(out)["different_from_reference"], {
            "_a": self.LIBRARIES, "_b": ["not imported", self.LIBRARIES[0]]})

    def test_malformed_input(self):
        for data in (b"", b"MZ" * 40, program([], self.LIBRARIES)[:40]):
            self.assertEqual(self.check(data)[0], 2)


if __name__ == "__main__":
    unittest.main()
