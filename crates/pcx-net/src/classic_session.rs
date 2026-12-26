//! Socket-free classic lobby, realm and game session policy.
//!
//! This is the admission, readiness, countdown, seed, ordered-action and
//! timeout/lag policy shared by both host directions and by the realm
//! client. It performs no I/O and reads no clock: time enters as caller
//! `now_ms`, which keeps the policy deterministic and WASM-usable. Sockets,
//! threads and cancellation live in `transport` and `classic_frame::tcp`.
//!
//! Wire sources: `classic_frame::lobby` for lobby/gameplay bodies,
//! `classic_frame::bncs` for realm bodies, `classic_frame::slot_seed` for
//! slot blobs, and `classic_frame::map_check::Fingerprints` for the
//! negotiated map identity. A matching map fingerprint refuses mismatched
//! edition/build/map before start; asset transfer is never performed here.

use std::collections::BTreeMap;

use crate::classic_frame::action::{
    ActionError, ActionLimits, ActionRecord, OutgoingAction, crc32_prefix, encode_incoming_action,
    verify_incoming_crc32_prefix,
};
use crate::classic_frame::bncs::{
    AccountLogonReply, AuthCheckReply, AuthInfoReply, ChatEvent, ChatEventKind, KeyState,
};
use crate::classic_frame::lobby::{
    ChatMessage, DOWNLOAD_VERIFIED, IncomingJoin, Keepalive, LagEntry, LeaveCode, LobbyError,
    MapSizeReport, SLOT_OCCUPIED, SlotReadiness,
};
use crate::classic_frame::map_check::{Fingerprints, MapCheckBudget, MapCheckError, SelectedMap};
use crate::classic_frame::slot_seed::{RawSlot, SlotSeedRecord};
use crate::classic_frame::{OwnedFrame, REJECTJOIN_FULL, REJECTJOIN_STARTED, RejectJoin};

/// Which edition/build the lobby negotiates. Explicit labels, never
/// inferred from a path: a mismatched client refuses before start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiatedBuild {
    /// Edition label, e.g. `tft` or `roc`.
    pub edition: String,
    /// Version label, e.g. `1.29b`.
    pub version: String,
}

/// The map identity every peer must match before start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiatedMap {
    /// Wire path, compared byte for byte.
    pub protocol_path: Vec<u8>,
    /// Whole-file size, CRC-32, XOR/rotate mix and script-stream SHA-1.
    pub fingerprints: Fingerprints,
}

/// Timing policy. All bounds are caller configuration, not protocol
/// defaults: the original client's own cadences are unmeasured here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingPolicy {
    /// Milliseconds between host pings while waiting for pongs.
    pub ping_interval_ms: u64,
    /// Milliseconds without any frame before a peer times out.
    pub peer_timeout_ms: u64,
    /// Milliseconds a peer may lag before `START_LAG` is announced.
    pub lag_threshold_ms: u64,
    /// Milliseconds a countdown lasts before the game starts.
    pub countdown_ms: u64,
    /// Most ordered-action bytes retained per game, bounding memory.
    pub max_action_bytes: usize,
    /// Most queued ordered-action entries retained per turn, bounding
    /// zero-payload action flooding.
    pub max_action_count: usize,
    /// Most unverified lockstep turns retained for keepalive checksum
    /// comparison, bounding memory.
    pub max_pending_turns: usize,
    /// Most lobby chat lines retained, bounding memory.
    pub max_chat_lines: usize,
}

impl Default for TimingPolicy {
    fn default() -> Self {
        Self {
            ping_interval_ms: 5_000,
            peer_timeout_ms: 30_000,
            lag_threshold_ms: 10_000,
            countdown_ms: 5_000,
            max_action_bytes: 1 << 20,
            max_action_count: 1024,
            max_pending_turns: 64,
            max_chat_lines: 128,
        }
    }
}

/// Why a join was refused. Every variant is a refusal, never admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinRefusal {
    /// Host counter or entry key differs from the advertisement.
    StaleAdvertisement,
    /// The lobby is full.
    Full,
    /// The game already started.
    Started,
    /// The name is empty or already taken.
    Name,
    /// The peer key is already bound to another player.
    DuplicatePeer,
}

impl JoinRefusal {
    /// Standard `W3GS_REJECTJOIN` reason word where the pinned protocol defines
    /// an exact match; other local refusals return `None` rather than guessing.
    pub fn wire_code(&self) -> Option<u32> {
        match self {
            Self::Full => Some(REJECTJOIN_FULL),
            Self::Started => Some(REJECTJOIN_STARTED),
            Self::StaleAdvertisement | Self::Name | Self::DuplicatePeer => None,
        }
    }
}

/// One admitted lobby player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobbyPlayer {
    /// Assigned player id.
    pub pid: u8,
    /// Name bytes from the join request.
    pub name: Vec<u8>,
    /// Peer key from the join request.
    pub peer_key: u32,
    /// Client listen port from the join request.
    pub listen_port: u16,
    /// Download status: 255 unverified, 100 verified.
    pub download_status: u8,
    /// Slot status: 0 open, 1 closed, 2 occupied.
    pub slot_status: u8,
    /// Last frame time from this peer.
    pub last_seen_ms: u64,
    /// Last ping tick sent to this peer.
    pub last_ping_ms: u64,
    /// Wire tick value of the last ping sent to this peer, if any.
    pub last_ping_ticks: Option<u32>,
    /// When the lag began, if the peer is lagging.
    pub lagging_since_ms: Option<u64>,
    /// Whether the peer reported a loaded game.
    pub loaded: bool,
}

/// Lobby phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LobbyPhase {
    /// Advertising; clients may discover and request to join.
    Open,
    /// Countdown running; no new joins.
    Countdown {
        /// When the countdown began.
        started_ms: u64,
        /// Whether `poll` already reported the elapsed countdown.
        finished_reported: bool,
    },
    /// The game is running; discovery is not answered.
    Playing,
    /// The lobby is closed after a graceful end or a failure.
    Closed,
}

/// Events the caller must serve: frames to send or peers to drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbyEvent {
    /// Send a ping with this tick value to every listed peer.
    PingDue {
        /// Tick value to echo back in the pong.
        ticks: u32,
        /// Peers owed a ping.
        pids: Vec<u8>,
    },
    /// These peers missed their deadline; disconnect them.
    Timeout {
        /// Timed-out player ids.
        pids: Vec<u8>,
    },
    /// These peers crossed the lag threshold; announce `START_LAG`.
    LagStarted {
        /// Entries with elapsed milliseconds.
        entries: Vec<LagEntry>,
    },
    /// A lagging peer sent activity; announce `STOP_LAG`.
    LagStopped {
        /// Peer id and elapsed lag milliseconds.
        entry: LagEntry,
    },
    /// The countdown elapsed; deal the seed and start.
    CountdownFinished,
}

/// A retained ordered action: player id, four CRC bytes and payload, in
/// wire order. CRC bytes are retained without verification: the outgoing
/// checksum algorithm is not qualified against a captured 1.29.2 game frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedAction {
    /// Sending player id.
    pub player_id: u8,
    /// Four CRC bytes from the outgoing action, retained raw.
    pub crc: [u8; 4],
    /// Payload bytes after the checksum, in order.
    pub payload: Vec<u8>,
}

/// Result of flushing one lockstep turn into a `W3GS_INCOMING_ACTION` frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnDispatch {
    /// Turn number assigned to this dispatch (monotonic from 0).
    pub turn: u64,
    /// Ordered actions included in this turn.
    pub actions: Vec<OrderedAction>,
    /// Encoded `W3GS_INCOMING_ACTION` wire frame ready to broadcast.
    pub frame: Vec<u8>,
}

