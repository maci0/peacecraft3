# Unit health and mana regeneration

Initial-map follow-up (2026-10-21): the host now has a W3E-derived blight layer
and an exact straight-segment eligibility integrator. The historical refusal and
probe sections below describe the earlier frontier. Script/player painting,
native eligibility/tick parity and blight rendering remain open. See
[terrain blight](terrain-blight.md) for the implementation and verification scope.

## Clock semantics

Each unit has its own regeneration clock, `Regen.through`. It is set to the game time
of creation and moves forward at every projection step. A unit never regenerates for
time before it existed. `advance_unit_regen(now)` runs inside `advance_unit_activity`,
after motion and before combat and inventory. Each step integrates
`[through, now)` per unit, then sets `through = now`.

- Dead units and units at life ≤ 0 keep their pools, and their clock still moves,
  so a later life write cannot regenerate across the dead span. Revive is not admitted: `ReviveHero` and `ReviveHeroLoc` are declared by `common.j` only.
- A step that errors keeps every pool and clock unchanged. The next call integrates
  the same spans.
- A span that starts before the last time-of-day rebase is refused, because the stored
  hour cannot be classified there. Scripts run after the projection to the same
  timer time, so this does not happen in the production order.
- Integration is continuous: a rate × elapsed span. Splitting a span into chunks gives
  the same pools up to f32 rounding of the stored pool.
- Not established: whether the native game integrates continuously or on a discrete
  regeneration tick, and its rounding. Nothing here claims native tick parity.

## Sources

| Input | Source | Use |
|---|---|---|
| `regenHP` (`uhpr`) | `Units/UnitBalance.slk`, column `regenHP` | base life per second; SLK `-` reads as 0 |
| `regenMana` (`umpr`) | `Units/UnitBalance.slk`, column `regenMana` | base mana per second; SLK `-` reads as 0 |
| `regenType` | `Units/UnitBalance.slk`, column `regenType` (Token); map override `uhrt` as a string | life eligibility: `always`, `day`, `night`, `none`, `blight`. An override carries the same tokens (RoC `Undead01` sets `uhrt` to `always` and `blight`; TFT `UndeadX02` sets `none`) |
| `StrRegenBonus`, `IntRegenBonus` | `Units/MiscGame.txt` `[Misc]` | life/mana regen per derived STR/INT point, via `HeroVitals` |
| `bj_TOD_DAWN`, `bj_TOD_DUSK` | `Scripts/Blizzard.j` constants | day window `[6, 18)` hours, read from the admitted program globals |
| `DayLength`, `DayHours` | `Units/MiscGame.txt` | game seconds per hour (existing time-of-day clock) |

### Explicit install gate

`crates/pcx-play/tests/unit_regen_original_gate.rs` (ignored; needs
`PEACECRAFT3_LEGACY_DIR`) reads the selected install directly through `MpqSet`:

