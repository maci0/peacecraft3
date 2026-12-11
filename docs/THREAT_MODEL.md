# Threat model — PeaceCraft III

Systemic view of what can be attacked, what it costs, and what stands in the
way. Point vulnerabilities belong to sec-review; this document owns the whole
surface. Every entry point, boundary, and mitigation below carries a file
reference so the next pass can re-verify it against the code.

- **Status:** starter model (first pass). Internet-facing and authentication
  boundaries first; deeper sections are named stubs, not filled.
- **Last reviewed:** 2026-12-11 (first pass; no prior model or `SECURITY.md`
  existed in the tree).
- **Owner / review cadence:** not named in the repository. Do not invent one;
  record it here when the project names it.
- **Scope note:** PeaceCraft III is a local-first recreation. It has no
  accounts, no server-side database, no deployed public service, and no
  telemetry. The assets it holds are the player's own machine, the player's
  licensed game install, and — when the local session host runs — the
  availability and integrity of one match.

## Risk-ranked summary

| # | Threat (boundary) | Impact | Existing mitigation | Gap |
|---|---|---|---|---|
| T1 | Malicious asset file (MPQ/CASC/BLP/MDL/TGA/SLQ/map/replay) crashes or exhausts memory on parse (file → parser) | High: memory exhaustion, panic/abort on the player's machine | Caller-supplied `ReadBudget` checked before allocation (`crates/pcx-mpq/src/checked.rs:7`); per-format ceilings (BLP `MAX_DECODED_RGBA_BYTES` 16 MiB, `crates/pcx-blp/src/lib.rs:77`); script fuel caps (`crates/pcx-script/src/eval.rs:63-72`) | Budgets are caller-supplied with no default; a caller that passes a huge budget or parses unbounded has no backstop. No single enforced ceiling across all parsers. |
| T2 | Session host slot squatting / impersonation: any first sender of a well-formed 32-hex token claims the next player slot for the host's lifetime (`crates/pcx-net/src/host.rs:160-176`) | Medium (local/LAN): hostile peer takes a seat, desyncs or denies the match | Token shape validated; a token maps to one slot and reconnect restores it (`host.rs:167`); `MAX_PLAYERS` cap; per-socket `MAX_PACKET_BYTES` frame/message caps (`host.rs:114-115`) | Token is a bearer secret with no host-issued enrolment, expiry, or revocation; first-claim wins. Bound address is operator-chosen (`session_server --bind`, default `127.0.0.1:9` in `crates/pcx-net/src/bin/session_server.rs`); binding a LAN/public address exposes it. No TLS, no Origin check. |
| T3 | Unauthenticated WebSocket admission via browser (CSWSH-shaped): host accepts any WebSocket handshake (`NoCallback`, `crates/pcx-net/src/host/admission.rs:81`); browser client auto-sends its token on open (`web/network.js:88`) | Medium if host is bound beyond loopback: a web page in the player's browser could open a socket to a locally-running host | Host admission reads pending sockets with bounded work; handshake junk refused | No Origin allowlist and no TLS termination — documented as local-development-only in `docs/browser-online.md:74`. Becomes a real boundary the moment a public host ships. |
| T4 | Script execution from untrusted map data (`war3map.j` + `common.j`/`Blizzard.j`): JASS VM runs map-authored code (`crates/pcx-script/src/eval.rs`, host seam in `crates/pcx-script/src/lib.rs:23`) | Medium: infinite loop / resource exhaustion; native-call abuse depends on host implementation | Fuel: `MAX_STEPS` 20M, `MAX_CALL_DEPTH` 512, `MAX_SPAWN_DEPTH` 64 (`eval.rs:63-72`), enforced in-loop (`eval.rs:1074`, `1581`, `2345`); unimplemented natives refused/suspended (`Host::suspend`, `lib.rs:87`) | Hosts implement natives themselves (`crates/pcx-play/src/*_host.rs`); each native is a privilege decision. No sandbox beyond fuel + native allowlist-by-implementation. |
| T5 | LAN discovery spoofing / reflection: unauthenticated UDP broadcast on port 6112, plaintext (`crates/pcx-net/src/transport.rs:17`, `98-99`); classic W3GS discovery likewise (`transport.rs:964-1010`, `1113-1201`) | Low–Medium (LAN): fake host advertisements, join redirection, advertisement flooding | Bounded collection (`max_hosts`/`max_datagrams`, `transport.rs:935-953`); datagram size cap `u16::MAX` (`transport.rs:29`); source-address binding note: "Source-address matching is not endpoint authentication" (`transport.rs:55-56`) | No authentication or integrity on discovery by design (original-game parity). Anything on the LAN can advertise. |
| T6 | Replay (`.w3g`) decompression growth: block count bounded by input length, each block inflates to a declared `u16` size with CRC check (`crates/pcx-net/src/w3g.rs:349-384`) | Low: bounded by input size; a small file cannot declare a large output | Per-block declared-size inflation with exact-consume check; `try_reserve` with `Capacity` error (`w3g.rs:371`) | Content length is only validated against the header *after* inflation (`w3g.rs:184-196`); total growth is input-proportional, not independently capped. |
| T7 | Build/release tampering: shipped artifact integrity rests on a same-directory `.sha256` sidecar (`tools/build-desktop.py:362-381`) | Medium: a replaced archive with a recomputed sidecar passes a checksum-only check | `shipped_rustflags()` refuses ambient ISA-raising flags (`tools/build-desktop.py:154`); FreeArc codec inputs verified against pinned `upstream.sha256` (`tools/freearc-codec/build.sh:13`, `tools/package-pages.py:84-93`); CI pins actions by SHA, `permissions:` minimal, checkout `persist-credentials: false` (`.github/workflows/desktop-builds.yml:28,71`) | No signing key, no signed provenance. Checksums detect corruption, not compromise. |
| T8 | Developer-tool secret handling: LLM-decision tools hold third-party API keys in-process and POST to fixed HTTPS endpoints (`tools/jev-harness/jev_harness/jev_provider.py:7,328`; `tools/original-game-reference/campaign_agent.py:28-29,378-381,868-891`) | Medium (developer machines only): key theft via logs/env/process list; data sent to third parties | Keys loaded in-process, never forwarded to subprocesses (`jev_provider.py:150`); redirect-refusing opener, timeout + size limits (`jev_provider.py:67-85`); mock transport for tests | Not part of the shipped game. Still a real secret-flow boundary on contributor machines; keys in environment variables are visible to same-user processes. |
| T9 | Browser asset import: user-selected ISO/MPQ/blte files + bundled FreeArc WASM codec run in-page (`web/iso/freearc.js`, `web/iso/import.js`, `web/loader.js`; `docs/browser-iso-import.md`) | Medium: malicious archive → parser bugs in Rust/WASM or JS; storage exhaustion via OPFS/localStorage | Original data read only from a `Blob`; codec verified against pinned SHA-256 at packaging time (above); import size/member limits in `web/iso/*` | Runs with full page privileges (no sandbox/worker isolation for the main-thread parsers; only the FreeArc codec is worker-isolated, `web/iso/arc-worker.js`). No CSP observed in tree — verify before any hosted deployment. |
| T10 | Intro cinematic subprocess: native build spawns `ffmpeg` for the startup movie (`crates/peacecraft3/src/intro.rs:242`) | Low: PATH hijack / malicious media decode by `ffmpeg` | Audio output capped (`MAX_AUDIO_BYTES` 32 MiB, `intro.rs:109,298-302`); frame buffer fixed-size (`intro.rs:108`) | `ffmpeg` resolved from PATH; media parsing delegated to an external binary. |

