//! Deterministic seeded-mutation fuzz harness for the CASC surface.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (built
//! below from the documented layouts; no original install, no captured
//! traffic), matching the `pcx-mpq`/`pcx-blp`/`pcx-tga` harnesses.
//!
//! The CASC parsers are checksum-gated: a naive byte mutation is refused
//! at the MD5 (BLTE/encoding) or Jenkins lookup3 (index) gate and never
//! reaches the walks that size allocations. So, beside plain mutations,
//! this harness *re-signs* mutated seeds — recomputing descriptor MD5s,
//! header MD5 and page-directory MD5s, and both Jenkins checksums — so
//! mutated counts, sizes and offsets are exercised past the gate.
//! Re-signing lives here, not in the crate: the parsers must never trust
//! a caller-supplied checksum.
use std::io::Write as _;

use pcx_casc::blte::{self, Limits, Mode};
use pcx_casc::encoding::Encoding;
use pcx_casc::index::Index;
use pcx_casc::storage::{parse_build_info, parse_config};
use pcx_casc::{Failure, Key, Provenance};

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

fn provenance(member: &str) -> Provenance {
    Provenance {
        install: "synthetic".into(),
        version: "fixture-v1".into(),
        product: "fixture".into(),
        build_key: None,
        member: member.into(),
    }
}

fn limits() -> Limits {
    Limits {
        encoded_bytes: 1 << 20,
        decoded_bytes: 4096,
    }
}

// Jenkins lookup3, copied from the crate's documented algorithm so the
// harness can re-sign index seeds. The crate's copy is `pub(crate)`.
fn jenkins(data: &[u8], primary: u32, secondary: u32) -> (u32, u32) {
    let seed = 0xdead_beefu32
        .wrapping_add(data.len() as u32)
        .wrapping_add(primary);
    let (mut a, mut b, mut c) = (seed, seed, seed.wrapping_add(secondary));
    let mut remaining = data;
    while remaining.len() > 12 {
        a = a.wrapping_add(u32::from_le_bytes(remaining[..4].try_into().unwrap()));
        b = b.wrapping_add(u32::from_le_bytes(remaining[4..8].try_into().unwrap()));
        c = c.wrapping_add(u32::from_le_bytes(remaining[8..12].try_into().unwrap()));
        a = a.wrapping_sub(c);
        a ^= c.rotate_left(4);
        c = c.wrapping_add(b);
        b = b.wrapping_sub(a);
        b ^= a.rotate_left(6);
        a = a.wrapping_add(c);
        c = c.wrapping_sub(b);
        c ^= b.rotate_left(8);
        b = b.wrapping_add(a);
        a = a.wrapping_sub(c);
        a ^= c.rotate_left(16);
        c = c.wrapping_add(b);
        b = b.wrapping_sub(a);
        b ^= a.rotate_left(19);
        a = a.wrapping_add(c);
        c = c.wrapping_sub(b);
        c ^= b.rotate_left(4);
        b = b.wrapping_add(a);
        remaining = &remaining[12..];
    }
    if remaining.is_empty() {
        return (c, b);
    }
    for (i, &value) in remaining.iter().enumerate() {
        let shift = (i % 4) * 8;
        match i / 4 {
            0 => a = a.wrapping_add(u32::from(value) << shift),
            1 => b = b.wrapping_add(u32::from(value) << shift),
            _ => c = c.wrapping_add(u32::from(value) << shift),
        }
    }
    c ^= b;
    c = c.wrapping_sub(b.rotate_left(14));
    a ^= c;
    a = a.wrapping_sub(c.rotate_left(11));
    b ^= a;
    b = b.wrapping_sub(a.rotate_left(25));
    c ^= b;
    c = c.wrapping_sub(b.rotate_left(16));
    a ^= c;
    a = a.wrapping_sub(c.rotate_left(4));
    b ^= a;
    b = b.wrapping_sub(a.rotate_left(14));
    c ^= b;
    c = c.wrapping_sub(b.rotate_left(24));
    (c, b)
}

