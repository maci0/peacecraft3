# Threat model — PeaceCraft III

Systemic view of what can be attacked, what it costs, and what stands in the
way. Point vulnerabilities belong to sec-review; this document owns the whole
surface. Every entry point, boundary, and mitigation below carries a file
reference so the next pass can re-verify it against the code.

- **Status:** third pass (drift correction + one implemented fix).
  Corrections since the second pass are marked *(third pass)*: the
  developer-tool env leak named in T8 is fixed (see T8), the shipped
  builds are now locked/offline, symbol-stripped and path-remapped,
  and the retained preload cache is a named mitigation. Every other
  ref below was re-verified to exist in range this pass.
- **Last reviewed:** 2026-12-11 (third pass same day; three commits
  landed between passes: `1750698c` single-pass MPQ hashing, `7df8aecf`
  perf-gate refusal, `6bb5a969` reproducible/offline builds).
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
| T1 | Malicious asset file (MPQ/CASC/BLP/MDL/TGA/SLQ/map/replay) crashes or exhausts memory on parse (file → parser) | High: memory exhaustion, panic/abort on the player's machine | Caller-supplied `ReadBudget`, explicitly *no default* (`crates/pcx-mpq/src/checked.rs:7`); shipped callers pass concrete ceilings — 64 MiB per asset / 512 MiB aggregate (`crates/pcx-play/src/install_source.rs:9`,`:10`) via `admission_limits()` (`crates/peacecraft3/src/custom_game.rs:176`) and `map_read_budget()` (`crates/peacecraft3/src/native_campaign.rs:572`); per-format ceilings (MPQ legacy extract 64 MiB `crates/pcx-mpq/src/lib.rs:60`, enforced `:660`; BLP 16 MiB `crates/pcx-blp/src/lib.rs:77`; TGA 4 MiB `crates/pcx-tga/src/lib.rs:106`; MDL 64 MiB `crates/pcx-mdl/src/lib.rs:85`; SLQ load 8 MiB `crates/pcx-slq/src/lib.rs:1113`); retained preload cache refused past 4,096 entries / 128 MiB decoded (`crates/pcx-assets/src/resolver.rs:316`, enforced `:339`); script fuel caps (T4) | Still no single enforced default: a new caller chooses its own budget, and budgets do not bound decoder RSS (`crates/pcx-mpq/src/extraction.rs`, on `extract_bounded`). Some entries remain unbounded-by-design unless the caller opts in: SLQ `Table::parse` vs `parse_bounded` (`crates/pcx-slq/src/lib.rs:408`,`:418`; doc at `:390`), CASC `Limits` is caller-supplied (`crates/pcx-casc/src/blte.rs:6`). |
| T2 | Session host slot squatting / impersonation: any first sender of a well-formed 32-hex token claims the next player slot, permanently for the host's lifetime (slots are never removed) (`crates/pcx-net/src/host.rs:77`, insert `:195`) | Medium (local/LAN): hostile peer takes seats (16 junk tokens exhaust the roster), desyncs or denies the match | Token shape validated (`host.rs:34`,`:170`); token→slot bound once admitted (`host.rs:181`,`:195`); `MAX_PLAYERS` 16 (`crates/pcx-net/src/session.rs:10`) caps connections+pending (`host.rs:116`); join deadline 5 s (`host.rs:30`,`:163`); per-socket `MAX_PACKET_BYTES` 1024 frame/message caps (`host.rs:122`, `session.rs:11`); retained future ticks capped at 64 (`session.rs:19`, enforced `:246`) *(corrected: bound added after first pass, `3a68c44d`)* | Token is a bearer secret with no host-issued enrolment, expiry, or revocation; first-claim wins and burns the slot forever. Bind address is a positional operator argument, default `127.0.0.1:8932` (`crates/pcx-net/src/bin/session_server.rs:28`) *(corrected: no `--bind` flag and no `:9` default exist)*; binding beyond loopback exposes it. No TLS, no Origin check. |
| T3 | Unauthenticated WebSocket admission via browser (CSWSH-shaped): host accepts any WebSocket handshake (`NoCallback`, `crates/pcx-net/src/host/admission.rs:81`); browser client auto-sends its token on open (`web/network.js:88`) | Medium if host is bound beyond loopback: a web page in the player's browser could open a socket to a locally-running host | Admission reads pending sockets with bounded work: 8 calls / 4 KiB per poll, 5 s deadline (`admission.rs:15`,`:16`,`:17`); handshake junk refused; 5 s join deadline after upgrade (`host.rs:30`) | No Origin allowlist and no TLS termination — documented as local-development-only in `docs/browser-online.md:74`. Becomes a real boundary the moment a public host ships. |
| T4 | Script execution from untrusted map data (`war3map.j` + `common.j`/`Blizzard.j`): JASS VM runs map-authored code (`crates/pcx-script/src/eval.rs:132` trait `Host`, seam doc `crates/pcx-script/src/lib.rs:23`) | Medium: infinite loop / resource exhaustion; native-call abuse depends on host implementation | Fuel: `MAX_STEPS` 20M, `MAX_CALL_DEPTH` 512, `MAX_SPAWN_DEPTH` 64 (`eval.rs:63`,`:67`,`:72`), enforced in-loop (`eval.rs:1074`,`:1581`,`:2345`); unimplemented natives refused by default (`eval.rs:146`) or parked only if the host opts in (`eval.rs:218`, default `false`) | Hosts implement natives themselves — 161 `crates/pcx-play/src/*_host.rs` files (counted this pass); each native is a privilege decision and the surface has never been audited as a whole. No sandbox beyond fuel + per-host native implementation. |
| T5 | LAN discovery spoofing (project protocol): unauthenticated UDP broadcast on port 6112, plaintext (`crates/pcx-net/src/transport.rs:17`,`:23`,`:112`); host binds `0.0.0.0:6112` (`transport.rs:401`, in `LanHost::bind`), finder binds `0.0.0.0:0` (`transport.rs:474`) | Low–Medium (LAN): fake host advertisements, join redirection, advertisement flooding during the collect window | Host reply path bounded (`MAX_DATAGRAMS` 4096 per `serve_discovery` call, `transport.rs:432`); collection dedups by address and sorts (`transport.rs:129`); send-side datagram cap `u16::MAX` (`transport.rs:29`,`:234`); source-address binding note: "Source-address matching is not endpoint authentication" (`transport.rs:54`) *(corrected: `max_hosts`/`max_datagrams` bounds belong to the classic protocol below, not to project collection, which is deadline-bounded only — buffer `transport.rs:141`)* | No authentication or integrity on discovery by design (original-game parity). Anything on the LAN can advertise. Library/test surface today: no shipped binary calls `LanHost`/`Finder` (verified: callers only under `crates/pcx-net` tests). |
| T5b | Classic W3GS LAN discovery/join spoofing (library-only, `pub mod classic` `transport.rs:966`): `W3GS_SEARCHGAME` broadcast + TCP `W3GS_REQJOIN` echo (`transport.rs:1053`,`:1298`) | Low today (no shipped caller); Medium if a binary binds it | Default ceilings `ClassicLanLimits` 2049 B datagram / 2048 B frame / 16 hosts / 64 datagrams (`transport.rs:1017`,`:1029`); decode-before-allocate header validation (`crates/pcx-net/src/classic_frame.rs:361`, limits struct `:48`); join must echo host counter + entry key (`transport.rs:1298`) | Profile echo is not authentication — any LAN peer that heard the broadcast can echo it. Caller duties (slots/map/readiness admission) are explicitly the `ClassicLobby` caller's, not enforced here (doc at `transport.rs` `PendingJoin`). |
| T6 | Replay (`.w3g`) decompression growth: block count bounded by input length, each block inflates to a declared `u16` size with CRC check (`crates/pcx-net/src/w3g.rs:349`) | Low: bounded by input size; a small file cannot declare a large output | Per-block declared-size inflation with exact-consume check; `try_reserve` with `Capacity` error (`w3g.rs:370`,`:383`) | Content length is only validated against the header *after* inflation (`w3g.rs:184`); total growth is input-proportional, not independently capped. |
| T7 | Build/release tampering: shipped artifact integrity rests on a same-directory `.sha256` sidecar (`write_checksum`, `tools/build-desktop.py:429`) | Medium: a replaced archive with a recomputed sidecar passes a checksum-only check | `shipped_rustflags()` refuses ambient ISA-raising flags and remaps the checkout path (`tools/build-desktop.py:197`, remap `:225`); shipped desktop builds are `--locked --offline` so the registry cannot drift the closure (`tools/build-desktop.py:460`, args `:464`); release binaries strip symbols (`Cargo.toml:97`); archive timestamps honour clamped `SOURCE_DATE_EPOCH` (`tools/build-desktop.py:48`); FreeArc codec inputs verified against pinned `upstream.sha256` (`tools/freearc-codec/build.sh:13`, `tools/package-pages.py:84`,`:93`) and the codec source archive is byte-pinned (zeroed tar/gzip metadata, `tools/package-pages.py:102`,`:108`); CI pins actions by SHA, `permissions: contents: read` (`.github/workflows/desktop-builds.yml:32`), checkout `persist-credentials: false` (`:80`) | No signing key, no signed provenance. Checksums and reproducibility detect corruption/drift, not compromise. |
| T8 | Developer-tool secret handling: LLM-decision tools hold third-party API keys and POST to fixed HTTPS endpoints (`tools/jev-harness/jev_harness/jev_provider.py:7`, Bearer header `:328`; `tools/original-game-reference/campaign_agent.py:28`, env names `:885`) | Medium (developer machines only): key theft via logs/env/process list; data sent to third parties | Keys loaded in-process only (`tools/jev-harness/jev_harness/secrets.py:65`; caller `jev_provider.py:172`); redirect-refusing opener, timeout + 1 MB response cap (`jev_provider.py:67`,`:59`); errors carry status only, never the raw body; browser backend now spawns its Node driver with `_child_env()` (`tools/jev-harness/jev_harness/backend.py:42`, applied `:352`): display vars plus credential-shaped names (`*_API_KEY`, `*_SECRET`, `*_TOKEN`, `*_PASSWORD`, `KEY_PATH` — `backend.py:37`) are stripped, pinned by `test_child_env_strips_credentials_and_display` and `test_backend_child_env_excludes_parent_credentials` (`tools/jev-harness/tests/test_backend.py`) | *(third pass: fixed)* Deny-list, not allowlist: a credential var whose name matches no listed shape (e.g. a bare `APIKEY` without underscore suffix/prefix match) would still pass. The original-game-reference tool spawns game binaries and `tesseract` without env scrubbing (`tools/original-game-reference/reference.py:26`, `campaign_agent.py:540`) — same developer-machine boundary, lower value. Not part of shipped builds. |
| T9 | Browser asset import: user-selected ISO/MPQ/blte files + bundled FreeArc WASM codec run in-page (`web/iso/freearc.js`, `web/iso/import.js`, `web/loader.js`; `docs/browser-iso-import.md`) | Medium: malicious archive → parser bugs in Rust/WASM or JS; storage exhaustion via OPFS/localStorage | Original data read only from a `Blob` (`web/iso/freearc.js:1`); codec verified against pinned SHA-256 at packaging time (T7); import budgets: 5×256 MiB selected total (`web/iso/import.js:14`, enforced `:23`), worker caps 2 GiB intermediate / 5×256 MiB selected (`web/iso/arc-worker.js:13`,`:14`), codec stream memory cap 256 MiB (`arc-worker.js:29`); temp OPFS storage removed per attempt (`web/iso/arc-extract.js:115`, `arc-worker.js` cleanup) | Runs with full page privileges (no sandbox/worker isolation for the main-thread parsers; only the FreeArc codec is worker-isolated, `web/iso/arc-worker.js`). No CSP meta/header observed in `web/index.html`/`web/demo.html` (charset/viewport only) — verify before any hosted deployment. No `innerHTML`/`eval`/`document.write` sink found in `web/` (re-verified third pass; only `textContent` writes). |
| T10 | Subprocess execution: native build spawns PATH-resolved `ffmpeg` for the startup movie (`crates/peacecraft3/src/intro.rs:242`) and PATH-resolved `innoextract` for ISO staging (`crates/peacecraft3/src/launch.rs:410`) | Low–Medium: PATH hijack executes a hostile binary with user privileges; malicious media/installer parsed by the external tool | Fixed argv construction (paths are arguments, not shell strings); `ffmpeg` audio output capped 32 MiB (`intro.rs`, `MAX_AUDIO_BYTES` `:109`, enforced on the capped read); frame buffer fixed-size; `innoextract` refusal leaves the staged tree untouched on non-zero exit; dev tools bound subprocess output (2 MiB metadata cap, `tools/original-game-reference/reference.py:18`) | Shipped binaries are PATH-resolved with the user's full environment (unlike the scrubbed Jev driver, T8); media/installer parsing delegated to external tools. `tesseract` is spawned the same way by a dev tool (`campaign_agent.py:540`). |

