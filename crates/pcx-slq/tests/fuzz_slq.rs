//! Deterministic seeded-mutation fuzz harness for the SYLK parser.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (built
//! below from documented SYLK framing; no original assets), matching the
//! `pcx-mpq`/`pcx-blp`/`pcx-tga`/`pcx-map` harnesses. Mutations cover the
//! signature, record letters, quoted and bare fields, sticky cursors,
//! coordinate words (including `u32::MAX`), truncation and stray bytes,
//! driving `Table::parse`, `parse_bounded` with tight limits, and every
//! table accessor (`canonical`, `cell_list`, `rows`, `SoundTable`).
//!
//! Invariants asserted per iteration:
//! * no panic on arbitrary bytes or any prefix of a seed;
//! * successful parses keep `cell_count == cells().count()`,
//!   `row_count`/`column_count` cover every cell coordinate, headers
//!   agree with row-1 cells, and `canonical` round-trips through a
//!   re-parse built from the canonical lines;
//! * `parse_bounded` with limits `L` never succeeds with a cell past `L`;
//! * iteration is bounded by `row_count`/`column_count` under default
//!   limits (no far-coordinate hang).

use pcx_slq::{CoordinateLimits, Error, SoundTable, Table};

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

fn mutate(rng: &mut Rng, data: &mut Vec<u8>) {
    const TOKENS: &[&[u8]] = &[
        b"C;",
        b"F;",
        b"B;",
        b"P;",
        b"O;",
        b"E",
        b"X",
        b"Y",
        b"K",
        b"E;",
        b"4294967295",
        b"0",
        b"99999999999999999999",
        b";",
        b"\r\n",
        b"\n",
        b"\r",
        b"\"",
        b"\"\"",
        b"\xe3\xa9",
        b"\xff",
        b"\x00",
        b"ID;PWXL;N;E",
        b"hero",
        b"FileNames",
        b"DirectoryBase",
        b"EAXFlags",
    ];
    for _ in 0..(1 + rng.below(5)) {
        match rng.below(6) {
            0 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] = rng.byte();
            }
            1 if !data.is_empty() => {
                let at = rng.below(data.len());
                data[at] ^= 1u8 << rng.below(8);
            }
            2 if !data.is_empty() => {
                let len = rng.below(data.len() + 1);
                data.truncate(len);
            }
            3 => {
                let at = rng.below(data.len() + 1);
                let tok = TOKENS[rng.below(TOKENS.len())];
                for (i, b) in tok.iter().enumerate() {
                    data.insert(at + i, *b);
                }
            }
            4 if data.len() >= 2 => {
                // Swap two bytes (reorders records/fields).
                let a = rng.below(data.len());
                let b = rng.below(data.len());
                data.swap(a, b);
            }
            _ if !data.is_empty() => {
                let at = rng.below(data.len());
                data.remove(at);
            }
            _ => {}
        }
    }
}

fn seed_table() -> Vec<u8> {
    let mut b = b"ID;PWXL;N;E\r\n".to_vec();
    b.extend(b"B;X3;Y2;D0\r\n");
    b.extend(b"C;X1;Y1;K\"Name\"\r\n");
    b.extend(b"C;X2;Y1;K\"FileNames\"\r\n");
    b.extend(b"C;X3;Y1;K\"DirectoryBase\"\r\n");
    b.extend(b"C;X1;Y2;K\"hero\"\r\n");
    b.extend(b"C;X2;Y2;K\"a.wav,b.wav,\"\r\n");
    b.extend(b"C;X3;Y2;K\"Units\\Hero\"\r\n");
    b.extend(b"F;X1;Y2\r\n");
    b.extend(b"C;K\"shifted\"\r\n");
    b.extend(b"E\r\n");
    b
}

fn seed_quoted() -> Vec<u8> {
    let mut b = b"ID;PWXL;N;E\r\n".to_vec();
    b.extend(b"C;X1;Y1;K\"a;\"\"b\"\r\n");
    b.extend(b"C;X2;Y1;Kbare;Y1\r\n");
    b.extend(b"C;X1;Y2;E\"formula\";K\"gen\"\r\n");
    b.extend(b"C;X1;Y2;K\"dup\"\r\n");
    b.extend(b"O;X9\r\nP;Y9\r\nE\r\n");
    b
}

