//! MPQ file payload: sector splitting, decryption and decompression.
//!
//! Three facts drive this module, each established by decoding the shipped
//! archives rather than assumed:
//!
//! 1. The file key comes from the hash of the **basename only** (the part after
//!    the last `/` or `\`), using table slice `0x300` — not the `name1`/`name2`
//!    pair used for hash-table lookups. With `FIX_KEY` set it becomes
//!    `(key + block.file_pos) ^ block.file_size`.
//! 2. The sector offset table is decrypted with `file_key - 1`, sector `i` with
//!    `file_key + i`, and a single-unit file with `file_key`.
//! 3. War3 archives are dominated by PKWare implode (`0x08`); zlib (`0x02`) and
//!    bzip2 (`0x10`) also occur.
//!
//! Solved against `war3.mpq`'s `(listfile)`: `hash("(listfile)", 0x300)` with the
//! fixed table is `0x2D2F0A94`, `FIX_KEY` yields `0x47619FC7`, the offset table
//! decrypts with `0x47619FC6`, and all 130 sectors come out type `0x08`.

use crate::crypt::decrypt;
use crate::flags;
use crate::hash;

/// Per-sector compression mask bits.
///
/// Format identifiers, not measured asset values: the mask byte layout comes
/// from the container format (StormLib `SCompression.cpp` at pinned revision
/// `116135c2`) and is independently established by the shipped-table sweeps.
/// `0x12` is an exact LZMA mask, not a bit set: testing it bitwise would also
/// swallow plain ZLIB (`0x02`).
pub const COMPRESSION_HUFFMAN: u8 = 0x01;
pub const COMPRESSION_ZLIB: u8 = 0x02;
pub const COMPRESSION_PKWARE: u8 = 0x08;
pub const COMPRESSION_BZIP2: u8 = 0x10;
pub const COMPRESSION_SPARSE: u8 = 0x20;
pub const COMPRESSION_ADPCM_MONO: u8 = 0x40;
pub const COMPRESSION_ADPCM_STEREO: u8 = 0x80;
pub const COMPRESSION_LZMA: u8 = 0x12;

/// Masks the current sector reader decodes.
pub const SUPPORTED_MASKS: u8 = COMPRESSION_PKWARE
    | COMPRESSION_ZLIB
    | COMPRESSION_HUFFMAN
    | COMPRESSION_ADPCM_MONO
    | COMPRESSION_ADPCM_STEREO;

/// Exact sparse-combined mask the reader admits (ZLIB outer, sparse inner).
pub const COMPRESSION_SPARSE_ZLIB: u8 = COMPRESSION_SPARSE | COMPRESSION_ZLIB;

/// Static taxonomy of a sector mask byte.
///
/// `Supported` covers every non-zero subset of [`SUPPORTED_MASKS`]; whether it
/// decodes on a given call still depends on codec-table availability (see
/// [`needs_codec_tables`]). All other variants are refused before any bytes
/// are produced, preserving the existing [`PayloadError::UnsupportedCompression`]
/// contract. Ordering matters: [`MaskKind::Lzma`] is exact and wins over the
/// `BZIP2` bit it contains, and any sparse bit outside the two admitted exact
/// masks is a [`MaskKind::SparseCombo`] regardless of accompanying bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskKind {
    /// `0x00`: stored verbatim, no mask semantics.
    Stored,
    /// Exact standalone sparse (`0x20`).
    Sparse,
    /// Exact sparse-plus-ZLIB (`0x22`).
    SparseZlib,
    /// Exact LZMA (`0x12`).
    Lzma,
    /// Any remaining mask carrying the `BZIP2` (`0x10`) bit.
    Bzip2,
    /// Any remaining mask carrying the `SPARSE` (`0x20`) bit.
    SparseCombo,
    /// Any remaining mask with bits outside the supported set.
    Unknown,
    /// Non-zero subset of [`SUPPORTED_MASKS`].
    Supported,
}

/// Classify a sector mask byte without reading any payload bytes.
pub fn classify_mask(mask: u8) -> MaskKind {
    if mask == 0 {
        return MaskKind::Stored;
    }
    if mask == COMPRESSION_SPARSE {
        return MaskKind::Sparse;
    }
    if mask == COMPRESSION_SPARSE_ZLIB {
        return MaskKind::SparseZlib;
    }
    if mask == COMPRESSION_LZMA {
        return MaskKind::Lzma;
    }
    if mask & COMPRESSION_SPARSE != 0 {
        return MaskKind::SparseCombo;
    }
    if mask & COMPRESSION_BZIP2 != 0 {
        return MaskKind::Bzip2;
    }
    if mask & !SUPPORTED_MASKS != 0 {
        return MaskKind::Unknown;
    }
    MaskKind::Supported
}

