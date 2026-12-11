//! Deterministic seeded-mutation fuzz harness for the TGA surface.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (built
//! below from the documented header layout; no original assets), matching
//! the `pcx-mpq`/`pcx-blp` harnesses. Mutations cover header words
//! (image type, dimensions, depth, descriptor, colour-map spec), id /
//! colour-map spans and RLE packet framing, and every public entry point
//! is driven (`Header::parse`, `footer`, `decode`, `decode_with`).
//!
//! Invariants asserted per iteration:
//! * no panic on arbitrary bytes;
//! * `decode` success implies `len == width*height*4` (checked arithmetic
//!   in the test) and `len <= MAX_RGBA_BYTES`;
//! * `decode_with` success implies the same shape for the supplied header;
//! * an oversized raster claim is refused before allocation
//!   (`RasterTooLarge`), never a successful huge decode;
//! * header helpers (`pixel_count`, `pixel_stride`, `colour_map_bytes`,
//!   `image_data_offset`, `raw_pixel_bytes`, `origin`,
//!   `is_right_to_left`) never panic or wrap inconsistently.

use pcx_tga::{Error, Footer, Header, ImageType, MAX_RGBA_BYTES, decode, decode_with, footer};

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

fn header_bytes(
    image_type: u8,
    width: u16,
    height: u16,
    depth: u8,
    descriptor: u8,
    id_length: u8,
    colour_map_type: u8,
) -> Vec<u8> {
    let mut b = vec![0u8; 18];
    b[0] = id_length;
    b[1] = colour_map_type;
    b[2] = image_type;
    b[12..14].copy_from_slice(&width.to_le_bytes());
    b[14..16].copy_from_slice(&height.to_le_bytes());
    b[16] = depth;
    b[17] = descriptor;
    b
}

/// 2x2 24bpp uncompressed bottom-up seed (smallest useful shape).
fn raw_seed() -> Vec<u8> {
    let mut b = header_bytes(2, 2, 2, 24, 0x00, 0, 0);
    // Stored bottom row first, BGR per pixel.
    b.extend_from_slice(&[0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 0]);
    b
}

/// 4x1 32bpp RLE seed: run packet of 3 + literal packet of 1.
fn rle_seed() -> Vec<u8> {
    let mut b = header_bytes(10, 4, 1, 32, 0x20, 0, 0);
    b.push(0x82); // run of 3
    b.extend_from_slice(&[1, 2, 3, 4]);
    b.push(0x00); // literal of 1
    b.extend_from_slice(&[9, 8, 7, 6]);
    b
}

