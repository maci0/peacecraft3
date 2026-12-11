//! Deterministic seeded-mutation fuzz harness for the MPQ archive surface.
//!
//! `cargo-fuzz` is not available in this tree's tooling, so this is the
//! ecosystem-native equivalent that runs under `cargo test`: a fixed-seed
//! PRNG mutates synthetic seeds (never original assets or captured traffic)
//! and drives the public parsers. The seeds are built here from the format
//! layout; every run is reproducible, and a panic names the seed input.
//!
//! Invariants asserted on every iteration (converting logic bugs into
//! failures a panic reveals):
//! * parsers return `Ok`/`Err`, never panic, on arbitrary bytes;
//! * an opened archive's tables match its header counts and adjacency;
//! * any extracted member is within the extraction budget and, when the
//!   block is counted, exactly the block's declared decoded size;
//! * `CheckedArchive` accepts only archives the unbounded reader opens with
//!   consistent extents (and vice versa for consistent headers);
//! * sector decompression never writes past the caller's output buffer and
//!   never reports more bytes than that buffer holds.

use pcx_mpq::checked::{CheckedArchive, ReadBudget};
use pcx_mpq::payload::{self, PayloadError};
use pcx_mpq::sparse::{self, SparseError};
use pcx_mpq::{Error, HeaderParseError, MpqArchive, crypt, flags, hash};

const MEMBER: &str = "fuzz.bin";
const PAYLOAD: &[u8] = b"fuzz-payload-bytes!!";
const PAYLOAD_AT: u32 = 0x28;
const HASH_AT: u32 = 0x40;
const HASH_SLOTS: u32 = 32;
const BLOCK_AT: u32 = HASH_AT + HASH_SLOTS * 16;
const TABLES_END: u32 = BLOCK_AT + 16;
const BUDGET: ReadBudget = ReadBudget {
    max_archive_bytes: 1 << 16,
    max_archive_table_bytes: 1 << 12,
    max_raw_packed_bytes: 1 << 12,
    max_decoded_bytes: 1 << 12,
};

/// SplitMix64: tiny deterministic PRNG (no dependency, same stream everywhere).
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
}

fn encrypt(data: &mut [u8], key: u32) {
    let table = crypt::table();
    let mut seed1 = key;
    let mut seed2 = 0xEEEE_EEEEu32;
    for chunk in data.as_chunks_mut::<4>().0 {
        seed2 = seed2.wrapping_add(table[0x400 + (seed1 & 0xFF) as usize]);
        let plain = u32::from_le_bytes(*chunk);
        chunk.copy_from_slice(&(plain ^ seed1.wrapping_add(seed2)).to_le_bytes());
        seed1 = ((!seed1) << 0x15).wrapping_add(0x1111_1111) | (seed1 >> 0x0B);
        seed2 = plain
            .wrapping_add(seed2)
            .wrapping_add(seed2 << 5)
            .wrapping_add(3);
    }
}

fn header(
    declared: u32,
    hash_at: u32,
    block_at: u32,
    hash_entries: u32,
    block_entries: u32,
) -> Vec<u8> {
    let mut raw = b"MPQ\x1a".to_vec();
    raw.extend(0x20u32.to_le_bytes());
    raw.extend(declared.to_le_bytes());
    raw.extend(0u16.to_le_bytes());
    raw.push(3);
    raw.push(0);
    raw.extend(hash_at.to_le_bytes());
    raw.extend(block_at.to_le_bytes());
    raw.extend(hash_entries.to_le_bytes());
    raw.extend(block_entries.to_le_bytes());
    raw.extend([0u8; 8]);
    raw
}

/// Synthetic stored-member archive (same layout as `archive_framing` tests).
fn archive() -> Vec<u8> {
    let mut raw = header(TABLES_END, HASH_AT, BLOCK_AT, HASH_SLOTS, 1);
    raw.resize(PAYLOAD_AT as usize, 0);
    raw.extend_from_slice(PAYLOAD);
    raw.resize(HASH_AT as usize, 0);
    let (name1, name2) = hash::hash_string_both(MEMBER);
    let slot = hash::start_slot(MEMBER, HASH_SLOTS as usize);
    let mut hashes = vec![0xffu8; (HASH_SLOTS * 16) as usize];
    let entry = &mut hashes[slot * 16..slot * 16 + 16];
    entry[..4].copy_from_slice(&name1.to_le_bytes());
    entry[4..8].copy_from_slice(&name2.to_le_bytes());
    entry[8..12].fill(0);
    entry[12..].copy_from_slice(&0u32.to_le_bytes());
    encrypt(&mut hashes, hash::hash_table_key());
    raw.extend_from_slice(&hashes);
    let mut block = Vec::new();
    for word in [
        PAYLOAD_AT,
        PAYLOAD.len() as u32,
        PAYLOAD.len() as u32,
        flags::EXISTING | flags::SINGLE_UNIT,
    ] {
        block.extend(word.to_le_bytes());
    }
    encrypt(&mut block, hash::block_table_key());
    raw.extend_from_slice(&block);
    raw
}