/// Whether a sector's mask needs weights or ADPCM tables from the codec source.
pub fn needs_codec_tables(mask: u8) -> bool {
    mask & (COMPRESSION_HUFFMAN | COMPRESSION_ADPCM_MONO | COMPRESSION_ADPCM_STEREO) != 0
}

#[derive(Debug, thiserror::Error)]
pub enum PayloadError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported compression mask 0x{mask:02x} in sector")]
    UnsupportedCompression { mask: u8 },
    #[error(transparent)]
    Huffman(#[from] crate::huffman::HuffmanError),
    #[error("zlib sector is corrupt")]
    Zlib,
    #[error(transparent)]
    Sparse(#[from] crate::sparse::SparseError),
    #[error(
        "sparse intermediate capacity for {output_capacity} final bytes cannot fit allocation layout"
    )]
    SparseStageCapacity { output_capacity: usize },
    #[error("bzip2 sector is corrupt")]
    Bzip2,
    #[error("ADPCM sector is truncated or exceeds its output buffer")]
    Adpcm,
    #[error("PKWARE sector is corrupt")]
    Pkware,
    #[error("sector {index} of {count} lies outside the packed data")]
    SectorOutOfRange { index: usize, count: usize },
    #[error("block claims {file_size} bytes but sectors produced {produced}")]
    SizeMismatch { file_size: usize, produced: usize },
    #[error("block claims {file_size} decoded bytes, over the {limit}-byte decoder ceiling")]
    DecodedTooLarge { file_size: usize, limit: usize },
}

/// The key Storm uses for a file's payload.
pub fn file_key(path: &str, file_pos: u32, file_size: u32, block_flags: u32) -> u32 {
    let basename = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let mut key = hash::hash_bytes(basename.as_bytes(), 0x300);
    if block_flags & flags::FIX_KEY != 0 {
        key = key.wrapping_add(file_pos) ^ file_size;
    }
    key
}

/// Number of sectors a multi-sector block has.
pub fn sector_count(file_size: u32, sector_size: u32) -> usize {
    if file_size == 0 || sector_size == 0 {
        return 0;
    }
    (file_size - 1) as usize / sector_size as usize + 1
}

/// A sector is stored verbatim when it occupies the whole sector size, or when
/// it exactly fills the output space still owed. Such a sector carries **no**
/// compression-mask byte; treating its first byte as a mask feeds raw map data
/// to the imploder, which is exactly how `war3.mpq`'s `.w3m` entries break.
///
/// Nearly-incompressible files (`cs ~= fs`) hit this on nearly every sector,
/// while highly compressible ones like `(listfile)` never do.
fn is_stored_verbatim(sector_len: usize, remaining_out: usize, sector_size: usize) -> bool {
    sector_len == sector_size || sector_len == remaining_out
}

/// Decompress one sector, which begins with its compression mask byte.
pub fn decompress_sector(sector: &[u8], out: &mut [u8]) -> Result<usize, PayloadError> {
    decompress_sector_with_huffman(sector, out, None)
}

/// Decode with Huffman weights imported from the caller's original Storm.dll.
pub fn decompress_sector_with_huffman(
    sector: &[u8],
    out: &mut [u8],
    table: Option<&crate::huffman::HuffmanTable>,
) -> Result<usize, PayloadError> {
    decompress_sector_in(&mut Scratch::default(), sector, out, table)
}

/// Decoder state shared by the sectors of one block, so each sector does not
/// allocate and clear a fresh inflate window.
#[derive(Default)]
struct Scratch {
    zlib: Option<flate2::Decompress>,
}

