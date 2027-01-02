//! Uses one symbol from each of many system libraries, so starting it on a Mac
//! shows that the generated install names and symbol owners are right.
#![allow(non_upper_case_globals)] // Apple's names.

use std::ffi::{c_char, c_double, c_int, c_void};

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    static NSFilenamesPboardType: *const c_void;
}
#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeVideo: *const c_void;
}
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
}
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    static kCTFontAttributeName: *const c_void;
}
#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVPixelBufferPixelFormatTypeKey: *const c_void;
}
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    static NSKeyValueChangeNewKey: *const c_void;
}
#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {
    static UNErrorDomain: *const c_void;
}

fn statics() -> Vec<(&'static str, bool)> {
    // SAFETY: each is an immutable pointer that its framework initializes at load.
    unsafe {
        vec![
            ("NSFilenamesPboardType", !NSFilenamesPboardType.is_null()),
            ("AVMediaTypeVideo", !AVMediaTypeVideo.is_null()),
            (
                "kTISPropertyUnicodeKeyLayoutData",
                !kTISPropertyUnicodeKeyLayoutData.is_null(),
            ),
            ("kCFRunLoopDefaultMode", !kCFRunLoopDefaultMode.is_null()),
            ("kCGColorSpaceSRGB", !kCGColorSpaceSRGB.is_null()),
            ("kCTFontAttributeName", !kCTFontAttributeName.is_null()),
            (
                "kCVPixelBufferPixelFormatTypeKey",
                !kCVPixelBufferPixelFormatTypeKey.is_null(),
            ),
            ("NSKeyValueChangeNewKey", !NSKeyValueChangeNewKey.is_null()),
            ("UNErrorDomain", !UNErrorDomain.is_null()),
        ]
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> *mut c_void;
}
#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(component: *mut c_void, description: *const [u32; 5]) -> *mut c_void;
}
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn LMGetKbdType() -> u8;
}
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
}
#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> *mut c_void;
}
#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLGetCurrentContext() -> *mut c_void;
}
#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    fn CACurrentMediaTime() -> c_double;
}
#[link(name = "iconv")]
unsafe extern "C" {
    fn iconv_open(to: *const c_char, from: *const c_char) -> *mut c_void;
    fn iconv_close(descriptor: *mut c_void) -> c_int;
}
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
}

fn main() {
    let mut failed = false;
    for (name, present) in statics() {
        println!("{name}: {}", if present { "ok" } else { "null" });
        failed |= !present;
    }
    // SAFETY: each call follows its documented C signature with live arguments.
    unsafe {
        let class = objc_getClass(c"NSWindow".as_ptr());
        let converter = iconv_open(c"UTF-16".as_ptr(), c"UTF-8".as_ptr());
        failed |= class.is_null() || iconv_close(converter) != 0;
        failed |= IOServiceMatching(c"IOPlatformExpertDevice".as_ptr()).is_null();
        failed |= CACurrentMediaTime() <= 0.0;
        println!("NSWindow class: {class:?}, iconv: {converter:?}");
        println!("default Metal device: {:?}", MTLCreateSystemDefaultDevice());
        println!(
            "default output: {:?}",
            AudioComponentFindNext(
                std::ptr::null_mut(),
                &[0x61756f75, 0x64656620, 0x6170706c, 0, 0]
            )
        );
        println!("display 0 UUID: {:?}", CGDisplayCreateUUIDFromDisplayID(0));
        println!("trusted for accessibility: {}", AXIsProcessTrusted());
        println!("keyboard type: {}", LMGetKbdType());
        println!("current OpenGL context: {:?}", CGLGetCurrentContext());
    }
    std::process::exit(failed.into());
}