/// Why queuing or flushing a lockstep action failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionActionError {
    /// Actions are accepted only while the lobby is in [`LobbyPhase::Playing`].
    NotPlaying,
    /// The sending player id is not admitted.
    UnknownPlayer(u8),
    /// The retained action queue exceeded byte or entry count ceilings.
    Budget(&'static str),
    /// Encoding the turn frame failed.
    Encode(String),
    /// The turn counter overflowed `u64`.
    TurnOverflow,
    /// Backing allocation failed.
    Allocation,
}

impl std::fmt::Display for SessionActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPlaying => write!(f, "action arrived outside playing phase"),
            Self::UnknownPlayer(pid) => write!(f, "action player {pid} is not admitted"),
            Self::Budget(reason) => write!(f, "{reason}"),
            Self::Encode(err) => write!(f, "failed to encode incoming action turn: {err}"),
            Self::TurnOverflow => write!(f, "lockstep turn counter overflow"),
            Self::Allocation => write!(f, "action queue allocation failed"),
        }
    }
}

impl std::error::Error for SessionActionError {}

/// Verdict after recording one peer's `W3GS_OUTGOING_KEEPALIVE` checksum for a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepaliveVerdict {
    /// Recorded, still waiting on other active players for this turn.
    Pending {
        /// Turn number.
        turn: u64,
        /// Number of active peers that have submitted a matching checksum.
        received: usize,
        /// Total active peers required to agree.
        expected: usize,
    },
    /// Every active peer submitted the same checksum word for this turn.
    Verified {
        /// Turn number.
        turn: u64,
        /// Agreed raw checksum word (opaque; WC3's internal sim hash is not
        /// reimplemented here).
        checksum: u32,
    },
}

/// Why a `W3GS_OUTGOING_KEEPALIVE` report was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeepaliveError {
    /// Keepalives are accepted only while the lobby is in [`LobbyPhase::Playing`].
    NotPlaying,
    /// The reporting player id is not admitted.
    UnknownPlayer(u8),
    /// This player already reported a keepalive for the same turn.
    Duplicate {
        /// Turn number.
        turn: u64,
        /// Player id.
        pid: u8,
    },
    /// Too many unverified turns are retained simultaneously.
    TurnWindowExceeded {
        /// Configured ceiling.
        limit: usize,
    },
    /// Peer checksum differs from the first recorded checksum for this turn.
    /// The reference checksum is kept unchanged so later checks stay anchored.
    ChecksumMismatch {
        /// Turn number.
        turn: u64,
        /// First player id that established the reference word for `turn`.
        expected_pid: u8,
        /// Reference checksum word.
        expected: u32,
        /// Disagreeing player id.
        got_pid: u8,
        /// Disagreeing checksum word.
        got: u32,
    },
}

impl std::fmt::Display for KeepaliveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPlaying => write!(f, "keepalive arrived outside playing phase"),
            Self::UnknownPlayer(pid) => write!(f, "keepalive player {pid} is not admitted"),
            Self::Duplicate { turn, pid } => {
                write!(f, "duplicate keepalive from player {pid} for turn {turn}")
            }
            Self::TurnWindowExceeded { limit } => {
                write!(f, "unverified keepalive turn window exceeds {limit}")
            }
            Self::ChecksumMismatch {
                turn,
                expected_pid,
                expected,
                got_pid,
                got,
            } => write!(
                f,
                "keepalive checksum mismatch on turn {turn}: player {got_pid} sent 0x{got:08x}, expected 0x{expected:08x} from player {expected_pid}"
            ),
        }
    }
}

impl std::error::Error for KeepaliveError {}

#[derive(Debug, Clone)]
struct PendingTurnChecksums {
    reference_pid: u8,
    reference_checksum: u32,
    reported: BTreeMap<u8, u32>,
}

/// A classic lobby: slots, readiness, countdown, seed, ordered actions,
/// and peer-to-peer keepalive checksum agreement.
#[derive(Debug)]
pub struct ClassicLobby {
    build: NegotiatedBuild,
    map: NegotiatedMap,
    host_counter: u32,
    entry_key: u32,
    max_players: u8,
    phase: LobbyPhase,
    players: BTreeMap<u8, LobbyPlayer>,
    names: BTreeMap<Vec<u8>, u8>,
    timing: TimingPolicy,
    next_pid: u8,
    seed: Option<[u8; 4]>,
    turn: u64,
    actions: Vec<OrderedAction>,
    action_bytes: usize,
    pending_keepalives: BTreeMap<u64, PendingTurnChecksums>,
    chat: Vec<String>,
}

/// Uniqueness key for a lobby player name.
///
/// Player names are identity-bearing text from an untrusted peer: an NFD
/// spelling (`Cafe\u{301}`) and the NFC spelling of the same name must be
/// one player, and ASCII case must not admit `CAFE` beside `cafe`. Valid
/// UTF-8 names fold NFC + ASCII-lowercase (never full Unicode lowercase, so
/// `Ä` and `ä` stay distinct, matching `AssetPath`); non-UTF8 names keep
/// their authored bytes as the key, since the wire profile is byte-oriented
/// and ANSI bytes must round-trip unmangled.
fn player_name_key(name: &[u8]) -> Vec<u8> {
    use unicode_normalization::UnicodeNormalization as _;
    let Ok(text) = std::str::from_utf8(name) else {
        return name.to_vec();
    };
    if text.is_ascii() {
        return text.to_ascii_lowercase().into_bytes();
    }
    let nfc: String = if unicode_normalization::is_nfc(text) {
        text.to_owned()
    } else {
        text.nfc().collect()
    };
    nfc.to_ascii_lowercase().into_bytes()
}

impl ClassicLobby {
    /// Creates a lobby that admits up to `max_players` peers against the
    /// negotiated build, map and advertisement keys.
    pub fn new(
        build: NegotiatedBuild,
        map: NegotiatedMap,
        host_counter: u32,
        entry_key: u32,
        max_players: u8,
        timing: TimingPolicy,
    ) -> Self {
        Self {
            build,
            map,
            host_counter,
            entry_key,
            max_players: max_players.max(1),
            phase: LobbyPhase::Open,
            players: BTreeMap::new(),
            names: BTreeMap::new(),
            timing,
            next_pid: 1,
            seed: None,
            turn: 0,
            actions: Vec::new(),
            action_bytes: 0,
            pending_keepalives: BTreeMap::new(),
            chat: Vec::new(),
        }
    }

    /// Current lockstep turn counter (incremented on each [`Self::flush_turn`]).
    pub fn turn(&self) -> u64 {
        self.turn
    }

    /// Negotiated build labels.
    pub fn build(&self) -> &NegotiatedBuild {
        &self.build
    }

    /// Negotiated map identity.
    pub fn map(&self) -> &NegotiatedMap {
        &self.map
    }

    /// Current lobby phase.
    pub fn phase(&self) -> LobbyPhase {
        self.phase
    }

    /// Admitted players by id.
    pub fn players(&self) -> &BTreeMap<u8, LobbyPlayer> {
        &self.players
    }

    /// Negotiated game seed, once the countdown finishes.
    pub fn seed(&self) -> Option<[u8; 4]> {
        self.seed
    }