Out of scope for this pass (named so later passes fill them): full STRIDE
per boundary, secrets lifecycle/rotation, audit-trail inventory, abuse-case
scenarios beyond T2/T3 notes above.

## 1. Attack surface inventory

### Entry points (from code)

| Entry point | Where | Trust of input |
|---|---|---|
| Native CLI args: `peacecraft3 [launch\|view]`, `session_server`, inspector bins (`blpx`, `mpqx`/`mpqxtract`, `mapx`, `mdlx`, `tgax`, `slqx`, `trigx`, `objx`, `scriptx`, `playrun`, `playrun-script`, `playgen`, `pcx-diff`, `pcx-corpus`) | `crates/peacecraft3/src/main.rs`; each `crates/*/src/bin/` | Operator-supplied paths/values; files at those paths are untrusted data |
| Environment variables: `PEACECRAFT3_INSTALL` / `PEACECRAFT3_LEGACY_DIR` / `PEACECRAFT3_REFORGED_DIR` (install resolution); `TYPESAFE_API_KEY`, `JEV_API_KEY`, `OPENROUTER_API_KEY` (dev tools only) | `crates/pcx-assets/src/source.rs`; `crates/pcx-play/src/install_source.rs`; `tools/jev-harness/jev_harness/jev_provider.py:7`; `tools/original-game-reference/campaign_agent.py:885-891` | Operator's own environment; a hostile env is already code execution — but note install-path env vars steer which files get parsed |
| File parsers: MPQ, CASC (blte), BLP, TGA, MDL/MDX, SLQ, map (`.w3m`/`.w3n`), objects, triggers, W3G replay, JASS script | `crates/pcx-mpq`, `pcx-casc`, `pcx-blp`, `pcx-tga`, `pcx-mdl`, `pcx-slq`, `pcx-map`, `pcx-objects`, `pcx-trig`, `pcx-net/src/w3g.rs`, `pcx-script` | **Untrusted** — files can come from the internet (custom maps, replays) or from the player's install |
| Native session host: WebSocket listener, token-gated admission, lockstep relay | `crates/pcx-net/src/host.rs`, `crates/pcx-net/src/host/admission.rs`, `crates/pcx-net/src/bin/session_server.rs` | **Untrusted peers** — any process that can reach the bound address |
| Native session client: outbound WebSocket to operator-named host | `crates/pcx-net/src/session_client.rs:71` | Server responses untrusted; identity pinned by caller-supplied `SessionIdentity` SHA-256 |
| Browser client: `WebSocket` to operator-entered URL, auto-sends reconnect token on open | `web/network.js:80-88` | Server frames untrusted; token is a bearer secret in page memory |
| Project LAN discovery: UDP broadcast `PEACECRAFT3-DISCOVER-v1` → `6112`, plaintext host records | `crates/pcx-net/src/transport.rs:17,38-98` | **Untrusted LAN** — any LAN host can answer or flood |
| Classic LAN (W3GS/BNCS framing): UDP discovery + TCP join exchange, caller-supplied `FrameLimits` | `crates/pcx-net/src/classic_frame.rs:48-52`, `transport.rs:971-1201`, `classic_frame/tcp.rs:476` | **Untrusted LAN / remote TCP peer**; library-level today (no shipped binary binds it — verified: no caller outside `pcx-net` tests) |
| Browser file import: ISO/MPQ/blte selection, in-page FreeArc WASM codec, OPFS + localStorage/cache persistence | `web/iso/*`, `web/loader.js`, `web/game-cache.js`, `web/local-archives.js` | **Untrusted files**, user-selected; page-origin storage |
| Browser static fetches: game WASM package, fonts, codec WASM | `web/loader.js:104,132,342`; `web/iso/arc-worker.js:23` | Same-origin hosting assumption; integrity = transport + hosting |
| Script VM over map JASS (`war3map.j`, `common.j`, `Blizzard.j`) | `crates/pcx-script/src/eval.rs`; hosts in `crates/pcx-play/src/*_host.rs` | **Untrusted map-authored code** with fuel caps (T4) |
| `ffmpeg` subprocess (native intro cinematic) | `crates/peacecraft3/src/intro.rs:242` | Media file + PATH-resolved binary (T10) |
| Dev-only Python tools: original-game reference CLI (stdio/JSON, subprocess of game binaries), Jev harness HTTP POSTs | `tools/original-game-reference/reference.py:26`, `campaign_agent.py:378-381`; `tools/jev-harness/jev_harness/backend.py:225,393` | Operator-run; holds third-party API keys (T8). Not shipped in game builds |
| CI / build: GitHub Actions desktop builds, `tools/build-desktop.py`, Pages packaging | `.github/workflows/desktop-builds.yml`; `tools/package-pages.py` | Build-time trust boundary (T7) |