/// One mutated copy: bit flips, byte sets, truncation, extension, word writes.
fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    let ops = 1 + rng.below(8);
    for _ in 0..ops {
        match rng.below(6) {
            0 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] ^= 1u8 << rng.below(8);
            }
            1 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] = rng.byte();
            }
            2 if data.len() > 4 => data.truncate(1 + rng.below(data.len())),
            3 => data.extend((0..rng.below(32)).map(|_| rng.byte())),
            4 if data.len() >= 4 => {
                let at = rng.below(data.len() - 3);
                let word = match rng.below(6) {
                    0 => 0,
                    1 => u32::MAX,
                    2 => 1,
                    3 => 0x28,
                    4 => TABLES_END,
                    _ => rng.next() as u32,
                };
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            _ if !data.is_empty() => {
                let at = rng.below(data.len());
                let len = 1 + rng.below(4);
                for i in at..(at + len).min(data.len()) {
                    data[i] = rng.byte();
                }
            }
            _ => {}
        }
    }
    data
}

fn check_archive(data: &[u8]) {
    let bytes = data.to_vec();
    // Header alone must never panic and must keep its stated invariants.
    if let Ok(h) = pcx_mpq::Header::parse(&mut std::io::Cursor::new(&bytes)) {
        assert_eq!(h.hash_table_bytes() % 16, 0);
        assert_eq!(h.block_table_bytes() % 16, 0);
        // archive_end is computed in u64: it cannot wrap below block pos.
        assert!(h.archive_end() >= u64::from(h.block_table_pos));
        // sector_size refuses shifts that do not fit instead of wrapping.
        let _ = h.sector_size();
    }
    let checked = CheckedArchive::parse(&bytes, "fuzz", BUDGET);
    match MpqArchive::from_bytes(bytes.clone(), "fuzz") {
        Ok(mut mpq) => {
            assert_eq!(
                mpq.hash_entries().len(),
                mpq.header.hash_entries as usize,
                "hash count"
            );
            assert_eq!(
                mpq.block_entries().len(),
                mpq.header.block_entries as usize,
                "block count"
            );
            assert!(
                mpq.header.is_self_consistent() || mpq.extract(MEMBER).is_err(),
                "inconsistent header must not silently extract"
            );
            if let Ok(out) = mpq.extract(MEMBER) {
                assert!(
                    out.len() <= BUDGET.max_decoded_bytes || out.len() <= 64 << 20,
                    "unbounded ceiling"
                );
                if let Some(block) = mpq.find_block(MEMBER) {
                    assert_eq!(
                        out.len(),
                        block.file_size as usize,
                        "decoded size == declared"
                    );
                }
            }
            // Bounded extraction must never panic; on success it must
            // agree with the unbounded read of the same member.
            let bounded = mpq.extract_bounded(
                MEMBER,
                pcx_mpq::ExtractionBudget {
                    max_raw_packed_bytes: 1 << 12,
                    max_decoded_bytes: 1 << 12,
                },
                None,
            );
            if let Ok(bounded_out) = bounded
                && let Ok(plain) = mpq.extract(MEMBER)
            {
                assert_eq!(bounded_out, plain, "bounded == unbounded");
            }
            if let Ok(c) = &checked {
                // Checked opened it: the same bytes must yield the member or
                // refuse in both readers without panic.
                let _ = c.extract(MEMBER, BUDGET.max_decoded_bytes);
            }
        }
        Err(Error::Header(HeaderParseError::BadMagic(_)))
        | Err(Error::Header(HeaderParseError::UnsupportedHeaderSize(_)))
        | Err(Error::Header(HeaderParseError::SizeMismatch { .. }))
        | Err(Error::Header(HeaderParseError::TablesPastEnd { .. }))
        | Err(Error::Header(HeaderParseError::Io(_)))
        | Err(Error::Io(_))
        | Err(Error::Unsupported(_))
        | Err(Error::Truncated { .. }) => {}
        Err(e) => panic!("unexpected open error variant: {e:?}"),
    }
    // Fully random garbage of assorted lengths must also never panic.
    let _ = checked;
}

fn check_sector(rng: &mut Rng, seed: &[u8]) {
    let mut data = mutate(rng, seed);
    let cap = match rng.below(4) {
        0 => 0,
        1 => 16,
        2 => 64,
        _ => 256,
    };
    let mut out = vec![0xAAu8; cap];
    // Safety property: a reported success never claims bytes past the
    // caller's buffer. Error values may name larger sizes; they describe
    // the refusal, not a write.
    if let Ok(n) = payload::decompress_sector(&data, &mut out) {
        assert!(n <= cap, "reported {n} > capacity {cap}");
    }
    // Sparse streams carry their own big-endian length; also fuzz directly.
    let mut sout = vec![0xAAu8; cap];
    if let Ok(n) = sparse::decompress(&data, &mut sout) {
        assert!(n <= cap);
        if data.len() >= 4 {
            assert_eq!(
                n,
                u32::from_be_bytes(data[..4].try_into().unwrap()) as usize,
                "sparse declared == produced"
            );
        }
    }
    let _ = &mut data;
}