fn decompress_sector_in(
    scratch: &mut Scratch,
    sector: &[u8],
    out: &mut [u8],
    table: Option<&crate::huffman::HuffmanTable>,
) -> Result<usize, PayloadError> {
    let Some(&mask) = sector.first() else {
        return Ok(0);
    };
    if mask == COMPRESSION_SPARSE {
        return Ok(crate::sparse::decompress(&sector[1..], out)?);
    }
    if mask == (COMPRESSION_SPARSE | COMPRESSION_ZLIB) {
        // StormLib 116135c2 SCompression.cpp decodes ZLIB before SPARSE.
        // Accepted sparse framing needs at most its four-byte header plus
        // one marker and one literal per final byte. Zero markers emit at
        // least one remaining byte, including a capped terminal run.
        let capacity = sparse_stage_capacity(out.len())?;
        let mut intermediate = Vec::new();
        intermediate.try_reserve_exact(capacity).map_err(|_| {
            PayloadError::SparseStageCapacity {
                output_capacity: out.len(),
            }
        })?;
        intermediate.resize(capacity, 0);
        let produced = decompress_stage(
            scratch,
            COMPRESSION_ZLIB,
            &sector[1..],
            &mut intermediate,
            table,
        )?;
        return Ok(crate::sparse::decompress(&intermediate[..produced], out)?);
    }
    // Taxonomy preserves the historical refusal set exactly: exact LZMA,
    // any other sparse- or BZIP2-carrying mask, any mask with bits outside
    // the supported set, or a supported mask whose codec tables are absent.
    let unsupported = !matches!(classify_mask(mask), MaskKind::Stored | MaskKind::Supported);
    if unsupported || needs_codec_tables(mask) && table.is_none() {
        return Err(PayloadError::UnsupportedCompression { mask });
    }
    let body = &sector[1..];
    if mask == 0 {
        if body.len() > out.len() {
            return Err(PayloadError::SizeMismatch {
                file_size: out.len(),
                produced: body.len(),
            });
        }
        out[..body.len()].copy_from_slice(body);
        return Ok(body.len());
    }
    // FUN_1500dd30 visits the runtime dispatcher table backwards:
    // ev_7be596f3cf153d1fe4da9a3529555c088e88377b6c47cf10ab20d521226f82e0.
    let mut stages = [0u8; 5];
    let mut count = 0;
    for stage in [
        COMPRESSION_PKWARE,
        COMPRESSION_ZLIB,
        COMPRESSION_HUFFMAN,
        COMPRESSION_ADPCM_STEREO,
        COMPRESSION_ADPCM_MONO,
    ] {
        if mask & stage != 0 {
            stages[count] = stage;
            count += 1;
        }
    }
    let stages = &stages[..count];
    // The usual sector has one stage and decodes straight from the archive bytes.
    if let [only] = stages {
        return decompress_stage(scratch, *only, body, out, table);
    }
    let mut input = body.to_vec();
    for (index, stage) in stages.iter().enumerate() {
        if index + 1 == stages.len() {
            return decompress_stage(scratch, *stage, &input, out, table);
        }
        let mut next = Vec::new();
        next.try_reserve_exact(out.len())
            .map_err(|_| PayloadError::Io(std::io::Error::from(std::io::ErrorKind::OutOfMemory)))?;
        next.resize(out.len(), 0);
        let produced = decompress_stage(scratch, *stage, &input, &mut next, table)?;
        next.truncate(produced);
        input = next;
    }
    unreachable!("nonzero supported mask has a decoding stage")
}

fn sparse_stage_capacity(output_capacity: usize) -> Result<usize, PayloadError> {
    let invalid = || PayloadError::SparseStageCapacity { output_capacity };
    let capacity = output_capacity
        .checked_mul(2)
        .and_then(|bytes| bytes.checked_add(4))
        .ok_or_else(invalid)?;
    std::alloc::Layout::array::<u8>(capacity).map_err(|_| invalid())?;
    Ok(capacity)
}

fn decompress_stage(
    scratch: &mut Scratch,
    mask: u8,
    body: &[u8],
    out: &mut [u8],
    table: Option<&crate::huffman::HuffmanTable>,
) -> Result<usize, PayloadError> {
    match mask {
        COMPRESSION_ZLIB => {
            let z = match &mut scratch.zlib {
                Some(z) => {
                    z.reset(true);
                    z
                }
                empty => empty.insert(flate2::Decompress::new(true)),
            };
            match z.decompress(body, out, flate2::FlushDecompress::Finish) {
                Ok(flate2::Status::StreamEnd) if z.total_in() == body.len() as u64 => {
                    Ok(z.total_out() as usize)
                }
                _ => Err(PayloadError::Zlib),
            }
        }
        COMPRESSION_PKWARE => decompress_implode(body, out),
        COMPRESSION_HUFFMAN => Ok(crate::huffman::decompress(
            body,
            out,
            table.ok_or(PayloadError::UnsupportedCompression { mask })?,
        )?),
        COMPRESSION_ADPCM_MONO | COMPRESSION_ADPCM_STEREO => {
            let tables = table
                .and_then(|table| table.adpcm.as_ref())
                .ok_or(PayloadError::UnsupportedCompression { mask })?;
            let channels = if mask == COMPRESSION_ADPCM_MONO { 1 } else { 2 };
            decompress_adpcm(body, out, channels, tables)
        }
        _ => Err(PayloadError::UnsupportedCompression { mask }),
    }
}