No scheduled jobs, webhooks, message queues, or IPC endpoints were found in
the tree. No database exists. No HTTP server other than the WebSocket session
host exists; there is no admin/debug port.

### Inputs treated as trusted that arrive from outside

- **Install directory contents** (`PEACECRAFT3_INSTALL` and legacy/reforged
  dirs): parsed at full trust of *shape*, though budgets still apply.
  `crates/pcx-assets/src/source.rs` resolves layers including an
  `OverrideDirectory` — a directory the operator points at wins over archive
  members. Whoever controls that directory controls parsed content.
- **Asset paths inside archives/maps**: mitigated by construction —
  `AssetPath::new` rejects absolute/traversal/colon/control forms
  (`crates/pcx-assets/src/path.rs:27-44`), and errors name the member.
- **LAN discovery payloads**: host name/map strings are displayed, not
  executed; collection is count-bounded. Still spoofable (T5).
- **Third-party API responses** (dev tools): parsed and size-limited;
  redirects refused in the Jev provider (`jev_provider.py:67-85`).

## 2. Trust boundaries and data flow

| Boundary | Crossing | Named validation / auth point |
|---|---|---|
| User → native app (files) | Install archives, maps, replays opened from disk | Per-parser budgets: `ReadBudget` (`crates/pcx-mpq/src/checked.rs:7-12`), BLP ceilings, script fuel (T1/T4). **No global default budget** — each caller chooses. |
| User → browser app (files) | ISO/MPQ/blte picked in-page; loose-file import | `AssetPath` construction in Rust; import guards in `web/loader.js` (reentrancy guard armed before first await — pinned by `web/loader-import-guard.test.mjs`); FreeArc codec worker isolation (`web/iso/arc-worker.js`) |
| User → session host | WebSocket connect + 32-hex token text frame | Shape check + slot map (`crates/pcx-net/src/host.rs:160-176`); pending-connection cap `MAX_PLAYERS` (`host.rs:109`). **No enrolment, expiry, TLS, or Origin check** (T2/T3). |
| App → app (session client/host) | Lockstep command frames, snapshot/state | `SessionIdentity` SHA-256 pinning (`crates/pcx-net/src/session.rs`); wrong-identity connect refused (tests: `crates/pcx-net/tests/local_peers.rs:195`, `production_peers.rs:110`). Commands decoded by bounded codec (`crates/pcx-net/src/transport.rs` / `session.rs` packet caps). |
| LAN peer → app | UDP discovery datagrams, W3GS advertisements, TCP join frames | Count/size/frame limits (`transport.rs:935-953`, `classic_frame.rs:361-474`); profile echo required for classic joins. **No authentication** (T5). |
| Map author → VM | `war3map.j` execution under `pcx-play` hosts | Fuel caps + native surface per host (T4). Privilege transition: VM → host natives (`Host::native`, `crates/pcx-script/src/lib.rs:87`). |
| Secrets → code | Reconnect tokens (browser/native), dev-tool API keys | Tokens: generated client-side (`crypto.getRandomValues`, `web/network.js:68`), sent as first WS message, held in host slot map for host lifetime (`host.rs:72,176`). No rotation, no at-rest storage. API keys: env/file → in-process only (T8). **The game holds no signing keys and no stored credentials.** |
| Build → runtime | Desktop archives + `.sha256` sidecars; Pages site; FreeArc codec WASM | Checksums staged+renamed (`tools/build-desktop.py:362-381`); pinned codec SHA-256 (`tools/package-pages.py:84-93`). **No signatures** (T7). |
| App → subprocess | `ffmpeg` (intro), Python dev tools → game binaries | Fixed argv construction; dev subprocesses run with stripped env (`tools/jev-harness/jev_harness/backend.py:396`). |

