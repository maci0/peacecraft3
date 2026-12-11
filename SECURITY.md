# Security policy

PeaceCraft III is a local-first recreation: no accounts, no server-side
database, no deployed public service, and no telemetry. The threat model —
risk-ranked attack surface, trust boundaries, and named gaps — is
[`docs/THREAT_MODEL.md`](docs/THREAT_MODEL.md). Read it before reporting.

## Supported versions

Only the current release line is supported for fixes (workspace version in
`Cargo.toml`, currently `0.25.0`). Older releases in `docs/releases/` are
historical records, not supported branches.

## Reporting a vulnerability

No disclosure contact, security mailing list, or private reporting channel
is published in this repository. Do not invent one from other documents.

Until the project publishes a contact: open a normal issue or pull request
through the contribution path in [`CONTRIBUTING.md`](CONTRIBUTING.md), with
the smallest reproduction you can (file type, parser/tool, expected vs
actual behaviour). Do not attach original Blizzard assets, extracted game
data, or credentials to any report — synthetic fixtures only.

Highest-value report areas, per the threat model: file parsers fed
untrusted data (allocation sized from declared counts/sizes is the
recurring class), the local session host (`crates/pcx-net`), map script
execution (`crates/pcx-script`, `crates/pcx-play` hosts), browser asset
import (`web/iso/`), release-artifact integrity
(`tools/build-desktop.py`), subprocess spawning (`ffmpeg` for the intro
cinematic, `innoextract` for ISO staging), and the LAN discovery protocols
(`crates/pcx-net/src/transport.rs`).

## Claims this project does not make

- The session host has no accounts, TLS, or token enrolment/expiry; it
  is local-development only (`docs/browser-online.md`). Browser WebSocket
  `Origin` is gated at handshake (loopback and operator
  `--allowed-origin` only, threat model T3), but origin-less
  non-browser clients are admitted by design — that gate is not
  authentication.
- Release artifacts carry SHA-256 checksums and a lockfile-derived
  CycloneDX SBOM (`sbom.cyclonedx.json`), not signatures; nothing here
  proves an artifact's provenance beyond its checksum and inventory.
  Shipped builds are locked/offline, symbol-stripped and
  checkout-path-remapped, which bounds drift but is not signing.
- Developer tools under `tools/` that call third-party LLM APIs are not
  part of shipped game builds and hold contributor API keys; they are not
  covered by any game-side guarantee. The Jev harness browser backend
  strips display variables and credential-shaped env vars before spawning
  its Node subprocess (threat model T8); the original-game-reference tool
  does not scrub its subprocess environment.

Security fixes land through the normal gates in `CONTRIBUTING.md`
(`make verify`, affected builds). There is no separate security-release
process documented in-tree.