Out of scope for this pass (named so later passes fill them): full STRIDE
per boundary, secrets lifecycle/rotation, audit-trail inventory, abuse-case
scenarios beyond T2/T3 notes above.

## 1. Attack surface inventory

### Entry points (from code)

| Entry point | Where | Trust of input |
|---|---|---|
| Native CLI args: `peacecraft3 [launch\|view]` (`crates/peacecraft3/src/main.rs:101`), `session_server [ADDRESS\|identity\|check-map --map FILE\|schema]` (`crates/pcx-net/src/bin/session_server.rs:3`), inspector bins `blpx`, `mpqxtract`, `mapx`, `mdlx`, `tgax`, `slqx`, `trigx`, `objx`, `scriptx`, `playrun`, `playrun-script`, `playgen`, `pcx-diff`, `pcx-corpus` (one `src/bin/` per crate; *(corrected: no `mpqx` binary exists)*) | `crates/peacecraft3/src/main.rs:101`; each `crates/*/src/bin/` | Operator-supplied paths/values; files at those paths are untrusted data |
| Environment variables (production): `PEACECRAFT3_INSTALL` / `PEACECRAFT3_LEGACY_DIR` (install resolution, `crates/peacecraft3/src/launch_gui.rs:674`, `crates/pcx-gfx/src/viewer.rs:28`); (test-only): `PEACECRAFT3_REFORGED_DIR` and per-test fixture vars *(corrected: Reforged dir is read only by `#[ignore]`d tests)*; dev tools: `TYPESAFE_API_KEY`, `JEV_API_KEY`, `OPENROUTER_API_KEY`, `KEY_PATH`/`.secrets` | `crates/pcx-gfx/src/viewer.rs:28`; ignored tests under `crates/pcx-*/tests/`; `tools/jev-harness/jev_harness/secrets.py:65`; `tools/original-game-reference/campaign_agent.py:885` | Operator's own environment; a hostile env is already code execution — but note install-path env vars steer which files get parsed |
| File parsers: MPQ, CASC (blte), BLP, TGA, MDL/MDX, SLQ, map (`.w3m`/`.w3n`), objects, triggers, W3G replay, JASS script | `crates/pcx-mpq`, `pcx-casc`, `pcx-blp`, `pcx-tga`, `pcx-mdl`, `pcx-slq`, `pcx-map`, `pcx-objects`, `pcx-trig`, `pcx-net/src/w3g.rs:349`, `pcx-script` | **Untrusted** — files can come from the internet (custom maps, replays) or from the player's install |
| Native session host: WebSocket listener, token-gated admission, lockstep relay. Bind address is the positional `ADDRESS` argument, default `127.0.0.1:8932` | `crates/pcx-net/src/host.rs`, `crates/pcx-net/src/host/admission.rs`, `crates/pcx-net/src/bin/session_server.rs:28` | **Untrusted peers** — any process that can reach the bound address |
| `session_server check-map --map FILE`: bounded map read, refusal report only (no serve) | `crates/pcx-net/src/bin/session_server.rs:297` (64 MiB, enforced `:304`) | Operator-supplied file; parsed only to assess/refuse |
| Native session client: outbound `ws://` to operator-named host | `crates/pcx-net/src/session_client.rs:71` | Server responses untrusted; identity pinned by caller-supplied `SessionIdentity` SHA-256 |
| Browser client: `WebSocket` to operator-entered URL, auto-sends reconnect token on open | `web/network.js:88` | Server frames untrusted; token is a bearer secret in page memory |
| Project LAN discovery: UDP broadcast `PEACECRAFT3-DISCOVER-v1` → `6112`, plaintext host records (library only — no shipped caller) | `crates/pcx-net/src/transport.rs:17`,`:401`,`:474` | **Untrusted LAN** — any LAN host can answer or flood |
| Classic LAN (W3GS/BNCS framing): UDP discovery + TCP join exchange, caller-supplied `FrameLimits` (library only — no shipped caller) | `crates/pcx-net/src/classic_frame.rs:48`, `transport.rs:966`,`:1053` | **Untrusted LAN / remote TCP peer** |
| Browser file import: ISO/MPQ/blte selection, in-page FreeArc WASM codec (worker), OPFS temp storage + localStorage/cache persistence | `web/iso/*`, `web/loader.js`, `web/game-cache.js`, `web/local-archives.js`; caps `web/iso/arc-worker.js:13` | **Untrusted files**, user-selected; page-origin storage |
| Browser static fetches: game WASM package, fonts, codec WASM | `web/loader.js:104`; `web/iso/arc-worker.js:23` | Same-origin hosting assumption; integrity = transport + hosting |
| Script VM over map JASS (`war3map.j`, `common.j`, `Blizzard.j`) | `crates/pcx-script/src/eval.rs:132`; hosts in `crates/pcx-play/src/*_host.rs` | **Untrusted map-authored code** with fuel caps (T4) |
| Subprocesses: `ffmpeg` (native intro cinematic), `innoextract` (ISO staging on `launch`) *(corrected/expanded)* | `crates/peacecraft3/src/intro.rs:242`; `crates/peacecraft3/src/launch.rs:410` | Media/installer file + PATH-resolved binary (T10) |
| Dev-only Python tools: original-game reference CLI (stdio/JSON, subprocess of game binaries and `tesseract`), Jev harness HTTP POSTs | `tools/original-game-reference/reference.py:26`, `campaign_agent.py:28`; `tools/jev-harness/jev_harness/backend.py:225`, `:396` | Operator-run; holds third-party API keys (T8). Not shipped in game builds |
| CI / build: GitHub Actions desktop builds, `tools/build-desktop.py`, Pages packaging | `.github/workflows/desktop-builds.yml:32`; `tools/package-pages.py:84` | Build-time trust boundary (T7) |