Privilege transitions worth naming: (1) session host starts relaying
authoritative lockstep state once a peer claims a slot (T2); (2) JASS VM
gains host authority per implemented native (T4); (3) browser page gains
storage writes (OPFS/localStorage) on import; (4) `session_server` gains a
network listener from a single `--bind` flag.

## 3. Assets and impact

| Asset | Impact if compromised |
|---|---|
| Player machine (native app runs with user privileges; parsers are the exposure) | Crash/DoS (T1), potential memory-safety bug → code execution in user context. This codebase is overwhelmingly safe Rust (`unsafe_code = "deny"` workspace-wide, `Cargo.toml:31`; exceptions: counting allocator `crates/peacecraft3/src/counting_allocator.rs:76` and platform clock `crates/peacecraft3/src/music_wall.rs:18,53`), which lowers — does not eliminate — parser risk. Vendored deps (`vendor/`) carry their own `unsafe` (e.g. `vendor/bevy_render`, `vendor/jpeg-decoder`). |
| Player's licensed game install + extracted assets | Corruption of local files the app writes (caches under install-adjacent paths); privacy: install path disclosure in errors/logs. Original assets are never committed (`.gitignore` covers `*.mpq`, `*.iso`, install dirs). |
| Match integrity & availability (session host) | Slot squatting, impersonation of a reconnecting player, desync (T2). Blast radius is one match on one host — there is no account system to pivot into. |
| Reconnect tokens | Bearer credentials for one match slot. Theft = impersonation until host restart. They are not passwords and protect nothing else. |
| Release artifacts (desktop archives, Pages WASM) | Supply-chain compromise → every downloader (T7). Currently checksum-only. |
| Developer API keys (Jev/OpenRouter, dev machines only) | Billing/quota abuse; prompts sent to third parties may include game state/screenshots (`tools/jev-harness/jev_harness/decision_adapter.py`). Not in shipped builds. |
| Browser profile storage (OPFS/localStorage) | Extracted game data persists in the browser profile; any same-origin script (XSS) reads it. No XSS sink found in `web/` (`innerHTML`/`eval` search: no hits) as of this pass. |

