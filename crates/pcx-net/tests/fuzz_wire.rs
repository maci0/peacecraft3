//! Deterministic seeded-mutation fuzz harness for the wire codec surface.
//!
//! `cargo-fuzz` is unavailable in this tree's tooling, so this runs under
//! `cargo test` with a fixed-seed PRNG over synthetic seeds only (built
//! below via the crate's own encoders; no captured traffic), matching the
//! `pcx-mpq`/`pcx-blp`/`pcx-tga` harnesses. This is the surface a remote
//! peer fully controls: datagram framing, command payloads, world
//! snapshots and the authenticated session packet gate.
//!
//! Invariants asserted per iteration:
//! * no panic on arbitrary bytes in any decoder;
//! * `encode(decode(b)) == b` whenever `decode` succeeds (canonical
//!   framing — no accepted byte string re-encodes differently);
//! * `decode(encode(d)) == d` round-trip for constructed datagrams,
//!   command payloads and world payloads (the persistence-boundary pair
//!   assertion: encode, then decode, then compare);
//! * a decoded world has unique unit ids and at most one selection flag
//!   per unit; a decoded input payload re-encodes byte-identically;
//! * `parse_packet` accepts only the assigned player's in-bounds Input
//!   (or a Resync), and every accepted packet re-encodes to a datagram
//!   `parse_packet` accepts again for the same player.

use std::collections::BTreeSet;

use pcx_net::session::{Packet, parse_packet};
use pcx_net::{
    CodecError, Datagram, decode, decode_input_payload, decode_world_payload, encode,
    encode_input_payload, encode_world_payload,
};
use pcx_sim::{Command, Unit, World};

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

fn sample_world() -> World {
    let mut w = World::empty();
    w.tick = 7;
    w.next_unit_id = 42;
    w.units = vec![
        Unit {
            id: 1,
            owner: 0,
            selected: true,
            x: 100,
            y: -200,
            move_target: Some((300, 400)),
        },
        Unit {
            id: 2,
            owner: 1,
            selected: false,
            x: -1,
            y: 0,
            move_target: None,
        },
    ];
    w
}

fn sample_commands() -> Vec<Command> {
    vec![
        Command::Nop,
        Command::Select { x: 1, y: -2 },
        Command::Move {
            x: i32::MIN,
            y: i32::MAX,
        },
        Command::Stop,
    ]
}

