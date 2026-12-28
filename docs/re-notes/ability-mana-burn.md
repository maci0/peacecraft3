# Mana Burn (`AEmb`, `CAbilityManaBurn`)

Evidence target: Legacy `Warcraft III.exe` 1.29.2.9231
(`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`).

## Native-code findings

- `CAbilityManaBurn` vtable: `0xf96b8c` (`269` slots)
  - `[7] +0x01c`: `0xc4a940` (`'AEmb'`, `0x41456d62`)
  - `[196] +0x310`: `0xc4a9a0` (order id `0xd00d3`)
  - `[254] +0x3f8`: `0xc4a9c0` (target validation: requires `target.max_mana > 0.0` via `0x800e20`,
    else error `0x7d`)
  - `[267] +0x42c`: `0xc4aa10` (reads `DataA`/`DataB`/`DataC` and launches `CMissileManaBurn`)
- Order string: `"manaburn"` at `0xe930d8`.
- `CMissileManaBurn` vtable: `0xf96fc8`
  - `[3] +0x00c`: `0xc4b270` (handles `0xd01d2` impact and `0xd01d3` expiry)
  - `[33] +0x084`: `0xc4b010` (drains `min(target.mana, DataA)` via `0x6d4c90`, deals
    `burned * DataC` damage with spell flag `0x4000`)
  - `[41] +0x0a4`: `0xc4ae50` (schedules `0xd01d2` bolt impact timer)

## Shipped-byte data (`War3.mpq`)

- `Units\AbilityData.slk` row `AEmb`:
  - `targs1..3`: `air,ground,enemy,neutral`
  - `Cool1..3`: `7`, `6`, `5` | `Cost1..3`: `60` | `Rng1..3`: `300`
  - `DataA1..3` (max mana drained): `50`, `100`, `150`
  - `DataB1..3` (bolt delay): `0.25`
  - `DataC1..3` (damage factor): `1`
- `Maps\Campaign\NightElf06.w3m` `war3map.j` (`:2688`):
  - `IssueTargetOrderBJ( udg_Illidan, "manaburn", udg_Arthas )` (rank 2 `AEmb`).

## Implementation notes & open fidelity items

Implemented in `crates/pcx-play/src/mana_burn_host.rs`:
- All parameters (`DataA`, `DataB`, `DataC`, `Cool`, `Cost`, `Rng`, `targs`) are read from
  `hero_ability_level_cell` with zero hard-coded asset values.
- Supports walking into `Rng` before casting, deducts mana and starts cooldown on cast, delays
  impact by `DataB`, clamps burn to current target mana, and applies `burned * DataC` damage.
- Still open for later fidelity work:
  - Routing `0x4000` damage through spell-resistance / spell-immunity modifiers (`0x69e310`).
  - Floating mana-burned text popup and Mana Burn beam/impact visual effects.
