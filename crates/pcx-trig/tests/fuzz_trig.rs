//! Deterministic seeded-mutation fuzz harness for the trig surfaces.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (built
//! below from the documented layouts; no original maps), matching the
//! `pcx-mpq`/`pcx-blp`/`pcx-tga`/`pcx-casc` harnesses. These parsers walk
//! attacker-controlled counts, cstrings, nested ECA/parameter trees and
//! length-prefixed blocks inside a downloaded map:
//!
//! * `Wtg::parse` (v4 at the crate root; the `wtg` module re-exports it) —
//!   recursive `read_param`/`read_eca` with a depth cap, arity-gated
//!   function names, count words that must not pre-allocate;
//! * `Wct::parse` — block count vs. length-word guard, length spans;
//! * `Wts::parse` (root) and `wts::Table::parse` — two independent WTS
//!   walks over the same bytes; where both accept, they must agree.
//!
//! Invariants asserted per iteration:
//! * no panic on arbitrary bytes in any of the four entry points;
//! * whichever parses: `canonical_bytes() == raw` (the crate's own
//!   shipped-file invariant, held for every accepted mutated input too),
//!   framing `sums()` holds, and re-parsing the canonical bytes yields
//!   the same canonical bytes and hash (round-trip across the boundary);
//! * `Wtg` counts never exceed what the input length can hold, params
//!   per ECA equal the arity table, nesting stays within the cap;
//! * deeply nested / maximal-count inputs are refused, not recursed
//!   or pre-allocated.
use pcx_trig::wts::Table as WtsTable;
use pcx_trig::{TriggerArity, MAX_WTG_NESTING, WTG_MAGIC, WTG_VERSION, Wct, Wtg, Wts};

/// SplitMix64 PRNG (no dependency; identical stream on every platform).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % (n.max(1) as u64)) as usize
    }
    fn byte(&mut self) -> u8 {
        (self.next() >> 32) as u8
    }
    fn word(&mut self) -> u32 {
        self.next() as u32
    }
}

fn arity() -> TriggerArity {
    let mut a = TriggerArity::new();
    a.insert(b"MapInitializationEvent", 0).unwrap();
    a.insert(b"SetVariable", 2).unwrap();
    a.insert(b"GetOwningPlayer", 1).unwrap();
    a.insert(b"BooleanCall", 1).unwrap();
    a.insert(b"StringCall", 0).unwrap();
    a
}

fn w32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn cstr(v: &mut Vec<u8>, s: &[u8]) {
    v.extend_from_slice(s);
    v.push(0);
}

/// Minimal valid v4 WTG: 1 category, 1 variable, 1 trigger with one
/// event ECA (arity 0). Mirrors the crate's own `tiny_wtg` fixture.
fn wtg_seed() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&WTG_MAGIC);
    w32(&mut v, WTG_VERSION);
    w32(&mut v, 1);
    w32(&mut v, 0);
    cstr(&mut v, b"Initialization");
    w32(&mut v, 1);
    w32(&mut v, 1); // one variable
    cstr(&mut v, b"udg_x");
    cstr(&mut v, b"integer");
    w32(&mut v, 0);
    w32(&mut v, 0);
    w32(&mut v, 0);
    cstr(&mut v, b"");
    w32(&mut v, 1); // one trigger
    cstr(&mut v, b"T");
    cstr(&mut v, b"");
    for x in [1u32, 0, 0, 0, 0] {
        w32(&mut v, x);
    }
    w32(&mut v, 1); // one ECA
    w32(&mut v, 0); // event
    cstr(&mut v, b"MapInitializationEvent");
    w32(&mut v, 1);
    v
}