No scheduled jobs, webhooks, message queues, or IPC endpoints were found in
the tree. No database exists. No HTTP server other than the WebSocket session
host exists; there is no admin/debug port.

### Inputs treated as trusted that arrive from outside

- **Install directory contents** (`PEACECRAFT3_INSTALL` and legacy dir):
  parsed at full trust of *shape*, though budgets still apply.
  `OverrideDirectory` (`crates/pcx-assets/src/source.rs:136`) canonicalizes
  its root and refuses symlinks/non-regular entries below it — a directory
  the operator points at wins over archive members. Whoever controls that
  directory controls parsed content.
- **Asset paths inside archives/maps**: mitigated by construction —
  `AssetPath::new` rejects absolute/traversal/colon/control forms
  (`crates/pcx-assets/src/path.rs:35`) and NFC-normalizes first (`:46`), so
  NFD (macOS) and NFC spellings are one identity, mirrored in JS
  (`web/iso/engine-member.js:11`) *(corrected: NFC pass added after first
  pass, `411a6093`)*. Errors name the member.
- **LAN discovery payloads**: host name/map strings are displayed, not
  executed; collection is deadline-bounded (project) or count-bounded
  (classic). Still spoofable (T5/T5b).
- **Third-party API responses** (dev tools): parsed and size-limited;
  redirects refused in the Jev provider (`jev_provider.py:67`).

