//! MPQ filename hashing.
//!
//! One routine, four seeds, exactly as Storm.dll implements it
//! (`FUN_150175E0`, evidence `ev_ddc2808ad6bdeac104d96f2c1c2520a975ac38f0d36e884cb777f7b1ffcc4324`):
//!
//! ```text
//! seed1 = 0x7FED7FED
//! seed2 = 0xEEEEEEEE
//! for each byte of the uppercased name:
//!     seed1 = TABLE[seed * 256 + byte] ^ (seed1 + seed2)
//!     seed2 = byte + seed1 + seed2 + (seed2 << 5) + 3
//! ```
//!
//! The seed selects which 256-entry slice of the encryption table is used:
//! `0` for the initial hash-table index, `1` for `name1`, `2` for `name2`, and
//! `3` for the table keys. Confirmed by the shipped archives: `hash_bytes(b"(hash table)", 3)`
//! and `hash_bytes(b"(block table)", 3)` produce exactly the keys that decrypt their
//! tables into self-consistent contents.
//!
//! Text paths are NFC-normalized before hashing (see `prepare_key`): an
//! NFD spelling from a macOS filesystem (`Cafe\u{301}.mdx`) must hash like
//! the NFC spelling stored in archives (`Caf\u{e9}.mdx`), matching
//! `pcx_assets::AssetPath`. Pure-ASCII paths stay on the zero-allocation
//! fast path.

use unicode_normalization::UnicodeNormalization;

use crate::crypt::{TABLE_ENTRIES, table};

/// Seed selecting the slice used for the initial hash-table index.
pub const SEED_INDEX: u32 = 0;
/// Seed selecting the slice used for `name1`.
pub const SEED_NAME1: u32 = 1;
/// Seed selecting the slice used for `name2`.
pub const SEED_NAME2: u32 = 2;
/// Seed selecting the slice used for the table keys.
pub const SEED_TABLE_KEY: u32 = 3;

/// Hash `bytes` with the given table slice.
pub fn hash_bytes(bytes: &[u8], seed_slice: u32) -> u32 {
    let t = table();
    let base = ((seed_slice << 8) as usize) % TABLE_ENTRIES;
    let mut seed1: u32 = 0x7FED_7FED;
    let mut seed2: u32 = 0xEEEE_EEEE;
    for &b in bytes {
        let c = b.to_ascii_uppercase() as usize;
        seed1 = t[base + c] ^ seed1.wrapping_add(seed2);
        seed2 = (c as u32)
            .wrapping_add(seed1)
            .wrapping_add(seed2)
            .wrapping_add(seed2 << 5)
            .wrapping_add(3);
    }
    seed1
}

/// The two name hashes a hash-table entry is keyed by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HashResult {
    pub name1: u32,
    pub name2: u32,
}

fn hash_normalized(bytes: &[u8], seed_slice: u32) -> u32 {
    // Hash in place: '/' is fed as '\\', exactly the normalised form WC3
    // stores, without allocating a copy of the path per lookup.
    let t = table();
    let base = ((seed_slice << 8) as usize) % TABLE_ENTRIES;
    let mut seed1: u32 = 0x7FED_7FED;
    let mut seed2: u32 = 0xEEEE_EEEE;
    for &b in bytes {
        let c = if b == b'/' { b'\\' } else { b }.to_ascii_uppercase() as usize;
        seed1 = t[base + c] ^ seed1.wrapping_add(seed2);
        seed2 = (c as u32)
            .wrapping_add(seed1)
            .wrapping_add(seed2)
            .wrapping_add(seed2 << 5)
            .wrapping_add(3);
    }
    seed1
}

/// All three Storm hashes for `bytes` in one pass. The seeds differ only by
/// table slice, so the loop is shared; only scalars are carried between
/// iterations, so the three streams cannot alias each other.
fn hash_all(bytes: &[u8]) -> (u32, u32, u32) {
    let t = table();
    let bases = [
        ((SEED_INDEX << 8) as usize) % TABLE_ENTRIES,
        ((SEED_NAME1 << 8) as usize) % TABLE_ENTRIES,
        ((SEED_NAME2 << 8) as usize) % TABLE_ENTRIES,
    ];
    let mut s1 = [0x7FED_7FEDu32; 3];
    let mut s2 = [0xEEEE_EEEEu32; 3];
    for &b in bytes {
        let c = if b == b'/' { b'\\' } else { b }.to_ascii_uppercase() as usize;
        for i in 0..3 {
            s1[i] = t[bases[i] + c] ^ s1[i].wrapping_add(s2[i]);
            s2[i] = (c as u32)
                .wrapping_add(s1[i])
                .wrapping_add(s2[i])
                .wrapping_add(s2[i] << 5)
                .wrapping_add(3);
        }
    }
    (s1[0], s1[1], s1[2])
}