/// Storm FUN_1500d240, ev_5abf352abd1291d6df0c852c62634902616f2b08066b7ae35baf05e0173c3c6a
/// (coordinator ev_5884eec95cd29ec921db15f15b27b0cab0bf6e7ccd8256db30061e5852272a21).
/// Mono/stereo wrappers at 0x1500d960/0x1500d9f0 supply channel counts 1/2.
fn decompress_adpcm(
    body: &[u8],
    out: &mut [u8],
    channels: usize,
    tables: &crate::huffman::AdpcmTables,
) -> Result<usize, PayloadError> {
    if tables.steps.is_empty() || tables.index_adjust.len() < 32 {
        return Err(PayloadError::Adpcm);
    }
    let header_size = 2 + channels * 2;
    if body.len() < header_size {
        return Err(PayloadError::Adpcm);
    }
    let shift = body[1] & 31; // x86 SHR masks the authored shift count.
    let mut indices = [44i32; 2];
    let mut samples = [0i32; 2];
    let mut written = 0;
    let emit = |value: i32, written: &mut usize, out: &mut [u8]| {
        let end = written.checked_add(2).ok_or(PayloadError::Adpcm)?;
        let target = out.get_mut(*written..end).ok_or(PayloadError::Adpcm)?;
        target.copy_from_slice(&(value as i16).to_le_bytes());
        *written = end;
        Ok::<_, PayloadError>(())
    };
    for (channel, sample) in body[2..header_size].as_chunks::<2>().0.iter().enumerate() {
        samples[channel] = i16::from_le_bytes(*sample) as i32;
        emit(samples[channel], &mut written, out)?;
    }
    let mut channel = channels - 1;
    for &byte in &body[header_size..] {
        if channels == 2 {
            channel ^= 1;
        }
        if byte & 0x80 != 0 {
            match byte & 0x7f {
                0 => {
                    indices[channel] = (indices[channel] - 1).max(0);
                    emit(samples[channel], &mut written, out)?;
                }
                1 | 2 => {
                    let adjustment = if byte & 0x7f == 1 { 8 } else { -8 };
                    indices[channel] =
                        (indices[channel] + adjustment).clamp(0, tables.steps.len() as i32 - 1);
                    if channels == 2 {
                        channel ^= 1;
                    }
                }
                _ => {}
            }
            continue;
        }
        let step = tables.steps[indices[channel] as usize];
        let mut delta = step >> shift;
        for bit in 0..6 {
            if byte & (1 << bit) != 0 {
                delta += step >> bit;
            }
        }
        let delta = delta as i32;
        samples[channel] = if byte & 0x40 == 0 {
            (samples[channel] + delta).min(i16::MAX as i32)
        } else {
            (samples[channel] - delta).max(i16::MIN as i32)
        };
        emit(samples[channel], &mut written, out)?;
        indices[channel] = (indices[channel] + tables.index_adjust[(byte & 0x1f) as usize])
            .clamp(0, tables.steps.len() as i32 - 1);
    }
    Ok(written)
}

/// Legacy IMPLODE blocks have no compression-mask prefix.
fn decompress_implode(body: &[u8], out: &mut [u8]) -> Result<usize, PayloadError> {
    use implode::exploder::Exploder;
    use implode::symbol::DEFAULT_CODE_TABLE;
    // The dependency supports binary literals and dictionary widths 4..=6.
    if body.len() < 2 || body[0] != 0 || !(4..=6).contains(&body[1]) {
        return Err(PayloadError::Pkware);
    }
    let mut ex = Exploder::new(&DEFAULT_CODE_TABLE);
    let mut read = 0;
    let mut written = 0;
    while !ex.ended {
        let (consumed, block) = ex
            .explode_block(&body[read..])
            .map_err(|_| PayloadError::Pkware)?;
        let stalled = consumed == 0 && block.is_empty();
        read += consumed;
        if block.len() > out.len() - written {
            return Err(PayloadError::Pkware);
        }
        out[written..written + block.len()].copy_from_slice(block);
        written += block.len();
        if stalled && !ex.ended {
            return Err(PayloadError::Pkware);
        }
    }
    Ok(written)
}

fn decompress_payload(
    scratch: &mut Scratch,
    data: &[u8],
    out: &mut [u8],
    block_flags: u32,
    table: Option<&crate::huffman::HuffmanTable>,
) -> Result<usize, PayloadError> {
    if block_flags & flags::COMPRESS != 0 {
        decompress_sector_in(scratch, data, out, table)
    } else {
        decompress_implode(data, out)
    }
}