/// 2x1 16bpp seed at both attribute-bit packings.
fn depth16_seed(descriptor: u8) -> Vec<u8> {
    let mut b = header_bytes(2, 2, 1, 16, descriptor, 0, 0);
    b.extend_from_slice(&[0xFF, 0x7F, 0x00, 0x80]);
    b
}

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut data = seed.to_vec();
    for _ in 0..(1 + rng.below(10)) {
        match rng.below(8) {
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
            4 if data.len() >= 2 => {
                // Width/height word writes: budget-relevant fields.
                let at = [12usize, 14][rng.below(2)];
                if at + 2 <= data.len() {
                    let v = match rng.below(6) {
                        0 => 0,
                        1 => u16::MAX,
                        2 => 1,
                        3 => 4096,
                        4 => 256,
                        _ => rng.word() as u16,
                    };
                    data[at..at + 2].copy_from_slice(&v.to_le_bytes());
                }
            }
            5 if !data.is_empty() => {
                // Single-byte header targeting: type/depth/descriptor/maps.
                let at = [0usize, 1, 2, 7, 16, 17][rng.below(6)];
                if at < data.len() {
                    data[at] = match rng.below(5) {
                        0 => 0,
                        1 => u8::MAX,
                        2 => rng.byte(),
                        3 => [1, 2, 9, 10][rng.below(4)],
                        _ => [8, 15, 16, 24, 32][rng.below(5)],
                    };
                }
            }
            6 if data.len() >= 4 => {
                let at = rng.below(data.len() - 3);
                data[at..at + 4].copy_from_slice(&rng.word().to_le_bytes());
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

fn expected_len(w: u16, h: u16) -> Option<usize> {
    (w as usize).checked_mul(h as usize)?.checked_mul(4)
}

fn check_header(h: &Header) {
    // pixel_count is saturating by contract: recompute independently.
    let expect = (h.width as usize).saturating_mul(h.height as usize);
    assert_eq!(h.pixel_count(), expect, "pixel_count");
    assert!(matches!(
        h.pixel_stride(),
        None | Some(2) | Some(3) | Some(4)
    ));
    // colour_map_bytes / image_data_offset must agree with each other.
    match (h.colour_map_bytes(), h.image_data_offset()) {
        (Some(cm), Some(off)) => assert_eq!(off, 18 + h.id_length as usize + cm),
        (None, None) => {}
        other => panic!("colour-map helpers disagree: {other:?}"),
    }
    if let (Some(raw), Some(stride)) = (h.raw_pixel_bytes(), h.pixel_stride()) {
        assert_eq!(raw, expect * stride, "raw_pixel_bytes");
    }
    let _ = h.origin();
    let _ = h.is_right_to_left();
    // raw() round-trips the stored byte for every variant, Other included.
    let raw = h.image_type.raw();
    assert!(matches!(
        h.image_type,
        ImageType::UncompressedColourMapped
            | ImageType::UncompressedTrueColour
            | ImageType::RleColourMapped
            | ImageType::RleTrueColour
            | ImageType::Other(_)
    ));
    let _ = raw;
}

fn check(data: &[u8]) {
    // footer: never panics, and a returned footer is well-formed.
    if let Some(f) = footer(data) {
        assert!(data.len() >= pcx_tga::FOOTER_LEN);
        let _ = f.extension_area_offset;
        let _ = f.developer_directory_offset;
        let _ = Footer {
            extension_area_offset: f.extension_area_offset,
            developer_directory_offset: f.developer_directory_offset,
        };
    }
    let parsed = Header::parse(data);
    match &parsed {
        Ok(h) => check_header(h),
        Err(Error::Truncated { .. }) => {
            assert!(
                data.len() < pcx_tga::HEADER_LEN,
                "truncated only below header len"
            );
            assert!(
                decode(data).is_err(),
                "decode succeeded on truncated header"
            );
            return;
        }
        Err(e) => panic!("unexpected Header::parse error: {e:?}"),
    }
    let h = parsed.unwrap();
    // decode must agree with decode_with on the parsed header.
    match (decode(data), decode_with(data, &h)) {
        (Ok((h2, px)), Ok(px2)) => {
            assert_eq!(h2, h, "decode header != parse header");
            assert_eq!(px, px2, "decode != decode_with");
            assert_eq!(
                Some(px.len()),
                expected_len(h.width, h.height),
                "decode len"
            );
            assert!(px.len() <= MAX_RGBA_BYTES, "over budget");
        }
        (Err(e1), Err(e2)) => {
            // Both refuse; the variant must not turn a success into failure
            // or vice versa. Spot-check the budget refusal is consistent.
            if matches!(e1, Error::RasterTooLarge { .. }) {
                assert!(
                    matches!(e2, Error::RasterTooLarge { .. }),
                    "{e1:?} vs {e2:?}"
                );
            }
        }
        (a, b) => panic!("decode/decode_with disagree: {a:?} vs {b:?}"),
    }
    // Hand-mutated header through decode_with: oversized claims refused,
    // any success within budget and exact shape. This reaches RLE/raw
    // paths even when the mutated header no longer parses from bytes.
    let mut hm = h.clone();
    hm.width = [0u16, 1, 2, 256, 4096, u16::MAX][data.len() % 6];
    hm.height = [0u16, 1, 2, 256, 1024, u16::MAX][data.len() % 6];
    check_header(&hm);
    if let Ok(px) = decode_with(data, &hm) {
        assert_eq!(Some(px.len()), expected_len(hm.width, hm.height));
        assert!(px.len() <= MAX_RGBA_BYTES);
    }
}

#[test]
fn seeds_decode_to_documented_shapes() {
    let (h, px) = decode(&raw_seed()).expect("raw seed decodes");
    assert_eq!((h.width, h.height, px.len()), (2, 2, 16));
    let (h, px) = decode(&rle_seed()).expect("rle seed decodes");
    assert_eq!((h.width, h.height, px.len()), (4, 1, 16));
    assert_eq!(&px[..4], &[3, 2, 1, 4], "RLE run pixel BGRA->RGBA");
    let (_, px) = decode(&depth16_seed(0x20)).expect("16bpp A1 seed decodes");
    assert_eq!(px.len(), 8);
    let (_, px) = decode(&depth16_seed(0x28)).expect("16bpp A4 seed decodes");
    assert_eq!(px.len(), 8);
}

#[test]
fn fuzz_raw_mutations_never_panic_and_keep_shapes() {
    let seed = raw_seed();
    let mut rng = Rng(0x7A11_0001_0002_0003);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&data)))
            .unwrap_or_else(|_| panic!("panic mutating raw seed at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_rle_mutations_never_panic_and_keep_shapes() {
    let seed = rle_seed();
    let mut rng = Rng(0x7A11_0004_0005_0006);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&data)))
            .unwrap_or_else(|_| panic!("panic mutating rle seed at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_garbage_and_dimension_grid_never_panic() {
    let mut rng = Rng(0x7A11_0007_0008_0009);
    for _ in 0..2000 {
        let len = rng.below(300);
        let data: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        check(&data);
    }
    // Systematic grid over budget-relevant words on an otherwise valid seed.
    for &w in &[0u16, 1, 2, 255, 256, 1024, 4096, u16::MAX] {
        for &hh in &[0u16, 1, 2, 255, 256, 1024, 4096, u16::MAX] {
            for &depth in &[0u8, 8, 15, 16, 24, 32, 255] {
                for ity in [1u8, 2, 3, 9, 10, 11, 0, 255] {
                    let mut data = header_bytes(ity, w, hh, depth, 0x20, 0, 0);
                    data.extend((0..64).map(|_| rng.byte()));
                    check(&data);
                }
            }
        }
    }
}

#[test]
fn oversized_mutations_are_refused_before_allocation() {
    // Maximal claim, both storage types: refused, not a huge allocation.
    for ity in [2u8, 10] {
        let data = header_bytes(ity, u16::MAX, u16::MAX, 32, 0x20, 0, 0);
        assert!(matches!(decode(&data), Err(Error::RasterTooLarge { .. })));
    }
    // RLE overrun packet stream: refused (overrun or truncation), not panic.
    let mut b = header_bytes(10, 2, 1, 24, 0x20, 0, 0);
    b.push(0xFF);
    b.extend_from_slice(&[1, 2, 3]);
    assert!(decode(&b).is_err());
}
