# Mass Teleport (`AHmt`, `CAbilityMassTeleport`)

Evidence target: Legacy `Warcraft III.exe` 1.29.2.9231
(`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`).

## Native-code findings

- RTTI type descriptor: `0x110cfb4` (`.?AVCAbilityMassTeleport@@`)
- CompleteObjectLocator: `0x100ccdc`
- Vtable: `0xf190d4` (`269` slots)
  - `[7] +0x01c`: `0xb2f4a0` (ability class `'AHmt'`)
  - `[22] +0x058`: `0xb2f490` (`"CAbilityMassTeleport"`)
  - `[32] +0x080`: `0xb2f510` (starts `DataB` timer via `0x46ee20`, clears bit `0x80000`)
  - `[228] +0x390`: `0xb2ff70` (cleanup / completion -> `0xb292c0`)
  - `[233] +0x3a4`: `0xb2fc20` (gather, sort, truncate, teleport)
  - `[254] +0x3f8`: `0xb2f6b0` (target validation)
  - `[264] +0x420` / `[267] +0x42c`: `0xb2f790` / `0xb2f7c0` (start channel, bind target handle,
    schedule `0xd01c1`, strip `Bvul` `0x4276756c`, `BHds` `0x42486473`, `BOvd` `0x424f7664`)
- Order string: `"massteleport"` at `0xeb2fac` (xrefs `0x77596b`, `0x77598a`, `0xb11b41`).
- Ability level record (`0x70`-byte entries):
  - `0x46e900` (`+0x18`): `Area` — gather radius around caster.
  - `0x46ed70` (`+0x20`): `DataA` — max units including caster (`DataA - 1` companions).
  - `0x46ee20` (`+0x24`): `DataB` — channel delay in seconds.
  - `0x46eed0` (`+0x28`): `DataC` — clustering flag combined with `[Misc] MassTeleportCluster`.
- Companion eligibility (`0xb31710` / `0xb31070`):
  - Excludes caster itself, dead/hidden units, structures, non-allies, `Aloc` (`0x416c6f63`),
    `Btrv` (`0x42747276`), and `Arep` (`0x41726570`) gate.
- Companion sort order (`0xb31650`, comparator on `0x14`-byte entries):
  1. `+0x10`: `same_owner` DESC (`1` if same player as caster)
  2. `+0x0c`: `is_hero` DESC (`1` if rawcode first byte in `'A'..='Z'`)
  3. `+0x08`: `level` DESC (hero level `[hero+0x90]` or `UnitBalance` `level`)
  4. `+0x04`: `distance` ASC
  5. `+0x00`: unit handle (`[unit+0xc]`) DESC

## Shipped-byte data (`War3.mpq`)

- `Units\AbilityData.slk` row `AHmt`:
  - `targs1`: `ground,structure,vuln,invu,player,neutral,ally`
  - `Cast1`: `0`, `Cool1`: `20`, `Cost1`: `100`, `Area1`: `700`, `Rng1`: `99999`
  - `DataA1`: `24`, `DataB1`: `3`, `DataC1`: `1`
- `Units\MiscGame.txt`:
  - `MassTeleportCluster=1`
- `Maps\Campaign\Human05.w3m` `war3map.j` `Trig_Cinematic_D_Actions` (`:3562..3587`):
  - Creates `'hfoo'` `udg_TeleportUnit` at `gg_rct_01Jaina_Teleports_B`, orders Jaina (`Hjai`)
    `"massteleport"` on it, waits `6.00s`, hides Jaina, transfers her to neutral passive, and
    removes `udg_TeleportUnit`.

## Implementation notes & open fidelity items

Implemented in `crates/pcx-play/src/mass_teleport_host.rs`:
- All parameters (`Area`, `DataA`, `DataB`, `Cool`, `Cost`, `Rng`, `targs`) are read from the
  ability tables at runtime via `hero_ability_level_cell` with zero hard-coded asset values.
- Companion selection uses the exact `0xb31650` priority ordering and `relocate_unit_to` (shared
  with `SetUnitPosition`) so placement stamps and blight projections stay consistent.
- Still open for later fidelity work:
  - Stripping `Bvul`, `BHds`, `BOvd` on channel start and excluding `Btrv` / `Arep` gates.
  - Applying `MassTeleportCluster` formation offsets (`0xb31eb0`) when relocating companions.
  - Emitting Mass Teleport start/target visual and audio effects.
  - Matching exact `0xd01c1` event ordering vs other timers on the same tick.
