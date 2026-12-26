//! Local WebSocket session host: admits peers by reconnect token, binds each connection to a
//! player slot and drives a [`SessionAuthority`] clock. The default authority is the harness
//! [`Session`].
//!
//! The caller owns the loop. [`Host::poll`] performs one bounded service pass, so a test or
//! launcher can run it on a thread and stop it deterministically.

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    net::{SocketAddr, TcpListener, TcpStream},
    time::{Duration, Instant},
};

use pcx_sim::{FX_ONE, TICK_MS, World};
use sha2::{Digest, Sha256};
use tracing::{debug, error, info, warn};
use tungstenite::{Message, WebSocket, protocol::WebSocketConfig};

use crate::{
    Peer, encode_world_payload,
    session::{
        MAX_PACKET_BYTES, MAX_PLAYERS, Session, SessionAuthority, SessionError, SessionIdentity,
    },
};

mod admission;

const TICK_INTERVAL: Duration = Duration::from_millis(TICK_MS as u64);
// Joining requires a token message; an idle socket cannot hold a slot open.
const JOIN_DEADLINE: Duration = Duration::from_secs(5);
// Bounds per-peer work per pass so one busy browser cannot monopolize the clock.
const MESSAGES_PER_PEER_PER_POLL: usize = 32;
const WRITE_BUFFER_BYTES: usize = 64 * 1024;
const TOKEN_HEX_LEN: usize = 32;

struct Connection {
    socket: WebSocket<admission::Io<TcpStream>>,
    player: Option<u8>,
    deadline: Instant,
}

fn blocked(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(e) if e.kind() == ErrorKind::WouldBlock)
}

fn send(connection: &mut Connection, message: Message) -> bool {
    // A blocked send retains its frame in tungstenite's write buffer, bounded
    // by `max_write_buffer_size`; a peer that never drains fills that buffer
    // and the send then errors, closing the connection in `poll`.
    match connection.socket.send(message) {
        Ok(()) => true,
        Err(e) if blocked(&e) => true, // tungstenite retains the unfinished frame for flush().
        Err(e) => {
            // The caller treats false as "drop this connection"; without
            // the cause that teardown is undebuggable.
            error!(player = ?connection.player, "session send failed, closing connection: {e}");
            false
        }
    }
}

/// The harness world: one unit per player slot, placed at fixed offsets.
///
/// Stands in for map initialization, which is not wired to this session yet.
pub fn local_world() -> World {
    let mut world = World::empty();
    for player in 0..MAX_PLAYERS {
        world.spawn(player, player as i32 * 2 * FX_ONE, 0);
    }
    world
}

/// A TCP/WebSocket host for one authority. The default is the harness [`Session`].
pub struct Host<A: SessionAuthority = Session> {
    listener: TcpListener,
    authority: A,
    identity: SessionIdentity,
    connections: BTreeMap<Peer, Connection>,
    pending: Vec<(SocketAddr, admission::Pending<TcpStream>)>,
    /// token -> player; inserted only after admission, never removed, so its
    /// growth is bounded by the authority roster (see `player_for_new_token`).
    slots: BTreeMap<String, u8>,
    /// Browser `Origin` values admitted at handshake beyond loopback pages;
    /// empty by default (see `admission::OriginGate`).
    allowed_origins: std::sync::Arc<[String]>,
    next_peer: u32,
    next_tick: Instant,
    /// One lag warning per lag episode; reset when the clock catches up.
    tick_lag_reported: bool,
}

impl Host {
    /// Hosts the harness session over `world`, with `seed` as its new-game seed.
    pub fn bind(address: &str, world: World, seed: u64) -> io::Result<Self> {
        Self::with_authority(address, Session::new(world, seed))
    }
}

impl<A: SessionAuthority> Host<A> {
    /// Every joining peer is told this authority's identity and must verify it before play.
    pub fn with_authority(address: &str, authority: A) -> io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            identity: authority.identity(),
            authority,
            connections: BTreeMap::new(),
            pending: Vec::new(),
            slots: BTreeMap::new(),
            allowed_origins: std::sync::Arc::from([]),
            next_peer: 0,
            next_tick: Instant::now() + TICK_INTERVAL,
            tick_lag_reported: false,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Admit browser pages whose `Origin` exactly matches one of `origins`
    /// (scheme + host + port, case-insensitive) at handshake. Loopback-page
    /// origins and origin-less non-browser clients are always admitted;
    /// any other browser origin is refused with 403 before tokens are read.
    pub fn set_allowed_origins(&mut self, origins: impl IntoIterator<Item = String>) {
        self.allowed_origins = origins
            .into_iter()
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .collect();
    }