    /// Admits a join request, assigning the next player id. The host
    /// counter and entry key must equal the advertisement; anything else
    /// is a stale advertisement, not a join.
    pub fn join(&mut self, req: &IncomingJoin<'_>, now_ms: u64) -> Result<u8, JoinRefusal> {
        // Refuse before touching any registry, and before the pid check below
        // can burn `next_pid`: a rejected join must retain nothing.
        if self.players.len() >= self.max_players as usize {
            return Err(JoinRefusal::Full);
        }
        if req.host_counter != self.host_counter || req.entry_key != self.entry_key {
            return Err(JoinRefusal::StaleAdvertisement);
        }
        if !matches!(self.phase, LobbyPhase::Open) {
            return Err(JoinRefusal::Started);
        }
        if req.player_name.is_empty() {
            return Err(JoinRefusal::Name);
        }
        if self.names.contains_key(&player_name_key(req.player_name)) {
            return Err(JoinRefusal::Name);
        }
        if self.players.values().any(|p| p.peer_key == req.peer_key) {
            return Err(JoinRefusal::DuplicatePeer);
        }
        // Check pid exhaustion before mutating, so a refused join allocates
        // no pid and retains no name/player state.
        if self.next_pid == 255 {
            return Err(JoinRefusal::Full);
        }
        let pid = self.next_pid;
        self.next_pid += 1;
        self.players.insert(
            pid,
            LobbyPlayer {
                pid,
                name: req.player_name.to_vec(),
                peer_key: req.peer_key,
                listen_port: req.listen_port,
                download_status: super::classic_frame::lobby::DOWNLOAD_UNVERIFIED,
                slot_status: SLOT_OCCUPIED,
                last_seen_ms: now_ms,
                last_ping_ms: now_ms,
                last_ping_ticks: None,
                lagging_since_ms: None,
                loaded: false,
            },
        );
        self.names.insert(player_name_key(req.player_name), pid);
        Ok(pid)
    }

    /// Records a map-size report. A mismatched size refuses the peer's map
    /// before any readiness is published; a matching report with the
    /// have-map flag marks the map verified.
    pub fn report_map_size(
        &mut self,
        pid: u8,
        report: &MapSizeReport,
        now_ms: u64,
    ) -> Result<bool, MapMismatch> {
        let Some(player) = self.players.get_mut(&pid) else {
            return Err(MapMismatch::UnknownPlayer);
        };
        player.last_seen_ms = now_ms;
        if report.map_size != self.map.fingerprints.size {
            return Err(MapMismatch::Size {
                expected: self.map.fingerprints.size,
                got: report.map_size,
            });
        }
        if report.size_flag == super::classic_frame::lobby::MAPSIZE_HAVE_MAP {
            player.download_status = DOWNLOAD_VERIFIED;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Readiness of one player's slot.
    pub fn readiness(&self, pid: u8) -> Option<SlotReadiness> {
        self.players.get(&pid).map(|p| {
            SlotReadiness::of(&crate::classic_frame::slot_seed::RawSlot {
                pid: p.pid,
                download_status: p.download_status,
                slot_status: p.slot_status,
                computer: 0,
                team: 0,
                colour: 0,
                race: 0,
                computer_type: 1,
                handicap: 100,
            })
        })
    }

    /// True when every admitted player is map-verified and the lobby may
    /// start its countdown.
    pub fn all_ready(&self) -> bool {
        !self.players.is_empty()
            && self
                .players
                .keys()
                .all(|pid| matches!(self.readiness(*pid), Some(SlotReadiness::Ready)))
    }

    /// Begins the countdown. Refuses unless the lobby is open and ready.
    pub fn begin_countdown(&mut self, now_ms: u64) -> Result<(), &'static str> {
        if !matches!(self.phase, LobbyPhase::Open) {
            return Err("countdown needs an open lobby");
        }
        if !self.all_ready() {
            return Err("countdown needs every player map-verified");
        }
        self.phase = LobbyPhase::Countdown {
            started_ms: now_ms,
            finished_reported: false,
        };
        Ok(())
    }

    /// Finishes the countdown with the negotiated seed and enters play.
    /// The seed is caller-supplied deal bytes; equal seeds alone never prove
    /// equal random streams.
    pub fn finish_countdown(&mut self, seed: [u8; 4]) -> Result<(), &'static str> {
        if !matches!(self.phase, LobbyPhase::Countdown { .. }) {
            return Err("no countdown is running");
        }
        self.seed = Some(seed);
        self.phase = LobbyPhase::Playing;
        Ok(())
    }