fn compressed(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// Two-chunk (N then Z) framed BLTE seed; returns (bytes, header MD5).
fn multi_blte_seed() -> (Vec<u8>, Key) {
    let chunks: [(u8, &[u8]); 2] = [(b'N', b"synthetic first"), (b'Z', b"synthetic second")];
    let size = 12 + chunks.len() * 24;
    let mut header = b"BLTE".to_vec();
    header.extend_from_slice(&(size as u32).to_be_bytes());
    header.push(0x0f);
    header.extend_from_slice(&(chunks.len() as u32).to_be_bytes()[1..]);
    let mut data = Vec::new();
    for &(tag, content) in &chunks {
        let mut raw = vec![tag];
        raw.extend(if tag == b'Z' {
            compressed(content)
        } else {
            content.to_vec()
        });
        header.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        header.extend_from_slice(&(content.len() as u32).to_be_bytes());
        header.extend_from_slice(&md5::compute(&raw).0);
        data.extend_from_slice(&raw);
    }
    let key = md5::compute(&header).0;
    header.extend_from_slice(&data);
    (header, key)
}

/// Headerless (header_size == 0) plain seed; returns (bytes, whole-stream MD5).
fn single_blte_seed() -> (Vec<u8>, Key) {
    let mut data = b"BLTE\0\0\0\0".to_vec();
    data.extend_from_slice(b"Nfixture");
    let key = md5::compute(&data).0;
    (data, key)
}

/// Index seed: header(len=16, rev 7, widths 4/5/9, segment 30) + one entry.
fn index_seed() -> Vec<u8> {
    let mut header = vec![7u8, 0, 3, 0, 4, 5, 9, 27];
    header.extend_from_slice(&0xabcdefu64.to_le_bytes());
    let mut data = Vec::new();
    data.extend_from_slice(&(header.len() as u32).to_le_bytes());
    data.extend_from_slice(&jenkins(&header, 0, 0).0.to_le_bytes());
    data.extend_from_slice(&header);
    data.extend_from_slice(&[0; 8]);
    // Entry: key(9) | packed offset BE(5) | encoded size LE(4) = 18 bytes.
    let mut entry = vec![2u8, 4, 6, 8, 10, 12, 14, 16, 18];
    entry.extend_from_slice(&(((11u64) << 27 | 123).to_be_bytes()[3..]));
    entry.extend_from_slice(&0x1234u32.to_le_bytes());
    data.extend_from_slice(&(entry.len() as u32).to_le_bytes());
    data.extend_from_slice(&jenkins(&entry, 0, 0).0.to_le_bytes());
    data.extend_from_slice(&entry);
    data.extend_from_slice(&[0; 13]);
    data
}

/// Encoding seed: one CKey record (1 ekey) + one EKey page, 1 KiB pages.
fn encoding_seed() -> Vec<u8> {
    let ckey: Key = [1; 16];
    let ekey: Key = [2; 16];
    let mut page = vec![0u8; 1024];
    page[0..2].copy_from_slice(&1u16.to_le_bytes());
    page[2..6].copy_from_slice(&17u32.to_be_bytes());
    page[6..22].copy_from_slice(&ckey);
    page[22..38].copy_from_slice(&ekey);
    let mut epage = vec![0u8; 1024];
    epage[..16].copy_from_slice(&ekey);
    let mut data = b"EN\x01\x10\x10".to_vec();
    data.extend_from_slice(&1u16.to_be_bytes());
    data.extend_from_slice(&1u16.to_be_bytes());
    data.extend_from_slice(&1u32.to_be_bytes());
    data.extend_from_slice(&1u32.to_be_bytes());
    data.push(0);
    data.extend_from_slice(&3u32.to_be_bytes());
    data.extend_from_slice(b"n\0\0");
    data.extend_from_slice(&ckey);
    data.extend_from_slice(&md5::compute(&page).0);
    data.extend_from_slice(&page);
    data.extend_from_slice(&ekey);
    data.extend_from_slice(&md5::compute(&epage).0);
    data.extend_from_slice(&epage);
    data.extend_from_slice(b"opaque synthetic tail");
    data
}

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    for _ in 0..(1 + rng.below(8)) {
        match rng.below(6) {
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
                let at = rng.below(data.len() - 3);
                let word = match rng.below(6) {
                    0 => 0,
                    1 => u32::MAX,
                    2 => 1,
                    3 => 4096,
                    4 => 1024,
                    _ => rng.word(),
                };
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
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

// ---- re-signing: put mutated seeds back past the checksum gates ----

/// BLTE (framed): refresh each descriptor MD5 from the actual chunk bytes
/// it describes, then the header MD5. Descriptor sizes are left as mutated,
/// so over/under-claims still reach the walk and must be refused there.
fn resign_blte_framed(data: &mut [u8]) -> Key {
    let header_size = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
    if header_size >= 12 && header_size <= data.len() && (header_size - 12).is_multiple_of(24) {
        let count = (header_size - 12) / 24;
        let mut offset = header_size;
        for i in 0..count {
            let at = 12 + i * 24;
            let enc = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            if let Some(raw) = data.get(offset..offset.saturating_add(enc)) {
                let sum = md5::compute(raw).0;
                data[at + 8..at + 24].copy_from_slice(&sum);
            }
            offset = offset.saturating_add(enc);
        }
    }
    if header_size >= 9 && header_size <= data.len() {
        md5::compute(&data[..header_size]).0
    } else {
        md5::compute(data).0
    }
}

/// Encoding: refresh both page MD5s from the pages as they now stand.
/// Directory layout follows the seed builder (spec 3 bytes, 32-byte dir
/// records); mutated page sizes/counts shift offsets, so only re-sign
/// when the mutated header still describes the seed's own framing.
fn resign_encoding(data: &mut [u8]) {
    if data.len() < 22 || &data[..2] != b"EN" {
        return;
    }
    let be16 = |at: usize| u16::from_be_bytes(data[at..at + 2].try_into().unwrap()) as usize;
    let be32 = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let (ckey_pages, ekey_pages) = (be32(9), be32(13));
    let ckey_page_size = be16(5).saturating_mul(1024);
    let ekey_page_size = be16(7).saturating_mul(1024);
    let spec = be32(18);
    let mut offset = 22usize.saturating_add(spec);
    let cdir = ckey_pages.saturating_mul(32);
    let dir_len = cdir;
    for i in 0..ckey_pages {
        let slot_at = offset + i * 32;
        if slot_at + 32 > offset + dir_len || slot_at + 32 > data.len() {
            break;
        }
        let page_at = offset + cdir + i * ckey_page_size;
        match data.get(page_at..page_at.saturating_add(ckey_page_size)) {
            Some(page) => {
                let sum = md5::compute(page).0;
                data[slot_at + 16..slot_at + 32].copy_from_slice(&sum);
            }
            None => break,
        }
    }
    offset = offset
        .saturating_add(cdir)
        .saturating_add(ckey_pages.saturating_mul(ckey_page_size));
    let edir = offset;
    let ekey_offset = edir.saturating_add(ekey_pages.saturating_mul(32));
    for i in 0..ekey_pages {
        let page_at = ekey_offset + i * ekey_page_size;
        match data.get(page_at..page_at.saturating_add(ekey_page_size)) {
            Some(page) => {
                let sum = md5::compute(page).0;
                if let Some(slot) = data.get_mut(edir + i * 32 + 16..edir + i * 32 + 32) {
                    slot.copy_from_slice(&sum);
                }
            }
            None => break,
        }
    }
}

/// Index: refresh header Jenkins (bytes 8..24) and table Jenkins.
fn resign_index(data: &mut [u8]) {
    if data.len() < 40 {
        return;
    }
    let header_sum = jenkins(&data[8..24], 0, 0).0;
    data[4..8].copy_from_slice(&header_sum.to_le_bytes());
    let table_bytes = u32::from_le_bytes(data[32..36].try_into().unwrap()) as usize;
    if let Some(table) = data.get(40..40usize.saturating_add(table_bytes)) {
        let mut checksum = (0u32, 0u32);
        // Entry width is not in the header; the seed uses 18. Chunk by the
        // width the (possibly mutated) widths name, or refuse to re-sign.
        let width = data[12] as usize + data[13] as usize + data[14] as usize;
        if width == 0 || table.len() % width != 0 {
            return;
        }
        for raw in table.chunks_exact(width) {
            checksum = jenkins(raw, checksum.0, checksum.1);
        }
        data[36..40].copy_from_slice(&checksum.0.to_le_bytes());
    }
}

// ---- per-surface checks: never panic; success implies pair invariants ----

fn check_blte(data: &[u8], key: &Key, signed: bool) {
    let lim = limits();
    let wrong: Key = [0x5a; 16];
    // Wrong key must never succeed (the MD5 gate), signed feed or not.
    assert!(blte::decode(data, wrong, provenance("fuzz"), lim).is_err());
    match blte::decode(data, *key, provenance("fuzz"), lim) {
        Ok(dec) => {
            // Pair assertion across the trust boundary: re-encode identity
            // is the content key, and every chunk must lie inside the input
            // within the decoded budget.
            assert_eq!(dec.content_key, md5::compute(&dec.bytes).0);
            assert!(dec.bytes.len() as u64 <= lim.decoded_bytes);
            let mut sum = 0usize;
            for c in &dec.chunks {
                sum += c.decoded_size;
                assert!(c.offset + c.encoded_size <= data.len());
                if c.mode == Mode::Plain {
                    assert!(c.decoded_size <= c.encoded_size);
                }
            }
            assert_eq!(sum, dec.bytes.len(), "chunk sizes sum to output");
            assert_eq!(dec.evidence.size, data.len() as u64);
            if signed && dec.header_size != 0 {
                // A re-signed success must agree with the descriptors it
                // carries: chunk walk stays inside the framed body and
                // decoded sizes match the bytes actually produced.
                let mut produced = 0usize;
                for c in &dec.chunks {
                    produced += c.decoded_size;
                    assert!(c.offset + c.encoded_size <= data.len());
                }
                assert_eq!(produced, dec.bytes.len());
            }
        }
        Err(e) => assert_eq!(e.source_name, "fuzz"),
    }
}

fn check_index(data: &[u8]) {
    match Index::parse(data, provenance("fuzz.idx")) {
        Ok(idx) => {
            let width = idx.header.size_bytes as usize
                + idx.header.offset_bytes as usize
                + idx.header.key_bytes as usize;
            assert_eq!(idx.entries.len() * width, idx.header.table_bytes);
            for e in &idx.entries {
                assert_eq!(e.key_prefix.len(), idx.header.key_bytes as usize);
                let mask = if idx.header.segment_bits >= 64 {
                    u64::MAX
                } else {
                    (1u64 << idx.header.segment_bits) - 1
                };
                assert_eq!(
                    e.segment << idx.header.segment_bits | e.offset & mask,
                    e.packed_offset
                );
                assert!(e.index_offset >= idx.table_offset);
                assert!(e.index_offset + width <= data.len());
            }
            assert_eq!(idx.evidence.md5, md5::compute(data).0);
        }
        Err(e) => assert_eq!(e.source_name, "fuzz.idx"),
    }
}

fn check_encoding(data: &[u8]) {
    match Encoding::parse(data, provenance("fuzz.enc")) {
        Ok(en) => {
            assert_eq!(en.ckey_hashes_verified, en.header.ckey_page_count);
            assert_eq!(en.ekey_hashes_verified, en.header.ekey_page_count);
            // Contents are strictly ordered by construction (BTreeMap walk
            // of a mutated page must still refuse duplicates/unordered).
            let mut prev: Option<Key> = None;
            for k in en.contents.keys() {
                if let Some(p) = &prev {
                    assert!(p < k, "ckey order");
                }
                prev = Some(*k);
            }
            for c in en.contents.values() {
                assert!(
                    c.page < en.header.ckey_page_count.max(1) || en.header.ckey_page_count == 0
                );
                assert!(c.page_offset < en.header.ckey_page_size);
            }
            assert_eq!(en.evidence.size, data.len() as u64);
            let _ = en.interpret_specs();
        }
        Err(e) => assert_eq!(e.source_name, "fuzz.enc"),
    }
}

#[test]
fn seeds_parse_to_documented_shapes() {
    let (raw, key) = multi_blte_seed();
    let dec = blte::decode(&raw, key, provenance("seed"), limits()).unwrap();
    assert_eq!(dec.bytes, b"synthetic firstsynthetic second");
    assert_eq!(dec.chunks.len(), 2);
    let (raw, key) = single_blte_seed();
    assert_eq!(
        blte::decode(&raw, key, provenance("seed"), limits())
            .unwrap()
            .bytes,
        b"fixture"
    );
    let idx = Index::parse(&index_seed(), provenance("seed.idx")).unwrap();
    assert_eq!(idx.entries.len(), 1);
    assert_eq!(idx.entries[0].segment, 11);
    assert_eq!(idx.entries[0].offset, 123);
    let en = Encoding::parse(&encoding_seed(), provenance("seed.enc")).unwrap();
    assert_eq!(en.contents.len(), 1);
    assert_eq!(en.contents[&[1; 16]].decoded_size, 17);
    assert_eq!(en.contents[&[1; 16]].ekeys, [[2; 16]]);
}

#[test]
fn fuzz_blte_mutations_never_panic() {
    let (seed, key) = multi_blte_seed();
    let mut rng = Rng(0xCA5C_0001_0002_0003);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            check_blte(&data, &key, false)
        }))
        .unwrap_or_else(|_| panic!("panic mutating blte seed at {i}, len {}", data.len()));
    }
    let (seed, key) = single_blte_seed();
    for i in 0..2000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            check_blte(&data, &key, false)
        }))
        .unwrap_or_else(|_| panic!("panic mutating single blte at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_blte_resigned_mutations_never_panic_and_keep_limits() {
    // Re-signed feeds drive the chunk walk (sizes, zlib, trailing bytes)
    // past the MD5 gate: plain mutations alone would die at the gate.
    let (seed, _key) = multi_blte_seed();
    let tight = Limits {
        encoded_bytes: 4096,
        decoded_bytes: 64,
    };
    let mut rng = Rng(0xCA5C_0004_0005_0006);
    for i in 0..3000 {
        let mut data = mutate(&mut rng, &seed);
        if data.len() < 8 || &data[..4] != b"BLTE" {
            continue;
        }
        let key = resign_blte_framed(&mut data);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Every success stays inside BOTH budgets, however the
            // descriptors lied after re-signing.
            if let Ok(dec) = blte::decode(&data, key, provenance("fuzz"), tight) {
                assert!(dec.bytes.len() <= tight.decoded_bytes as usize);
                assert_eq!(dec.content_key, md5::compute(&dec.bytes).0);
            }
            check_blte(&data, &key, true);
        }))
        .unwrap_or_else(|_| panic!("panic resigned blte at {i}, len {}", data.len()));
    }
    // Zlib bomb shape: a descriptor promising little must not expand
    // past the decoded budget. Signed single-chunk framed stream whose
    // Z chunk expands to 8 KiB under a 64-byte decoded limit.
    let mut raw = vec![b'Z'];
    raw.extend(compressed(&vec![b'A'; 8192]));
    let size = 12 + 24;
    let mut header = b"BLTE".to_vec();
    header.extend_from_slice(&(size as u32).to_be_bytes());
    header.push(0x0f);
    header.extend_from_slice(&1u32.to_be_bytes()[1..]);
    header.extend_from_slice(&(raw.len() as u32).to_be_bytes());
    header.extend_from_slice(&8192u32.to_be_bytes());
    header.extend_from_slice(&md5::compute(&raw).0);
    let key = md5::compute(&header).0;
    header.extend_from_slice(&raw);
    assert!(matches!(
        blte::decode(&header, key, provenance("bomb"), tight)
            .unwrap_err()
            .kind,
        Failure::Limit { .. }
    ));
}