## 2. Trust boundaries and data flow

| Boundary | Crossing | Named validation / auth point |
|---|---|---|
| User → native app (files) | Install archives, maps, replays opened from disk | Per-parser budgets: `ReadBudget` (`crates/pcx-mpq/src/checked.rs:7`); shipped ceilings 64 MiB/512 MiB (`crates/pcx-play/src/install_source.rs:9`); legacy-unbounded entries ceilinged (T1). **No global default budget** — each caller chooses. |
| User → browser app (files) | ISO/MPQ/blte picked in-page; loose-file import | `AssetPath` construction in Rust; import guards in `web/loader.js`; byte budgets `web/iso/import.js:14`, `web/iso/arc-worker.js:13`; FreeArc codec worker isolation (`web/iso/arc-worker.js`) |
| User → session host | WebSocket connect + 32-hex token text frame | Shape check (`host.rs:170`) + slot map (`host.rs:77`); pending+live cap `MAX_PLAYERS` (`host.rs:116`, `session.rs:10`); 5 s join deadline (`host.rs:30`). **No enrolment, expiry, TLS, or Origin check** (T2/T3). |
| App → app (session client/host) | Lockstep command frames, snapshot/state | `SessionIdentity` SHA-256 pinning (`crates/pcx-net/src/session.rs:24`; client check `crates/pcx-net/src/session_client.rs:71` connect path); wrong-identity connect refused (tests: `crates/pcx-net/tests/local_peers.rs:195`); packet cap 1024 B + ≤32 commands/tick (`session.rs:73`,`:138`… see `MAX_COMMANDS_PER_TICK` `session.rs:12`); retained future ticks ≤64 (`session.rs:246`). |
| LAN peer → app | UDP discovery datagrams, W3GS advertisements, TCP join frames | Project: deadline window + dedup (`transport.rs:129`); host replies bounded per call (`transport.rs:432`). Classic: `ClassicLanLimits` defaults (`transport.rs:1029`) + `FrameLimits` (`classic_frame.rs:48`); profile echo required for classic joins. **No authentication** (T5/T5b). |
| Map author → VM | `war3map.j` execution under `pcx-play` hosts | Fuel caps + native surface per host (T4). Privilege transition: VM → host natives (`Host::native` `crates/pcx-script/src/eval.rs:146`; `Host::suspend` opt-in `:218`). |
| Secrets → code | Reconnect tokens (browser/native), dev-tool API keys | Tokens: generated client-side (`crypto.getRandomValues`, `web/network.js:68`), sent as first WS message (`web/network.js:88`), held in host slot map for host lifetime (`host.rs:77`). No rotation, no at-rest storage. API keys: env/`.secrets` file → in-process (`secrets.py:65`); the Jev browser backend now strips credential-shaped env vars before spawning its Node driver (`backend.py:42`, T8). **The game holds no signing keys and no stored credentials.** |
| Build → runtime | Desktop archives + `.sha256` sidecars; Pages site; FreeArc codec WASM | Checksums staged+renamed (`tools/build-desktop.py:429`); shipped builds `--locked --offline` with checkout path remapped (`tools/build-desktop.py:464`,`:225`; `Makefile:91` `build-wasm`); pinned codec SHA-256 (`tools/package-pages.py:84`). **No signatures** (T7). |
| App → subprocess | `ffmpeg` (intro), `innoextract` (ISO staging), Python dev tools → game binaries/`tesseract` | Fixed argv construction (no shell); dev browser backend restricts its URL to loopback http and spawns with credential-scrubbed env (`backend.py:42`,`:352`) *(third pass: was display-only)*. |