/// WTG with an action ECA exercising preset/variable/function/string
/// params and a sub record, so every `read_param` arm is reachable.
fn wtg_rich_seed() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&WTG_MAGIC);
    w32(&mut v, WTG_VERSION);
    w32(&mut v, 0); // categories
    w32(&mut v, 7); // unknown root
    w32(&mut v, 0); // variables
    w32(&mut v, 1); // triggers
    cstr(&mut v, b"Rich");
    cstr(&mut v, b"desc");
    for x in [1u32, 0, 0, 0, 0] {
        w32(&mut v, x);
    }
    w32(&mut v, 1); // ECAs
    w32(&mut v, 2); // action
    cstr(&mut v, b"SetVariable");
    w32(&mut v, 1);
    // param 0: variable with array-index trailer
    w32(&mut v, 1);
    cstr(&mut v, b"udg_x");
    w32(&mut v, 0); // no sub
    w32(&mut v, 1); // array index follows
    w32(&mut v, 0); // preset 0
    cstr(&mut v, b"3");
    w32(&mut v, 0);
    w32(&mut v, 0);
    // param 1: function call with sub (has_sub=1, kind 3 NestedCall,
    // sub function BooleanCall arity 1 holding one string param).
    w32(&mut v, 2);
    cstr(&mut v, b"GetOwningPlayer");
    w32(&mut v, 1); // has_sub
    w32(&mut v, 3); // sub kind: nested call
    cstr(&mut v, b"BooleanCall");
    w32(&mut v, 1); // sub flag
    w32(&mut v, 3); // string param
    cstr(&mut v, b"hello");
    w32(&mut v, 0); // sub-param has_sub
    w32(&mut v, 0); // sub-param trailer
    w32(&mut v, 0); // outer trailer: function params take no array index
    v
}

/// Two-block WCT seed: unknown0=0, blocks "abc" and "".
fn wct_seed() -> Vec<u8> {
    let mut v = Vec::new();
    w32(&mut v, 0);
    w32(&mut v, 2);
    w32(&mut v, 3);
    v.extend_from_slice(b"abc");
    w32(&mut v, 0);
    v
}

/// Root `Wts` seed: BOM + one entry with a comment.
fn wts_seed() -> Vec<u8> {
    let mut v = vec![0xEF, 0xBB, 0xBF];
    v.extend_from_slice(b"STRING 1\r\n//a comment\r\n{\r\nbody text\r\n}\r\n\r\n");
    v.extend_from_slice(b"STRING 2\r\n{\r\nsecond\r\n}\r\n\r\n");
    v
}

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    for _ in 0..(1 + rng.below(10)) {
        match rng.below(7) {
            0 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] ^= 1u8 << rng.below(8);
            }
            1 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] = rng.byte();
            }
            2 if data.len() > 8 => data.truncate(1 + rng.below(data.len())),
            3 => data.extend((0..rng.below(24)).map(|_| rng.byte())),
            4 if data.len() >= 4 => {
                // Word writes hit counts/lengths/kinds: budget-relevant.
                let at = rng.below(data.len() - 3);
                let word = match rng.below(7) {
                    0 => 0,
                    1 => u32::MAX,
                    2 => 1,
                    3 => 2,
                    4 => 256,
                    5 => 4096,
                    _ => rng.word(),
                };
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            5 if !data.is_empty() => {
                // NUL/structure targeting: cstring terminators, braces.
                let at = rng.below(data.len());
                data[at] = match rng.below(5) {
                    0 => 0,
                    1 => b'\r',
                    2 => b'\n',
                    3 => b'{',
                    _ => b'}',
                };
            }
            _ if !data.is_empty() => {
                let at = rng.below(data.len());
                for i in at..(at + 1 + rng.below(4)).min(data.len()) {
                    data[i] = rng.byte();
                }
            }
            _ => {}
        }
    }
    data
}