    /// Queues one outgoing ordered action, preserving wire order and the
    /// raw CRC bytes. Refuses when the retained backlog would exceed the
    /// caller's byte or entry count budgets.
    pub fn queue_action(&mut self, action: OrderedAction) -> Result<(), &'static str> {
        if self.actions.len() >= self.timing.max_action_count {
            return Err("ordered-action backlog exceeds its count budget");
        }
        let len = action.payload.len();
        if self
            .action_bytes
            .checked_add(len)
            .is_none_or(|n| n > self.timing.max_action_bytes)
        {
            return Err("ordered-action backlog exceeds its byte budget");
        }
        self.actions
            .try_reserve(1)
            .map_err(|_| "ordered-action backlog allocation failed")?;
        self.action_bytes += len;
        self.actions.push(action);
        Ok(())
    }

    /// Records a validated `W3GS_OUTGOING_ACTION` frame during play.
    ///
    /// Returns `Some(LagEntry)` if this peer was lagging and should trigger
    /// `W3GS_STOP_LAG`.
    pub fn record_outgoing_action(
        &mut self,
        action: &OutgoingAction<'_>,
        now_ms: u64,
    ) -> Result<Option<LagEntry>, SessionActionError> {
        if !matches!(self.phase, LobbyPhase::Playing) {
            return Err(SessionActionError::NotPlaying);
        }
        if !self.players.contains_key(&action.player_id) {
            return Err(SessionActionError::UnknownPlayer(action.player_id));
        }
        if self.actions.len() >= self.timing.max_action_count {
            return Err(SessionActionError::Budget(
                "ordered-action backlog exceeds its count budget",
            ));
        }
        let len = action.payload.len();
        if self
            .action_bytes
            .checked_add(len)
            .is_none_or(|n| n > self.timing.max_action_bytes)
        {
            return Err(SessionActionError::Budget(
                "ordered-action backlog exceeds its byte budget",
            ));
        }
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(len)
            .map_err(|_| SessionActionError::Allocation)?;
        payload.extend_from_slice(action.payload);
        self.actions
            .try_reserve(1)
            .map_err(|_| SessionActionError::Allocation)?;
        self.action_bytes += len;
        self.actions.push(OrderedAction {
            player_id: action.player_id,
            crc: *action.checksum,
            payload,
        });
        Ok(self.touch_peer(action.player_id, now_ms))
    }

    /// Drains the current turn's queued actions into an ordered
    /// `W3GS_INCOMING_ACTION` wire frame and advances [`Self::turn`].
    ///
    /// When non-empty, computes the 2-byte ISO-HDLC CRC-32 prefix over the
    /// serialized subrecords via [`crc32_prefix`].
    pub fn flush_turn(
        &mut self,
        send_interval: u16,
        limits: ActionLimits,
        max_frame_bytes: usize,
    ) -> Result<TurnDispatch, SessionActionError> {
        if !matches!(self.phase, LobbyPhase::Playing) {
            return Err(SessionActionError::NotPlaying);
        }
        if self.actions.len() > limits.max_records {
            return Err(SessionActionError::Budget(
                "queued turn actions exceed incoming action record limit",
            ));
        }
        let next_turn = self
            .turn
            .checked_add(1)
            .ok_or(SessionActionError::TurnOverflow)?;
        let records: Vec<ActionRecord<'_>> = self
            .actions
            .iter()
            .map(|a| ActionRecord {
                player_id: a.player_id,
                payload: &a.payload,
            })
            .collect();
        let checksum_prefix = if records.is_empty() {
            None
        } else {
            Some(
                crc32_prefix(&records, limits)
                    .map_err(|e| SessionActionError::Encode(e.to_string()))?,
            )
        };
        let frame = encode_incoming_action(
            send_interval,
            checksum_prefix,
            &records,
            limits,
            max_frame_bytes,
        )
        .map_err(|e| SessionActionError::Encode(e.to_string()))?;
        let turn = self.turn;
        self.turn = next_turn;
        let actions = self.drain_actions();
        Ok(TurnDispatch {
            turn,
            actions,
            frame,
        })
    }

    /// Records one peer's `W3GS_OUTGOING_KEEPALIVE` checksum for `turn` and
    /// verifies agreement against the first peer checksum recorded for `turn`.
    ///
    /// Does not attempt to reimplement WC3's internal simulation hash. A
    /// disagreeing checksum returns [`KeepaliveError::ChecksumMismatch`]
    /// without overwriting the reference checksum.
    pub fn record_keepalive(
        &mut self,
        pid: u8,
        turn: u64,
        keepalive: Keepalive,
        now_ms: u64,
    ) -> Result<KeepaliveVerdict, KeepaliveError> {
        if !matches!(self.phase, LobbyPhase::Playing) {
            return Err(KeepaliveError::NotPlaying);
        }
        if !self.players.contains_key(&pid) {
            return Err(KeepaliveError::UnknownPlayer(pid));
        }
        let _ = self.touch_peer(pid, now_ms);
        let active_count = self.players.len();
        if !self.pending_keepalives.contains_key(&turn) {
            if self.pending_keepalives.len() >= self.timing.max_pending_turns {
                return Err(KeepaliveError::TurnWindowExceeded {
                    limit: self.timing.max_pending_turns,
                });
            }
            if active_count == 1 {
                return Ok(KeepaliveVerdict::Verified {
                    turn,
                    checksum: keepalive.checksum,
                });
            }
            let mut reported = BTreeMap::new();
            reported.insert(pid, keepalive.checksum);
            self.pending_keepalives.insert(
                turn,
                PendingTurnChecksums {
                    reference_pid: pid,
                    reference_checksum: keepalive.checksum,
                    reported,
                },
            );
            return Ok(KeepaliveVerdict::Pending {
                turn,
                received: 1,
                expected: active_count,
            });
        }
        let entry = self
            .pending_keepalives
            .get_mut(&turn)
            .expect("checked turn presence");
        if entry.reported.contains_key(&pid) {
            return Err(KeepaliveError::Duplicate { turn, pid });
        }
        if keepalive.checksum != entry.reference_checksum {
            return Err(KeepaliveError::ChecksumMismatch {
                turn,
                expected_pid: entry.reference_pid,
                expected: entry.reference_checksum,
                got_pid: pid,
                got: keepalive.checksum,
            });
        }
        entry.reported.insert(pid, keepalive.checksum);
        let received = entry.reported.len();
        if received >= active_count {
            let checksum = entry.reference_checksum;
            self.pending_keepalives.remove(&turn);
            Ok(KeepaliveVerdict::Verified { turn, checksum })
        } else {
            Ok(KeepaliveVerdict::Pending {
                turn,
                received,
                expected: active_count,
            })
        }
    }

    /// Takes every queued ordered action in wire order.
    pub fn drain_actions(&mut self) -> Vec<OrderedAction> {
        self.action_bytes = 0;
        std::mem::take(&mut self.actions)
    }

    /// Records lobby chat, retaining a bounded tail.
    pub fn chat(&mut self, message: &ChatMessage<'_>) {
        let line = format!(
            "{}: {}",
            message.from_pid,
            String::from_utf8_lossy(message.payload)
        );
        self.chat.push(line);
        while self.chat.len() > self.timing.max_chat_lines {
            self.chat.remove(0);
        }
    }

    /// Retained chat tail, oldest first.
    pub fn chat_log(&self) -> &[String] {
        &self.chat
    }

    /// Records activity from `pid` at `now_ms`. If the peer was lagging,
    /// clears its lag state and returns a `LagEntry` for `W3GS_STOP_LAG`.
    pub fn touch_peer(&mut self, pid: u8, now_ms: u64) -> Option<LagEntry> {
        let player = self.players.get_mut(&pid)?;
        player.last_seen_ms = now_ms;
        let since = player.lagging_since_ms.take()?;
        let elapsed_ms = u32::try_from(now_ms.saturating_sub(since)).unwrap_or(u32::MAX);
        Some(LagEntry { pid, elapsed_ms })
    }

    /// Records a `W3GS_PONG_TO_HOST` echo. When a ping tick is outstanding
    /// for `pid`, the echo must match it. Returns `Some(LagEntry)` if the
    /// peer recovered from lag.
    pub fn record_pong(
        &mut self,
        pid: u8,
        ticks: u32,
        now_ms: u64,
    ) -> Result<Option<LagEntry>, &'static str> {
        let Some(player) = self.players.get_mut(&pid) else {
            return Err("unknown player cannot pong");
        };
        if let Some(expected) = player.last_ping_ticks
            && ticks != expected
        {
            return Err("pong tick does not match last sent ping");
        }
        player.last_ping_ticks = None;
        Ok(self.touch_peer(pid, now_ms))
    }

    /// Marks a peer loaded. Returns `false` if unknown.
    pub fn mark_loaded(&mut self, pid: u8, now_ms: u64) -> bool {
        if let Some(player) = self.players.get_mut(&pid) {
            player.loaded = true;
            player.last_seen_ms = now_ms;
            player.lagging_since_ms = None;
            true
        } else {
            false
        }
    }

    /// True when at least one player is admitted and every admitted player
    /// has reported `W3GS_GAMELOADED_SELF`.
    pub fn all_loaded(&self) -> bool {
        !self.players.is_empty() && self.players.values().all(|p| p.loaded)
    }

    fn prune_departed_player(&mut self, player: LobbyPlayer) {
        self.names.remove(&player_name_key(&player.name));
        let remaining = self.players.len();
        self.pending_keepalives.retain(|_, pending| {
            pending.reported.remove(&player.pid);
            !pending.reported.is_empty() && pending.reported.len() < remaining
        });
    }

    /// Applies a graceful leave: removes the peer and reports its code.
    /// Unknown peers are refused rather than silently dropped.
    pub fn leave(&mut self, pid: u8, code: u32) -> Result<LeaveCode, &'static str> {
        let Some(player) = self.players.remove(&pid) else {
            return Err("unknown player cannot leave");
        };
        self.prune_departed_player(player);
        Ok(LeaveCode::of(code))
    }

    /// Kicks a peer with the lobby-leave code.
    pub fn kick(&mut self, pid: u8) -> Result<(), &'static str> {
        self.leave(pid, super::classic_frame::lobby::LEAVE_LOBBY)
            .map(|_| ())
    }

    /// Advances timeout, ping and lag bookkeeping at `now_ms`, returning
    /// the events the caller must serve. Countdown completion is reported
    /// once, when the elapsed countdown first reaches the policy.
    pub fn poll(&mut self, now_ms: u64, ticks: u32) -> Vec<LobbyEvent> {
        let mut events = Vec::new();
        let mut timed_out = Vec::new();
        let mut lagged = Vec::new();
        let mut ping_due = Vec::new();
        for player in self.players.values_mut() {
            if now_ms.saturating_sub(player.last_seen_ms) >= self.timing.peer_timeout_ms {
                timed_out.push(player.pid);
                continue;
            }
            if now_ms.saturating_sub(player.last_ping_ms) >= self.timing.ping_interval_ms {
                ping_due.push(player.pid);
                player.last_ping_ms = now_ms;
                player.last_ping_ticks = Some(ticks);
            }
            let silent = now_ms.saturating_sub(player.last_seen_ms);
            if silent >= self.timing.lag_threshold_ms && player.lagging_since_ms.is_none() {
                player.lagging_since_ms = Some(now_ms - silent);
                lagged.push(LagEntry {
                    pid: player.pid,
                    // Wire field is u32 ms (~49.7 days); saturate, never wrap.
                    elapsed_ms: u32::try_from(silent).unwrap_or(u32::MAX),
                });
            }
        }
        for pid in &timed_out {
            if let Some(player) = self.players.remove(pid) {
                self.prune_departed_player(player);
            }
        }
        if !timed_out.is_empty() {
            events.push(LobbyEvent::Timeout { pids: timed_out });
        }
        if !lagged.is_empty() {
            events.push(LobbyEvent::LagStarted { entries: lagged });
        }
        if !ping_due.is_empty() {
            events.push(LobbyEvent::PingDue {
                ticks,
                pids: ping_due,
            });
        }
        if let LobbyPhase::Countdown {
            started_ms,
            finished_reported,
        } = &mut self.phase
            && !*finished_reported
            && now_ms.saturating_sub(*started_ms) >= self.timing.countdown_ms
        {
            *finished_reported = true;
            events.push(LobbyEvent::CountdownFinished);
        }
        events
    }

    /// Closes the lobby; no further joins or countdowns are accepted.
    pub fn close(&mut self) {
        self.phase = LobbyPhase::Closed;
    }
}