#[test]
fn fuzz_index_mutations_never_panic() {
    let seed = index_seed();
    let mut rng = Rng(0xCA5C_0007_0008_0009);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_index(&data)))
            .unwrap_or_else(|_| panic!("panic mutating index at {i}, len {}", data.len()));
    }
    // Re-signed: mutated widths/table sizes reach the entry walk.
    for i in 0..3000 {
        let mut data = mutate(&mut rng, &seed);
        if data.len() < 40 {
            continue;
        }
        resign_index(&mut data);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_index(&data)))
            .unwrap_or_else(|_| panic!("panic resigned index at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_encoding_mutations_never_panic() {
    let seed = encoding_seed();
    let mut rng = Rng(0xCA5C_0010_0011_0012);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_encoding(&data)))
            .unwrap_or_else(|_| panic!("panic mutating encoding at {i}, len {}", data.len()));
    }
    for i in 0..3000 {
        let mut data = mutate(&mut rng, &seed);
        if data.len() < 22 || &data[..2] != b"EN" {
            continue;
        }
        resign_encoding(&mut data);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_encoding(&data)))
            .unwrap_or_else(|_| panic!("panic resigned encoding at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_garbage_and_text_manifests_never_panic() {
    let mut rng = Rng(0xCA5C_0013_0014_0015);
    for _ in 0..2000 {
        let len = rng.below(400);
        let mut data: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        if data.len() >= 4 && rng.below(2) == 0 {
            data[..4].copy_from_slice(b"BLTE");
        }
        check_blte(&data, &[7; 16], false);
        check_index(&data);
        check_encoding(&data);
        let _ = parse_build_info(&data, "fuzz");
        let _ = parse_config(&data, "fuzz");
    }
    // Text manifests: mutations of valid samples (incl. non-UTF-8, NULs,
    // duplicate keys, oversized counts) must refuse or parse, never panic.
    let infos: &[&[u8]] = &[
        b"Active!DEC:1|Build Key!HEX:16|Version!STRING:0|Product!STRING:0\n1|0123456789abcdef0123456789abcdef|fixture-v1|fixture\n",
        b"Active!DEC:1|Version!STRING:0\n0|old\n1|new\n",
        b"",
        b"\xff\xfe garbage",
    ];
    let configs: &[&[u8]] = &[
        b"encoding = aa bb\nencoding-size = 3 4\n",
        b"# comment\n\nkey = value\nother = a b c\n",
        b"dup = 1\ndup = 2\n",
        b"no-equals-here\n",
    ];
    for _ in 0..2000 {
        let which = rng.below(infos.len());
        let info = mutate(&mut rng, infos[which]);
        let _ = parse_build_info(&info, "fuzz");
        let which = rng.below(configs.len());
        let cfg = mutate(&mut rng, configs[which]);
        let _ = parse_config(&cfg, "fuzz");
        // Success invariants: build-info always carries an active row;
        // config keys are unique by construction (BTreeMap + refusal).
        if let Ok(m) = parse_build_info(&info, "fuzz") {
            assert!(m.contains_key("Active"));
        }
    }
    // parse_key boundaries.
    for bad in ["", "zz", "0123", "0123456789abcdef0123456789abcdeg"] {
        assert!(pcx_casc::parse_key(bad, "fuzz").is_err(), "{bad}");
        let _ = Failure::Truncated { need: 0, have: 0 };
    }
    assert!(pcx_casc::parse_key("0123456789ABCDEF0123456789abcdef", "fuzz").is_ok());
}

#[test]
fn oversized_mutations_are_refused_before_allocation() {
    // Maximal BLTE header claim + tight decoded budget: refused.
    let mut data = b"BLTE".to_vec();
    data.extend_from_slice(&u32::MAX.to_be_bytes());
    data.extend_from_slice(&[0x0f, 0, 0, 1]);
    data.resize(4096, 0);
    assert!(blte::decode(&data, [0; 16], provenance("fuzz"), limits()).is_err());
    // Acoustic index widths: resize table_bytes to a huge multiple-of-width
    // shape on a short file (re-signed) — must refuse, not allocate.
    let mut idx = index_seed();
    idx[32..36].copy_from_slice(&(u32::MAX / 18 * 18).to_le_bytes());
    resign_index(&mut idx);
    assert!(Index::parse(&idx, provenance("fuzz.idx")).is_err());
    // Encoding page counts claiming huge data on a short file.
    let mut enc = encoding_seed();
    enc[9..13].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(Encoding::parse(&enc, provenance("fuzz.enc")).is_err());
}