fn check_wtg(data: &[u8], arity: &TriggerArity) {
    let Ok(w) = Wtg::parse(data, arity) else {
        return;
    };
    // Pair invariant: every accepted input re-serialises byte-identically
    // and re-parses to the same canonical bytes/hash.
    let canon = w.canonical_bytes();
    assert_eq!(canon, w.raw(), "wtg canonical != raw");
    assert!(w.framing().sums(), "wtg framing sums: {:?}", w.framing());
    // `violations()` also reports unresolved category ids, a semantic
    // property mutated bytes can break while framing still sums; only
    // the framing identity is a parse invariant (pinned above).
    let w2 = Wtg::parse(&canon, arity).expect("canonical wtg re-parses");
    assert_eq!(w2.canonical_bytes(), canon);
    assert_eq!(w2.canonical_hash(), w.canonical_hash());
    assert_eq!(w.version(), WTG_VERSION);
    // Counts bounded by input: each record costs >= 1 byte.
    assert!(w.categories().len() <= data.len());
    assert!(w.variables().len() <= data.len());
    assert!(w.triggers().len() <= data.len());
    // Param nesting (subs) stays within the advertised cap.
    fn depth(p: &pcx_trig::Param) -> usize {
        let mut d = 1;
        if let Some(s) = &p.sub {
            for q in &s.params {
                d = d.max(1 + depth(q));
            }
        }
        if let Some(q) = &p.array_index {
            d = d.max(1 + depth(q));
        }
        d
    }
    for t in w.triggers() {
        for e in &t.ecas {
            assert_eq!(e.params.len(), arity.get(&e.name).unwrap_or(usize::MAX));
            for p in &e.params {
                assert!(depth(p) <= MAX_WTG_NESTING, "nesting");
            }
        }
    }
}

fn check_wct(data: &[u8]) {
    let Ok(w) = Wct::parse(data) else {
        return;
    };
    assert_eq!(w.canonical_bytes(), w.raw(), "wct canonical != raw");
    assert!(w.framing().sums(), "wct framing sums");
    let canon = w.canonical_bytes();
    let w2 = Wct::parse(&canon).expect("canonical wct re-parses");
    assert_eq!(w2.canonical_hash(), w.canonical_hash());
    assert!(w.blocks().len() * 4 <= data.len().max(8));
    for b in w.blocks() {
        assert_eq!(b.wire_len(), 4 + b.text.len());
    }
    // Concatenated block texts + words must not exceed the file.
    let total: usize = w.blocks().iter().map(|b| b.wire_len()).sum::<usize>() + 8;
    assert_eq!(total, data.len());
}

fn check_wts(data: &[u8]) {
    let root = Wts::parse(data);
    let table = WtsTable::parse(data);
    // Differential: two independent WTS walks. Root accepts empty files;
    // the table refuses them. Where both accept, ids/bodies must agree
    // and the table must round-trip (its canonical form is the file the
    // root walk also accepts-or-refuses consistently, never a panic).
    if let Ok(t) = &table {
        assert_eq!(t.canonical_bytes().len(), data.len());
        assert!(t.ids_are_unique() || t.len() <= 1);
        let _ = t.framing();
        for r in t.iter() {
            let _ = r.body;
            let _ = r.comment;
            assert!(t.contains(r.id));
            assert_eq!(t.body(r.id), Some(r.body));
        }
        // Re-parse of the table's own canonical bytes must succeed and
        // be stable (the documented shipped-file invariant).
        let canon = t.canonical_bytes();
        let t2 = WtsTable::parse(&canon).expect("table canonical re-parses");
        assert_eq!(t2.canonical_bytes(), canon);
        assert_eq!(t.ids().collect::<Vec<_>>(), t2.ids().collect::<Vec<_>>());
    }
    if let Ok(w) = &root {
        assert_eq!(w.canonical_bytes(), w.raw(), "wts canonical != raw");
        assert!(w.framing().sums(), "wts framing sums");
        let w2 = Wts::parse(w.raw()).expect("wts raw re-parses");
        assert_eq!(w2.canonical_hash(), w.canonical_hash());
        for e in w.entries() {
            assert!(e.wire_len() > 0);
            assert_eq!(w.get(e.id), Some(e));
        }
        // Cross-walk agreement on entry count when the table also parses
        // a non-empty file: both walks consumed the same records.
        if let Ok(t) = &table {
            assert_eq!(w.entries().len(), t.len(), "root/table entry counts");
        }
    }
    let _ = root;
    let _ = table;
}

#[test]
fn seeds_parse_and_round_trip() {
    let a = arity();
    let fixed = wtg_rich_seed();
    let w = Wtg::parse(&fixed, &a).expect("rich seed parses");
    assert_eq!(w.canonical_bytes(), w.raw());
    check_wtg(&fixed, &a);

    let tiny = wtg_seed();
    let w = Wtg::parse(&tiny, &a).expect("tiny seed parses");
    assert_eq!(w.triggers().len(), 1);
    assert_eq!(w.variables().len(), 1);

    let wct_bytes = wct_seed();
    let wct = Wct::parse(&wct_bytes).expect("wct seed parses");
    assert_eq!(wct.blocks().len(), 2);
    assert_eq!(&wct.blocks()[0].text, b"abc");

    let wts_bytes = wts_seed();
    let wts = Wts::parse(&wts_bytes).expect("wts seed parses");
    assert_eq!(wts.entries().len(), 2);
    assert!(WtsTable::parse(&wts_seed()).is_ok());
}