History signal (recurring class): the git log is dominated by
budget/refusal fixes — "bound CLI input reads against oversized files",
"refuse hostile nesting and sparse-coordinate floods in asset parser",
"bound texture and asset loads before allocation", "bound MPQ extraction
and PE/model reads before allocation", "checked mdl record bounds". The
demonstrated threat class for this codebase is **allocation sized from
untrusted declared counts/sizes**; every new parser or caller-supplied
budget should be reviewed against it first.

## 4. Threats per boundary (summary; STRIDE detail is a later pass)

- **File → parser:** DoS by declared-size allocation (T1, demonstrated
  repeatedly in history); tampering via malformed offsets (mitigated by
  checked reads in `pcx-mpq::checked`, `pcx-blp`, `pcx-mdl` bounds); info
  disclosure low (local app). Elevation only via a memory-safety bug in
  safe Rust or vendored `unsafe` deps.
- **Peer → session host:** spoofing (T2 first-claim token), tampering
  (commands are relayed; authority is the host's deterministic sim —
  a malicious peer can send valid-shaped but game-illegal orders, bounded
  by sim validation), DoS (pending-socket cap + frame caps exist;
  connection-churn rate is uncapped), EoP n/a (no accounts/privileges).
- **LAN → discovery:** spoofing/flooding (T5); repudiation n/a.
- **Map → VM:** DoS by fuel exhaustion (mitigated, T4); EoP via host
  natives is per-host, unaudited as a whole.
- **Build → runtime:** tampering (T7). **Browser page:** info disclosure
  via storage if XSS ever lands (T9).

DoS exposure, concretely: unbounded-by-default caller budgets (T1); uncapped
connection rate to the session host (T3); LAN advertisement floods bounded
per collect call but repeatable (T5); replay inflation proportional to input
(T6). No amplification path beyond UDP discovery replies was found (replies
are one-for-one, count-bounded).

## 5. Mitigations mapping (existing vs missing)

Existing, with file references:

- Allocation budgets before allocation: `crates/pcx-mpq/src/checked.rs`
  (`check_bytes`, layout checks), `crates/pcx-blp/src/lib.rs:70-85` ceilings,
  `crates/pcx-net/src/host.rs:114-115` WS frame caps, `crates/pcx-net/src/classic_frame.rs:361-474`
  header validation before buffer growth, `crates/pcx-net/src/w3g.rs:349-384`
  exact-consume inflation, `crates/peacecraft3/src/intro.rs:298-302` audio cap.