Privilege transitions worth naming: (1) session host starts relaying
authoritative lockstep state once a peer claims a slot (T2); (2) JASS VM
gains host authority per implemented native (T4); (3) browser page gains
storage writes (OPFS temp dir, localStorage) on import; (4) `session_server`
gains a network listener from its single positional `ADDRESS` argument
(default loopback `127.0.0.1:8932`, `session_server.rs:28`).

## 3. Assets and impact

| Asset | Impact if compromised |
|---|---|
| Player machine (native app runs with user privileges; parsers are the exposure) | Crash/DoS (T1), potential memory-safety bug → code execution in user context. This codebase is overwhelmingly safe Rust (`unsafe_code = "deny"` workspace-wide, `Cargo.toml:31`; exceptions: counting allocator `crates/peacecraft3/src/counting_allocator.rs:76` and platform clock `crates/peacecraft3/src/music_wall.rs:18`,`:53`), which lowers — does not eliminate — parser risk. Vendored deps (`vendor/`) carry their own `unsafe` (e.g. `vendor/bevy_render`, `vendor/jpeg-decoder`). |
| Player's licensed game install + extracted assets | Corruption of local files the app writes (caches under install-adjacent paths); privacy: install path disclosure in errors/logs. Original assets are never committed (`.gitignore:24` `*.iso`, `:26` `*.mpq`). |
| Match integrity & availability (session host) | Slot squatting (permanent within host lifetime — slots never removed, `host.rs:77`), impersonation of a reconnecting player, desync (T2). Blast radius is one match on one host — there is no account system to pivot into. |
| Reconnect tokens | Bearer credentials for one match slot. Theft = impersonation until host restart. They are not passwords and protect nothing else. |
| Release artifacts (desktop archives, Pages WASM) | Supply-chain compromise → every downloader (T7). Currently checksum-only. |
| Developer API keys (Jev/OpenRouter, dev machines only) | Billing/quota abuse; prompts sent to third parties may include game state/screenshots. Keys in the parent environment also reach the Jev harness's Node subprocess (T8). Not in shipped builds. |
| Browser profile storage (OPFS temp dir + localStorage) | Extracted game data persists in the browser profile; any same-origin script (XSS) reads it. No XSS sink found in `web/` (`innerHTML`/`eval`/`document.write` search: no hits, re-verified this pass). |

