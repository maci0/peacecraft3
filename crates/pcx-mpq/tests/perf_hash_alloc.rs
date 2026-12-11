use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
};
struct C;
thread_local! {static N:Cell<Option<usize>>=const{Cell::new(None)};}
fn cnt() {
    let _ = N.try_with(|n| {
        if let Some(v) = n.get() {
            n.set(Some(v + 1))
        }
    });
}
// SAFETY: pass-through to System; counter cannot allocate.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for C {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        cnt();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, s: usize) -> *mut u8 {
        cnt();
        unsafe { System.realloc(p, l, s) }
    }
}
#[global_allocator]
static A: C = C;
#[test]
fn hash_lookups_allocate_zero() {
    N.set(Some(0));
    for _ in 0..1000 {
        black_box(pcx_mpq::hash::hash_string_both(black_box(
            "units/human/footman/footman.mdl",
        )));
        black_box(pcx_mpq::hash::start_slot(
            black_box("units/human/footman/footman.mdl"),
            32768,
        ));
    }
    let n = N.replace(None).unwrap();
    eprintln!("hash allocations per 1000 lookups={n}");
    assert_eq!(n, 0, "hash_string_both+start_slot must not allocate");
}
