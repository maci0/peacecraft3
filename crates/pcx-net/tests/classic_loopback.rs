//! Deterministic synthetic loopback integration tests for the classic W3GS
//! host<->client lifecycle using real loopback TCP sockets (`127.0.0.1:0`).
//!
//! No original game assets, executables, keys, or external endpoints are used.

#![cfg(not(target_arch = "wasm32"))]

use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use pcx_mpq::checked::ReadBudget;
use pcx_net::classic_frame::action::{
    ActionLimits, encode_outgoing_action, verify_incoming_crc32_prefix,
};
use pcx_net::classic_frame::game_info::{
    DiscoveryProfile, GameAdvertisement, JoinRequest, encode_game_info, join_ipv4_tail_129,
};
use pcx_net::classic_frame::lobby::{
    self, DOWNLOAD_VERIFIED, JOIN_AF_INET_LE, JoinEndpoint, LEAVE_DISCONNECT, LeaveCode,
    PlayerInfo, SLOT_OCCUPIED,
};
use pcx_net::classic_frame::map_check::{
    Fingerprints, MapCheckBudget, SelectedBytes, SelectedMap, encode_map_check,
};
use pcx_net::classic_frame::slot_seed::{RawSlot, SlotSeedProfile};
use pcx_net::classic_frame::tcp::{CallPolicy, Connection};
use pcx_net::classic_frame::{
    FrameLimits, REJECTJOIN_FULL, RejectJoin, decode_one, encode_reject_join,
};
use pcx_net::classic_session::{
    ClassicClient, ClassicLobby, ClientError, ClientPhase, JoinRefusal, KeepaliveError,
    KeepaliveVerdict, LobbyEvent, LobbyPhase, NegotiatedBuild, NegotiatedMap, TimingPolicy,
};
use pcx_net::w3g::action::{
    Action, ActionBudget, ActionVersion, QUALIFIED_BUILD, QUALIFIED_GAME_VERSION, decode_actions,
};

const MPQ_OFFSET: usize = 0x200;
const MAP_PATH: &[u8] = b"Maps\\synthetic_loopback.w3x";
const PROFILE: DiscoveryProfile = DiscoveryProfile {
    product: *b"PX3W",
    version: 29,
};
const MAP_XORO: u32 = 0xFC4D_C740;
const MAP_SHA1: [u8; 20] = [
    0x5a, 0x73, 0xb2, 0x53, 0x2c, 0xae, 0x50, 0xf1, 0x5e, 0x75, 0xb9, 0x8c, 0x13, 0x96, 0xbc, 0xf1,
    0x99, 0x7b, 0x48, 0x3b,
];

fn encrypt_mpq_table(bytes: &mut [u8], mut key: u32) {
    let mut seed = 0xEEEE_EEEEu32;
    for word in bytes.as_chunks_mut::<4>().0 {
        seed = seed.wrapping_add(pcx_mpq::crypt::table()[0x400 + (key & 0xff) as usize]);
        let plain = u32::from_le_bytes(*word);
        *word = (plain ^ key.wrapping_add(seed)).to_le_bytes();
        key = ((!key) << 21).wrapping_add(0x1111_1111) | (key >> 11);
        seed = plain
            .wrapping_add(seed)
            .wrapping_add(seed << 5)
            .wrapping_add(3);
    }
}