History signal (recurring class): the git log is dominated by
budget/refusal fixes — "bound CLI input reads against oversized files",
"refuse hostile nesting and sparse-coordinate floods in asset parser",
"bound texture and asset loads before allocation", "bound MPQ extraction
and PE/model reads before allocation", "checked mdl record bounds", and
after the first pass: "bound retained peer and input state in net sessions"
(`3a68c44d`), "NFC-normalize member path identity across JS and Rust"
(`411a6093`); third pass added the T8 env-scrub fix and named the
locked/offline, stripped, path-remapped shipped build (`6bb5a969`) as a
mitigation. The demonstrated threat class for this codebase is
**allocation/state sized from untrusted declared counts/sizes**; every new
parser, caller-supplied budget, or retained-state map should be reviewed
against it first.

## 4. Threats per boundary (summary; STRIDE detail is a later pass)

- **File → parser:** DoS by declared-size allocation (T1, demonstrated
  repeatedly in history); tampering via malformed offsets (mitigated by
  checked reads in `pcx-mpq::checked`, `pcx-blp`, `pcx-mdl` bounds); info
  disclosure low (local app). Elevation only via a memory-safety bug in
  safe Rust or vendored `unsafe` deps.
- **Peer → session host:** spoofing (T2 first-claim token), tampering
  (commands are relayed; authority is the host's deterministic sim —
  a malicious peer can send valid-shaped but game-illegal orders, bounded
  by sim validation and the 1024 B / 32-per-tick caps), DoS (pending+live
  cap, frame caps, admission work bounds, and retained-tick cap all exist;
  connection-churn rate is uncapped, and 16 junk tokens permanently burn
  the roster), EoP n/a (no accounts/privileges).
