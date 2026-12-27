# Script RNG host: seed gate and call-site order

## Engine seed provenance, startup consumers, and secondary channels (2026-12-27)

Bounded native-code analysis of `Warcraft III.exe` `1.29.2.9231` (SHA-256
`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`) resolves the
engine seed accumulator, Fixed Random Seed branch, 24-row race-resolution draw,
`CAbilityWander` duration draw, and the active secondary-stream channel map
(see [original-rng-control.md](original-rng-control.md#engine-seed-provenance-and-startup-consumers-2026-12-27)).

`crates/pcx-play/src/script_random/engine_seed.rs` derives every mask, rotation
count, fixed-seed immediate, fixed-race table entry, and wander delay bound from
reviewed executable windows (`EngineSeedPolicy`, `RaceResolutionPolicy`,
`WanderDelayPolicy`) without hard-coded constants. `ObjectHost` exposes
`initialize_game_random_from_slots`, `draw_random_race_resolution`,
`resolve_player_slot_race`, `draw_random_wander`, and public
`draw_random_secondary_real`, recording `CallSite::RaceResolution` and
`CallSite::Wander` in `DrawLog` alongside full checkpoint persistence.
`crates/pcx-play/src/script_random/real.rs` also refuses exponent wrap on
addition underflow and refuses zero in `reciprocal`, while preserving native
`0x99ffe0` multiplication flush-to-zero (required for huge-angle trig inputs).

## Unmodified Human01 startup RNG & CinematicModeExBJ verification (2026-12-27)

Running unmodified `Maps\Campaign\Human01.w3m` through `playrun-script trace-map`
(`70d5f554`, `--step-mode counter`, includes `c8d42ae0`) reproduces the exact
startup primary-stream draw count and `CinematicModeExBJ` save/restore sequence
(evidence labels: `shipped-byte` for `Scripts\Blizzard.j` and `war3map.j`,
`native-code` for `0x9892a0`/`0x480dd0`/`0x4a99a0`, `runtime observation` for
the `playrun-script` trace):

- During `main()`, `InitCustomTriggers()` executes 5 unconditional
  `GetRandomReal` calls (`InitTrig_FarmerJerrett` L3531, `InitTrig_FarmerTed`
  L3576, `InitTrig_Maria` L3621, `InitTrig_Stephanie` L3666,
  `InitTrig_Amy_Diane` L3711) before `RunInitializationTriggers()` invokes
  `CinematicModeBJ(true, ...)` (L1679). The earlier `original-rng-control.md`
  checkpoint table captured through draw #4 (`InitTrig_Stephanie`).
- `CinematicModeExBJ(true)` (`Scripts\Blizzard.j` L6537/L6559) saves
  `bj_cineModeSavedSeed = GetRandomInt(0, 1000000)` and calls `SetRandomSeed(0)`
  (`0x16be8aa9` after the setter's discard draw, clearing `DrawLog`). That is
  why `Human01`, `Human02`, `Human03`, and `Undead02` all report
  `primary_word = 0x16be8aa9` at `t=0`, and why `Human04`'s first four `t=0`
  `script_real` draws (`0xba39c860`, `0xb1dfd560`, `0x6bbd62df`, `0x900f3784`)
  immediately follow `0x16be8aa9`.
- Skipping the `Human01` opening cinematic (`--escape-at 1`) triggers
  `CinematicModeExBJ(false)` (`SetRandomSeed(bj_cineModeSavedSeed)`):
  - `--seed 17` restores `0x2ce5aefa` = `SetRandomSeed(626654)`, matching the
    exact 1-based draw **#43** (`19` race + `18` `Awan` + `5` `InitTrig_*` + `1`
    `bj_cineModeSavedSeed`).
  - `--seed 18` restores `0xa8f624fa` = `SetRandomSeed(624910)`, also matching
    exact 1-based draw **#43**.

With `f3d3a8a3` (Slice 5), `campaign_inputs` / `map_startup_host` also admit
`attack_timing::Rules::read_image` into campaign startup, and
`on_unit_created_startup_random` returns the soft-float `0xb1928e` initial scan
delay (`AttackInitScanPolicy::initial_scan_delay`) ready to seed
`combat.next_acquire_scan_at` via `seed_initial_acquire_scan` once that helper
lands (eliminating the lazy duplicate `SecondaryReal(ch=2)` draw in
`advance_combat`). That hook landed at `ec1b0a46`, and `0c65ef30` switched
`attack_timing::Rules::read_image` to `&day_profiles` (`Units\MiscData.txt`).

## Secondary-channel, `MiscData`/`MiscGame`, and `0xa56bf0` audit (2026-12-27)

Bounded audit of Legacy `Warcraft III.exe` `1.29.2.9231` (`native-code`) and
`crates/pcx-play/src/`:

- **`ChooseRandomItem` / `ChooseRandomItemEx` (`0x48a7a0` / `0x48a7c0` → `0x6c4940` → `0x6c4b5d`):**
  Both wrappers call `0x6c4940`, which draws from secondary stream **`ch=35`
  (`0x23`)** via `0x699fd0(35, count)` (`52 6a 23 e8 6b54fdff`).
  `ChooseRandomItemPolicy` in `script_random/engine_seed.rs` (bound in
  `campaign_client::choose_random_item`) derives channel `35` directly from the
  executable windows. **Open follow-up:** `crates/pcx-play/src/item_sale_host.rs`
  currently draws `ChooseRandomItemEx` from the primary script stream
  (`draw_random_integer(0, last, CHOOSE)`), which should switch to
  `draw_random_secondary_die(channel, candidates.len(), CHOOSE)`.
- **Additional un-wired secondary-real callers confirmed (`0x69a030`):**
  `ch=8` (`CAbilityWander` target offset: `0xbe708a`, `0xbe70cc`, `0xbe70e4`,
  `0xbe7126`), `ch=21` (Alarm: `0xb16151`), and `ch=37` (Creep Sleep:
  `0xb3c0a0`).
- **`campaign_inputs.rs` `MiscData` vs `MiscGame` audit:**
  Every remaining `game_profiles` consumer (`FrostMoveSpeedDecrease`,
  `FrostAttackSpeedDecrease`, `MoveSpeedBonusesStack`, `AgiMoveBonus`,
  `PickupItemRange`, `DropItemRange`, `GiveItemRange`, aura `Illusions*` flags,
  `HeroVitals`, `CombatRules`, training/construction rules) reads keys authored
  in `Units\MiscGame.txt`; `0c65ef30` (`AttackHalfAngle`/`ReactionDelay`) was the
  only `MiscData`/`MiscGame` mismatch.
- **`0xa56bf0` rounding helper:** Disassembly of `0xa56bf0..0xa56c60` confirms
  it is the CRT `cvtps2pd`-based float-to-integer conversion checking
  `0xefdb38 = 9.223372036854776e+18` (`2^63`) and
  `0xefdb40 = 1.8446744073709552e+19` (`2^64`).
- **Exhaustive secondary-stream vs primary-stream audit (`7 + 68 = 75` calls, `0` data refs):**
  - `0x699fd0` (`secondary_die`, `ch < 0x2d`) has exactly **7** direct callers:
    `ch=35` (`0x6c4b60`, `ChooseRandomItem`/`ChooseRandomItemEx` — fixed in `ed95d03c`),
    `ch=38` (`0xc0ed9d`, Phoenix Fire), `ch=39` (`0xc7c6b3`/`0xc7c6c9`, Stampede),
    and `ch=42` (`0xc930db`/`0xc931e7`/`0xc936fb`, Volcano).
  - `0x69a030` (`secondary_real`, `ch < 0x2d`) has exactly **68** direct callers
    spanning channels `2` (6), `3` (1), `4` (5), `8` (4), `9` (1), `11` (8),
    `14` (2), `16` (1), `18` (2), `20` (3), `21` (1), `22` (1), `23` (12),
    `27` (2, incl. `0xc6bfc6` with `push 0x1b` at `0xc6bfaf`), `28` (1),
    `29` (1), `30` (2), `36` (1), `37` (1), `39` (1), `40` (1), `41` (5),
    `42` (4), and `43` (2).
  - Outside tests, `pcx-play` calls the primary stream only at
    `RaceResolution` (`0x47ea50`), `CAbilityWander` duration (`0xbe6fb0`),
    JASS `GetRandomInt`/`GetRandomReal`, and combat damage rolls;
    `Mirror Image` reads its secondary channel dynamically via
    `mirror_image_rules.rs`. **Zero** remaining `pcx-play` sites erroneously
    draw from the primary stream instead of a secondary channel.

## Explicit new-game input (2026-12-16)

The campaign host now passes the caller's new-game word to
`initialize_game_random` once, before any draws. The primary keeps that word
and a separate local stream starts from the same word to fill secondary state.
A later script `SetRandomSeed` still consumes one primary draw and initializes
the local stream from its result. A host with neither input remains unseeded.

The [reviewed prefixes](original-rng-control.md#enginescript-initializer-distinction-rechecked-2026-11-13)
provide native-code evidence for this distinction. The original session's
seed selection and complete consumer sequence remain unknown. The selected
image test in `tests/rng_fixture.rs` checks both paths with controlled inputs
against successive primary draws. Native and WASI agreement tests the two
builds of the same implementation. It cannot establish original-client parity.

## Caller log correction (2026-11-13)

The historical inventory below predates the current caller log. `DrawLog` now
records admitted calls, and the host already connects the held spell-orb consumer
through `orb_swing_start`. Secondary real calls were incorrectly named
`SecondaryDie` in that log. They now use `SecondaryReal`; both secondary call
kinds record their selected channel's post-draw word as well as the primary word.
Primary calls carry no secondary word. This changes trace identity and inspection,
not generator arithmetic, seeds, or draw order. Secondary records identify the
call kind and channel, not the runtime unit/ability owner.

Fresh bounded GNU objdump inspection of the selected image confirms the
`0xc9f35d` call to `0x69a030`. The helper's valid-owner/channel path selects
`base + 4 + channel * 8` before invoking the arithmetic draw. The stream operand
continues to come from the admitted orb policy; no observed operand is copied
into production. This is native-code evidence, not runtime parity. Source identity
is the `1.29.2.9231` image SHA-256
`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`.
The existing detailed binding is in [passive-held-items.md](passive-held-items.md#the-proc-roll-observed).

`interleaved_secondary_real_and_die_retain_distinct_exact_state_records` checks
mixed script integer/real and secondary real/die calls, including two channels,
a one-sided die, failed channel/sides calls, unseeded refusal, and reseeding.
Each checkpoint compares the complete retained State (including lanes) with
explicit low-level draws and checks the exact caller/word log. The existing
`an_orb_without_chance_never_marks_and_rolls_once_per_swing_on_its_own_stream`
now replays the actual combat/orb trace and checks complete final state. These
are synthetic host-routing/lifecycle regressions, not independent evidence for
the low-level arithmetic or native tick parity.

Engine initialization remains blocked on the semantic origin of the per-slot
seed inputs and the complete owner/consumer lifecycle. The fresh
[initializer review](original-rng-control.md#enginescript-initializer-distinction-rechecked-2026-11-13)
confirms that the reviewed engine path seeds secondary state from the raw seed,
whereas the script setter uses its discarded primary result. No captured seed or
universal warmup is admitted. The preexisting selected-code and Wine evidence
below remains scoped to its recorded inputs and selected paths.

Independent native validation uses `/tmp/pc3-fidelity-sol61-03-target`, with
source compilation from this worktree and explicit execution of both named
regressions above: six host tests, eighteen numeric/profile tests and 113 orb
cases pass. One separate venom selected-install gate remains explicitly ignored
because it requires `PEACECRAFT3_INSTALL`. All runs verify private Xvfb and null
audio before launch; workspace compiler warnings are errors. Shared-target logs
are superseded because parallel worktrees can reuse stale workspace artifacts.
The durable local receipt is `/tmp/pc3-sol61-03-validation.json`, with the exact
commands and per-stage logs. The independent native library build, browser WASM
compile check and browser WASM library build also pass with warnings denied.
WASM runtime execution and a new original-client comparison were not run.

## Historical inventory (superseded where noted above)

`ObjectHost` script RNG in `crates/pcx-play/src/script_random_host.rs` does not draw before an executed `SetRandomSeed`. It also does not record the Human01 startup callers in `docs/re-notes/original-rng-control.md`. No seed, warmup count, or generator constant is added. Generator identity stays open. A matching Wine probe is not recreation parity.

## No draw before SetRandomSeed

`with_script_random` stores `state: None` (`script_random_host.rs` lines 51-55). State is created only by the `SetRandomSeed` arm, which calls `state::seeded` (lines 124-128). `GetRandomInt`, `GetRandomReal`, `draw_random_integer`, and `draw_random_secondary_die` do not call `seeded`.

`state::integer` returns `low` when `low == high` and does not read `state` (`crates/pcx-play/src/script_random/state.rs` lines 141-143). Any other pair returns `StateError::Uninitialized` while `state` is `None` (line 144), before `preview`. `state::real` returns `low` when the absolute difference is below `policy.real_tolerance`, without reading `state` (lines 187-189). A wider pair returns `Uninitialized` while `state` is `None` (line 190), before `preview`. `state::secondary_die` returns `Uninitialized` in that case (line 166). Those early returns do not create a generator.

`state::seeded` does call `Primary::preview` once (lines 122-123). That runs only after `SetRandomSeed`. The explicit-seeded-host section of `original-rng-control.md` names that single discarded draw as the script setter's warmup, not an engine initial seed. The Human01 startup section says the 37 primary writes before the first recorded real entry are one run's history, not a production initialization rule. This host does not install 37.

`failed_calls_do_not_consume_existing_seed_and_new_host_has_no_seed` in `script_random_host_tests.rs` checks `GetRandomInt(8, 8)` before a seed and `GetRandomInt(0, 1)` refusing with `explicit seed`. A fresh host has `script_random_state() == None`. The test does not call `GetRandomReal` before `SetRandomSeed`. A non-degenerate real uses the same `Uninitialized` path. Human01 has no JASS `SetRandomSeed` before its first `GetRandomReal` (map span `186558..186584`), so that call stays refused here.

## Call-site order is not in this file

`original-rng-control.md` ("Startup consumer identities") records one unchanged Human01 Wine run. The 37 draws before the first recorded real entry are 19 player-slot race-resolution draws and 18 `CAbilityWander` draws reached through `CreateUnit`. No JASS `SetRandomSeed` and no integer wrapper are recorded before those four real calls ("Unmodified Human01 startup checkpoints").

`script_random_host.rs` names `GetRandomInt`, `GetRandomReal`, `SetRandomSeed`, `draw_random_integer` (one draw as `GetRandomInt` makes), and `draw_random_secondary_die` (caller channel and sides, not the primary stream). It does not name the race resolver or `CAbilityWander`, and it stores no caller sequence.

The same note forbids installing that prefix: 37 is not a universal warmup, a generic startup skip or an unconditional `CreateUnit` draw would drop the race-preference and fresh-unit conditions, and the private adapter that reuses the script setter's first draw is not a production engine initializer ("Startup inputs and owned-factory boundary"). No order is both specified by that note and already present in this file, so none is recorded.

## Generator identity still missing

Not identified. Not selected here.

For one local `Warcraft III.exe` `1.29.2.9231`, SHA-256 `3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`, the note binds candidate handlers `GetRandomInt` at `0x494e40`, `GetRandomReal` at `0x494e80`, and `SetRandomSeed` at `0x4a99a0`, with primary draw helper `0x480dd0` and seed helper `0x9892a0` then `0x69a0d0`. Those addresses belong to that image. Offline checks matched 80 integer observations and 16 formatted real strings from two authored Wine runs, then raw real bits for four checkpoints on each of three fresh Human01 runs (12 checkpoints). The owned factory matches one of four required Human01 real results and stops at `TriggerRegisterUnitInRange` (Blizzard span `82885..82941`). Wine with software Mesa is not native Windows ground truth. `TRACKER.md` leaves RE-Q6 open.

Still missing:

- The semantic origin of the per-slot values mixed into the engine seed accumulator. The note leaves that origin unresolved. Neither a captured seed nor the 37-draw total is a production default. Human01 JASS does not supply `SetRandomSeed` before the first `GetRandomReal`.
- Whether every map takes the loaded-seed path seen on the retained Human01 runs. The static caller branches between a loaded seed and an instruction immediate. Only the loaded-seed path was observed.
- Consumers besides the 19 race rows and 18 wander entries in that startup prefix, including draws before globals, `config`, or `main`, and secondary-stream owners. `0x69a0d0` is not a reconstructed consumer set. The retained secondary block is recreation-owned. The offline comparison used a synthetic owner pointer.
- A captured mapping from each wander draw to a runtime handle. The `Awan` join finds 18 `CreateNeutralPassive` lists, a static count agreement, not that mapping. Fresh-unit flag and component conditions are not a rule in this host.
- Native Windows runs, unmodified runs beyond the three Wine captures, bit-exact reals outside those checkpoints (`R2S` text is not bits), and NaN, infinity, and denormal behavior. The 100-consecutive unchanged-map baseline is open.
- The four-result factory gate. One matching real is not call-site parity.

`pcx_sim::Rng` is a separate generator and is not used by this host.