/// Why a map report was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapMismatch {
    /// The reporting peer is not admitted.
    UnknownPlayer,
    /// Whole-file size differs from the negotiated map.
    Size {
        /// Negotiated size.
        expected: u32,
        /// Reported size.
        got: u32,
    },
}

/// Realm login phase for one Battle.net connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealmPhase {
    /// No realm connection.
    Disconnected,
    /// Init selector sent; waiting for the auth-info challenge.
    Challenge,
    /// Challenge accepted; version/key material sent, awaiting the verdict.
    VersionCheck,
    /// Version accepted; account logon in progress.
    Logon,
    /// Authenticated; entering chat.
    EnterChat,
    /// In a channel; may chat, list, advertise and join games.
    Channel,
}

/// Why a realm step failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealmFailure {
    /// The version check failed: key state plus the realm's description.
    VersionCheck {
        /// Classified key state.
        state: KeyState,
        /// Realm description bytes.
        description: Vec<u8>,
    },
    /// The account logon failed with this status word.
    Logon {
        /// Raw status word.
        status: u32,
    },
    /// The logon proof failed.
    LogonProof,
    /// The server token or challenge shape was malformed.
    Challenge(&'static str),
}

/// A realm client: version/auth failures, login, channels, chat, game
/// advertisement, listing and joining. Packet builders and parsers live in
/// `classic_frame::bncs`; this holds the phase each reply advances. Key and
/// password-proof math stay caller-supplied: this machine never derives
/// key material, and a failed step is an explicit `RealmFailure`, never a
/// silent retry.
#[derive(Debug)]
pub struct RealmSession {
    phase: RealmPhase,
    channel: Option<Vec<u8>>,
    logon_type: Option<[u8; 4]>,
    server_token: Option<[u8; 4]>,
    account: Option<Vec<u8>>,
    chat: Vec<String>,
    max_chat_lines: usize,
}

impl RealmSession {
    /// Starts disconnected.
    pub fn new(max_chat_lines: usize) -> Self {
        Self {
            phase: RealmPhase::Disconnected,
            channel: None,
            logon_type: None,
            server_token: None,
            account: None,
            chat: Vec::new(),
            max_chat_lines: max_chat_lines.max(1),
        }
    }

    /// Current realm phase.
    pub fn phase(&self) -> RealmPhase {
        self.phase
    }

    /// Begins the connection: the caller sends the init selector, then the
    /// auth-info request, and waits for the challenge.
    pub fn begin(&mut self) {
        self.phase = RealmPhase::Challenge;
    }

    /// Handles the auth-info challenge, retaining the logon type and server
    /// token for the version check. The version-check filename and equation
    /// stay caller-selected profile data: this compares nothing and proves
    /// nothing here.
    pub fn on_auth_info(&mut self, reply: &AuthInfoReply<'_>) -> Result<(), RealmFailure> {
        if self.phase != RealmPhase::Challenge {
            return Err(RealmFailure::Challenge("auth-info arrived out of phase"));
        }
        if reply.ver_file_name.is_empty() || reply.value_string_formula.is_empty() {
            return Err(RealmFailure::Challenge("auth-info challenge is empty"));
        }
        self.logon_type = Some(reply.logon_type);
        self.server_token = Some(reply.server_token);
        self.phase = RealmPhase::VersionCheck;
        Ok(())
    }

    /// Handles the version-check verdict. Anything but `Good` is an
    /// explicit failure carrying the realm's description.
    pub fn on_auth_check(&mut self, reply: &AuthCheckReply<'_>) -> Result<(), RealmFailure> {
        if self.phase != RealmPhase::VersionCheck {
            return Err(RealmFailure::Challenge("auth-check arrived out of phase"));
        }
        if reply.state != KeyState::Good {
            return Err(RealmFailure::VersionCheck {
                state: reply.state,
                description: reply.description.to_vec(),
            });
        }
        self.phase = RealmPhase::Logon;
        Ok(())
    }

    /// Handles the account-logon reply: status 0 with salt and server key
    /// continues to the proof step; anything else fails with its status.
    pub fn on_account_logon(
        &mut self,
        reply: &AccountLogonReply<'_>,
    ) -> Result<bool, RealmFailure> {
        if self.phase != RealmPhase::Logon {
            return Err(RealmFailure::Challenge(
                "account-logon arrived out of phase",
            ));
        }
        if reply.status != 0 || reply.salt.is_none() || reply.server_key.is_none() {
            return Err(RealmFailure::Logon {
                status: reply.status,
            });
        }
        Ok(true)
    }

    /// Handles the logon-proof reply: true continues to chat entry.
    pub fn on_account_logon_proof(&mut self, accepted: bool) -> Result<(), RealmFailure> {
        if self.phase != RealmPhase::Logon {
            return Err(RealmFailure::Challenge("logon-proof arrived out of phase"));
        }
        if !accepted {
            return Err(RealmFailure::LogonProof);
        }
        self.phase = RealmPhase::EnterChat;
        Ok(())
    }

    /// Enters the realm chat with the authenticated account name.
    pub fn enter_chat(&mut self, account: &[u8]) -> Result<(), RealmFailure> {
        if self.phase != RealmPhase::EnterChat {
            return Err(RealmFailure::Challenge("chat entry arrived out of phase"));
        }
        if account.is_empty() || account.len() > 32 {
            return Err(RealmFailure::Challenge("account name is empty or overlong"));
        }
        self.account = Some(account.to_vec());
        Ok(())
    }

    /// Joins a channel once the realm confirms chat entry.
    pub fn join_channel(&mut self, channel: &[u8]) -> Result<(), RealmFailure> {
        if self.phase != RealmPhase::EnterChat && self.phase != RealmPhase::Channel {
            return Err(RealmFailure::Challenge("channel join arrived out of phase"));
        }
        if channel.len() > 64 {
            return Err(RealmFailure::Challenge(
                "channel exceeds the 64-byte ceiling",
            ));
        }
        self.channel = Some(channel.to_vec());
        self.phase = RealmPhase::Channel;
        Ok(())
    }

    /// Current channel, if any.
    pub fn channel(&self) -> Option<&[u8]> {
        self.channel.as_deref()
    }

    /// Records a chat event's user and message, retaining a bounded tail.
    pub fn on_chat_event(&mut self, event: &ChatEvent<'_>) {
        if self.phase != RealmPhase::Channel {
            return;
        }
        let line = format!(
            "{:?} {}: {}",
            ChatEventKind::of(event.event),
            String::from_utf8_lossy(event.user),
            String::from_utf8_lossy(event.message)
        );
        self.chat.push(line);
        while self.chat.len() > self.max_chat_lines {
            self.chat.remove(0);
        }
    }

    /// Retained chat tail, oldest first.
    pub fn chat_log(&self) -> &[String] {
        &self.chat
    }

    /// Retained server token for version-check hashing, if any.
    pub fn server_token(&self) -> Option<[u8; 4]> {
        self.server_token
    }