- Script fuel: `crates/pcx-script/src/eval.rs:63-72` enforced at `1074/1581/2345`.
- Path safety: `crates/pcx-assets/src/path.rs:27-44`.
- Session identity pinning: `crates/pcx-net/src/session.rs` (`SessionIdentity`),
  enforced client-side; host-side slot binding `crates/pcx-net/src/host.rs:167-176`.
- Build: pinned actions + minimal workflow permissions + `persist-credentials: false`
  (`.github/workflows/desktop-builds.yml:28,71`); `shipped_rustflags()` ISA refusal
  (`tools/build-desktop.py:154`); checksums (`tools/build-desktop.py:362-381`);
  codec SHA-256 pins (`tools/package-pages.py:84-93`, `tools/freearc-codec/build.sh:13`).
- Safe-Rust policy: `unsafe_code = "deny"` (`Cargo.toml:31`), warnings denied.
- Dev tools: in-process keys, no env forwarding to subprocesses, redirect refusal,
  timeouts (`tools/jev-harness/jev_harness/jev_provider.py:67-85,150,328`).

Missing / named gaps (ranked): no default parser budget (T1); no token
enrolment/expiry/revocation and no TLS/Origin for the session host (T2/T3);
no artifact signing (T7); no whole-VM native audit (T4); no CSP statement for
hosted builds (T9). Single points of failure: the per-caller budget choice
(T1) carries every file-parser threat; the host slot map carries all session
authentication (T2).

Documentation-claims check: `docs/browser-online.md:74` correctly states the
host is local-development-only with no Origin/TLS — claim matches code.
`docs/browser-iso-import.md` states original data is read only from a `Blob`
and stays local — matches `web/iso/freearc.js:1`. No `SECURITY.md` existed
to contradict (created alongside this model, without invented contacts).

## 6. Abuse cases (documented scenarios, not demonstrated)

- **Hostile LAN peer:** answers every discovery broadcast with fake hosts
  (T5, `transport.rs:98-99` reply path trusts any respondent); a browsing
  player joins the wrong "host". Enabling path: plaintext unauthenticated
  discovery.
- **Hostile session peer:** connects first with any 32-hex token, occupies
  slots up to `MAX_PLAYERS`, then idles or sends valid-shaped illegal orders
  to stall/desync peers (T2). Enabling path: `host.rs:160-176` first-claim
  slot assignment; slots freed only at host lifetime end.
- **Malicious custom map:** crafted `war3map.j` loops to the fuel cap per
  entry (20M steps, `eval.rs:72`) — repeated entries multiply CPU cost;
  crafted member sizes probe for a caller that passed an unbounded budget
  (T1/T4).
- **Client-side enforcement trusted by peers:** lockstep means each peer's
  sim must refuse illegal orders; the browser client (`web/network.js:129`
  command cap 32) is tamperable by its owner. Any future server-trust must
  not assume client checks.

## 7. Document quality / SECURITY.md

- This file is the starter model. It has a risk-ranked summary, last-reviewed
  date, and file references; owner/cadence intentionally unnamed (none exists
  in-tree — do not invent).
- `SECURITY.md` (repo root) created with this pass: states supported versions
  truthfully (current `0.24.0` line, `Cargo.toml:24`), names the parser/host
  focus areas, and gives **no disclosure contact** because none is published
  in the tree. Add one when the project publishes one.
- Response readiness (note only): no audit trail for session-host events
  beyond `tracing` in-process (o11y owns log structure); no documented
  report→fix→release path exists in-tree besides the normal contribution flow
  in `CONTRIBUTING.md`. Release cadence evidence: `docs/releases/0.24.0.md`.

## 8. For the next pass

Verify in order: (1) every `ReadBudget` call site passes an explicit,
justified ceiling — consider a default; (2) decide session-host exposure
(loopback-only enforcement vs TLS+Origin) before any public deployment;
(3) audit `pcx-play` host natives as one privilege surface; (4) CSP/headers
for hosted Pages build; (5) artifact signing story. Point fixes go to
sec-review; this model only tracks them here.