- **LAN → discovery:** spoofing/flooding (T5/T5b); repudiation n/a.
- **Map → VM:** DoS by fuel exhaustion (mitigated, T4); EoP via host
  natives is per-host, unaudited as a whole.
- **Build → runtime:** tampering (T7). **Browser page:** info disclosure
  via storage if XSS ever lands (T9). **App → subprocess:** PATH hijack
  (T10).

DoS exposure, concretely: unbounded-by-default caller budgets (T1);
uncapped connection rate to the session host (T3); LAN advertisement
flooding — project collection window is repeatable, host replies bounded
per call (T5); replay inflation proportional to input (T6). No
amplification path beyond UDP discovery replies was found (replies are
one-for-one; project host answers ≤4096 datagrams per `serve_discovery`
call, classic host ≤16 per call by default limits).

## 5. Mitigations mapping (existing vs missing)

Existing, with file references:

- Allocation budgets before allocation: `crates/pcx-mpq/src/checked.rs`
  (`check_bytes`, layout checks), shipped ceilings (`install_source.rs:9`),
  `crates/pcx-blp/src/lib.rs:77` ceilings, `crates/pcx-tga/src/lib.rs:106`,
  `crates/pcx-mdl/src/lib.rs:85`, `crates/pcx-net/src/host.rs:122` WS frame
  caps, `crates/pcx-net/src/classic_frame.rs:361`
  header validation before buffer growth, `crates/pcx-net/src/w3g.rs:349`
  exact-consume inflation, `crates/peacecraft3/src/intro.rs:298` audio cap,
  `crates/pcx-net/src/bin/session_server.rs:297` map-read cap.
- Retained-state bounds (added `3a68c44d`): `MAX_FUTURE_TICKS` 64
  (`session.rs:19`, enforced `:246`); classic lobby caps via
  `TimingPolicy` defaults (1 MiB ordered actions, 128 chat lines).
- Script fuel: `crates/pcx-script/src/eval.rs:63` enforced at
  `1074/1581/2345`.
- Path safety incl. NFC identity: `crates/pcx-assets/src/path.rs:35`,`:46`;
  JS mirror `web/iso/engine-member.js:11`.
- Session identity pinning: `crates/pcx-net/src/session.rs:24`
  (`SessionIdentity`), enforced client-side; host-side slot binding
  `crates/pcx-net/src/host.rs:195`.
- Build: pinned actions + minimal workflow permissions + `persist-credentials: false`
  (`.github/workflows/desktop-builds.yml:32`,`:80`); `shipped_rustflags()` ISA refusal
  + path remap (`tools/build-desktop.py:197`,`:225`); `--locked --offline` shipped
  builds (`tools/build-desktop.py:464`); symbol-stripped release (`Cargo.toml:97`);
  checksums (`tools/build-desktop.py:429`); codec SHA-256 pins
  (`tools/package-pages.py:84`, `tools/freearc-codec/build.sh:13`).