    /// Retained logon type, if any.
    pub fn logon_type(&self) -> Option<[u8; 4]> {
        self.logon_type
    }
}

/// Client-side lifecycle phase for a classic W3GS game connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientPhase {
    /// Not connected to a host.
    Disconnected,
    /// `W3GS_REQJOIN` sent; waiting for `W3GS_SLOTINFOJOIN` or `W3GS_REJECTJOIN`.
    Joining,
    /// Admitted; waiting for `W3GS_MAPCHECK`.
    MapCheck,
    /// Selected map verified and `W3GS_MAPSIZE` prepared; waiting in lobby.
    Lobby,
    /// Countdown started; waiting for `W3GS_COUNTDOWN_END`.
    Countdown,
    /// Countdown ended; loading map before sending `W3GS_GAMELOADED_SELF`.
    Loading,
    /// Loaded and exchanging ordered lockstep turns.
    Playing,
    /// Left gracefully with the classified leave code.
    Left(LeaveCode),
    /// Refused by the host or terminated by a protocol error.
    Failed,
}

/// One ordered subrecord owned by a [`ClassicClient`] after frame validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientActionRecord {
    /// Sending player id.
    pub player_id: u8,
    /// Raw action payload bytes, in wire order.
    pub payload: Vec<u8>,
}

