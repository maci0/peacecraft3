# Immolation (`AEim`, `CAbilityImmolation`)

Evidence target: Legacy `Warcraft III.exe` 1.29.2.9231
(`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`).
See also [mana-shield-immolation.md](mana-shield-immolation.md) for the OFF cleanup hook.

## Native-code findings

- `CAbilityImmolation` vtable: `0xf277ec`
  - `[7] +0x01c`: `0xb6d610` (`'AEim'`)
  - `[196] +0x310`: `0xb6d700` (ON order `0xd00d1`, `"immolation"`)
  - `[200] +0x320`: `0xb6d710` (OFF order `0xd00d2`, `"unimmolation"`)
  - `[211] +0x34c`: `0xb6da30` (OFF cleanup, flag `0x8000`, ref `+0xe8/+0xec`)
  - `[221] +0x374`: `0xb6d740` (reads `DataC` via `0x46eed0` — mana buffer threshold)
  - `[242] +0x3c8`: `0xb6d760` (creates/refreshes `BEim` `0x4245696d` with `DataA` via
    `0x46ed70`, `Area` via `0x46e900`, `Dur` via `0x46f3a0`)

## Shipped-byte data (`War3.mpq`)

- `Units\AbilityData.slk` row `AEim`:
  - `targs1..3`: `ground,enemy,neutral,organic`
  - `Cost1..3`: `25` | `Dur1..3`: `1` | `Area1..3`: `160` | `Cool1..3`: `0`
  - `DataA1..3` (damage per interval): `10`, `15`, `20`
  - `DataB1..3` (mana drained per second): `7`
  - `DataC1..3` (mana buffer threshold): `10`
  - `BuffID1..3`: `BEim,BEia`
- `Maps\Campaign\NightElf06.w3m` `war3map.j` (`:2731..2733`):
  - `IssuePointOrderLocBJ( udg_Illidan, "move", ... )` immediately followed by
    `IssueImmediateOrderBJ( udg_Illidan, "immolation" )` — toggling ON must not cancel movement.

## Implementation notes & open fidelity items

Implemented in `crates/pcx-play/src/immolation_host.rs` (lazy `Option<Box<Immolations>>` on
`ObjectHost`, `#[inline(never)]` entrypoints to avoid debug stack growth):
- Intercepts `AEim` ON in `autocast_host.rs` before the generic autocast ON refusal, reads
  `Cost`/`Dur`/`Area`/`DataA`/`DataB`/`DataC`/`targs` from `hero_ability_level_cell`, deducts
  activation mana, flips the shared autocast state bit ON, and leaves movement intact.
- Clears active state on `unimmolation` (OFF) and `forget_unit_activity`.
- Periodic tick drains `DataB * Dur` mana (auto-deactivating below drain/buffer) and damages
  matching enemies within `Area` by `DataA`.
- Still open for later fidelity work:
  - Attaching `BEim` / `BEia` buffs and visual/audio effects.
  - Magic-resistance / spell-immunity damage filtering and `ACim` non-hero table fallback.