- `Warcraft III.exe` SHA256 must be `3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`.
- `UnitBalance.slk`: the three columns exist; every row's `regenType` is admitted.
- One row, `ubsp`, has `regenMana` `-3`. A negative rate is admitted: see
  [Native negative mana rate](#native-negative-mana-rate).
  Census on the selected install: always 502, blight 41, night 51, none 242 (837 rows).
  No row uses `day`. Parser admits `day` in the editor's token family.
- `MiscGame.txt` through the production `HeroVitals::read`: `StrRegenBonus=0.05`,
  `IntRegenBonus=0.05`.
- `Blizzard.j`: `bj_TOD_DAWN=6`, `bj_TOD_DUSK=18`.

Run: `PEACECRAFT3_LEGACY_DIR="…/Warcraft III (Legacy)" cargo test -p pcx-play --test unit_regen_original_gate -- --ignored`.

The gate covers source fields and constants. It does not run a map.

## Native negative mana rate

Reviewed exe `Warcraft III.exe` 1.29.2.9231 (SHA-256 `3f2ed012…570eed`). Instruction-level
evidence; nothing was run. VAs below are in that exe.

Arming (observed):

- The `UnitBalance` loader writes `regenMana` into the unit type record at `+0x2a8` (`0x6b4180`,
  via `0x6ac590`); the refresh reads the unit's rate at `+0x1dc`.
- Mana refresh `0x6a1070` arms the rate operation (object at unit `+0x1e0`) when the unit's
  **maximum** mana is above `0.0`, not the current pool. `0x800e20` on the stat holder at unit
  `+0x1c0` reads holder object field `+0x84`, the upper clamp; `0x5f9ad0` ("has a mana pool")
  and `0x4ab820` (an amount combined with the maximum) read it the same way. This corrects
  the earlier reading that the gate was the current pool.
- It also cancels the operation (`0x6a118c`) when unit flags `+0x164 & 0x100` or `+0x20 & 0x100`
  are set. The rate is passed without a sign test. If an operation already exists it only
  updates the rate (`0x804670` then `0x8c4b40`).
- Operation constructor `0x8043e0` (vtable `0xe7b150`, built by `0x800f40`): sets the rate with
  `0x8c4b40` and passes a duration of `0.0`, which is stored as the large constant at `0x10dfe60`,
  so the operation is permanent. `0x8c4b40` ignores a change under the epsilon at `0x10db124`,
  stores the new rate, and calls `0x8c46e0` on the pool with the delta.

Integrator (observed). The pool object, with the holder at unit `+0x1c0`, keeps value `+0x78`, the
summed rate `+0x7c`, lower clamp `+0x80`, upper clamp `+0x84`, and a time stamp (`+0x70`/`+0x74`).
The value is evaluated lazily from `dt`, the time since the stamp (`0x8ae7c0`, from the game time
manager at `0x1161d90`):

- Read `0x800d80`, `0x8c5090`: `clamp(value + rate * dt, lower, upper)`, with the lower bound tested
  first, then the upper. Software float helpers `0x99ffe0` (multiply), `0x9a01c0` (add) and
  `0x9a00b0` (subtract) are used throughout.
- Rate change `0x8c46e0`: stores `clamp(value + rate * dt)` into `+0x78`, stamps the time (`0x8ae800`),
  adds the delta to `+0x7c`, and zeroes `+0x7c` when its magnitude is under the epsilon at
  `0x10db12c`. Value set `0x8c47a0` and range set `0x8c4990` rebase and clamp the same way.
- No sign test exists in any of these. A negative rate decreases the value until it reaches the
  lower clamp, which holds it. The operation is not cancelled at that point: nothing in the
  integrator or the operation disarms it, and the refresh is not called when the pool reaches a
  limit. A pool raised later (for example by `SetUnitState`) drains again from that moment.
- The lower clamp of the mana pool is zero: the pool constructor (`0x806700`, stores at
  `0x80673e`-`0x806760`) zeroes `+0x78`-`+0x88`, and unit initialisation (`0x66f449`, `0x800ff0`) sets
  only the upper clamp and the starting value. No call sets the lower clamp of the `+0x1c0` pool
  (`0x801070` is called only for the `+0x420` pool). This is inferred from the absence of a
  setter, not from a runtime observation.
- Tick period: none. The integration is continuous (rate times elapsed game time), evaluated at
  each read or rebase. Clamping at each rebase equals clamping once for a constant-sign rate.
- `regenType` is not read by the mana path (`0x6a1070` has no reference to it). The life
  equivalent `0x6a0f20` (op at unit `+0x1bc`, rate `+0x1b8`, pool `+0x1a0`) has the same shape:
  no sign test, but it arms on unit flags `+0x20 & 0x40` instead of a pool test.

Not decoded:

- The unit of `dt` (seconds per stamp tick) in `0x8b6e60`. The per-second reading stays the
  editor's label.
- The native scaling of a negative rate by a held mana-regeneration fraction. A nonzero fraction on
  a negative mana rate refuses (`held mana regeneration fraction on a negative mana rate is not decoded`).
- Life with a negative `regenHP`: the life pool shares the integrator, but the death handling when
  it reaches zero is not decoded, so the `regenHP` reader still refuses a negative value.
- An upgrade (`rmnr`) that makes the summed rate negative still refuses
  (`upgrade-effects.md`), although `0x680310` has no sign test.

Implementation: `unit_activity_host.rs` `column_optional_signed_real` and `balance_signed_real`,
`unit_vitals_host.rs` `signed_balance_or_empty` (`regenMana` only) and `regen_rates`. Tests:
`negative_mana_rate_drains_to_zero_clamps_and_keeps_draining_after_a_refill`,
`zero_maximum_mana_stays_empty_under_a_negative_rate`,
`held_mana_fraction_on_a_negative_mana_rate_refuses_as_undecoded`.

## Rules implemented

- Life rate = `regenHP` + (hero only) derived STR × `StrRegenBonus`.
- Mana rate = `regenMana` + (hero only) derived INT × `IntRegenBonus`.
- Derived STR and INT use `derive_hero_attribute`, with the current level and held
  item bonus, so level changes and items change the rate.
- `always`: life regenerates for the whole span. `day`: only inside the day window.
  `night`: the complement. `none`: never. `blight`: refuses while the rate is nonzero.
- Mana regenerates regardless of `regenType`.
- Life is capped at `max_life`. Mana is clamped to `[0, max_mana]`, and a negative mana rate drains the pool to 0 and holds it there.
- The day window requires the admitted time-of-day clock and dawn/dusk constants.
  Without them, a nonzero day or night rate refuses.

Day seconds are an exact integral: the hour is linear between rebases, each window
edge crossing is solved for, and each piece is classified at its midpoint.

## Production ordering

`NewGameInput` sets `activity` and `hero_vitals` together. Map startup
(`map_startup_host.rs`) admits unit activity before `admit_unit_vitals`, and
time-of-day before vitals. `admit_unit_vitals` requires admitted activity and fails
before any mutation. The fresh-game fixture sets `hero_vitals: None`, so it is unaffected.
Synthetic fixtures admit activity before vitals (`combat_tests`, `unit_guard_tests`,
`inventory_powerup_host_tests`).

## Blight trace (not implemented)

- `common.j` declares `SetBlight`, `SetBlightRect`, `SetBlightPoint`,
  `SetBlightLoc` (lines 1697-1700). It declares no blight query such as
  `IsPointBlighted`, so scripts cannot observe blight state.
- No host code admits any `SetBlight*` native. `pcx-tera/src/tiles.rs` reads
  `Terrain.slk` identity columns and documents `blightPri` and `convertTo` as
  uninterpreted.
- So no per-cell or per-player blight state exists. A `blight` unit with a nonzero
  rate refuses. That refusal is interim: the task stays open.

Needed for real eligibility: the initial blight source (terrain tile type and
`blightPri` semantics, or map data), the `SetBlight*` natives with per-player planes
and radius/rect/point/loc inputs, and the eligibility sample point and chunking rule.
Units move, so a moving unit's eligibility changes inside a span. Sampling at step
boundaries is not chunk-invariant for moving units.

## Evidence grade

- Shipped-byte evidence: the `UnitBalance`, `MiscGame` and `Blizzard.j` values above,
  verified through the explicit install gate.
- Inference, not native-verified:
  - Per-second units (the editor labels `regenHP` as a per-second rate).
  - Mana is not gated by `regenType`, because the column sits outside the HP group.
  - STR/INT terms share the gating of the base rate.
  - The native day window matches the `Blizzard.j` `[dawn, dusk)` test.
- Not established: native tick period and rounding, regeneration suppression after
  damage (none is implemented), and native ordering of regeneration against timer
  and event delivery. The current order is motion, regeneration, combat, inventory.

## Tests

- `regeneration_integrates_stock_rates_and_caps_at_maxima_for_any_tick_chunking`:
  one 10 s span and 1/64 s steps give identical pools; caps hold.
- `regeneration_never_applies_to_units_without_rate_or_with_none`.
- `night_and_blight_regeneration_refuse_without_their_source_state`: atomic refusal.
- `dead_units_do_not_regenerate_and_their_clock_still_advances`.
- `daytime_integrates_exact_window_crossings_and_ignores_chunking` and
  `suspended_or_stopped_clock_holds_its_hour`: window integral, chunking, negative
  scale, suspension.
- The refusal for a span before the time-of-day rebase has no direct test yet.

Pure and synthetic tests do not prove native parity. The full native and WASM gates
belong to the integrator.

## Clock ordering around time-of-day changes

Each `SetFloatGameState`, `SuspendTimeOfDay` and `SetTimeOfDayScale` first integrates
unit regeneration to the change time, then mutates the clock. Every regeneration span
therefore lies inside one clock segment. Multiple changes in one projection interval
compose: the composition test splits a span across two rebases and checks the sum.
Clock arms are validated before the advance, so a rejected call has no effect. An
advance that refuses (for example a blight unit) refuses the clock change too.
End-to-end tests (`combat_tests.rs`, fixture `open_clocked`: startup clock at hour 9,
admitted time-of-day, real unit pools):

- `clock_rebases_integrate_each_span_once_for_day_and_night_regeneration`: the clock
  moves to t=6 without projecting units, then scale changes. Day gives 13 and night 17
  from life 5 over 20 s. Without the advance, the span is refused with
  "span predates the time-of-day rebase". The mutation check confirmed the test
  fails on that refusal when the advance is removed.
- `rejected_clock_change_leaves_pools_and_clock_unchanged`: NaN scale and hour are
  refused before any integration; pools, scale and the later result are unchanged.
- `mid_run_units_and_manually_lifed_dead_units_gain_no_retroactive_regeneration`: a unit
  created at t=5 regenerates from 5, and a unit killed at t=10 and set to 5 life at
  t=13 gains nothing until its clock reaches t=20.
- `moving_unit_regenerates_at_its_rate_while_it_travels`: the unit moves 56 units and
  gains its rate unchanged.

Ordering is not evidenced natively. The moving-unit test checks the rate only, since
no blight or motion-dependent eligibility exists yet.

## Dead, manually lifed and created units

- Creation sets `through` to the creation time. No regeneration before creation.
- Dead or lifeless units advance `through` with pools unchanged. A later life write integrates
  from the last advance, which excludes the dead span.
- Native comparison of these policies is not established. This is a recreation policy.

## Terrain blight trace

- Terrain.slk, selected install: 178 rows, 14 columns, `blightPri` and `convertTo`
  present. Eight rows have the blight class letter `B`: `Bdrt`, `Bdrh`, `Bdrr`,
  `Bdrg`, `Bdsr`, `Bdsd`, `Bflr`, `Bgrr`.
- Each row's `convertTo` lists 15 counterparts in the class order
  `F W B A C N Y V Q X D G Z I O`. Index 2 is the `B` class for every ground row
  checked (for example `Ldrt` → `Bdsr`, `Lgrs` → `Bgrr`). Read the entry by class
  letter, not by position.
- The W3E corner nibble selects a map ground slot (`pcx-map` `slot_nibble`). The
  probe report maps Human01 slots to `Ldrt`, `Ldro`, `Ldrg`, `Lrok`, `Lgrs`, `Lgrd`.
  No `B`-class tile appears in those slots.
- `pcx-tera` reads only identity columns and documents `blightPri` as uninterpreted.
- No `SetBlight*` native is admitted. `IsPointBlighted` is not declared in
  `common.j`, so scripts cannot query blight.

Not established: whether native regeneration reads the ground class, a per-player
blight plane, or both; the player affinity of `SetBlight*`; and the native conversion
rule. Those need native evidence or an explicit reviewed source.

Remaining work before blight eligibility can be enabled:
1. A ground-class query at a unit point, from the selected map's W3E slot list and
   the `pcx-tera` slot-to-tile resolution. The map startup must pass it to `ObjectHost`.
2. `SetBlight`, `SetBlightRect`, `SetBlightPoint`, `SetBlightLoc` with per-player
   state, admitted only after the affinity rule is evidenced.
3. Eligibility along each movement span: solve tile-boundary crossings on the
   existing motion path, not sample at step boundaries. Motion and regeneration
   order must match the event delivery order.

Until then, a nonzero blight rate refuses. This refusal is interim and the task stays open.

## Controlled blight runtime probe (prepared, not launched, not evidence)

Question: does original runtime regeneration of a non-hero `regenType=blight` unit
depend on `SetBlight*` state, and for which owner? The probe does not depend on the
initial W3E encoding. It varies only the known `SetBlight*` calls.

Source values, read from the installed archives (`War3.mpq` and `War3x.mpq` hold
byte-identical `Units\UnitBalance.slk`, SHA-256
`93c4f25eb75c46818e11f2569ca11e5efd742e97e68dbce4f96094059fa9f9c2`):

| Unit | Role | `HP` (max) | `realHP` | `regenHP` | `regenType` |
|---|---|---|---|---|---|
| `ugho` | blight unit, non-hero | 340 | 340 | 2 | blight |
| `hfoo` | control, non-hero | 420 | 420 | 0.25 | always |

- Rawcodes are lowercase, so neither unit uses the hero rawcode convention.
  Uppercase rawcodes follow the repo's hero convention and are excluded. `Ucrl` is a hero (`HeroCryptLord`).
- Reset life 100 is valid for both: it is above zero and at most min(340, 420).
- Rate expectation is `regenHP × elapsed`, using the timer that the probe records.
  No gain threshold is used.

Build (`.scratch/blight-probe`, ignored): `src/unit_rows.awk` extracts the rows from
the installed SLK, `src/source_values.py` validates them and writes the receipt,
`src/fill_block.py` substitutes the validated values into `src/probe_block.j`, and
`src/blight_map.py` (adapted from the wave03 packer) patches the Human01 template.
`run_build.sh` runs the chain. `src/plan_launch.py` prints the reference argument
vectors and starts nothing. Receipts: `out/source-values.json`,
`out/PCXB-blight-probe.receipt.json`, `out/launch-plan.json`, `out/compile.txt`.

Probe phases, each 20 s of `TriggerSleepAction` after a life reset of both units to 100:

1. `off`: no blight. Blight unit expected Δ = 0 (`regenType blight`, no blight).
2. `SetBlightPoint(Player(0))` on, then off.
3. `SetBlightPoint(Player(1))` on, then off (affinity).
4. `SetBlightRect(Player(0))` on, then off.
5. `SetBlight(Player(0), radius 256)` on, then off.
6. Move (0,0) to (300,0) with `IssuePointOrder "move"` under `SetBlightRect` x 128..512 on,
   then the same walk with blight off. The probe logs whether the order was accepted.

Each `Preload` line records `t0`, `t1`, `dt`, life before and after for both units,
positions, the expected control delta (`CONTROL_RATE × dt`), and the blight source
rate. Life values come from `GetUnitState` and are printed with `R2S`. The header
also records `R2S` output for `1/3` and `12345.678901`, which measures display
precision. The output file is `PCXB-blight-probe.txt`, written by `PreloadGenEnd`.

Interpretation (no thresholds):

- Control validity: the `hfoo` delta must equal `0.25 × dt` within the `R2S` display
  precision. Any other control residual invalidates that phase.
- Blight: on a point or rect phase, the `ugho` delta is compared with `2 × dt` and
  with 0. A residual matching neither is recorded as unexplained, not as a blight result.
- Affinity: compare Player(0) and Player(1) point phases with their off controls.
- Crossing: the walk logs the first sample where x ≥ 128. The 20 s window is one
  sample, so no crossing time is resolved by this probe. Crossing timing needs the
  motion segments from motion09.
- Uncertainty sources, not yet measured: `R2S` precision (logged), timer read
  latency, and whether life is updated in discrete ticks within `dt`.

Scene and initialization (verified from the template `war3map.j`, the installed
`Blizzard.j`, and the audit in `out/reads-audit.json`):

- Derived `main` (`src/build_main.py`) keeps every template statement except
  `CreateAllUnits`, `InitCustomTriggers` and `RunInitializationTriggers`. It keeps
  `InitBlizzard` and `InitGlobals`, and calls the probe runner last. The derivation
  refuses if an omitted call is missing or a kept initialization call is missing.
- Emptied-scene distinction: the probe world has no authored placed units
  (`CreateAllUnits` skipped). Authored triggers are not initialized. Regions, cameras,
  destructables, sounds and tech setup are kept. Any comparison must record this.
- The probe reads only native functions, two `common.j` constants
  (`UNIT_STATE_LIFE`, `GAME_STATE_TIME_OF_DAY`), three integer camera-margin constants,
  its own functions and globals, and no `udg_` value. The audit classifies all 26
  natives, 6 constants, 15 functions and 3 globals, with no unknown name.
- The template `InitGlobals` writes no `common.j` constant and no probe state. The
  installed `InitBlizzard` writes none either. So neither is a prerequisite for the
  probe's reads. Those constants come from global initialization; this repo's VM runs
  `init_globals` at startup (inferred from its model, not native-verified).
- `InitBlizzard` is stock initialization. It creates stock triggers and timers, which
  are kept (not authored). They are listed in `out/final-receipt.json`: the queued-trigger
  timeout, the day/night sound triggers (time-of-day events), the neutral-passive
  sell-item trigger, the restock timer and the game-started timer. The day/night
  triggers can fire on a time-of-day change, so a `SetFloatGameState` to hour 12 may
  play a sound. They do not touch the probe units.

Compile check: `compile_check` resolves the derived patched script against
`Scripts\common.j` and `Scripts\Blizzard.j` from the installed archives (pass). The
probe's `B2S` was an undeclared name the resolver caught; it is replaced.

Receipts (`.scratch/blight-probe/out/`, ignored):

- `final-receipt.json`: executable SHA-256 `3f2ed0120d…` (resource version 1.29.2.9231,
  plan target 1.29b), `War3.mpq` and `War3x.mpq` SHA-256, `common.j`, `Blizzard.j` and
  `UnitBalance.slk` SHA-256, the Human01 template map and script hashes, the probe map
  hash, the source-value and read-audit hashes, and the scene and read-dependency
  records. `acceptance_evidence` and `launched` are false.
- `source-values.json`, `reads-audit.json`, `compile.txt`, `main_receipt.json`,
  `launch-plan.json`.

Launch plan (not run): `prepare` the run directory, stage the map under
`game/Maps/PCXB-Reference/`, then `launch` 1280×960 at 96 DPI with `--game-arg=-loadfile`
and the staged path. Launch waits for the root GUI queue after Sound03. The
`PreloadGenEnd` output location is unverified on the installed game.

## Motion segments requested from root09

Blight eligibility along a moving unit needs exact time-spans inside the active
motion path, not point samples. The minimal request for the motion owner:

- Per active unit: `unit`, `segment` (index), `from` (x, y), `to` (x, y), `start` and
  `end` in the timer clock used by `advance_unit_activity`, `speed` (units per second),
  and a `turn`/`hold` flag that marks non-moving spans.
- Segments are monotonic in time and cover `[projected_through, now]` exactly, with
  no gaps and no overlap.
- Work bound: one pass per advance, O(segments intersecting the span) per unit.
  Segment count per unit is bounded by its path length in points, and the eligibility
  integrator splits each segment only at blight region boundary crossings.

## Blight probe run outcome (2026-10-20, 1280×960, 96 DPI)

One original-runtime run, `run-20261020T162004Z`, container stopped by the harness.
Staged map hash matched the build receipt (`75a90577…`), and the staged `war3map.j`
member matched the patched script.

- Observed: the main-entry file `PCXB-main-entry-5bfbaf157b37.txt`, written by
  `PreloadGenEnd` into `Documents/Warcraft III/CustomMapData` in the Wine prefix. Its
  run ID and SLK hash prefix match the build.
- Not observed: the on-screen entry text, any post-initialization marker, every
  phase record, and the final `PCXB-blight-probe-5bfbaf157b37.txt`.
- The chapter card (Chapter One, "press any key") was up at launch. One harness Space
  press dismissed it. The HUD then appeared over a black world, and the frames at
  about 18:21 and 18:27 UTC were identical.
- No life delta, start time, unit identity or residual is interpreted. The probe did
  not record a phase, so the blight question is still open.

Next: the game clock appears frozen after dismissal. Diagnosis (for example a
modal, a runtime error, or the sleep not advancing game time) needs its own
bounded diagnostic before this probe is rerun.

## Blight probe: non-blocking redesign and startup diagnostic (2026-10-20)

The probe no longer waits in `main`. Its phases run in one self-referencing timer
callback (`PCXB_OnTick`), armed with `TimerStart`. `main` creates the clock and tick
timers, writes on-disk marks, runs the stock `InitBlizzard` and `InitGlobals` between
pre/post marks, creates the units, arms a 5 s startup timer, and returns.
Each mark is a separate `PreloadGenEnd` file named `PCXB-mark-<seq>-<tag>-<run>.txt`.
Phase records are written at each phase end.

Checks in `.scratch/blight-probe/src` (ignored; receipts in `out/`):

- `structure_check.py`: call graph from `main`, from both probe callbacks, and from the
  stock timer callbacks reached from `main`. Calls are edges; `function NAME` references
  are asynchronous and not edges. Fails if `TriggerSleepAction` is reachable. Synthetic
  positive and negative cases pass (`test_structure_check.py`).
- `forward_check.py`: fails if a probe function or `main` references a function defined
  later. Stock `Blizzard.j` defines each function before its first use, and the probe
  follows that rule.
- Both variants resolve against the selected `common.j` and `Blizzard.j`. The read audit
  has no unknown names.

Failed attempts, all preserved as receipts:

1. The first redesign's `main` never created `PCXB_Clock`, so the first mark read a
   null timer and the run stopped with no on-disk markers. Fixed in `build_main.py`.
2. The next build had a `@HEADER@` placeholder left in `main`, because the filler ran
   only on the probe functions. Fixed by filling the whole block.
3. The next build failed in-game with a JASS error dialog, which the captures show. The
   cause was a forward reference: `PCXB_NextPhase` referenced `PCXB_PhaseEnd` before its
   definition. Fixed by merging the two into `PCXB_OnTick`.

Startup-only diagnostic, variant `phases=0`, run `4fd93d0868c2`, one container, stopped
and cleaned up:

| marker (on disk) | game time (s) |
|---|---|
| main-entry | 0.000 |
| pre-InitBlizzard, post-InitBlizzard, pre-InitGlobals, post-InitGlobals | 0.000 |
| units-created | 0.000 |
| main-return-dispatch | 0.000 |
| startup-timer-fired | 5.000 |

`main` returned before the timer fired, and the game timer advanced 5 s after it
returned. The marker set and the copied files are in `out/phases-0/markers`, with the
receipt in `out/phases-0/startup-receipt.json`. One Space key was sent 86 s after
launch, while the timer marker had not appeared; the marker appeared during the
following poll. The key's effect is therefore unattributed. The final capture shows the
HUD over a black world, with no probe units and no chapter card. Visual scope is
separate from timing scope.

The full blight sequence (`phases=1`) has not run. It compiles and passes the structural
and forward checks, but it stays unlaunched until this prerequisite is accepted.

## Phase-enabled blight probe: one run, outcome (2026-10-20)

Run `85146733cc27`, map SHA-256 `feedea06…` (staged hash matched the build receipt; the
staged `war3map.j` member `282569c3…` matched the patched script). The container was
stopped by the harness and the copied game tree was removed; the records and receipts
are kept in `.scratch/blight-probe/out/phases-1/`.

Observed on disk: all startup marks, `units-created`, `main-return-dispatch` at 0.000 s,
`startup-timer-fired` at 5.000 s, 4 samples per phase, and 11 phase records.

Identity: the blight unit is type `ugho`, owner 0, alive. The control `hfoo` matches
type, owner, liveness and max (420). The blight unit's observed max is 330, not the
stock 340. The cause is not established: the template `war3map.j` `war3map.w3u` has no
`ugho` or `uhpm` record.

Controls: `hfoo` gained 4.999 to 5.000 per 20 s, matching 0.25/s within the printed
quantum (0.001, from the three-decimal output of every `R2S` value).

Defects that invalidate this run as an eligibility test:

1. Preload strings are cut at 259 characters. Every phase record lost its tail, so
   `blight_max`, `control_max` and `move_accepted` were not recorded.
2. The blight unit never occupied (0,0). Creation at (0,0) and `SetUnitPosition(0,0)`
   both left it at (-16, 304) in every phase, so the point, rect and radius placements
   did not cover it, and the walk did not start from the intended point.
3. Blight regeneration appears to lag `SetBlight*` by about 1 s in both directions. The
   on-phase's first 5 s gained 8.003, not 10, and the off phase after the radius phase
   gained a residual of +2.006.
4. The radius phase gained 2 HP/s although the unit was outside the nominal 256 radius
   about (0,0), at a distance of about 304. The region rule is unexplained at the
   boundary, so this is recorded, not interpreted.

Phase outcome: 4 of 11 phases were invalid for placement (`on-own-point`,
`on-other-point`, `on-own-rect`, `on-own-radius`), and the two walk phases were invalid
for an unrecorded move flag and a unit that never moved. The off phases showed no
blight gain, except the off phase after the radius phase (residual +2.006, as above).

A corrected run (records split below 259 characters, blight placed at the unit's
position after creation, and a pathable start) needs a new reservation. No run has been
started for it.

## Hero base mana regen arming (`Huth` 1.650/s vs 1.660/s)

Static native-code inspection of `Warcraft III.exe` 1.29.2.9231 (SHA-256
`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`) confirms:

- `CUnit::Init` (`0x66f422..0x66f454`) initializes pool `unit+0x1c0` upper clamp
  (`max_mana`) from `UnitBalance.manaN` (`[type+0x290]`), copies `regenMana`
  (`[type+0x2a8]`) into `unit+0x1dc`, and calls `0x6a1070` at `0x66f65f`.
- `0x6a1070` skips arming `unit+0x1e0` whenever `max_mana <= 0.0`
  (`0x6a10bd..0x6a10c4`). Heroes whose base `manaN` is `0` therefore do not arm
  `unit+0x1e0` at spawn; later INT-derived max-mana growth (`0x680350`) does not
  call `0x6a1070`.
- Hero INT mana regen (`0xb3e9c0`) installs a separate rate op via `0xb3ff40`,
  yielding `INT * IntRegenBonus` (`33 * 0.05 = 1.650/s` for `Huth`, matching
  `+0.4125/0.25s`).
- `AIrm` (`0xbc9b80`) separately reads `0xb3e9c0()` plus `UnitBalance.regenMana`
  via `0x697330` and scales their sum by the held fraction (`(1.65 + 0.01) * 0.50
  = 0.830/s`, matching [passive-intelligence.md](passive-intelligence.md)).
- Upgrade `rmnr` (`0x680310`) calls `0x6a1070` at `0x680341`, re-arming
  `unit+0x1e0` when `max_mana > 0.0`.

Implementation: `Regen::base_mana_armed` in `unit_vitals_host.rs` is initialized
from `manaN > 0.0` before hero INT max-mana growth, updated by `Effect::ManaRegen`
in `unit_upgrade_effects_host.rs`, excluded from direct mana regeneration when
`false`, and retained in `fraction_base` for held mana-regeneration fractions.
