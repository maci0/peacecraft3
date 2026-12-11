//! Banded (rayon) JPEG decode must reproduce the one-thread bytes exactly.
//!
//! `pcx_blp::decode_jpeg` always builds `jpeg-decoder` with its `rayon`
//! feature (see `crates/pcx-blp/Cargo.toml`), so images over the
//! decoder's 128*128 heuristic threshold are decoded by worker bands
//! over rows (`append_rows`) and over output rows
//! (`compute_image_parallel`). Decoded pixels are an exact output: the
//! platform-independent integer IDCT is pinned because architecture
//! specific transforms must not change pixels (see
//! `vendor/jpeg-decoder/PATCHES.md`), and the same bytes must come out
//! however the bands are scheduled.
//!
//! No earlier test pinned banded == one-thread at the public API: the
//! only JPEG fixtures decoded a 2x1 grayscale image, far below the
//! threshold, so the banded path never ran in a test at all.
//!
//! The 200x200 and 129x131 cases sit above the decoder's parallelism
//! threshold (`width * width > 128 * 128` as written in
//! `select_worker`), so they take the banded path when the installed
//! pool has more than one thread; a band starting one row late or an
//! unwritten row changes those bytes. The 64x64 and 127x127 cases stay
//! on the immediate path and pin that the one-thread reference itself
//! is stable.
//!
//! The one-thread side is not `RAYON_NUM_THREADS=1` (rayon's global
//! pool reads that once, and this crate forbids the unsafe `set_var`):
//! it is an explicit one-thread rayon pool installed for the decode,
//! which `compute_image_parallel` and `append_rows` both honour.
//! A custom pool also proves the banded path ran: with 4 threads the
//! 200-row image is split by `par_chunks_mut(..).with_max_len(1)`.

mod jpeg_lane_fixtures;

use jpeg_lane_fixtures::*;

fn decode_in_pool(blp: &[u8], threads: usize) -> Vec<u8> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap();
    let header = pcx_blp::Header::parse(blp).unwrap();
    pool.install(|| pcx_blp::decode_jpeg(blp, &header, 0).unwrap())
}

#[test]
fn banded_jpeg_decode_matches_one_thread_bytes_at_every_size() {
    let cases: &[(&[u8], u32, u32)] = &[
        (GRAD_64X64, 64, 64),
        (GRAD_127X127, 127, 127),
        (GRAD_200X200, 200, 200),
        (GRAD_129X131, 129, 131),
    ];
    // One-thread reference: an explicit single-thread pool. The banded
    // code still runs, but every band lands on one thread.
    let reference: Vec<Vec<u8>> = cases
        .iter()
        .map(|(blp, _, _)| decode_in_pool(blp, 1))
        .collect();
    for ((_, w, h), bytes) in cases.iter().zip(&reference) {
        assert_eq!(bytes.len(), (*w as usize) * (*h as usize) * 4, "{w}x{h}");
        assert!(
            bytes.iter().any(|&b| b != 0),
            "{w}x{h} reference decoded to all zeros"
        );
    }

    // Banded: four threads split the row bands. Every byte must match
    // the one-thread reference — an unwritten or late row differs.
    for ((blp, w, h), want) in cases.iter().zip(&reference) {
        let banded = decode_in_pool(blp, 4);
        assert_eq!(&banded, want, "banded vs one-thread at {w}x{h}");
    }

    // A repeat banded decode must be deterministic too: completion
    // order must not leak into the output.
    for ((blp, w, h), want) in cases.iter().zip(&reference) {
        let again = decode_in_pool(blp, 4);
        assert_eq!(&again, want, "repeat banded decode at {w}x{h}");
    }
}