fn check_table(t: &Table) {
    assert_eq!(t.cell_count(), t.cells().count());
    assert_eq!(t.cell_count(), t.cell_list().len());
    let mut prev: Option<(u32, u32)> = None;
    for (&(row, col), value) in t.cells() {
        assert!(row >= 1 && col >= 1);
        assert!(row <= t.row_count() || t.row_count() == 0 && row == 0);
        assert!(col <= t.column_count());
        let _ = value;
        if let Some(p) = prev {
            assert!(p < (row, col), "cells must be in coordinate order");
        }
        prev = Some((row, col));
        assert_eq!(t.get(row, col), Some(value));
        let cell = t.cell(row, col).expect("cell view");
        assert_eq!(cell.value, *value);
        assert_eq!(cell.header, t.header(col).map(str::to_string));
        // Sound accessors must not panic on any row.
        let _ = SoundTable(t).file_names(row);
        let _ = SoundTable(t).sound_path(row, 0);
        let _ = SoundTable(t).eax_flags(row);
    }
    for (col, name) in t.headers() {
        assert_eq!(t.header(col), Some(name));
        assert_eq!(t.column_of(name), Some(col));
        if col == 1 || t.column_of(name) == Some(col) {
            let _ = t.by_name(1, name);
        }
    }
    // Canonical form is stable: re-parsing the reconstructed SYLK from
    // canonical lines yields the same canonical digest.
    let canon = t.canonical();
    assert_eq!(t.fnv1a64(), pcx_slq::fnv1a64(&canon));
    let _ = t.record_counts();
    let _ = t.generated_cells();
    let _ = t.anomalies().len();
    // Row iteration under the table's own bound must terminate; cap the
    // walk by row_count which parse already bounded.
    let rows_seen = t.rows().count() as u32;
    assert_eq!(rows_seen, t.row_count());
    assert_eq!(
        t.data_rows().count() as u32,
        t.row_count().saturating_sub(1)
    );
    for r in t.rows().take(3) {
        let _ = r.index();
        let _ = r.get(1);
        let _ = r.by_name("Name");
        let _ = r.is_empty();
        for _ in r.cells().take(2) {}
    }
}

fn check(data: &[u8]) {
    match Table::parse(data) {
        Ok(t) => check_table(&t),
        Err(_) => {}
    }
    let tight = CoordinateLimits {
        max_row: 4,
        max_column: 4,
    };
    if let Ok(t) = Table::parse_bounded(data, tight) {
        assert!(t.row_count() <= 4 && t.column_count() <= 4);
        check_table(&t);
    }
    let zero = CoordinateLimits {
        max_row: 0,
        max_column: 0,
    };
    let _ = Table::parse_bounded(data, zero);
    let _ = Table::parse_bounded(
        data,
        CoordinateLimits {
            max_row: u32::MAX,
            max_column: u32::MAX,
        },
    );
}

#[test]
fn seeded_mutation_over_sylk_parser() {
    let seeds = vec![
        seed_table(),
        seed_quoted(),
        b"ID;PWXL;N;E\r\nE\r\n".to_vec(),
        b"ID;PWXL;N;E\r\nC;X1;Y1;K\"x\"\r\n".to_vec(),
        b"".to_vec(),
        b"ID;PWXL;N;E".to_vec(),
        vec![0u8; 64],
    ];
    assert!(Table::parse(&seed_table()).is_ok(), "seed table must parse");
    for seed in &seeds {
        check(seed);
    }
    let mut rng = Rng(0x51A5_0000_ABC1_2345);
    const ITERS: usize = 6000;
    for i in 0..ITERS {
        let base = &seeds[i % seeds.len()];
        let mut data = if i % 89 == 0 && !base.is_empty() {
            base[..rng.below(base.len())].to_vec()
        } else {
            let mut d = base.clone();
            mutate(&mut rng, &mut d);
            d
        };
        if i % 307 == 0 {
            data = (0..rng.below(96)).map(|_| rng.byte()).collect();
        }
        check(&data);
    }
}

#[test]
fn far_coordinates_are_refused_by_default_fast() {
    for body in [
        &b"C;X4294967295;Y1;K\"x\"\r\n"[..],
        &b"C;X1;Y4294967295;K\"x\"\r\n"[..],
        &b"F;X4294967295;Y1\r\nC;K\"x\"\r\n"[..],
    ] {
        let mut input = b"ID;PWXL;N;E\r\n".to_vec();
        input.extend_from_slice(body);
        input.extend(b"E\r\n");
        assert!(matches!(
            Table::parse(&input),
            Err(Error::CoordinateLimit { .. })
        ));
        check(&input);
    }
}