/// NFC-normalize `name` when needed; borrow unchanged otherwise.
///
/// ASCII input (the overwhelmingly common MPQ case) and already-NFC input
/// allocate nothing, preserving the allocation-free lookup contract.
fn nfc_borrowed(name: &str) -> std::borrow::Cow<'_, str> {
    if name.is_ascii() || unicode_normalization::is_nfc(name) {
        std::borrow::Cow::Borrowed(name)
    } else {
        std::borrow::Cow::Owned(name.nfc().collect())
    }
}

/// Hash a path. MPQ names are ASCII and case-insensitive; the path separator is
/// normalised to `\` before hashing because that is what WC3 stores internally.
/// Non-ASCII names are NFC-normalized first so NFD and NFC spellings of the
/// same path hash identically.
pub fn hash_string(name: &str) -> HashResult {
    let nfc = nfc_borrowed(name);
    let (_, name1, name2) = hash_all(nfc.as_bytes());
    HashResult { name1, name2 }
}

/// The `(name1, name2)` a table entry must match for `name`.
pub fn hash_string_both(name: &str) -> (u32, u32) {
    let h = hash_string(name);
    (h.name1, h.name2)
}

/// The slot a lookup for `name` starts at, in a table of `entries` slots.
///
/// # Panics
/// Panics when `entries == 0`.
pub fn start_slot(name: &str, entries: usize) -> usize {
    assert!(entries > 0, "start_slot requires at least one entry");
    let nfc = nfc_borrowed(name);
    (hash_normalized(nfc.as_bytes(), SEED_INDEX) as usize) % entries
}

/// Start slot for a lookup whose `(name1, name2)` are already known, plus those
/// hashes and the index hash, in one allocation-free pass.
pub fn start_slot_and_hashes(name: &str, entries: usize) -> (usize, u32, u32) {
    assert!(
        entries > 0,
        "start_slot_and_hashes requires at least one entry"
    );
    let nfc = nfc_borrowed(name);
    let (index, name1, name2) = hash_all(nfc.as_bytes());
    ((index as usize) % entries, name1, name2)
}

/// Key used to decrypt the hash table.
pub fn hash_table_key() -> u32 {
    hash_bytes(b"(hash table)", SEED_TABLE_KEY)
}

/// Key used to decrypt the block table.
pub fn block_table_key() -> u32 {
    hash_bytes(b"(block table)", SEED_TABLE_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_keys_are_stable() {
        // These are the keys that actually decrypt the shipped archives'
        // tables into self-consistent contents, under the fixed table.
        assert_eq!(hash_table_key(), 0xC3AF_3770);
        assert_eq!(block_table_key(), 0xEC83_B3A3);
    }

    #[test]
    fn hashing_is_case_insensitive() {
        assert_eq!(hash_string("FOOTMAN.MDL"), hash_string("footman.mdl"));
    }

    #[test]
    fn nfd_and_nfc_spellings_hash_identically() {
        let nfd = "units\\Cafe\u{301}.mdl";
        let nfc = "units\\Caf\u{e9}.mdl";
        assert_eq!(hash_string(nfd), hash_string(nfc));
        assert_eq!(start_slot(nfd, 1024), start_slot(nfc, 1024));
        assert_eq!(
            start_slot_and_hashes(nfd, 1024),
            start_slot_and_hashes(nfc, 1024)
        );
    }

    #[test]
    fn separators_are_normalised() {
        assert_eq!(hash_string("a/b.mdl"), hash_string("a\\b.mdl"));
    }

    #[test]
    fn distinct_names_differ() {
        let a = hash_string("units\\human\\footman\\footman.mdl");
        let b = hash_string("units\\human\\herofootman\\herofootman.mdl");
        assert_ne!(a, b);
    }

    #[test]
    fn start_slot_is_in_range() {
        for n in [1usize, 0x4000, 0x8000] {
            let s = start_slot("units\\human\\footman\\footman.mdl", n);
            assert!(s < n);
        }
    }

    #[test]
    #[should_panic(expected = "at least one entry")]
    fn start_slot_rejects_zero_entries() {
        let _ = start_slot("units\\human\\footman\\footman.mdl", 0);
    }
}