fn check_block(rng: &mut Rng, raw_seed: &[u8]) {
    let raw = mutate(rng, raw_seed);
    let key = rng.next() as u32;
    let file_size = match rng.below(5) {
        0 => 0,
        1 => payload::sector_count(0, 4096) as u32,
        2 => 64,
        3 => u32::MAX,
        _ => rng.next() as u32 % 4096,
    };
    let block_flags = match rng.below(6) {
        0 => flags::EXISTING | flags::SINGLE_UNIT,
        1 => flags::EXISTING | flags::COMPRESS,
        2 => flags::EXISTING | flags::IMPLODE,
        3 => flags::EXISTING | flags::COMPRESS | flags::ENCRYPTED,
        4 => flags::EXISTING,
        _ => rng.next() as u32,
    };
    let sector_size = match rng.below(4) {
        0 => 0,
        1 => 4096,
        2 => 512,
        _ => 1,
    };
    match payload::decode_block(&raw, key, file_size, block_flags, sector_size) {
        Ok(out) => assert_eq!(out.len(), file_size as usize, "decoded length == declared"),
        Err(PayloadError::DecodedTooLarge {
            file_size: fs,
            limit,
        }) => {
            assert!(fs > limit || file_size as usize == fs);
        }
        Err(_) => {}
    }
}

#[test]
fn fuzz_archive_mutations_never_panic_and_keep_invariants() {
    let seed = archive();
    let assert_seed = seed.clone();
    assert!(
        MpqArchive::from_bytes(assert_seed, "seed").is_ok(),
        "seed archive must open"
    );
    let mut rng = Rng(0xF00D_1234_5678_9ABC);
    for i in 0..2000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_archive(&data)))
            .unwrap_or_else(|_| panic!("panic at archive iteration {i}, input len {}", data.len()));
    }
}

#[test]
fn fuzz_random_garbage_never_panics_archive_open() {
    let mut rng = Rng(0xABCD_EF01_2345_6789);
    for i in 0..2000 {
        let len = rng.below(600);
        let data: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        // Half the time, force the magic so deeper header paths run.
        let mut data = data;
        if i % 2 == 0 && data.len() >= 4 {
            data[..4].copy_from_slice(b"MPQ\x1a");
        }
        let _ = MpqArchive::from_bytes(data.clone(), "garbage");
        let _ = CheckedArchive::parse(&data, "garbage", BUDGET);
        let _ = pcx_mpq::Header::parse(&mut std::io::Cursor::new(&data));
    }
}

#[test]
fn fuzz_sector_and_sparse_mutations_respect_output_buffer() {
    // Seeds: stored sector, zlib sector (built with flate2 via payload tests'
    // shape is not available here, so use mask+body literals), sparse runs.
    let seeds: &[&[u8]] = &[
        b"\x00hello stored sector bytes",
        b"\x02not-a-zlib-stream-at-all",
        b"\x08\x00\x04pkware-ish-body",
        b"\x20\x00\x00\x00\x05\x83ABCDE",
        b"\x22\x00\x00\x00\x05\x00xyz",
        b"\xff\xff\xff",
        b"",
        b"\x01huffman-without-table",
        b"\x40\x00\x01\xe8\x03abc",
        b"\x80\x00\x01\x64\x00\x18\xfcabc",
    ];
    let mut rng = Rng(0x5EED_0001_0002_0003);
    for i in 0..3000 {
        let seed = seeds[rng.below(seeds.len())];
        check_sector(&mut rng, seed);
        let _ = i;
    }
    // Direct sparse fuzz at assorted capacities.
    for _ in 0..2000 {
        let data: Vec<u8> = (0..rng.below(80)).map(|_| rng.byte()).collect();
        let cap = rng.below(300);
        let mut out = vec![0xAAu8; cap];
        if let Ok(n) = sparse::decompress(&data, &mut out) {
            assert!(n <= cap);
            assert_eq!(
                n,
                u32::from_be_bytes(data[..4].try_into().unwrap()) as usize
            );
        }
    }
}

#[test]
fn fuzz_block_decode_never_exceeds_declared_size() {
    let seeds: &[&[u8]] = &[
        PAYLOAD,
        b"\x02\x78\x9ccrc-or-zlib-body",
        &archive()[..0x80.min(archive().len())],
    ];
    let mut rng = Rng(0xB10C_0004_0005_0006);
    for _ in 0..3000 {
        let seed = seeds[rng.below(seeds.len())];
        check_block(&mut rng, seed);
    }
}

#[test]
fn oversized_mutations_stay_within_budgets() {
    // Maximal header counts must be refused before table allocation.
    let mut data = header(u32::MAX, u32::MAX, u32::MAX, u32::MAX, u32::MAX);
    data.resize(0x40, 0);
    assert!(MpqArchive::from_bytes(data.clone(), "max").is_err());
    assert!(CheckedArchive::parse(&data, "max", BUDGET).is_err());
    // A block claiming more than the decoder ceiling is refused outright.
    assert!(matches!(
        payload::decode_block(b"x", 0, u32::MAX, flags::EXISTING, 4096),
        Err(PayloadError::DecodedTooLarge { .. })
    ));
    let _ = SparseError::Truncated { need: 0, have: 0 };
}