/// Reassemble a block from its raw packed bytes.
///
/// `raw` must be exactly `compressed_size` bytes starting at `file_pos`.
pub fn decode_block(
    raw: &[u8],
    key: u32,
    file_size: u32,
    block_flags: u32,
    sector_size: u32,
) -> Result<Vec<u8>, PayloadError> {
    decode_block_with_huffman(raw, key, file_size, block_flags, sector_size, None)
}

/// Reassemble with locally imported Huffman weights; the ordinary entry point refuses Huffman.
pub fn decode_block_with_huffman(
    raw: &[u8],
    key: u32,
    file_size: u32,
    block_flags: u32,
    sector_size: u32,
    table: Option<&crate::huffman::HuffmanTable>,
) -> Result<Vec<u8>, PayloadError> {
    // Refuse an oversized decoded claim before any allocation sized from it.
    // Archive callers check their own budgets first; this ceiling keeps a
    // direct decoder call from reserving a multi-gigabyte buffer for a
    // block-table value. It matches the legacy unbounded extraction ceiling.
    if file_size > crate::MAX_UNBOUNDED_DECODED_BYTES {
        return Err(PayloadError::DecodedTooLarge {
            file_size: file_size as usize,
            limit: crate::MAX_UNBOUNDED_DECODED_BYTES as usize,
        });
    }
    if sector_size == 0 {
        if file_size == 0 {
            return Ok(Vec::new());
        }
        return Err(PayloadError::SizeMismatch {
            file_size: file_size as usize,
            produced: 0,
        });
    }
    let encrypted = block_flags & flags::ENCRYPTED != 0;

    if block_flags & flags::SINGLE_UNIT != 0 {
        // Copied only when decryption must rewrite it.
        let mut buf = std::borrow::Cow::Borrowed(raw);
        if encrypted {
            decrypt(buf.to_mut(), key, crate::crypt::table());
        }
        if (block_flags & flags::COMPRESS != 0 || block_flags & flags::IMPLODE != 0)
            && buf.len() != file_size as usize
        {
            let mut plain = Vec::new();
            plain.try_reserve_exact(file_size as usize).map_err(|_| {
                PayloadError::Io(std::io::Error::from(std::io::ErrorKind::OutOfMemory))
            })?;
            plain.resize(file_size as usize, 0);
            let n = decompress_payload(
                &mut Scratch::default(),
                &buf,
                &mut plain,
                block_flags,
                table,
            )?;
            if n != file_size as usize {
                return Err(PayloadError::SizeMismatch {
                    file_size: file_size as usize,
                    produced: n,
                });
            }
            plain.truncate(n);
            return Ok(plain);
        }
        if buf.len() != file_size as usize {
            return Err(PayloadError::SizeMismatch {
                file_size: file_size as usize,
                produced: buf.len(),
            });
        }
        return Ok(buf.into_owned());
    }

    let nsec = sector_count(file_size, sector_size);

    // Compression (including legacy IMPLODE) needs an offset table.
    // Stored blocks, even encrypted ones, use fixed-size sectors —
    // reading a table where there is none yields offsets that point past the end
    // of the packed data, which is how most of `war3.mpq` fails.
    let has_offset_table = block_flags & (flags::COMPRESS | flags::IMPLODE) != 0;
    let table_bytes = if has_offset_table {
        nsec.checked_add(1)
            .and_then(|n| n.checked_mul(4))
            .ok_or(PayloadError::SizeMismatch {
                file_size: file_size as usize,
                produced: 0,
            })?
    } else {
        0
    };
    let offsets: Vec<u32> = if has_offset_table {
        if raw.len() < table_bytes {
            return Err(PayloadError::SizeMismatch {
                file_size: file_size as usize,
                produced: 0,
            });
        }
        let mut table = raw[..table_bytes].to_vec();
        if encrypted {
            decrypt(&mut table, key.wrapping_sub(1), crate::crypt::table());
        }
        table
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect()
    } else {
        // The final synthetic offset must not run past the packed data: a
        // stored block's last sector is short, and `cs` is usually not a
        // multiple of the sector size.
        let raw_cap = u32::try_from(raw.len()).unwrap_or(u32::MAX);
        (0..=nsec)
            .map(|i| (i as u32).saturating_mul(sector_size).min(raw_cap))
            .collect()
    };

    let mut out = Vec::new();
    out.try_reserve_exact(file_size as usize)
        .map_err(|_| PayloadError::Io(std::io::Error::from(std::io::ErrorKind::OutOfMemory)))?;
    let mut scratch = Scratch::default();
    for i in 0..nsec {
        let start = offsets[i] as usize;
        let end = offsets[i + 1] as usize;
        if start > end || end > raw.len() || (has_offset_table && start < table_bytes) {
            return Err(PayloadError::SectorOutOfRange {
                index: i,
                count: nsec,
            });
        }
        // Copied only when decryption must rewrite it.
        let mut sector = std::borrow::Cow::Borrowed(&raw[start..end]);
        if encrypted {
            decrypt(
                sector.to_mut(),
                key.wrapping_add(i as u32),
                crate::crypt::table(),
            );
        }
        let remaining = ((file_size as usize).saturating_sub(out.len())).min(sector_size as usize);
        if (block_flags & (flags::COMPRESS | flags::IMPLODE) != 0)
            && !is_stored_verbatim(sector.len(), remaining, sector_size as usize)
        {
            // Decode in place at the end of the output.
            let at = out.len();
            let next_len = at
                .checked_add(remaining)
                .ok_or(PayloadError::SizeMismatch {
                    file_size: file_size as usize,
                    produced: at,
                })?;
            out.resize(next_len, 0);
            let n = decompress_payload(&mut scratch, &sector, &mut out[at..], block_flags, table)?;
            if n != remaining {
                return Err(PayloadError::SizeMismatch {
                    file_size: remaining,
                    produced: n,
                });
            }
        } else {
            if sector.len() != remaining {
                return Err(PayloadError::SizeMismatch {
                    file_size: remaining,
                    produced: sector.len(),
                });
            }
            out.extend_from_slice(&sector);
        }
    }

    if out.len() != file_size as usize {
        return Err(PayloadError::SizeMismatch {
            file_size: file_size as usize,
            produced: out.len(),
        });
    }
    out.truncate(file_size as usize);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Write;

    fn adpcm_tables() -> crate::huffman::AdpcmTables {
        crate::huffman::tests::fixture_adpcm()
    }

    /// A synthetic codec source whose run pair is the fixture copy.
    fn adpcm_table() -> crate::huffman::HuffmanTable {
        crate::huffman::HuffmanTable::from_pe(
            &crate::huffman::tests::synthetic_pe(),
            "synthetic codec source",
        )
        .unwrap()
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        let mut packed = vec![COMPRESSION_ZLIB];
        packed.extend(encoder.finish().unwrap());
        packed
    }

    #[test]
    fn adpcm_mono_controls_and_literal_schedule() {
        let packed = [
            COMPRESSION_ADPCM_MONO,
            0,
            1,
            0xe8,
            3,
            0,
            0x40,
            0x80,
            1,
            0x81,
            0,
            0x82,
            0,
            0x83,
        ];
        let mut out = [0; 16];
        let n = decompress_sector_with_huffman(&packed, &mut out, Some(&adpcm_table())).unwrap();
        let samples: Vec<_> = out[..n]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes(*s))
            .collect();
        // Expected values from .scratch/adpcm_expect.py, an independent computation.
        assert_eq!(samples, [1000, 9077, 1183, 1183, 23764, 32767, 32767]);
    }

    #[test]
    fn adpcm_stereo_controls_preserve_channel_schedule() {
        let packed = [
            COMPRESSION_ADPCM_STEREO,
            0,
            1,
            100,
            0,
            0x18,
            0xfc,
            0x80,
            0x81,
            0,
            0x83,
            0,
            0x82,
            0,
        ];
        let mut out = [0; 16];
        let n = decompress_sector_with_huffman(&packed, &mut out, Some(&adpcm_table())).unwrap();
        let samples: Vec<_> = out[..n]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes(*s))
            .collect();
        // Expected values from .scratch/adpcm_expect.py, an independent computation.
        assert_eq!(samples, [100, -1000, 100, 8545, 17907, 6526]);
    }

    #[test]
    fn adpcm_saturates_samples_and_masks_shift_count() {
        for (initial, byte, expected) in [(i16::MAX, 0x3f, i16::MAX), (i16::MIN, 0x7f, i16::MIN)] {
            let mut body = vec![0, 33];
            body.extend(initial.to_le_bytes());
            body.push(byte);
            let mut out = [0; 4];
            assert_eq!(
                decompress_adpcm(&body, &mut out, 1, &adpcm_tables()).unwrap(),
                4
            );
            assert_eq!(i16::from_le_bytes(out[2..].try_into().unwrap()), expected);
        }
    }

    #[test]
    fn adpcm_truncation_overflow_and_huffman_chains_are_explicit() {
        // Without a codec source the ADPCM masks refuse before any stream is read.
        assert!(matches!(
            decompress_sector(&[COMPRESSION_ADPCM_MONO, 0, 0, 0, 0], &mut [0; 16]),
            Err(PayloadError::UnsupportedCompression { mask }) if mask == COMPRESSION_ADPCM_MONO
        ));
        for (mask, header_size) in [(COMPRESSION_ADPCM_MONO, 4), (COMPRESSION_ADPCM_STEREO, 6)] {
            for length in 0..header_size {
                let mut packed = vec![mask];
                packed.resize(length + 1, 0);
                assert!(matches!(
                    decompress_sector_with_huffman(&packed, &mut [0; 16], Some(&adpcm_table())),
                    Err(PayloadError::Adpcm)
                ));
            }
            let mut packed = vec![mask];
            packed.resize(header_size + 1, 0);
            assert!(matches!(
                decompress_sector_with_huffman(&packed, &mut [], Some(&adpcm_table())),
                Err(PayloadError::Adpcm)
            ));
            packed[0] |= COMPRESSION_HUFFMAN;
            assert!(
                matches!(decompress_sector(&packed, &mut [0; 16]), Err(PayloadError::UnsupportedCompression { mask: m }) if m == mask | COMPRESSION_HUFFMAN)
            );
        }
        for mask in [
            COMPRESSION_HUFFMAN,
            COMPRESSION_SPARSE | COMPRESSION_HUFFMAN,
        ] {
            assert!(
                matches!(decompress_sector(&[mask], &mut [0; 16]), Err(PayloadError::UnsupportedCompression { mask: m }) if m == mask)
            );
        }
        assert!(matches!(
            decompress_sector(&[COMPRESSION_SPARSE], &mut [0; 16]),
            Err(PayloadError::Sparse(
                crate::sparse::SparseError::Truncated { need: 4, have: 0 }
            ))
        ));
    }

    #[test]
    fn compressed_single_unit_is_decoded() {
        let plain = vec![b'Q'; 256];
        let packed = zlib(&plain);
        assert!(packed.len() < plain.len());
        assert_eq!(
            decode_block(
                &packed,
                0,
                plain.len() as u32,
                flags::SINGLE_UNIT | flags::COMPRESS,
                4096
            )
            .unwrap(),
            plain
        );
    }

    #[test]
    fn legacy_implode_has_no_mask_byte() {
        // Synthetic PKWARE stream: binary literals, 1 KiB dictionary,
        // two literals, a back-reference and the end marker.
        let packed = [0, 4, 0x82, 0x24, 0x25, 0x8f, 0x80, 0x7f];
        let plain = b"AIAIAIAIAIAIA";
        assert_eq!(
            decode_block(
                &packed,
                0,
                plain.len() as u32,
                flags::SINGLE_UNIT | flags::IMPLODE,
                4096
            )
            .unwrap(),
            plain
        );
        let mut sectors = Vec::new();
        sectors.extend(8u32.to_le_bytes());
        sectors.extend((8u32 + packed.len() as u32).to_le_bytes());
        sectors.extend(packed);
        assert_eq!(
            decode_block(&sectors, 0, plain.len() as u32, flags::IMPLODE, 4096).unwrap(),
            plain
        );
    }

    #[test]
    fn sector_offsets_are_rejected_before_slicing() {
        for offsets in [[8u32, 99], [4, 9], [9, 8]] {
            let mut packed = Vec::new();
            for offset in offsets {
                packed.extend(offset.to_le_bytes());
            }
            packed.push(b'x');
            assert!(matches!(
                decode_block(&packed, 0, 1, flags::COMPRESS, 4096),
                Err(PayloadError::SectorOutOfRange { .. })
            ));
        }
    }

    #[test]
    fn oversized_decoded_claim_is_refused_before_allocation() {
        let over = crate::MAX_UNBOUNDED_DECODED_BYTES + 1;
        assert!(matches!(
            decode_block(b"", 0, over, 0, 4096),
            Err(PayloadError::DecodedTooLarge { file_size, limit })
                if file_size == over as usize
                    && limit == crate::MAX_UNBOUNDED_DECODED_BYTES as usize
        ));
        assert!(matches!(
            decode_block(
                b"x",
                0,
                u32::MAX,
                flags::SINGLE_UNIT | flags::COMPRESS,
                4096
            ),
            Err(PayloadError::DecodedTooLarge { .. })
        ));
    }

    #[test]
    fn zero_sector_size_is_empty_only_for_empty_files_and_refuses_decode() {
        assert_eq!(sector_count(0, 0), 0);
        assert_eq!(sector_count(1, 0), 0);
        assert_eq!(decode_block(b"", 0, 0, 0, 0).unwrap(), Vec::<u8>::new());
        assert!(matches!(
            decode_block(b"", 0, 1, 0, 0),
            Err(PayloadError::SizeMismatch {
                file_size: 1,
                produced: 0
            })
        ));
    }

    #[test]
    fn single_unit_short_output_is_an_error() {
        assert!(matches!(
            decode_block(b"short", 0, 7, flags::SINGLE_UNIT, 4096),
            Err(PayloadError::SizeMismatch { .. })
        ));
        assert!(matches!(
            decode_block(
                &zlib(b"short"),
                0,
                30,
                flags::SINGLE_UNIT | flags::COMPRESS,
                4096
            ),
            Err(PayloadError::SizeMismatch { .. })
        ));
    }

    #[test]
    fn unsupported_compression_chain_is_not_partially_decoded() {
        let mut packed = zlib(&[1; 128]);
        packed[0] |= COMPRESSION_HUFFMAN;
        assert!(matches!(
            decompress_sector(&packed, &mut [0; 128]),
            Err(PayloadError::UnsupportedCompression { mask: 3 })
        ));
    }

    /// Sectors of one block share inflate state; none may see an earlier one's.
    #[test]
    fn compressed_sectors_around_a_stored_sector_decode_independently() {
        const SECTOR: usize = 64;
        let first: Vec<u8> = (0..SECTOR as u32).map(|i| (i % 5) as u8).collect();
        let second: Vec<u8> = (0..SECTOR as u32).map(|i| (i * 7 + 3) as u8).collect();
        let third = vec![b'z'; 21];
        let sectors = [zlib(&first), second.clone(), zlib(&third)];
        // The middle sector fills a whole sector, so it carries no mask byte.
        assert_eq!(sectors[1].len(), SECTOR);
        let table_bytes = (sectors.len() + 1) * 4;
        let mut raw = Vec::new();
        let mut at = table_bytes as u32;
        raw.extend(at.to_le_bytes());
        for sector in &sectors {
            at += sector.len() as u32;
            raw.extend(at.to_le_bytes());
        }
        for sector in &sectors {
            raw.extend(sector);
        }
        let expected: Vec<u8> = [first, second, third].concat();
        let decoded = decode_block(
            &raw,
            0,
            expected.len() as u32,
            flags::COMPRESS,
            SECTOR as u32,
        );
        assert_eq!(decoded.unwrap(), expected);
    }

    #[test]
    fn compressed_sector_cannot_borrow_next_sectors_output_space() {
        let packed = zlib(&[1; 80]);
        let mut raw = Vec::new();
        raw.extend(12u32.to_le_bytes());
        raw.extend((12u32 + packed.len() as u32).to_le_bytes());
        raw.extend((13u32 + packed.len() as u32).to_le_bytes());
        raw.extend(packed);
        raw.push(2);
        assert!(decode_block(&raw, 0, 65, flags::COMPRESS, 64).is_err());
    }
}