    /// Runs one service pass at `now`: accepts, admits, reads, closes, then advances
    /// the shared clock when a tick is due. An authority that stops ends the pass with an error.
    pub fn poll(&mut self, now: Instant) -> io::Result<()> {
        self.debug_lag(now);
        // One accept per poll. An accepted stream that cannot be configured
        // or admitted is dropped (closed) here, not leaked into `pending`.
        match self.listener.accept() {
            Ok((stream, remote)) => {
                if self.connections.len().saturating_add(self.pending.len()) >= MAX_PLAYERS as usize
                {
                    warn!(remote = %remote, connections = self.connections.len(), pending = self.pending.len(), "session_server: peer dropped at capacity");
                    // Drop `stream`, closing the socket.
                } else if stream.set_nonblocking(true).is_err() || stream.set_nodelay(true).is_err()
                {
                    warn!(remote = %remote, "session_server: peer dropped configuring socket");
                    // Drop `stream`, closing the socket.
                } else {
                    debug!(remote = %remote, "session_server: handshake started");
                    let config = WebSocketConfig::default()
                        .max_message_size(Some(MAX_PACKET_BYTES))
                        .max_frame_size(Some(MAX_PACKET_BYTES))
                        .max_write_buffer_size(WRITE_BUFFER_BYTES)
                        .write_buffer_size(0);
                    self.pending.push((
                        remote,
                        admission::Pending::new(
                            stream,
                            config,
                            now,
                            std::sync::Arc::clone(&self.allowed_origins),
                        ),
                    ));
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => warn!(error = %e, "session_server: accept failed"),
        }
        let mut at = 0;
        while at < self.pending.len() {
            match self.pending[at].1.poll(now) {
                Ok(None) => at += 1,
                Ok(Some(socket)) => {
                    let (remote, _) = self.pending.swap_remove(at);
                    self.next_peer = self
                        .next_peer
                        .checked_add(1)
                        .ok_or_else(|| io::Error::other("peer IDs exhausted"))?;
                    let peer = Peer(self.next_peer);
                    debug!(peer = peer.0, remote = %remote, "session_server: handshake complete");
                    self.connections.insert(
                        peer,
                        Connection {
                            socket,
                            player: None,
                            deadline: now + JOIN_DEADLINE,
                        },
                    );
                }
                Err(e) => {
                    let (remote, _) = self.pending.swap_remove(at);
                    debug!(remote = %remote, error = %e, "session_server: handshake refused");
                }
            }
        }
        let mut closed: Vec<(Peer, &'static str)> = vec![];
        for (&peer, connection) in &mut self.connections {
            match connection.socket.flush() {
                Err(e) if !blocked(&e) => {
                    debug!(peer = peer.0, player = connection.player, error = %e, "session_server: peer flush failed; closing");
                    closed.push((peer, "flush"));
                    continue;
                }
                _ => {}
            }
            if connection.player.is_none() && now > connection.deadline {
                debug!(
                    peer = peer.0,
                    "session_server: peer never sent a token; closing"
                );
                closed.push((peer, "join_deadline"));
                continue;
            }
            for _ in 0..MESSAGES_PER_PEER_PER_POLL {
                match connection.socket.read() {
                    Ok(Message::Text(token)) if connection.player.is_none() => {
                        if token.len() != TOKEN_HEX_LEN
                            || !token.bytes().all(|c| c.is_ascii_hexdigit())
                        {
                            // Never log the token itself.
                            warn!(
                                peer = peer.0,
                                "session_server: malformed reconnect token; closing"
                            );
                            closed.push((peer, "bad_token"));
                            break;
                        }
                        let known = self.slots.contains_key(token.as_str());
                        let player = if let Some(player) = self.slots.get(token.as_str()) {
                            *player
                        } else {
                            let Some(player) =
                                self.authority.player_for_new_token(self.slots.len())
                            else {
                                warn!(
                                    peer = peer.0,
                                    bound_slots = self.slots.len(),
                                    "session_server: no player slot for new token; closing"
                                );
                                closed.push((peer, "no_slot"));
                                break;
                            };
                            player
                        };
                        if let Err(e) = self.authority.join(peer, player) {
                            warn!(peer = peer.0, player, error = %e, "session_server: authority refused join; closing");
                            closed.push((peer, "join_refused"));
                            break;
                        }
                        info!(
                            peer = peer.0,
                            player,
                            reconnect = known,
                            "session_server: peer joined"
                        );
                        // Bind only once admitted: slots are never removed, so
                        // inserting before join would burn a slot on failure.
                        if !known {
                            self.slots.insert(token.to_string(), player);
                        }
                        connection.player = Some(player);
                        let hello = format!(
                            "{{\"player\":{player},\"tickMs\":{TICK_MS},\"session\":\"{}\"}}",
                            self.identity.to_hex()
                        );
                        let Ok(snapshot) = self.authority.snapshot() else {
                            warn!(
                                peer = peer.0,
                                player, "session_server: snapshot failed at join; closing"
                            );
                            closed.push((peer, "snapshot"));
                            break;
                        };
                        if !send(connection, Message::Text(hello.into()))
                            || !send(connection, Message::Binary(snapshot.into()))
                        {
                            warn!(
                                peer = peer.0,
                                player, "session_server: greeting send failed; closing"
                            );
                            closed.push((peer, "greeting_send"));
                            break;
                        }
                    }
                    Ok(Message::Binary(bytes)) if connection.player.is_some() => {
                        let player = connection.player.unwrap_or(0);
                        match self.authority.receive(peer, &bytes) {
                            Ok(Some(reply)) => {
                                if !send(connection, Message::Binary(reply.into())) {
                                    warn!(
                                        peer = peer.0,
                                        player, "session_server: reply send failed; closing"
                                    );
                                    closed.push((peer, "reply_send"));
                                    break;
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                warn!(peer = peer.0, player, error = %error, "session_server: authority refused packet");
                                let payload = encode_error_json(&error.to_string());
                                if !send(connection, Message::Text(payload.into())) {
                                    closed.push((peer, "refusal_send"));
                                    break;
                                }
                            }
                        }
                    }
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {}
                    Ok(_) => {
                        debug!(
                            peer = peer.0,
                            player = connection.player,
                            "session_server: unexpected message kind; closing"
                        );
                        closed.push((peer, "unexpected_message"));
                        break;
                    }
                    Err(e) if blocked(&e) => break,
                    Err(e) => {
                        debug!(peer = peer.0, player = connection.player, error = %e, "session_server: read failed; closing");
                        closed.push((peer, "read"));
                        break;
                    }
                }
            }
        }
        closed.sort();
        closed.dedup();
        for (peer, reason) in closed {
            let player = self.connections.remove(&peer).and_then(|c| c.player);
            if player.is_some() {
                info!(peer = peer.0, player, reason, "session_server: peer left");
            }
            self.authority.leave(peer);
        }
        if now >= self.next_tick {
            let snapshot = match self.authority.advance() {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    error!(error = %error, "session_server: authority stopped; exiting poll with error");
                    return Err(io::Error::other(error.to_string()));
                }
            };
            let authority = &mut self.authority;
            self.connections.retain(|&peer, connection| {
                if connection.player.is_none()
                    || send(connection, Message::Binary(snapshot.clone().into()))
                {
                    true
                } else {
                    warn!(
                        peer = peer.0,
                        player = connection.player,
                        "session_server: snapshot broadcast send failed; closing"
                    );
                    authority.leave(peer);
                    false
                }
            });
            // Keep overdue ticks owed; each service pass still advances at most one.
            self.next_tick += TICK_INTERVAL;
        }
        Ok(())
    }

    /// Ticks owed vs. wall-clock: warns once per lag episode so a stalled
    /// host (blocked poll, sleep overshoot) is visible without per-tick spam.
    fn debug_lag(&mut self, now: Instant) {
        if now < self.next_tick {
            self.tick_lag_reported = false;
            return;
        }
        let owed =
            now.duration_since(self.next_tick).as_millis() / TICK_INTERVAL.as_millis().max(1);
        if owed >= 4 && !self.tick_lag_reported {
            warn!(
                owed_ticks = owed as u64,
                tick_ms = TICK_MS,
                connections = self.connections.len(),
                pending = self.pending.len(),
                "session_server: tick clock lagging"
            );
            self.tick_lag_reported = true;
        }
    }
}

/// The identity of the harness session: its seed and initial world. Peers compare it before play.
pub fn session_identity(world: &World, seed: u64) -> SessionIdentity {
    let mut hash = Sha256::new();
    hash.update(b"pcx-session-world-v1\n");
    hash.update(seed.to_le_bytes());
    hash.update(encode_world_payload(world));
    SessionIdentity(hash.finalize().into())
}

impl SessionAuthority for Session {
    fn identity(&self) -> SessionIdentity {
        session_identity(self.world(), self.seed())
    }
    fn join(&mut self, peer: Peer, player: u8) -> Result<(), SessionError> {
        Session::join(self, peer, player)
    }
    fn leave(&mut self, peer: Peer) {
        Session::leave(self, peer);
    }
    fn receive(&mut self, peer: Peer, bytes: &[u8]) -> Result<Option<Vec<u8>>, SessionError> {
        Session::receive(self, peer, bytes)
    }
    fn advance(&mut self) -> Result<Vec<u8>, SessionError> {
        Ok(Session::advance(self))
    }
    fn snapshot(&mut self) -> Result<Vec<u8>, SessionError> {
        Ok(Session::snapshot(self))
    }
    fn player_for_new_token(&self, bound: usize) -> Option<u8> {
        (bound < MAX_PLAYERS as usize).then_some(bound as u8)
    }
}

fn encode_error_json(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

#[cfg(test)]
mod tick_debt_tests {
    use super::*;

    #[test]
    fn error_json_escapes_quotes_backslashes_and_newlines() {
        let raw = "bad \"tick\" \\ line\nnext";
        let encoded = encode_error_json(raw);
        let parsed: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(parsed["error"].as_str(), Some(raw));
    }

    #[test]
    fn delayed_polls_preserve_each_logical_tick() {
        let mut host = Host::bind("127.0.0.1:0", local_world(), 11).unwrap();
        let first = host.next_tick;
        let now = first + TICK_INTERVAL * 9;
        for tick in 1..=10 {
            host.poll(now).unwrap();
            assert_eq!(host.authority.world().tick, tick);
        }
        assert_eq!(host.next_tick, first + TICK_INTERVAL * 10);
        host.poll(now).unwrap();
        assert_eq!(host.authority.world().tick, 10);
    }
}