fn synthetic_map(script: &[u8]) -> Vec<u8> {
    let mut archive = vec![0u8; 0x40];
    let mut hashes = vec![[u32::MAX, u32::MAX, 0, u32::MAX]; 16];
    let block = [
        archive.len() as u32,
        script.len() as u32,
        script.len() as u32,
        pcx_mpq::flags::EXISTING | pcx_mpq::flags::SINGLE_UNIT,
    ];
    archive.extend_from_slice(script);
    let slot = pcx_mpq::hash::start_slot("war3map.j", hashes.len());
    let (name1, name2) = pcx_mpq::hash::hash_string_both("war3map.j");
    hashes[slot] = [name1, name2, 0, 0];

    let hash_pos = archive.len() as u32;
    let mut hash_bytes: Vec<u8> = hashes
        .iter()
        .flat_map(|row| row.iter().flat_map(|v| v.to_le_bytes()))
        .collect();
    encrypt_mpq_table(&mut hash_bytes, pcx_mpq::hash::hash_table_key());
    archive.extend(hash_bytes);

    let block_pos = archive.len() as u32;
    let mut block_bytes: Vec<u8> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
    encrypt_mpq_table(&mut block_bytes, pcx_mpq::hash::block_table_key());
    archive.extend(block_bytes);

    archive[..4].copy_from_slice(b"MPQ\x1a");
    for (at, value) in [
        (4, 0x20),
        (8, archive.len() as u32),
        (0x10, hash_pos),
        (0x14, block_pos),
        (0x18, hashes.len() as u32),
        (0x1c, 1),
    ] {
        archive[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    archive[0x0e] = 3;

    let mut map = b"HM3W\0\0\0\0Synthetic\0".to_vec();
    map.extend_from_slice(&1u32.to_le_bytes());
    map.extend_from_slice(&1u32.to_le_bytes());
    map.resize(MPQ_OFFSET, 0);
    map.extend(archive);
    map
}

fn selected_map(map_bytes: &[u8]) -> SelectedMap<'_> {
    let source = |bytes| SelectedBytes {
        edition: "synthetic",
        version: "1",
        source: "loopback-fixture",
        bytes,
    };
    SelectedMap {
        protocol_path: MAP_PATH,
        map: source(map_bytes),
        common: source(b"A"),
        blizzard: source(b"B"),
    }
}

fn map_budget(map_bytes: &[u8]) -> MapCheckBudget {
    MapCheckBudget {
        archive: ReadBudget {
            max_archive_bytes: map_bytes.len(),
            max_archive_table_bytes: 4096,
            max_raw_packed_bytes: 4096,
            max_decoded_bytes: 4096,
        },
        max_hashed_bytes: map_bytes.len() + 4096,
    }
}

fn policy(deadline: Instant) -> CallPolicy {
    CallPolicy {
        deadline,
        connect_timeout: Duration::from_secs(2),
        max_write_bytes: 64 * 1024,
        max_read_bytes: 64 * 1024,
        frames: FrameLimits {
            max_frame_bytes: 4096,
            max_frames: 64,
        },
    }
}

fn slot_snapshot(lobby: &ClassicLobby) -> Vec<RawSlot> {
    lobby
        .players()
        .values()
        .enumerate()
        .map(|(index, player)| RawSlot {
            pid: player.pid,
            download_status: player.download_status,
            slot_status: SLOT_OCCUPIED,
            computer: 0,
            team: index as u8,
            colour: index as u8,
            race: lobby::RACE_RANDOM,
            computer_type: lobby::COMP_NORMAL,
            handicap: 100,
        })
        .collect()
}

fn accept_pair(listener: &TcpListener, deadline: Instant) -> (Connection, Connection) {
    let addr = listener.local_addr().unwrap();
    let client_stream = TcpStream::connect(addr).unwrap();
    let (host_stream, _) = listener.accept().unwrap();
    let client_conn = Connection::from_accepted(client_stream, policy(deadline)).unwrap();
    let host_conn = Connection::from_accepted(host_stream, policy(deadline)).unwrap();
    (host_conn, client_conn)
}

#[test]
fn multi_peer_loopback_lifecycle_turns_keepalive_mismatch_and_clean_leave() {
    let deadline = Instant::now() + Duration::from_secs(10);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let game_port = listener.local_addr().unwrap().port();

    let map_bytes = synthetic_map(b"C");
    let map_fp = Fingerprints {
        size: u32::try_from(map_bytes.len()).unwrap(),
        crc32: crc32fast::hash(&map_bytes),
        xoro: MAP_XORO,
        sha1: MAP_SHA1,
    };

    // Build advertisement used by clients to construct REQJOIN.
    let ad_bytes = encode_game_info(&GameAdvertisement {
        profile: PROFILE,
        host_counter: 11,
        entry_key: 0x1234_5678,
        game_name: b"Loopback",
        name_suffix: 0,
        map_flags: [0; 4],
        stat_reserved: 0,
        map_dimensions: [64, 64],
        map_crc: map_fp.xoro.to_le_bytes(),
        map_path: MAP_PATH,
        host_name: b"host",
        stat_extension: &[],
        slots_total: 2,
        game_type: [0; 4],
        tail_word: [1, 0, 0, 0],
        slots_open: 2,
        uptime: 1,
        port: game_port,
    })
    .unwrap();
    let ad_frame = decode_one(&ad_bytes, ad_bytes.len()).unwrap();
    let ad = ad_frame.game_info(PROFILE, 1024).unwrap();

    let timing = TimingPolicy {
        ping_interval_ms: 1_000,
        lag_threshold_ms: 5_000,
        peer_timeout_ms: 10_000,
        countdown_ms: 500,
        max_action_bytes: 4096,
        max_action_count: 16,
        max_pending_turns: 8,
        max_chat_lines: 16,
    };
    let mut lobby = ClassicLobby::new(
        NegotiatedBuild {
            edition: "tft".into(),
            version: "1.29b".into(),
        },
        NegotiatedMap {
            protocol_path: MAP_PATH.to_vec(),
            fingerprints: map_fp,
        },
        11,
        0x1234_5678,
        2,
        timing,
    );

    let seed = [0x52, 0xFF, 0xB3, 0x04];
    let action_limits = ActionLimits { max_records: 8 };
    let tail = join_ipv4_tail_129(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 6113));

    // --- Admit two real TCP peers ---
    let mut peers: Vec<(u8, Connection, Connection, ClassicClient)> = Vec::new();
    for (idx, name, peer_key) in [(0u8, &b"Alpha"[..], 101u32), (1u8, &b"Beta"[..], 202u32)] {
        let (mut host_conn, mut client_conn) = accept_pair(&listener, deadline);
        let mut client = ClassicClient::new(4096);
        client.begin_join().unwrap();

        let req_bytes = ad
            .join_request(
                JoinRequest {
                    unknown: 0,
                    listen_port: 6113 + u16::from(idx),
                    peer_key,
                    player_name: name,
                    address_tail: &tail,
                },
                512,
            )
            .unwrap();
        client_conn.send(&req_bytes).unwrap();

        let req_frame = host_conn.receive().unwrap().unwrap();
        let incoming = req_frame.incoming_join().unwrap();
        let pid = lobby.join(&incoming, 0).unwrap();

        let slots = slot_snapshot(&lobby);
        let slotinfojoin = lobby::encode_slotinfojoin(
            &slots,
            [1, 0, 0, 0],
            0,
            2,
            12,
            &JoinEndpoint {
                pid,
                address_family: JOIN_AF_INET_LE,
                port: game_port.to_le_bytes(),
                external_ip: Ipv4Addr::LOCALHOST.octets(),
            },
        )
        .unwrap();
        host_conn.send(&slotinfojoin).unwrap();
        let sij_frame = client_conn.receive().unwrap().unwrap();
        let sij = sij_frame.slot_seed(SlotSeedProfile::SlotInfoJoin).unwrap();
        assert_eq!(client.on_slotinfojoin(&sij).unwrap(), pid);

        let pinfo = lobby::encode_playerinfo(&PlayerInfo {
            join_counter: 2,
            pid,
            name,
            external_ip: Ipv4Addr::LOCALHOST.octets(),
            internal_ip: Ipv4Addr::LOCALHOST.octets(),
        })
        .unwrap();
        host_conn.send(&pinfo).unwrap();
        let pinfo_frame = client_conn.receive().unwrap().unwrap();
        assert_eq!(pinfo_frame.player_info().unwrap().pid, pid);

        // MAPCHECK -> bind_selected_map -> MAPSIZE -> SLOTINFO (download_status = 100)
        let mapcheck = encode_map_check([1, 0, 0, 0], MAP_PATH, map_fp, 512).unwrap();
        host_conn.send(&mapcheck).unwrap();
        let mc_frame = client_conn.receive().unwrap().unwrap();
        let mapsize_reply = client
            .on_map_check(
                &mc_frame,
                selected_map(&map_bytes),
                map_budget(&map_bytes),
                [0; 4],
            )
            .unwrap();
        client_conn.send(&mapsize_reply).unwrap();

        let ms_frame = host_conn.receive().unwrap().unwrap();
        let report = ms_frame.map_size_report().unwrap();
        assert!(lobby.report_map_size(pid, &report, 10).unwrap());
        assert_eq!(lobby.players()[&pid].download_status, DOWNLOAD_VERIFIED);

        let slotinfo = lobby::encode_slotinfo(&slot_snapshot(&lobby), seed, 0, 2, 12).unwrap();
        host_conn.send(&slotinfo).unwrap();
        let si_frame = client_conn.receive().unwrap().unwrap();
        let si = si_frame.slot_seed(SlotSeedProfile::SlotInfo).unwrap();
        client.on_slotinfo(&si).unwrap();

        peers.push((pid, host_conn, client_conn, client));
    }

    // --- 3rd peer refused with W3GS_REJECTJOIN (REJECTJOIN_FULL) ---
    {
        let (mut host_conn, mut client_conn) = accept_pair(&listener, deadline);
        let mut extra = ClassicClient::new(4096);
        extra.begin_join().unwrap();
        let req_bytes = ad
            .join_request(
                JoinRequest {
                    unknown: 0,
                    listen_port: 6115,
                    peer_key: 303,
                    player_name: b"Gamma",
                    address_tail: &tail,
                },
                512,
            )
            .unwrap();
        client_conn.send(&req_bytes).unwrap();
        let req_frame = host_conn.receive().unwrap().unwrap();
        let refusal = lobby
            .join(&req_frame.incoming_join().unwrap(), 20)
            .unwrap_err();
        assert_eq!(refusal, JoinRefusal::Full);
        let reject_wire = encode_reject_join(refusal.wire_code().unwrap()).unwrap();
        host_conn.send(&reject_wire).unwrap();
        let reject_frame = client_conn.receive().unwrap().unwrap();
        let parsed = reject_frame.reject_join().unwrap();
        assert_eq!(parsed, RejectJoin::Full);
        extra.on_reject_join(parsed).unwrap();
        assert_eq!(extra.phase(), ClientPhase::Failed);
        assert_eq!(extra.reject_reason(), Some(RejectJoin::Full));
        let _ = REJECTJOIN_FULL;
    }

    // --- Ping / Pong ---
    let ping_events = lobby.poll(1_010, 1_010);
    assert!(matches!(
        ping_events.as_slice(),
        [LobbyEvent::PingDue { ticks: 1_010, .. }]
    ));
    let ping_wire = lobby::encode_ping(1_010).unwrap();
    for (pid, host_conn, client_conn, _) in &mut peers {
        host_conn.send(&ping_wire).unwrap();
        let ping_frame = client_conn.receive().unwrap().unwrap();
        let ticks = ping_frame.ping().unwrap();
        client_conn
            .send(&lobby::encode_pong(ticks).unwrap())
            .unwrap();
        let pong_frame = host_conn.receive().unwrap().unwrap();
        assert_eq!(
            lobby.record_pong(*pid, pong_frame.pong().unwrap(), 1_020),
            Ok(None)
        );
    }

    // --- Countdown & Loaded ---
    assert!(lobby.all_ready());
    lobby.begin_countdown(1_020).unwrap();
    let cd_start = lobby::encode_countdown(true).unwrap();
    for (_, host_conn, client_conn, client) in &mut peers {
        host_conn.send(&cd_start).unwrap();
        let frame = client_conn.receive().unwrap().unwrap();
        client.on_countdown(frame.countdown().unwrap()).unwrap();
        assert_eq!(client.phase(), ClientPhase::Countdown);
    }
    let cd_events = lobby.poll(1_520, 1_520);
    assert!(cd_events.contains(&LobbyEvent::CountdownFinished));
    lobby.finish_countdown(seed).unwrap();
    assert_eq!(lobby.phase(), LobbyPhase::Playing);

    let cd_end = lobby::encode_countdown(false).unwrap();
    for (pid, host_conn, client_conn, client) in &mut peers {
        host_conn.send(&cd_end).unwrap();
        let frame = client_conn.receive().unwrap().unwrap();
        client.on_countdown(frame.countdown().unwrap()).unwrap();
        assert_eq!(client.phase(), ClientPhase::Loading);

        client_conn
            .send(&lobby::encode_gameloaded_self().unwrap())
            .unwrap();
        client.mark_loaded().unwrap();
        let loaded = host_conn.receive().unwrap().unwrap();
        loaded.gameloaded_self().unwrap();
        assert!(lobby.mark_loaded(*pid, 1_600));
    }
    assert!(lobby.all_loaded());
    for i in 0..peers.len() {
        let other_pid = peers[1 - i].0;
        let wire = lobby::encode_gameloaded_others(other_pid).unwrap();
        peers[i].1.send(&wire).unwrap();
        let frame = peers[i].2.receive().unwrap().unwrap();
        assert_eq!(frame.gameloaded_others().unwrap(), other_pid);
    }

    // --- Turn 0: ordered multi-peer actions + matching keepalives ---
    let p1_payload = [0x66, 0x61]; // EnterHeroSkillSubmenu + Escape
    let p2_payload = [0x50, 23, 0x7F, 0x04, 0x00, 0x00]; // ChangeAllyOptions (1.29b slot 23)
    let p1_out = encode_outgoing_action(peers[0].0, [1, 2, 3, 4], &p1_payload, 256).unwrap();
    let p2_out = encode_outgoing_action(peers[1].0, [5, 6, 7, 8], &p2_payload, 256).unwrap();
    peers[0].2.send(&p1_out).unwrap();
    peers[1].2.send(&p2_out).unwrap();
    for (pid, host_conn, _, _) in &mut peers {
        let frame = host_conn.receive().unwrap().unwrap();
        let out = frame.outgoing_action(*pid).unwrap();
        assert_eq!(lobby.record_outgoing_action(&out, 1_700).unwrap(), None);
    }
    let turn0 = lobby.flush_turn(100, action_limits, 1024).unwrap();
    assert_eq!(turn0.turn, 0);
    let version = ActionVersion {
        game_version: QUALIFIED_GAME_VERSION,
        build: QUALIFIED_BUILD,
    };
    let action_budget = ActionBudget {
        max_commands: 1,
        max_actions: 8,
        max_objects: 0,
        max_bytes: 64,
    };
    for (_, host_conn, client_conn, client) in &mut peers {
        host_conn.send(&turn0.frame).unwrap();
        let frame = client_conn.receive().unwrap().unwrap();
        let parsed = frame.incoming_actions(action_limits).unwrap();
        assert!(verify_incoming_crc32_prefix(&parsed));
        let records = client
            .on_incoming_actions(&frame, action_limits, true)
            .unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].player_id, 1);
        assert_eq!(records[1].player_id, 2);
        assert_eq!(
            decode_actions(&records[0].payload, version, action_budget).unwrap(),
            vec![Action::EnterHeroSkillSubmenu, Action::Escape]
        );
        assert_eq!(
            decode_actions(&records[1].payload, version, action_budget).unwrap(),
            vec![Action::ChangeAllyOptions {
                player_slot: 23,
                flags: 0x047F,
            }]
        );
    }
    for (idx, (pid, host_conn, client_conn, _)) in peers.iter_mut().enumerate() {
        let wire = lobby::encode_keepalive(0, 0xA0A0_0001).unwrap();
        client_conn.send(&wire).unwrap();
        let frame = host_conn.receive().unwrap().unwrap();
        let verdict = lobby
            .record_keepalive(*pid, 0, frame.keepalive().unwrap(), 1_750)
            .unwrap();
        if idx == 0 {
            assert_eq!(
                verdict,
                KeepaliveVerdict::Pending {
                    turn: 0,
                    received: 1,
                    expected: 2,
                }
            );
        } else {
            assert_eq!(
                verdict,
                KeepaliveVerdict::Verified {
                    turn: 0,
                    checksum: 0xA0A0_0001,
                }
            );
        }
    }

    // --- Turn 1: empty turn + matching keepalives ---
    let turn1 = lobby.flush_turn(100, action_limits, 1024).unwrap();
    assert_eq!(turn1.turn, 1);
    assert!(turn1.actions.is_empty());
    for (_, host_conn, client_conn, client) in &mut peers {
        host_conn.send(&turn1.frame).unwrap();
        let frame = client_conn.receive().unwrap().unwrap();
        let records = client
            .on_incoming_actions(&frame, action_limits, true)
            .unwrap();
        assert!(records.is_empty());
    }
    for (pid, host_conn, client_conn, _) in &mut peers {
        client_conn
            .send(&lobby::encode_keepalive(0, 0xB0B0_0002).unwrap())
            .unwrap();
        let frame = host_conn.receive().unwrap().unwrap();
        let _ = lobby
            .record_keepalive(*pid, 1, frame.keepalive().unwrap(), 1_850)
            .unwrap();
    }

    // --- Turn 2: keepalive checksum mismatch is explicitly refused ---
    let turn2 = lobby.flush_turn(100, action_limits, 1024).unwrap();
    assert_eq!(turn2.turn, 2);
    for (_, host_conn, client_conn, client) in &mut peers {
        host_conn.send(&turn2.frame).unwrap();
        let frame = client_conn.receive().unwrap().unwrap();
        let _ = client
            .on_incoming_actions(&frame, action_limits, true)
            .unwrap();
    }
    peers[0]
        .2
        .send(&lobby::encode_keepalive(0, 0xC0C0_0003).unwrap())
        .unwrap();
    peers[1]
        .2
        .send(&lobby::encode_keepalive(0, 0xBAD0_FFFF).unwrap())
        .unwrap();
    let ka0 = peers[0].1.receive().unwrap().unwrap().keepalive().unwrap();
    assert!(matches!(
        lobby.record_keepalive(peers[0].0, 2, ka0, 1_950),
        Ok(KeepaliveVerdict::Pending { .. })
    ));
    let ka1 = peers[1].1.receive().unwrap().unwrap().keepalive().unwrap();
    assert_eq!(
        lobby.record_keepalive(peers[1].0, 2, ka1, 1_950),
        Err(KeepaliveError::ChecksumMismatch {
            turn: 2,
            expected_pid: 1,
            expected: 0xC0C0_0003,
            got_pid: 2,
            got: 0xBAD0_FFFF,
        })
    );

    // --- Graceful disconnect ---
    peers[1]
        .2
        .send(&lobby::encode_leave(LEAVE_DISCONNECT).unwrap())
        .unwrap();
    let leave_code = peers[1]
        .1
        .receive()
        .unwrap()
        .unwrap()
        .leave_reason()
        .unwrap();
    assert_eq!(
        lobby.leave(peers[1].0, leave_code),
        Ok(LeaveCode::Disconnect)
    );
    let left_wire = lobby::encode_playerleave_others(peers[1].0, leave_code).unwrap();
    peers[0].1.send(&left_wire).unwrap();
    let left_notice = peers[0]
        .2
        .receive()
        .unwrap()
        .unwrap()
        .player_left()
        .unwrap();
    assert_eq!(left_notice.pid, 2);
    assert_eq!(LeaveCode::of(left_notice.code), LeaveCode::Disconnect);

    assert_eq!(peers[0].3.on_leave(LEAVE_DISCONNECT), LeaveCode::Disconnect);
    assert_eq!(peers[0].3.phase(), ClientPhase::Left(LeaveCode::Disconnect));
    lobby.close();
    assert_eq!(lobby.phase(), LobbyPhase::Closed);
}