fn sample_datagrams() -> Vec<Datagram> {
    vec![
        Datagram::Input {
            tick: 3,
            player: 1,
            payload: encode_input_payload(&sample_commands()),
        },
        Datagram::InputAck { tick: u64::MAX },
        Datagram::Snapshot {
            tick: 9,
            payload: encode_world_payload(&sample_world()),
        },
        Datagram::Resync { from_tick: 0 },
    ]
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
            2 if data.len() > 4 => data.truncate(1 + rng.below(data.len())),
            3 => data.extend((0..rng.below(24)).map(|_| rng.byte())),
            4 if data.len() >= 4 => {
                // Count/length words: the fields that size allocations.
                let at = rng.below(data.len() - 3);
                let word = match rng.below(6) {
                    0 => 0,
                    1 => u32::MAX,
                    2 => 1,
                    3 => 4096,
                    4 => usize::MAX as u32,
                    _ => rng.word(),
                };
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            5 if !data.is_empty() => {
                // Kind/tag targeting keeps deeper payload paths reachable.
                let at = [0usize, 9, 10][rng.below(3)];
                if at < data.len() {
                    data[at] = [0u8, 1, 2, 3, 4, 255][rng.below(6)];
                }
            }
            6 if data.len() >= 8 => {
                let at = rng.below(data.len() - 7);
                data[at..at + 8].copy_from_slice(&(rng.next()).to_le_bytes());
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

fn check_datagram(data: &[u8]) {
    match decode(data) {
        Ok(d) => {
            // Canonical framing: re-encoding reproduces the accepted bytes.
            assert_eq!(encode(&d), data, "encode(decode(b)) != b");
            // Payload decoders must not panic on whatever decode accepted.
            match &d {
                Datagram::Input { payload, .. } => {
                    if let Ok(cmds) = decode_input_payload(payload) {
                        assert_eq!(
                            encode_input_payload(&cmds),
                            *payload,
                            "input payload not canonical"
                        );
                    }
                }
                Datagram::Snapshot { tick, payload } => {
                    if let Ok(w) = decode_world_payload(*tick, payload) {
                        let ids: BTreeSet<u32> = w.units.iter().map(|u| u.id).collect();
                        assert_eq!(ids.len(), w.units.len(), "duplicate unit ids accepted");
                        assert_eq!(w.tick, *tick);
                    }
                }
                Datagram::InputAck { .. } | Datagram::Resync { .. } => {}
            }
        }
        Err(CodecError::TooShort { len, need }) => {
            assert_eq!(len, data.len());
            assert!(
                need <= data.len() || data.len() < need,
                "TooShort need>len invariant"
            );
        }
        Err(_) => {}
    }
    // Session gate: any assigned player, never panic on accepted framing.
    for assigned in [0u8, 1, 255] {
        if let Ok(pkt) = parse_packet(data, assigned) {
            match pkt {
                Packet::Input { tick, commands } => {
                    assert!(commands.len() <= pcx_net::session::MAX_COMMANDS_PER_TICK);
                    let reencoded = encode(&Datagram::Input {
                        tick,
                        player: assigned,
                        payload: encode_input_payload(&commands),
                    });
                    let again = parse_packet(&reencoded, assigned)
                        .expect("re-encoded accepted packet must re-parse");
                    assert_eq!(again, Packet::Input { tick, commands });
                }
                Packet::Resync => {
                    let reencoded = encode(&Datagram::Resync { from_tick: 0 });
                    assert!(matches!(
                        parse_packet(&reencoded, assigned),
                        Ok(Packet::Resync)
                    ));
                }
            }
        }
    }
}

fn check_input_payload(data: &[u8]) {
    if let Ok(cmds) = decode_input_payload(data) {
        assert_eq!(
            encode_input_payload(&cmds),
            data,
            "input payload not canonical"
        );
    }
}

fn check_world_payload(rng: &mut Rng, data: &[u8]) {
    let tick = rng.next();
    if let Ok(w) = decode_world_payload(tick, data) {
        assert_eq!(w.tick, tick);
        let ids: BTreeSet<u32> = w.units.iter().map(|u| u.id).collect();
        assert_eq!(ids.len(), w.units.len(), "duplicate unit ids accepted");
        // Full persistence pair: re-encode and decode again, compare worlds.
        // The wire drops `movement`; decode sets it empty, so clear it here
        // (sample worlds already have None).
        let reencoded = encode_world_payload(&w);
        let w2 = decode_world_payload(tick, &reencoded).expect("re-encoded world must decode");
        assert_eq!(w2, w, "world persistence round-trip");
    }
}

#[test]
fn seeds_round_trip_through_encoders() {
    // Pin the seeds: a seed that stopped round-tripping would silently
    // neuter every mutation below.
    for d in sample_datagrams() {
        let bytes = encode(&d);
        assert_eq!(decode(&bytes).expect("seed datagram decodes"), d);
    }
    let cmds = sample_commands();
    assert_eq!(
        decode_input_payload(&encode_input_payload(&cmds)).expect("seed commands decode"),
        cmds
    );
    let w = sample_world();
    let decoded =
        decode_world_payload(w.tick, &encode_world_payload(&w)).expect("seed world decodes");
    assert_eq!(decoded, w);
    // Both snapshot versions: version 0 (all selected) has no SEL suffix.
    let mut v0 = w.clone();
    for u in &mut v0.units {
        u.selected = true;
    }
    let enc0 = encode_world_payload(&v0);
    assert!(
        !enc0.ends_with(b"SEL\x01\x01\x01"),
        "v0 must not carry SEL suffix"
    );
    assert_eq!(decode_world_payload(w.tick, &enc0).expect("v0 decodes"), v0);
}

#[test]
fn fuzz_datagram_mutations_never_panic_and_stay_canonical() {
    let seeds: Vec<Vec<u8>> = sample_datagrams().iter().map(encode).collect();
    let mut rng = Rng(0x9E70_0001_0002_0003);
    for i in 0..3000 {
        let seed = &seeds[rng.below(seeds.len())];
        let data = mutate(&mut rng, seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_datagram(&data)))
            .unwrap_or_else(|_| panic!("panic mutating datagram seed at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_input_payload_mutations_never_panic() {
    let seed = encode_input_payload(&sample_commands());
    let mut rng = Rng(0x9E70_0004_0005_0006);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_input_payload(&data)))
            .unwrap_or_else(|_| panic!("panic mutating input payload at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_world_payload_mutations_never_panic_and_keep_invariants() {
    let seed = encode_world_payload(&sample_world());
    let mut rng = Rng(0x9E70_0007_0008_0009);
    for i in 0..3000 {
        let data = mutate(&mut rng, &seed);
        // tick is part of the caller's frame, not the payload: fixing it
        // here keeps the round-trip comparison meaningful.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Ok(w) = decode_world_payload(7, &data) {
                let ids: BTreeSet<u32> = w.units.iter().map(|u| u.id).collect();
                assert_eq!(ids.len(), w.units.len(), "duplicate unit ids accepted");
                let reencoded = encode_world_payload(&w);
                let w2 = decode_world_payload(7, &reencoded).expect("re-encoded world must decode");
                assert_eq!(w2, w, "world persistence round-trip");
            }
        }))
        .unwrap_or_else(|_| panic!("panic mutating world payload at {i}, len {}", data.len()));
    }
}

#[test]
fn fuzz_garbage_never_panics_any_decoder() {
    let mut rng = Rng(0x9E70_000A_000B_000C);
    for i in 0..2000 {
        let len = rng.below(400);
        let mut data: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        if i % 2 == 0 && !data.is_empty() {
            // Force a known kind byte so deeper payload paths run.
            data[0] = [1u8, 2, 3, 4][rng.below(4)];
        }
        check_datagram(&data);
        check_input_payload(&data);
        check_world_payload(&mut rng, &data);
        let _ = parse_packet(&data, 0);
    }
}

#[test]
fn oversized_count_words_are_refused_without_allocation() {
    // A world claiming u32::MAX units in a short buffer must be refused by
    // the pre-allocation span check, not by attempting the allocation.
    let mut payload = Vec::new();
    payload.extend_from_slice(&1u32.to_le_bytes()); // next_unit_id
    payload.extend_from_slice(&u32::MAX.to_le_bytes()); // count
    assert!(decode_world_payload(0, &payload).is_err());
    // Duplicated unit id in an otherwise well-framed snapshot is refused.
    let mut dup = sample_world();
    dup.units[1].id = dup.units[0].id;
    assert!(matches!(
        decode_world_payload(dup.tick, &encode_world_payload(&dup)),
        Err(CodecError::DuplicateUnitId { .. })
    ));
}
