# Cargo Load & Unload (`Aloa`, `Acar`, `Adro`, `Adri`)

Evidence target: Legacy `Warcraft III.exe` 1.29.2.9231
(`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`).

## Native-code findings

- Order IDs registered at `0xb11710..0xb11750`:
  - `0xd004e`: `"load"`
  - `0xd004f`: `"unload"`
  - `0xd0050`: `"unloadall"`
  - `0xd0051`: `"unloadallinstant"`
- `CAbilityCargoLoad` vtable: `0xf205f0` (`269` slots)
  - `[7] +0x01c`: `0xb4b780` (`'Aloa'`, `0x416c6f61`)
  - `[196] +0x310`: `0xb4b840` (order `0xd004e`, `"load"`)
  - `[267] +0x42c`: `0xb4bd90`:
    - Looks up `'Acar'` (`0x41636172`, `CAbilityCargoHold`, vtable `0xf20d5c`) on the carrier.
    - Reads `Rng` via `0x46f840` on the Cargo Hold ability.
    - Checks distance `<= Rng` (`0x7ff5d0`) or adjacency (`0x696c10`).
    - When in range, commits via `0xb50f30(cargo_hold, passenger, 0)`; otherwise walks via
      `0xb50bc0`.
- `CAbilityCargoHold` (`'Acar'`, vtable `0xf20d5c`):
  - `0xb4c760`: accepts target-unit order `0xd004f` (`"unload"`) to drop one passenger.
- `CAbilityCargoDrop` (`'Adro'`, vtable `0xf214b4`):
  - `[7] +0x01c`: `0xb4dcb0` (`'Adro'`, `0x4164726f`)
  - `[196] +0x310`: `0xb4dd10` (order `0xd0050`, `"unloadall"`)
  - `[197] +0x314`: `0xb4dd20` (`0x4000002`, point order)
  - `[264] +0x420`: `0xb4e010`: looks up `'Acar'` (`0x41636172`) via `0x6d6570`, moves toward the
    target point if out of range, and invokes `0xb4f6b0`.
  - `0xb4f6b0`: iterates up to `10` cargo slots (`[edi+0x88]` stride `0xc`), tries to place each
    passenger via `0xb4fae0`, detaches placed passengers via `0xb4fca0`, and compares `Dur`
    (`0x46f3a0`) against `0.01f` (`0x10db058`).
- `CAbilityCargoDropInstant` (`'Adri'`, vtable `0xf210c4`):
  - `[7] +0x01c`: `0xb4d8e0` (`'Adri'`, `0x41647269`)
  - `[196] +0x310`: `0xb4d8f0` (order `0xd0051`, `"unloadallinstant"`)
  - `[197] +0x314`: `0xb4d900` (`0x4000001`, immediate order)

## Shipped-byte data (`War3.mpq`, `War3Local.mpq`)

- `Units\UnitAbilities.slk` `nzep` (Goblin Zeppelin): `Sch3,Achd,Aloa,Adro`
- `Units\AbilityData.slk`:
  - `Sch3` (`code='Acar'`, Cargo Hold Transport): `DataA1=8`, `Rng1=160`, `Dur1=0.5`,
    `targs1='ground,friend,invu,vuln,nonsapper'`
  - `Aloa` (`code='Aloa'`, Load): `Rng1=80`, `targs1='ground,friend,invu,vuln'`
  - `Adro` (`code='Adro'`, Drop): `Rng1=80`
- `Units\UnitData.slk`:
  - `orai`: `cargoSize=1`
  - `nzep`: `cargoSize='-'`
- `Maps\Campaign\Orc06.w3m` `war3map.j`:
  - `:1834..1844`: creates `'nzep'` and `'oC01'` at `gg_rct_Zeppelin_Scene_01a` and calls
    `IssueTargetOrderBJ( udg_Zeppelin, "load", udg_WolfRider03 )`.
  - `:2021..2022`: calls `IssuePointOrderLocBJ( udg_Zeppelin, "unloadall", GetRectCenter(gg_rct_Zeppelin_Scene_03c) )`
    immediately followed by `IssueImmediateOrderBJ( udg_WolfRider03, "stop" )`.

## Implementation notes & open fidelity items

Implemented in `crates/pcx-play/src/cargo_host.rs` (lazy `Option<Box<Cargos>>` on `ObjectHost`,
`#[inline(never)]` entrypoints to avoid debug stack growth):
- Keeps the existing refusal when a carrier has `Aloa` without a Cargo Hold (`Acar`) ability.
- Reads `DataA`, `Rng`, `targs` from `unit_ability_level_cell` and `cargoSize` from `UnitData`.
- Walks toward out-of-range load passengers / unload points, hides loaded passengers via
  `prepare_unit_visibility` / `commit_unit_visibility`, reveals unloaded passengers at the target
  point via `prepare_unit_visibility_at` / `commit_unit_visibility`, stops their motion/combat
  target on load, and keeps `ObjectHost::unit_loaded_in` synchronized for
  `IsUnitInTransport` / `IsUnitLoaded`.
- Cancels pending load/unload walks when a new unit activity order is accepted.
- Still open for later fidelity work:
  - Drop-on-death (`Achd`).
  - Post-unload stagger timer (`unloaded * Dur`) and native unplaceable-water retry rules (`0xb4fae0`).
  - `nonsapper` exclusion and `0x696c10` touching/adjacency check.
  - Boarding/unboarding animation and sound effects.