/// Errors produced by [`ClassicClient`] state transitions.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Message arrived in the wrong lifecycle phase.
    #[error("classic client received message outside expected phase {expected:?}, got {actual:?}")]
    OutOfPhase {
        /// Phase required by this transition.
        expected: ClientPhase,
        /// Current client phase.
        actual: ClientPhase,
    },
    /// `W3GS_SLOTINFOJOIN` was not the expected profile.
    #[error("classic client expected W3GS_SLOTINFOJOIN, got W3GS_SLOTINFO")]
    ExpectedSlotInfoJoin,
    /// `W3GS_SLOTINFO` was not the expected profile.
    #[error("classic client expected W3GS_SLOTINFO, got W3GS_SLOTINFOJOIN")]
    ExpectedSlotInfo,
    /// Selected local map failed verification against `W3GS_MAPCHECK`.
    #[error(transparent)]
    MapCheck(#[from] MapCheckError),
    /// Malformed lobby control frame.
    #[error(transparent)]
    Lobby(#[from] LobbyError),
    /// Malformed action frame.
    #[error(transparent)]
    Action(#[from] ActionError),
    /// Incoming action frame's 2-byte checksum prefix did not match
    /// [`crate::classic_frame::action::crc32_prefix`].
    #[error("incoming action CRC-32 prefix mismatch on turn {turn}")]
    ChecksumMismatch {
        /// Turn number where the mismatch occurred.
        turn: u64,
    },
    /// Turn counter overflowed `u64`.
    #[error("classic client turn counter overflow")]
    TurnOverflow,
    /// Buffer allocation failed.
    #[error("classic client allocation failed")]
    Allocation,
}

/// Socket-free client-side state machine mirroring [`ClassicLobby`].
#[derive(Debug)]
pub struct ClassicClient {
    phase: ClientPhase,
    pid: Option<u8>,
    seed: Option<[u8; 4]>,
    slots: Vec<RawSlot>,
    reject_reason: Option<RejectJoin>,
    turn: u64,
    max_action_bytes: usize,
}

impl ClassicClient {
    /// Starts disconnected with an explicit per-turn action byte cap.
    pub fn new(max_action_bytes: usize) -> Self {
        Self {
            phase: ClientPhase::Disconnected,
            pid: None,
            seed: None,
            slots: Vec::new(),
            reject_reason: None,
            turn: 0,
            max_action_bytes,
        }
    }

    /// Current client phase.
    pub fn phase(&self) -> ClientPhase {
        self.phase
    }

    /// Assigned player id, once `W3GS_SLOTINFOJOIN` is accepted.
    pub fn pid(&self) -> Option<u8> {
        self.pid
    }

    /// Latest seed bytes received in `W3GS_SLOTINFOJOIN` or `W3GS_SLOTINFO`.
    pub fn seed(&self) -> Option<[u8; 4]> {
        self.seed
    }

    /// Latest slot records received from the host.
    pub fn slots(&self) -> &[RawSlot] {
        &self.slots
    }

    /// Host rejection reason, if [`Self::on_reject_join`] fired.
    pub fn reject_reason(&self) -> Option<RejectJoin> {
        self.reject_reason
    }

    /// Number of incoming action turns accepted so far.
    pub fn turn(&self) -> u64 {
        self.turn
    }

    /// Transition `Disconnected -> Joining` after sending `W3GS_REQJOIN`.
    pub fn begin_join(&mut self) -> Result<(), ClientError> {
        if self.phase != ClientPhase::Disconnected {
            return Err(ClientError::OutOfPhase {
                expected: ClientPhase::Disconnected,
                actual: self.phase,
            });
        }
        self.phase = ClientPhase::Joining;
        Ok(())
    }

    /// Record a `W3GS_REJECTJOIN` refusal and enter [`ClientPhase::Failed`].
    pub fn on_reject_join(&mut self, reject: RejectJoin) -> Result<(), ClientError> {
        if self.phase != ClientPhase::Joining {
            return Err(ClientError::OutOfPhase {
                expected: ClientPhase::Joining,
                actual: self.phase,
            });
        }
        self.reject_reason = Some(reject);
        self.phase = ClientPhase::Failed;
        Ok(())
    }

    /// Accept `W3GS_SLOTINFOJOIN`, retaining the assigned pid, seed and slots.
    pub fn on_slotinfojoin(&mut self, record: &SlotSeedRecord) -> Result<u8, ClientError> {
        if self.phase != ClientPhase::Joining {
            return Err(ClientError::OutOfPhase {
                expected: ClientPhase::Joining,
                actual: self.phase,
            });
        }
        let SlotSeedRecord::SlotInfoJoin { info, join } = record else {
            return Err(ClientError::ExpectedSlotInfoJoin);
        };
        self.pid = Some(join.pid);
        self.seed = Some(info.random_seed);
        self.slots = info.slots.clone();
        self.phase = ClientPhase::MapCheck;
        Ok(join.pid)
    }

    /// Verify a `W3GS_MAPCHECK` frame against the caller's selected local map.
    ///
    /// On success, transitions `MapCheck -> Lobby` and returns the 13-byte
    /// `W3GS_MAPSIZE` reply using `reply_prefix`. On failure, transitions to
    /// [`ClientPhase::Failed`] and returns the refusal without emitting a reply.
    pub fn on_map_check(
        &mut self,
        frame: &OwnedFrame,
        selected: SelectedMap<'_>,
        budget: MapCheckBudget,
        reply_prefix: [u8; 4],
    ) -> Result<[u8; 13], ClientError> {
        if self.phase != ClientPhase::MapCheck {
            return Err(ClientError::OutOfPhase {
                expected: ClientPhase::MapCheck,
                actual: self.phase,
            });
        }
        match frame.bind_selected_map(selected, budget) {
            Ok(matched) => {
                self.phase = ClientPhase::Lobby;
                Ok(matched.map_size_reply(reply_prefix))
            }
            Err(err) => {
                self.phase = ClientPhase::Failed;
                Err(ClientError::MapCheck(err))
            }
        }
    }

    /// Accept a `W3GS_SLOTINFO` update while waiting in the lobby or countdown.
    pub fn on_slotinfo(&mut self, record: &SlotSeedRecord) -> Result<(), ClientError> {
        if !matches!(self.phase, ClientPhase::Lobby | ClientPhase::Countdown) {
            return Err(ClientError::OutOfPhase {
                expected: ClientPhase::Lobby,
                actual: self.phase,
            });
        }
        let SlotSeedRecord::SlotInfo(info) = record else {
            return Err(ClientError::ExpectedSlotInfo);
        };
        self.seed = Some(info.random_seed);
        self.slots = info.slots.clone();
        Ok(())
    }

    /// Handle `W3GS_COUNTDOWN_START` (`true`) or `W3GS_COUNTDOWN_END` (`false`).
    pub fn on_countdown(&mut self, start: bool) -> Result<(), ClientError> {
        if start {
            if self.phase != ClientPhase::Lobby {
                return Err(ClientError::OutOfPhase {
                    expected: ClientPhase::Lobby,
                    actual: self.phase,
                });
            }
            self.phase = ClientPhase::Countdown;
        } else {
            if self.phase != ClientPhase::Countdown {
                return Err(ClientError::OutOfPhase {
                    expected: ClientPhase::Countdown,
                    actual: self.phase,
                });
            }
            self.phase = ClientPhase::Loading;
        }
        Ok(())
    }

    /// Transition `Loading -> Playing` once `W3GS_GAMELOADED_SELF` is sent.
    pub fn mark_loaded(&mut self) -> Result<(), ClientError> {
        if self.phase != ClientPhase::Loading {
            return Err(ClientError::OutOfPhase {
                expected: ClientPhase::Loading,
                actual: self.phase,
            });
        }
        self.phase = ClientPhase::Playing;
        Ok(())
    }

    /// Accept a `W3GS_INCOMING_ACTION` or `W3GS_INCOMING_ACTION2` frame in play.
    ///
    /// When `verify_crc32` is true, validates the 2-byte checksum prefix via
    /// [`verify_incoming_crc32_prefix`] (ISO-HDLC CRC-32 low 16 bits LE per
    /// GHost++ convention; disable if inspecting unverified original 1.29.2
    /// captures whose checksum differs).
    pub fn on_incoming_actions(
        &mut self,
        frame: &OwnedFrame,
        limits: ActionLimits,
        verify_crc32: bool,
    ) -> Result<Vec<ClientActionRecord>, ClientError> {
        if self.phase != ClientPhase::Playing {
            return Err(ClientError::OutOfPhase {
                expected: ClientPhase::Playing,
                actual: self.phase,
            });
        }
        let parsed = frame.incoming_actions(limits)?;
        if verify_crc32 && !verify_incoming_crc32_prefix(&parsed) {
            return Err(ClientError::ChecksumMismatch { turn: self.turn });
        }
        let mut total_bytes = 0usize;
        let mut out = Vec::new();
        out.try_reserve_exact(parsed.records.len())
            .map_err(|_| ClientError::Allocation)?;
        for record in &parsed.records {
            total_bytes = total_bytes
                .checked_add(record.payload.len())
                .ok_or(ClientError::Allocation)?;
            if total_bytes > self.max_action_bytes {
                return Err(ClientError::Allocation);
            }
            let mut payload = Vec::new();
            payload
                .try_reserve_exact(record.payload.len())
                .map_err(|_| ClientError::Allocation)?;
            payload.extend_from_slice(record.payload);
            out.push(ClientActionRecord {
                player_id: record.player_id,
                payload,
            });
        }
        self.turn = self.turn.checked_add(1).ok_or(ClientError::TurnOverflow)?;
        Ok(out)
    }

    /// Record a graceful leave and transition to [`ClientPhase::Left`].
    pub fn on_leave(&mut self, code: u32) -> LeaveCode {
        let classified = LeaveCode::of(code);
        self.phase = ClientPhase::Left(classified);
        classified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lobby_refuses_nfd_nfc_and_ascii_case_name_twins() {
        let timing = TimingPolicy::default();
        let mut lobby = ClassicLobby::new(
            NegotiatedBuild {
                edition: "roc".into(),
                version: "1.29b".into(),
            },
            NegotiatedMap {
                protocol_path: b"Maps\\test.w3m".to_vec(),
                fingerprints: Fingerprints {
                    size: 1,
                    crc32: 0,
                    xoro: 0,
                    sha1: [0; 20],
                },
            },
            7,
            9,
            8,
            timing,
        );
        fn join(name: &[u8], peer_key: u32) -> IncomingJoin<'_> {
            IncomingJoin {
                host_counter: 7,
                entry_key: 9,
                unknown: 0,
                listen_port: 6112,
                peer_key,
                player_name: name,
                address_tail: &[0; 10],
            }
        }
        // NFC Café admitted; its NFD twin and ASCII-case twin are one name.
        lobby.join(&join("Caf\u{e9}".as_bytes(), 1), 0).unwrap();
        lobby.join(&join(b"cafe", 6), 0).unwrap();
        assert_eq!(
            lobby.join(&join("Cafe\u{301}".as_bytes(), 2), 0),
            Err(JoinRefusal::Name)
        );
        assert_eq!(lobby.join(&join(b"CAFE", 3), 0), Err(JoinRefusal::Name));
        // Authored bytes retained for display/wire fidelity.
        assert_eq!(
            lobby.players().values().next().unwrap().name,
            "Caf\u{e9}".as_bytes()
        );
        // Non-UTF8 (ANSI) names keep byte identity and still deduplicate.
        lobby.join(&join(b"Caf\xe9", 4), 0).unwrap();
        assert_eq!(lobby.join(&join(b"Caf\xe9", 5), 0), Err(JoinRefusal::Name));
    }

    #[test]
    fn lag_elapsed_saturates_at_wire_max_instead_of_wrapping() {
        let timing = TimingPolicy {
            peer_timeout_ms: u64::MAX,
            lag_threshold_ms: 10_000,
            ..TimingPolicy::default()
        };
        let mut lobby = ClassicLobby::new(
            NegotiatedBuild {
                edition: "roc".into(),
                version: "1.29b".into(),
            },
            NegotiatedMap {
                protocol_path: b"Maps\\test.w3m".to_vec(),
                fingerprints: Fingerprints {
                    size: 1,
                    crc32: 0,
                    xoro: 0,
                    sha1: [0; 20],
                },
            },
            7,
            9,
            8,
            timing,
        );
        let req = IncomingJoin {
            host_counter: 7,
            entry_key: 9,
            unknown: 0,
            listen_port: 6112,
            peer_key: 42,
            player_name: b"peer",
            address_tail: &[0; 10],
        };
        let pid = lobby.join(&req, 0).unwrap();
        let events = lobby.poll(u64::from(u32::MAX) + 5_000, 1);
        assert!(
            events.contains(&LobbyEvent::LagStarted {
                entries: vec![LagEntry {
                    pid,
                    elapsed_ms: u32::MAX,
                }],
            }),
            "expected saturated lag entry, got {events:?}"
        );
    }

    #[test]
    fn countdown_finished_is_reported_once_across_repeated_polls() {
        let timing = TimingPolicy {
            peer_timeout_ms: 60_000,
            lag_threshold_ms: 60_000,
            ping_interval_ms: 60_000,
            countdown_ms: 5_000,
            ..TimingPolicy::default()
        };
        let mut lobby = ClassicLobby::new(
            NegotiatedBuild {
                edition: "roc".into(),
                version: "1.29b".into(),
            },
            NegotiatedMap {
                protocol_path: b"Maps\\test.w3m".to_vec(),
                fingerprints: Fingerprints {
                    size: 1,
                    crc32: 0,
                    xoro: 0,
                    sha1: [0; 20],
                },
            },
            7,
            9,
            8,
            timing,
        );
        let pid = lobby
            .join(
                &IncomingJoin {
                    host_counter: 7,
                    entry_key: 9,
                    unknown: 0,
                    listen_port: 6112,
                    peer_key: 42,
                    player_name: b"peer",
                    address_tail: &[0; 10],
                },
                0,
            )
            .unwrap();
        lobby
            .report_map_size(
                pid,
                &MapSizeReport {
                    prefix: [0; 4],
                    map_size: 1,
                    size_flag: crate::classic_frame::lobby::MAPSIZE_HAVE_MAP,
                },
                0,
            )
            .unwrap();
        lobby.begin_countdown(0).unwrap();
        let first = lobby.poll(4_999, 1);
        assert!(!first.contains(&LobbyEvent::CountdownFinished));
        for now_ms in [5_000, 5_001, 10_000] {
            let events = lobby.poll(now_ms, 1);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| **e == LobbyEvent::CountdownFinished)
                    .count(),
                u32::from(now_ms == 5_000) as usize,
                "countdown finish must fire exactly once, got {events:?} at {now_ms}"
            );
        }
        assert!(lobby.finish_countdown([1, 2, 3, 4]).is_ok());
        assert!(lobby.finish_countdown([5, 6, 7, 8]).is_err());
        assert_eq!(lobby.seed(), Some([1, 2, 3, 4]));
    }

    fn test_lobby(timing: TimingPolicy, max_players: u8) -> ClassicLobby {
        ClassicLobby::new(
            NegotiatedBuild {
                edition: "tft".into(),
                version: "1.29b".into(),
            },
            NegotiatedMap {
                protocol_path: b"Maps\\test.w3x".to_vec(),
                fingerprints: Fingerprints {
                    size: 16,
                    crc32: 0,
                    xoro: 0,
                    sha1: [0; 20],
                },
            },
            7,
            9,
            max_players,
            timing,
        )
    }

    fn join_req(name: &[u8], peer_key: u32) -> IncomingJoin<'_> {
        IncomingJoin {
            host_counter: 7,
            entry_key: 9,
            unknown: 0,
            listen_port: 6112,
            peer_key,
            player_name: name,
            address_tail: &[0; 10],
        }
    }

    #[test]
    fn normalized_name_is_released_on_leave_and_timeout() {
        let timing = TimingPolicy {
            peer_timeout_ms: 1_000,
            lag_threshold_ms: 500,
            ping_interval_ms: 400,
            ..TimingPolicy::default()
        };
        let mut lobby = test_lobby(timing, 4);
        let pid1 = lobby.join(&join_req("Caf\u{e9}".as_bytes(), 1), 0).unwrap();
        lobby
            .leave(pid1, crate::classic_frame::lobby::LEAVE_LOBBY)
            .unwrap();
        let pid2 = lobby
            .join(&join_req("Cafe\u{301}".as_bytes(), 2), 100)
            .unwrap();
        let events = lobby.poll(1_100, 1);
        assert!(events.contains(&LobbyEvent::Timeout { pids: vec![pid2] }));
        assert!(
            lobby
                .join(&join_req("CAF\u{c9}".as_bytes(), 3), 1_200)
                .is_ok()
        );
    }

    #[test]
    fn zero_byte_action_flood_hits_count_ceiling_and_lag_recovers_on_pong() {
        let timing = TimingPolicy {
            ping_interval_ms: 100,
            lag_threshold_ms: 200,
            peer_timeout_ms: 1_000,
            max_action_count: 2,
            ..TimingPolicy::default()
        };
        let mut lobby = test_lobby(timing, 4);
        let pid = lobby.join(&join_req(b"peer", 1), 0).unwrap();
        for _ in 0..2 {
            lobby
                .queue_action(OrderedAction {
                    player_id: pid,
                    crc: [0; 4],
                    payload: Vec::new(),
                })
                .unwrap();
        }
        assert!(
            lobby
                .queue_action(OrderedAction {
                    player_id: pid,
                    crc: [0; 4],
                    payload: Vec::new(),
                })
                .is_err()
        );

        let events = lobby.poll(250, 77);
        assert!(events.contains(&LobbyEvent::PingDue {
            ticks: 77,
            pids: vec![pid],
        }));
        assert!(matches!(
            events.iter().find(|e| matches!(e, LobbyEvent::LagStarted { .. })),
            Some(LobbyEvent::LagStarted { entries }) if entries[0].pid == pid
        ));
        assert!(lobby.record_pong(pid, 76, 260).is_err());
        let recovered = lobby.record_pong(pid, 77, 260).unwrap();
        assert_eq!(
            recovered,
            Some(LagEntry {
                pid,
                elapsed_ms: 260,
            })
        );
    }

    #[test]
    fn keepalive_verifies_agreement_refuses_mismatch_duplicate_and_window_overflow() {
        let timing = TimingPolicy {
            max_pending_turns: 1,
            countdown_ms: 0,
            ..TimingPolicy::default()
        };
        let mut lobby = test_lobby(timing, 4);
        let p1 = lobby.join(&join_req(b"alpha", 1), 0).unwrap();
        let p2 = lobby.join(&join_req(b"beta", 2), 0).unwrap();
        for pid in [p1, p2] {
            lobby
                .report_map_size(
                    pid,
                    &MapSizeReport {
                        prefix: [0; 4],
                        size_flag: crate::classic_frame::lobby::MAPSIZE_HAVE_MAP,
                        map_size: 16,
                    },
                    0,
                )
                .unwrap();
        }
        lobby.begin_countdown(0).unwrap();
        lobby.finish_countdown([1, 2, 3, 4]).unwrap();

        assert_eq!(
            lobby
                .record_keepalive(
                    p1,
                    0,
                    Keepalive {
                        unknown: 0,
                        checksum: 0xDEAD_BEEF,
                    },
                    10,
                )
                .unwrap(),
            KeepaliveVerdict::Pending {
                turn: 0,
                received: 1,
                expected: 2,
            }
        );
        assert_eq!(
            lobby.record_keepalive(
                p1,
                0,
                Keepalive {
                    unknown: 0,
                    checksum: 0xDEAD_BEEF,
                },
                11,
            ),
            Err(KeepaliveError::Duplicate { turn: 0, pid: p1 })
        );
        assert_eq!(
            lobby.record_keepalive(
                p2,
                1,
                Keepalive {
                    unknown: 0,
                    checksum: 0x1111_1111,
                },
                12,
            ),
            Err(KeepaliveError::TurnWindowExceeded { limit: 1 })
        );
        assert_eq!(
            lobby.record_keepalive(
                p2,
                0,
                Keepalive {
                    unknown: 0,
                    checksum: 0xBAD0_0000,
                },
                13,
            ),
            Err(KeepaliveError::ChecksumMismatch {
                turn: 0,
                expected_pid: p1,
                expected: 0xDEAD_BEEF,
                got_pid: p2,
                got: 0xBAD0_0000,
            })
        );
        // Reference checksum stayed intact: matching submission verifies cleanly.
        assert_eq!(
            lobby
                .record_keepalive(
                    p2,
                    0,
                    Keepalive {
                        unknown: 0,
                        checksum: 0xDEAD_BEEF,
                    },
                    14,
                )
                .unwrap(),
            KeepaliveVerdict::Verified {
                turn: 0,
                checksum: 0xDEAD_BEEF,
            }
        );

        // Pending turn is cleared once departure leaves remaining peers satisfied.
        assert!(matches!(
            lobby.record_keepalive(
                p1,
                1,
                Keepalive {
                    unknown: 0,
                    checksum: 0xCAFE_BABE,
                },
                15,
            ),
            Ok(KeepaliveVerdict::Pending { .. })
        ));
        lobby
            .leave(p2, crate::classic_frame::lobby::LEAVE_DISCONNECT)
            .unwrap();
        assert_eq!(
            lobby
                .record_keepalive(
                    p1,
                    2,
                    Keepalive {
                        unknown: 0,
                        checksum: 0x2222_2222,
                    },
                    16,
                )
                .unwrap(),
            KeepaliveVerdict::Verified {
                turn: 2,
                checksum: 0x2222_2222,
            }
        );
    }
}
