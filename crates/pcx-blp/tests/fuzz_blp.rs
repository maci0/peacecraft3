//! Deterministic seeded-mutation fuzz harness for the BLP texture surface.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (built
//! below from the documented header layout; no original assets). Mutations
//! cover header words (magic/content/dimensions/mip tables), palette spans
//! and JPEG framing, and every public entry point is driven.
//!
//! Invariants asserted per iteration:
//! * no panic on arbitrary bytes;
//! * `decode` success implies `len == width*height*4` (checked arithmetic
//!   in the test, so an overflowing size cannot masquerade as success) and
//!   `len <= MAX_DECODED_RGBA_BYTES`;
//! * `decode_mip` success implies `len == mip_w*mip_h*4` for that mip;
//! * `Header::parse` success implies `mip_count() <= MAX_MIPS` and framing
//!   helpers (`palette_entry_count`, `Framing::of`) never wrap;
//! * `decode_mip`/`decode_jpeg_with_limit` refuse over-budget dimensions
//!   before allocation (asserted via the deterministic oversized cases).

use pcx_blp::{
    Error, Framing, Header, MAX_DECODED_RGBA_BYTES, MAX_MIPS, bytes_per_pixel, decode, decode_jpeg,
    decode_jpeg_with_limit, decode_mip, jpeg_header, mip_bytes, palette, palette_entry_count,
};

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
}

/// Direct (palettised) BLP1 seed: 2x2, palette entry + index/alpha planes.
/// Layout per module docs: magic, content=1, w/h, mip tables at 0x1C/0x5C,
/// palette at 0x9C, mip0 at 0xA0.
fn direct_seed() -> Vec<u8> {
    let mut b = vec![0u8; 0xA0 + 8];
    b[..4].copy_from_slice(b"BLP1");
    let put = |b: &mut [u8], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(&mut b, 0x04, 1); // content: direct
    put(&mut b, 0x08, 8); // alpha bits
    put(&mut b, 0x0C, 2); // width
    put(&mut b, 0x10, 2); // height
    put(&mut b, 0x14, 3); // picture type
    put(&mut b, 0x18, 1); // has mipmaps
    put(&mut b, 0x1C, 0xA0); // mip0 offset
    put(&mut b, 0x5C, 8); // mip0 size: 2x2 indices + 2x2 alpha
    b[0x9C..0xA0].copy_from_slice(&[10, 20, 30, 0]); // BGRA palette[0]
    b[0xA0..0xA8].copy_from_slice(&[0, 0, 0, 0, 255, 128, 64, 32]);
    b
}

/// 8x8 RGB JPEG split as BLP stores it: shared header at 0xA0 (through the
/// SOS segment), scan data as mip0. Synthetic encoder output, embedded as
/// bytes so the seed needs no external fixture.
const JPEG_HEADER: &[u8] = &[
    255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 2, 0, 0, 1, 0, 1, 0, 0, 255, 254, 0, 16, 76,
    97, 118, 99, 54, 48, 46, 51, 49, 46, 49, 48, 50, 0, 255, 219, 0, 67, 0, 8, 4, 4, 4, 4, 4, 5, 5,
    5, 5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 7, 7, 7, 8, 8, 8, 7, 7, 7, 6, 6, 7, 7, 8, 8,
    8, 8, 9, 9, 9, 8, 8, 8, 8, 9, 9, 10, 10, 10, 12, 12, 11, 11, 14, 14, 14, 17, 17, 20, 255, 196,
    0, 76, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 6, 7, 16, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 17, 1, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 192, 0, 17, 8, 0, 8, 0, 8, 3, 1, 34, 0, 2, 17,
    0, 3, 17, 0, 255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0,
];
const JPEG_BODY: &[u8] = &[139, 0, 81, 127, 127, 255, 217];

