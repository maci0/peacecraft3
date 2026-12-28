# Cargo Load (`Aloa` + `Acar`)

Evidence target: Legacy `Warcraft III.exe` 1.29.2.9231
(`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`).

## Native-code findings

- `CAbilityCargoLoad` vtable: `0xf205f0` (`269` slots)
  - `[7] +0x01c`: `0xb4b780` (`'Aloa'`, `0x416c6f61`)
  - `[196] +0x310`: `0xb4b840` (order `0xd004e`, `"load"`)
  - `[267] +0x42c`: `0xb4bd90`:
    - Looks up `'Acar'` (`0x41636172`, `CAbilityCargoHold`, vtable `0xf20d5c`) on the carrier.
    - Reads `Rng` via `0x46f840` on the Cargo Hold ability.
    - Checks distance `<= Rng` (`0x7ff5d0`) or adjacency (`0x696c10`).
    - When in range, commits via `0xb50f30(cargo_hold, passenger, 0)`; otherwise walks via
      `0xb50bc0`.

## Shipped-byte data (`War3.mpq`)

- `Units\UnitAbilities.slk` `nzep` (Goblin Zeppelin): `Sch3,Achd,Aloa,Adro`
- `Units\AbilityData.slk`:
  - `Sch3` (`code='Acar'`, Cargo Hold Transport): `DataA1=8`, `Rng1=160`,
    `targs1='ground,friend,invu,vuln,nonsapper'`
  - `Aloa` (`code='Aloa'`, Load): `Rng1=80`, `targs1='ground,friend,invu,vuln'`
- `Units\UnitData.slk`:
  - `orai`: `cargoSize=1`
  - `nzep`: `cargoSize='-'`
- `Maps\Campaign\Orc06.w3m` `war3map.j` (`:1834..1851`):
  - Creates `'nzep'` and `'oC01'` at `gg_rct_Zeppelin_Scene_01a` and calls
    `IssueTargetOrderBJ( udg_Zeppelin, "load", udg_WolfRider03 )`.

## Implementation notes & open fidelity items

Implemented in `crates/pcx-play/src/cargo_host.rs` (lazy `Option<Box<Cargos>>` on `ObjectHost`,
`#[inline(never)]` entrypoints to avoid debug stack growth):
- Keeps the existing refusal when a carrier has `Aloa` without a Cargo Hold (`Acar`) ability.
- Reads `DataA`, `Rng`, `targs` from `unit_ability_level_cell` and `cargoSize` from `UnitData`.
- Walks toward out-of-range passengers, hides loaded passengers via `prepare_unit_visibility` /
  `commit_unit_visibility`, stops their motion/combat target, and tracks loaded capacity.
- Still open for later fidelity work:
  - Unload orders (`unload`, `unloadall`, `unloadallinstant`) and `Achd` drop-on-death.
  - `nonsapper` exclusion and `0x696c10` touching/adjacency check.