#[cfg(test)]
mod sparse_capacity_tests {
    use super::*;
    #[test]
    fn derived_capacity_checks_arithmetic_and_layout_before_allocation() {
        assert_eq!(sparse_stage_capacity(0).unwrap(), 4);
        assert_eq!(sparse_stage_capacity(1).unwrap(), 6);
        assert_eq!(sparse_stage_capacity(64).unwrap(), 132);
        for capacity in [
            usize::MAX,
            usize::MAX / 2,
            isize::MAX as usize,
            isize::MAX as usize / 2,
        ] {
            assert!(
                matches!(sparse_stage_capacity(capacity), Err(PayloadError::SparseStageCapacity { output_capacity }) if output_capacity == capacity)
            );
        }
    }

    #[test]
    fn adpcm_empty_tables_and_short_index_adjust_refuse_without_panicking() {
        let body = [0u8, 0, 1, 0, 0];
        let mut out = [0u8; 8];
        let empty = crate::huffman::AdpcmTables {
            steps_va: 0,
            index_va: 0,
            steps: Vec::new(),
            index_adjust: vec![0; 32],
        };
        assert!(matches!(
            decompress_adpcm(&body, &mut out, 1, &empty),
            Err(PayloadError::Adpcm)
        ));
        let short_adjust = crate::huffman::AdpcmTables {
            steps_va: 0,
            index_va: 0,
            steps: vec![1; 89],
            index_adjust: vec![0; 31],
        };
        assert!(matches!(
            decompress_adpcm(&body, &mut out, 1, &short_adjust),
            Err(PayloadError::Adpcm)
        ));
    }
}