fn jpeg_seed() -> Vec<u8> {
    let mip0 = (0xA0 + JPEG_HEADER.len()) as u32;
    let mut b = vec![0u8; mip0 as usize + JPEG_BODY.len()];
    b[..4].copy_from_slice(b"BLP1");
    let put = |b: &mut [u8], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(&mut b, 0x04, 0); // content: JPEG
    put(&mut b, 0x08, 8);
    put(&mut b, 0x0C, 8);
    put(&mut b, 0x10, 8);
    put(&mut b, 0x14, 3);
    put(&mut b, 0x18, 0);
    put(&mut b, 0x1C, mip0);
    put(&mut b, 0x5C, JPEG_BODY.len() as u32);
    put(&mut b, 0x9C, JPEG_HEADER.len() as u32);
    b[0xA0..0xA0 + JPEG_HEADER.len()].copy_from_slice(JPEG_HEADER);
    b[mip0 as usize..].copy_from_slice(JPEG_BODY);
    b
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
                let at = rng.below(data.len() - 3);
                let word = match rng.below(7) {
                    0 => 0,
                    1 => u32::MAX,
                    2 => 1,
                    3 => 0x9C,
                    4 => 0xA0,
                    5 => 4096,
                    _ => rng.next() as u32,
                };
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            5 if data.len() >= 4 => {
                // Magic/content-targeted writes keep deeper paths reachable.
                let at = [0usize, 4, 0x0C, 0x10, 0x1C, 0x5C][rng.below(6)];
                if at + 4 <= data.len() {
                    data[at..at + 4].copy_from_slice(&(rng.next() as u32).to_le_bytes());
                }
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

fn expected_rgba(w: u32, h: u32) -> Option<usize> {
    (w as usize).checked_mul(h as usize)?.checked_mul(4)
}

fn check(data: &[u8]) {
    let Ok(h) = Header::parse(data) else {
        // decode must agree: unparseable header => decode refuses.
        assert!(
            decode(data).is_err(),
            "decode succeeded with unparseable header"
        );
        return;
    };
    assert!(h.mip_count() <= MAX_MIPS);
    // Framing helpers must not panic or wrap on any parsed header.
    let f = Framing::of(data, &h);
    let _ = f.sums();
    let _ = f.palette_is_whole_entries();
    let _ = f.jpeg_gap_is_padding(data);
    let _ = palette_entry_count(&h);
    let _ = palette(data, &h);
    let _ = jpeg_header(data, &h);
    for index in [0usize, 1, 7, 15, 16, usize::MAX] {
        let _ = mip_bytes(data, &h, index);
        let _ = bytes_per_pixel(data, &h, index);
        let _ = h.mip_encoding(data, index);
        let _ = h.mip_size(index);
        if let Ok(px) = decode_mip(data, &h, index) {
            let (w, hh) = h.mip_size(index);
            assert_eq!(Some(px.len()), expected_rgba(w, hh), "mip {index} size");
            assert!(px.len() <= MAX_DECODED_RGBA_BYTES);
        }
        let limit = [0usize, 64, 4096, MAX_DECODED_RGBA_BYTES][index % 4];
        if let Ok(px) = decode_jpeg_with_limit(data, &h, index, limit) {
            assert!(px.len() <= limit, "jpeg decode exceeded limit {limit}");
            let (w, hh) = h.mip_size(index);
            assert_eq!(Some(px.len()), expected_rgba(w, hh), "jpeg mip {index}");
        }
    }
    if let Ok((h2, px)) = decode(data) {
        assert_eq!(h2.width, h.width);
        assert_eq!(h2.height, h.height);
        assert_eq!(
            Some(px.len()),
            expected_rgba(h.width, h.height),
            "decode size"
        );
        assert!(px.len() <= MAX_DECODED_RGBA_BYTES);
    }
    let _ = decode_jpeg(data, &h, 0);
}

#[test]
fn seeds_decode_to_documented_shapes() {
    // Pin the seeds themselves: a seed that stopped decoding would silently
    // neuter every mutation below.
    let (h, px) = decode(&direct_seed()).expect("direct seed decodes");
    assert_eq!((h.width, h.height), (2, 2));
    assert_eq!(px.len(), 16);
    let (h, px) = decode(&jpeg_seed()).expect("jpeg seed decodes");
    assert_eq!((h.width, h.height), (8, 8));
    assert_eq!(px.len(), 8 * 8 * 4);
}

#[test]
fn fuzz_direct_mutations_never_panic_and_keep_shapes() {
    let seed = direct_seed();
    let mut rng = Rng(0xB1B0_0001_0002_0003);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&data)))
            .unwrap_or_else(|_| panic!("panic mutating direct seed at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_jpeg_mutations_never_panic_and_keep_shapes() {
    let seed = jpeg_seed();
    let mut rng = Rng(0xCAFE_0002_0003_0004);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&data)))
            .unwrap_or_else(|_| panic!("panic mutating jpeg seed at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_garbage_and_header_word_grid_never_panic() {
    let mut rng = Rng(0x0000_0001_0002_0003);
    for i in 0..2000 {
        let len = rng.below(400);
        let mut data: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        if i % 2 == 0 && data.len() >= 4 {
            data[..4].copy_from_slice(match rng.below(3) {
                0 => b"BLP0",
                1 => b"BLP1",
                _ => b"BLP2",
            });
        }
        check(&data);
    }
    // Systematic word grid over the fields that size allocations.
    let words = [0u32, 1, 2, 0x7FFF_FFFF, 0x8000_0000, u32::MAX, 4096, 16384];
    let mut rng = Rng(0x600D_0005_0006_0007);
    for &w in &words {
        for &hh in &words {
            for &off in &[0u32, 0x9C, 0xA0, u32::MAX] {
                let mut data = direct_seed();
                data[0x0C..0x10].copy_from_slice(&w.to_le_bytes());
                data[0x10..0x14].copy_from_slice(&hh.to_le_bytes());
                data[0x1C..0x20].copy_from_slice(&off.to_le_bytes());
                let _ = mutate(&mut rng, &data);
                check(&data);
                // And via a hand-built header (bypasses parse limits).
                if let Ok(mut h) = Header::parse(&direct_seed()) {
                    h.width = w;
                    h.height = hh;
                    h.mip_offsets[0] = off;
                    match decode_mip(&data, &h, 0) {
                        Ok(px) => assert!(px.len() <= MAX_DECODED_RGBA_BYTES),
                        Err(Error::Unsupported(_)) => {}
                        Err(_) => {}
                    }
                }
            }
        }
    }
}

#[test]
fn oversized_dimensions_are_refused_before_allocation() {
    // Direct path: the mip-size/bpp check refuses shapes the payload cannot
    // be, whatever the claimed dimensions; either refusal is acceptable,
    // allocation is not (the Ok arm would need a MAX-sized buffer).
    let mut h = Header::parse(&direct_seed()).unwrap();
    h.width = 8192;
    h.height = 8192;
    assert!(decode_mip(&direct_seed(), &h, 0).is_err());
    // JPEG path: the RGBA budget refuses before any jpeg decode.
    h.content = 0;
    assert!(matches!(
        decode_jpeg(&direct_seed(), &h, 0),
        Err(Error::Unsupported(_))
    ));
    h.width = u32::MAX;
    h.height = u32::MAX;
    assert!(decode_jpeg(&direct_seed(), &h, 0).is_err());
    assert!(decode_mip(&direct_seed(), &h, 0).is_err());
}