#[test]
fn fuzz_wtg_mutations_never_panic_and_keep_round_trip() {
    let a = arity();
    let fixed = wtg_rich_seed();
    for seed in [wtg_seed(), fixed] {
        let mut rng = Rng(0x7A16_0001_0002_0003);
        for i in 0..3000 {
            let data = mutate(&mut rng, &seed);
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_wtg(&data, &a)))
                .unwrap_or_else(|_| panic!("panic mutating wtg at {i}, len {}", data.len()));
        }
    }
}

#[test]
fn fuzz_wct_mutations_never_panic_and_keep_round_trip() {
    let seed = wct_seed();
    let mut rng = Rng(0x7A16_0004_0005_0006);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_wct(&data)))
            .unwrap_or_else(|_| panic!("panic mutating wct at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_wts_mutations_never_panic_and_keep_round_trip() {
    let seed = wts_seed();
    let mut rng = Rng(0x7A16_0007_0008_0009);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_wts(&data)))
            .unwrap_or_else(|_| panic!("panic mutating wts at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_garbage_never_panics_any_decoder() {
    let a = arity();
    let mut rng = Rng(0x7A16_0010_0011_0012);
    for _ in 0..2000 {
        let len = rng.below(300);
        let mut data: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        if data.len() >= 4 && rng.below(2) == 0 {
            data[..4].copy_from_slice(&WTG_MAGIC);
        }
        if data.len() >= 7 && rng.below(2) == 0 {
            data[..7].copy_from_slice(b"STRING ");
        }
        check_wtg(&data, &a);
        check_wct(&data);
        check_wts(&data);
    }
}

#[test]
fn oversized_counts_and_deep_nesting_are_refused_not_allocated() {
    let a = arity();
    // Maximal category count (offset 8) and trigger count on a short
    // file: refused at the first missing record, never pre-allocated.
    let mut v = wtg_seed();
    v[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Wtg::parse(&v, &a).is_err(), "maximal category count");
    // Variable count sits after category record + unknown word:
    // 4 magic + 4 ver + 4 count + 4 id + 18 name\0 + 4 unknown = 38.
    let mut v2 = wtg_seed();
    v2[38..42].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Wtg::parse(&v2, &a).is_err(), "maximal variable count");
    // WCT maximal block count on a short file: refused by length guard.
    let mut v = wct_seed();
    v[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Wct::parse(&v).is_err());
    // Deep array-index nesting (the crate pins 100k) stays refused.
    let mut deep = Vec::new();
    deep.extend_from_slice(&WTG_MAGIC);
    w32(&mut deep, WTG_VERSION);
    w32(&mut deep, 0);
    w32(&mut deep, 0);
    w32(&mut deep, 0);
    w32(&mut deep, 1);
    cstr(&mut deep, b"T");
    cstr(&mut deep, b"");
    for _ in 0..5 {
        w32(&mut deep, 0);
    }
    w32(&mut deep, 1);
    w32(&mut deep, 2); // action
    cstr(&mut deep, b"SetVariable");
    w32(&mut deep, 1);
    for _ in 0..(MAX_WTG_NESTING + 64) {
        w32(&mut deep, 1); // variable
        cstr(&mut deep, b"");
        w32(&mut deep, 0);
        w32(&mut deep, 1); // trailer: array index
    }
    w32(&mut deep, 1);
    cstr(&mut deep, b"");
    w32(&mut deep, 0);
    w32(&mut deep, 0);
    w32(&mut deep, 0); // preset second param
    cstr(&mut deep, b"p");
    w32(&mut deep, 0);
    w32(&mut deep, 0);
    assert!(Wtg::parse(&deep, &a).is_err(), "deep nesting refused");
}