- Safe-Rust policy: `unsafe_code = "deny"` (`Cargo.toml:31`), warnings denied.
- Dev tools: in-process keys, redirect refusal, timeouts
  (`tools/jev-harness/jev_harness/jev_provider.py:67`,`:172`); credential-scrubbed
  subprocess env (`tools/jev-harness/jev_harness/backend.py:42`).

Missing / named gaps (ranked): no default parser budget (T1); no token
enrolment/expiry/revocation and no TLS/Origin for the session host (T2/T3);
PATH-resolved shipped subprocesses (T10); no artifact signing (T7); no
whole-VM native audit (T4); no CSP for hosted builds (T9); credential-env
deny-list is shape-based, not an allowlist, and the reference tool does not
scrub its subprocess env at all (T8). Single points of failure: the per-caller budget choice
(T1) carries every file-parser threat; the host slot map carries all session
authentication (T2).

Documentation-claims check (third pass): `docs/browser-online.md:74`
correctly states the host is local-development-only with no Origin/TLS —
claim matches code (default bind is loopback, `session_server.rs:28`, but
nothing prevents an operator binding beyond it). `docs/browser-iso-import.md`
states original data is read only from a `Blob` and stays local — matches
`web/iso/freearc.js:1`. Earlier false claims in this model (a `--bind` flag,
a `127.0.0.1:9` default, a phantom `mpqx` binary, bounded project-protocol
collection, display-only env stripping as adequate) are corrected above.
No `SECURITY.md` claim contradicts the code as of this pass (see that
file's version line).

## 6. Abuse cases (documented scenarios, not demonstrated)

- **Hostile LAN peer:** answers every discovery broadcast with fake hosts
  (T5, reply path trusts any respondent; `transport.rs:441`); a browsing
  player joins the wrong "host". Enabling path: plaintext unauthenticated
  discovery.
- **Hostile session peer:** connects first with any 32-hex token, occupies
  slots up to `MAX_PLAYERS` (16 junk tokens permanently exhaust the roster
  for the host's lifetime — slots are never removed), then idles or sends
  valid-shaped illegal orders to stall/desync peers (T2). Enabling path:
  `host.rs:170`-`:195` first-claim slot assignment.
- **Malicious custom map:** crafted `war3map.j` loops to the fuel cap per
  entry (20M steps, `eval.rs:72`) — repeated entries multiply CPU cost;
  crafted member sizes probe for a caller that passed an unbounded budget
  (T1/T4).
- **Client-side enforcement trusted by peers:** lockstep means each peer's
  sim must refuse illegal orders; the browser client (`web/network.js:129`
  command cap 32) is tamperable by its owner. Any future server-trust must
  not assume client checks.

## 7. Document quality / SECURITY.md

- This file is the living model (third pass). It has a risk-ranked
  summary, last-reviewed date, and file references; owner/cadence
  intentionally unnamed (none exists in-tree — do not invent).
- `SECURITY.md` (repo root) states supported versions truthfully (current
  `0.25.0` line, `Cargo.toml:24`), names the parser/host focus areas, and
  gives **no disclosure contact** because none is published in the tree.
  Add one when the project publishes one.
- Response readiness (note only): no audit trail for session-host events —
  admission, token claims, and slot burns leave no persisted record (host
  errors are returned to the peer as `{"error":…}` and to stderr only;
  `tracing-subscriber` is a workspace dependency, `Cargo.toml:68`, and
  the host now emits `tracing` diagnostics to stderr behind the
  `session-server` feature, but there is still no persisted audit
  record of admission/token/slot events). No documented report→fix→release
  path exists in-tree besides the normal contribution flow in
  `CONTRIBUTING.md` (`make verify`). Release cadence evidence:
  `docs/releases/0.24.0.md`.

## 8. For the next pass

Verify in order: (1) every `ReadBudget` call site passes an explicit,
justified ceiling — consider a default; (2) decide session-host exposure
(loopback-only enforcement vs TLS+Origin) before any public deployment,
and whether slot maps should expire; (3) audit `pcx-play` host natives as
one privilege surface; (4) CSP/headers for hosted Pages build; (5) artifact
signing story; (6) decide whether the credential-env deny-list (T8) should
become an allowlist, and scrub the reference tool's subprocess env.
Point fixes go to sec-review; this model only tracks them here.
