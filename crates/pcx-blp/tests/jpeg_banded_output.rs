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
    // The pool must actually be live with the requested width, not a
    // silent one-thread fallback: broadcast runs once on every pool
    // thread and reports its index, so a degenerate pool fails here
    // instead of comparing the one-thread code with itself.
    let mut seen: Vec<usize> = pool.broadcast(|ctx| ctx.index());
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(
        seen.len(),
        threads,
        "pool of {threads} threads ran on {} distinct threads",
        seen.len()
    );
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
        // Fewer output rows than bands: width alone clears the
        // decoder's threshold, so these take the banded path with
        // 2 and 1 rows to split over 4 threads.
        (GRAD_200X2, 200, 2),
        (GRAD_200X1, 200, 1),
        // Subsampled chroma (4:2:0 = 2x2 luma, 4:2:2 = 2x1 luma):
        // the banded IDCT rows and the parallel upsample split on the
        // sampled-row pitch, not the output-row pitch, so a band
        // starting one sampled row late still changes bytes here
        // while the 1x1 fixtures above would not catch it. The odd
        // 201x199 size also exercises the short last MCU row.
        (GRAD_200X200_420, 200, 200),
        (GRAD_201X199_420, 201, 199),
        (GRAD_200X200_422, 200, 200),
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

    // Banded: two threads (an in-between core count) and four threads
    // split the row bands. Every byte must match the one-thread
    // reference — an unwritten or late row differs.
    for threads in [2usize, 4] {
        for ((blp, w, h), want) in cases.iter().zip(&reference) {
            let banded = decode_in_pool(blp, threads);
            assert_eq!(
                &banded, want,
                "banded ({threads} threads) vs one-thread at {w}x{h}"
            );
        }
    }

    // A repeat banded decode must be deterministic too: completion
    // order must not leak into the output.
    for ((blp, w, h), want) in cases.iter().zip(&reference) {
        let again = decode_in_pool(blp, 4);
        assert_eq!(&again, want, "repeat banded decode at {w}x{h}");
    }
}