#[test]
fn mutated_local_map_refuses_before_sending_mapsize() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut host_conn, mut client_conn) = accept_pair(&listener, deadline);

    let map_bytes = synthetic_map(b"C");
    let mut mutated = map_bytes.clone();
    mutated[0x240] ^= 0x01;
    let map_fp = Fingerprints {
        size: u32::try_from(map_bytes.len()).unwrap(),
        crc32: crc32fast::hash(&map_bytes),
        xoro: MAP_XORO,
        sha1: MAP_SHA1,
    };

    let mut client = ClassicClient::new(1024);
    client.begin_join().unwrap();
    let sij_wire = lobby::encode_slotinfojoin(
        &[],
        [1, 2, 3, 4],
        0,
        2,
        2,
        &JoinEndpoint {
            pid: 1,
            address_family: JOIN_AF_INET_LE,
            port: 6112u16.to_le_bytes(),
            external_ip: Ipv4Addr::LOCALHOST.octets(),
        },
    )
    .unwrap();
    host_conn.send(&sij_wire).unwrap();
    let sij = client_conn
        .receive()
        .unwrap()
        .unwrap()
        .slot_seed(SlotSeedProfile::SlotInfoJoin)
        .unwrap();
    client.on_slotinfojoin(&sij).unwrap();

    let mc_wire = encode_map_check([0; 4], MAP_PATH, map_fp, 512).unwrap();
    host_conn.send(&mc_wire).unwrap();
    let mc_frame = client_conn.receive().unwrap().unwrap();
    let err = client
        .on_map_check(
            &mc_frame,
            selected_map(&mutated),
            map_budget(&mutated),
            [0; 4],
        )
        .unwrap_err();
    assert!(matches!(err, ClientError::MapCheck(_)));
    assert_eq!(client.phase(), ClientPhase::Failed);
}
