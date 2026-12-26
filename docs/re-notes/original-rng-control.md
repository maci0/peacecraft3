# Original seeded RNG probe

## Deterministic simulation testing boundary (2026-10-18)

The explicit local `selected_rng_timer` gate couples the selected original RNG
and numeric policies to the actual VM and `ObjectHost` timer queue. Synthetic
periodic callbacks draw integers/reals on caller-supplied logical time. Three
polling schedules exercise fine stepping, stalled catch-up and one large catch-up;
delivery quanta and bounded CPU work differ. All 20 callback checkpoints must
retain exact logical timestamps, callback order, script counters, integer/real
bits and the complete RNG state, including its secondary lanes. Exhausted work
budgets preserve the next callback and RNG state; resuming delivers it once.
A changed seed must change the trace. Success uses deterministic work counts and
exact state, with no elapsed-time or FPS threshold.

Native and actual WASI runs emit the same exact trace digest. Each records
18 budget boundaries and 1,376,256 injected work iterations without changing
its 20 checkpoints. Strict native/browser Clippy and formatting pass.

This is a recreation scheduling invariance test with explicit inputs. Synthetic
durations and work counts are test conditions. It does not establish the native
timer tie policy, an application fixed-step clock, placement authority, all
engine RNG consumers or rendered lockstep. The original-game serial fixture
below remains a separate native RNG comparison. Broad deterministic gameplay and
100-consecutive unchanged-map gates remain open.

## Repeatable exact-bit harness (2026-10-18)

The local reference tool now generates an explicit serial JASS RNG fixture and
compares repeated original/recreation executions. One frozen scenario drives the
same generated script on both sides: explicit signed seed calls, ordered integer
and real calls, and stored results exported only after all draws finish. Real
results are normalized into binary32 bits; formatted decimal equality is no
longer the comparison criterion for this experiment. The extractor uses binary32
format invariants, with a bounded loop and refusal of unsupported classes.

Two fresh private original-game runs each complete 60 records: six seed
acknowledgments, 43 integer results and 11 exact real-bit results. Two fresh native
owned VMs and two fresh VMs under actual WASI produce the same records, with no
divergence. The fixture includes repeated reseeds, an alternate seed, negative
seeds, equal bounds, reversed integer bounds and a full signed integer span.
These are caller-selected synthetic controls, not original defaults or an engine
startup recipe. The supplied common declarations qualify the experiment; their
archive provenance remains independent of the executable identity.

The recreation executes the generated code in the actual VM and selected-policy
`ObjectHost`, including the numeric policy. Only fixture export and integer-to-
decimal reporting are adapted. The VM now runs `I2S` itself
([chapter-startup-refusals.md](chapter-startup-refusals.md), route section).
The extractor additionally checks signed zero and the smallest normal value in
the recreation. The original experiment changes only `war3map.j`, with reversible
insertion after `InitBlizzard`; all 17 retained members are independently checked.
Original main/config remain present. Both isolated containers are stopped and
preserved. Wine/software rendering is not native Windows ground truth.

`rng-plan` emits a bounded self-authored fixture, and `rng-compare` requires
2..8 independent receipts per target. It verifies source/probe fingerprints,
seed acknowledgments, every operation and argument, complete observations and
successful collection/execution. A local HTML table shows exact real bits and
the earliest differing operation. CLI tests exercise matching and differing
outcomes, JSON/stdout/stderr separation, invalid fingerprints, failed execution,
reused observations, malformed/over-budget inputs and refusal to overwrite prior
outputs. The schema is checked against the pinned published v0.3 candidate;
full CLI conformance is not claimed. Strict native/browser checks and the four
existing selected-code/original RNG gates pass on native and actual WASI.

This controls one serial callback, without world tick advancement. It does not
control all engine seed inputs, secondary consumers, world state, animation or
rendering. Visual replay still refuses a non-null seed, and its complete parity
flag stays false. The unchanged Human01 factory remains failed at one of four
required RNG results. The 100-consecutive baseline and paired gameplay gates
remain open. Receipts, original exports and the side-by-side report stay local in
`.scratch/deterministic-rng-harness-root-20261018/`; no original values or assets
are published. Usage is in the reference tool's README.

Current implementation: [explicit seeded host and factory](#explicit-seeded-production-host-2026-10-18). [Startup input observations and the owned-factory experiment](#startup-inputs-and-owned-factory-boundary-2026-10-18) qualify one primary-stream prefix. The [timed-trigger consumer](legacy-timer-start.md#owned-timed-trigger-consumer-2026-10-18) removes the registration boundary; the required four-checkpoint factory gate still fails after one match at unsupported `TriggerRegisterUnitInRange`. Production engine initialization and full consumer parity remain open. Earlier sections retain their historical scope.

Two fresh isolated Wine runs loaded the same private, intentionally modified
map and emitted identical measured results. This establishes a working seed
experiment and output channel; it does not establish recreation RNG parity.

The selected executable is `Warcraft III.exe`, VERSIONINFO `1.29.2.9231`,
SHA-256 `3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`.
Each run uses its own copied installation, Wine prefix, profile and framebuffer
at 1280×960 and 96 DPI. Wine/software Mesa is not native Windows ground truth.
The selected source map's release is not inferred from the adjacent executable.

## Experiment and observations

The local map preparation preserves every retained original member except its
script. Four reversible script edits add self-authored probe functions and call
them before the original `main` setup. The fresh unsigned archive omits optional
attributes/signature metadata rather than presenting stale checksums as valid.
All 15 retained members were independently re-extracted; the original map and
installation remain unchanged. Script resolution and five synthetic preparation
tests pass. This modified experiment is not unmodified-map acceptance.

Each measured block calls the declared `SetRandomSeed`, captures eight ordered
`GetRandomInt` results, two `GetRandomReal` results, then two more integers.
Caller-selected seeds and bounds are synthetic experiment inputs, not defaults.
Four blocks use seed A, A, B, A. Results are stored before formatting/export.

Both actual runs show:

- All ten integer results match across the three A blocks.
- The B block differs from A; returning to A restores its measured sequence.
- The four records match across both fresh runs, including formatted real text.
- The generated output file is byte-identical: 759 bytes, SHA-256
  `633a85c6c282e14f99ae29f163e893fd52fd9cbd3c6ede67f5f775ebe7eba17e`.
- The records also appear visibly in the running original game. Captures were
  inspected; no generated preload script was executed to read the results.

The output was absent before each launch. Each run produced exactly one matching
file under its private Documents/Warcraft III/CustomMapData directory. Original
UI navigation, launch/source/map digests, generated records and captures remain
local under `.scratch/original-game-vm/rng-probe-{1,2}/`. The preparation and
cross-run receipts are in `.scratch/original-rng-map-probe-20261016/`.
No original map, script, generated value sequence or capture is distributed.

## What remains open

`R2S` provides formatted real observations, not bit-exact floating-point results.
This experiment neither identifies the generator nor observes all consuming
subsystems. It controls one serial block after entering `main`, not every random
choice made during configuration or loading. Equal probe output does not prove
equal world state, draw order, simulation clocks or animation phase.

The recreation's JASS gameplay Host still lacks these random natives. Its
synthetic simulation and menu-particle RNGs are separate implementation choices.
The paired UI replay therefore continues to reject a non-null seed instead of
claiming a launcher flag or a shared applied seed. The next step is an evidenced
recreation RNG contract and an actual paired map execution checkpoint. RE-Q6 and
RE-Q11 remain open; two fresh runs do not meet the 100-run baseline gate.

## Selected primary generator: static and retained-output checks

A later root review binds the three JASS random names to their registration
sites in the same SHA-256-qualified executable above. The candidate handlers
are `GetRandomInt` at VA `0x494e40`, `GetRandomReal` at `0x494e80` and
`SetRandomSeed` at `0x4a99a0`. These addresses describe this input image only;
they are not production lookup constants or runtime observations. The second
registration family points all three names at one common stub and is not used
as evidence of their gameplay implementation.

The integer and real wrappers both call the primary draw helper at `0x480dd0`.
The seed wrapper calls `0x9892a0`, takes one primary draw, then transfers to a
separate routine at `0x69a0d0`. That last routine initializes additional state;
it has not been reconstructed as a complete set of consumers. The integer
wrapper has an equal-bound return before the draw. The real wrapper also has a
pre-draw near-equal branch and calls custom integer-based arithmetic helpers.
Ordinary host floating-point interpolation is therefore not established as a
bit-exact substitute.

A bounded offline interpreter executes the selected seed and primary-helper
instructions directly against the selected image's table bytes. It does not
copy the table or seed-mixing values into a production implementation. Three
self-authored checks cover multiplication/high-word handling, rotation and the
stack/return contract. The serial probe inputs come from the retained private
experiment configuration. All **80 integer observations in eight blocks across
the two original runs match**, including the two integers after the real calls.
Only the two caller-selected seeds are covered.
Those post-real checks support the inferred shared primary-stream consumption
for these nondegenerate bounds. They do not compare the numerical real outputs.
The interpreter refuses unknown instructions and bounds execution work. This is
offline selected-code emulation against earlier original output, not a new
original-client run or validation across all seeds and argument shapes.

The retained unchanged Human01 execution at `c2bf777` reaches one attempted
`GetRandomReal`, map span `186558..186584`. Its recorded JASS prefix has no
successful random native and no `SetRandomSeed` call before that frontier. This
is script-level ordering only; it does not expose engine-internal random users
before globals, `config` or `main`. The original initial generator state remains
unknown. Reusing the separate synthetic `pcx_sim::Rng` would not answer that gap.

The complete local records, selected-input fingerprints, decoder windows,
interpreter checks and startup-prefix receipt are in
`.scratch/script-rng-root-20261017/`. Generic literal-reference searches hit their
explicit caps; no complete alias/caller graph is claimed. No original payload,
value sequence or extracted table is distributed.

The next production acceptance needs a caller-qualified initial state, the real
arithmetic and degeneracy rules, secondary-state effects and a checked ordered
consumer. Native all-consumer behavior, paired recreation execution, the
100-consecutive baseline and crossplay parity remain open. `GetRandomReal` stays
unsupported on the production Host; no guessed seed or algorithm was installed.

## Selected real-wrapper arithmetic follow-up

The same fingerprinted image's real wrapper has now been followed through its
constant initializer, integer arithmetic helpers and primary draw. A bounded
offline interpreter executes those selected instructions rather than replacing
them with an assumed float formula. The initializer is read from the image;
its runtime constant is not taken from an uninitialized file-backed location.
The interpreter accepts only its implemented instruction subset, bounds work
and call depth, restricts memory writes and refuses unknown instructions or
unmapped reads. Six self-authored checks cover arithmetic, stack/return,
rotation, signed comparison and zero-input bit scanning.

The complete serial wrapper check preserves all 80 integer checkpoints and
matches all **16 formatted real observations** across the retained two runs and
eight seed blocks. Original real output is still only `R2S` text. Locally derived
result bits are emulation results, not newly captured original float bits.
Only the two original caller-selected seeds and their probe bounds are covered
by this runtime-observation comparison.

A separate check derives its bounds from the qualified Human01 frontier receipt
and uses 64 synthetic seeds. Ordinary round-to-nearest `f32` multiplication
followed by addition differs from the selected wrapper in **32 cases**. The
reference uses the same source-derived random fraction. This is a selected-code
counterexample to substituting ordinary float interpolation; it is not a new
original-client observation or proof for every bound/seed shape.

Eleven additional synthetic checks exercise equal integer/real bounds,
adjacent real bounds, the loaded tolerance boundary, and interpreter refusal
for unknown instructions, unbounded loops and unmapped reads. On these selected
paths equal/near-equal bounds preserve the primary state, while the tolerance
boundary consumes a draw. NaNs, infinities, denormals, all signed-zero cases and
native exceptional-input behavior remain outside this evidence.

The selected primary-owner constructor prefix forwards a caller argument to
the seed helper. That static path supplies no justified constant for Human01's
initial state. Its later engine consumption and secondary streams still need
an explicit caller-qualified checkpoint. The production Host therefore still
refuses `GetRandomReal`; neither a guessed seed nor the synthetic simulation RNG
has been substituted.

Private source/input fingerprints, complete decoder windows, preserved checks
and their actual exit receipts are in
`.scratch/script-rng-real-root-20261017/`. These results extend the selected-code
model. They do not close bit-exact original real outputs, paired recreation
execution, full campaign behavior or the 100-consecutive original baseline.
No new original-client, rendered gameplay, public-site or production build was
run for this documentation-only update.

## Explicit seeded production host (2026-10-18)

`ObjectHost::with_script_random` now admits the three exact, non-constant
`common.j` declarations together. The startup factory accepts an optional
`RandomInput` containing a shared source policy and an explicit secondary-state
allocation ceiling. Omission keeps those natives unsupported. Admission supplies
no initial seed: an executed `SetRandomSeed` creates the primary state, discards
the source-prescribed warmup draw, and initializes a retained secondary block.
An ordinary draw before that call refuses. Equal integer bounds and real bounds
strictly inside the loaded tolerance preserve the source's early return.

The policy reader uses twelve caller-reviewed code windows in one complete,
fingerprinted local PE. It derives the packing relations, lane periods, index
adjustments, rotations, indexed table span, real mask/base, initializer operand,
loaded tolerance and secondary count. It checks initialized readable/executable
ranges, selection budgets, window identity and overlap, shared primary-pointer
references, direct-call targets, and agreement between the standalone and
inlined secondary draw. Arithmetic-window checks recognize critical shapes;
the caller must still establish their reviewed roles. A digest establishes byte
identity, not semantic proof or automatic discovery of another executable.
No original address, table or output sequence is a production lookup constant.

The portable real helper preserves the selected integer arithmetic rather than
host round-to-nearest interpolation. Its admitted domain is finite normal
operands and signed zero, with unsupported intermediate/result classes refusing.
NaNs, infinities and denormals have no invented fallback. Refused calls leave the
retained state unchanged. Reversed integer bounds keep the original lower
argument as the anchor, and full signed-span reduction retains the selected
wrapping behavior and draw consumption. These are compatibility behaviors,
not a newly specified general-purpose random API.

The retained secondary block is a recreation-owned representation. Offline
comparison executes the selected loop with a synthetic non-null owner pointer;
it does not establish original owner availability or connect secondary streams
to game consumers. State belongs to the actual object host, survives `config`
into `main`, and is isolated from replacement candidates. A failed replacement
preserves the published VM/state and its witness; a successful replacement
retires it and starts without an inherited seed. No handle arena is added.

Validation runs 443 unit cases on native and actual WASI, with six unrelated
explicit local-asset gates ignored. Four explicit local RNG gates run on both:
1,815 selected-code arithmetic cases; a twelve-role profile with refusal
mutants; 2,842 host state/result checkpoints across seven synthetic seeds; and
all 80 integer plus 16 formatted real observations from the retained two
original runs. The local checkpoint inputs, including the synthetic secondary
owner setup, remain private. Formatted observations do not establish original
real bits. Native map loading passes 103 cases, and the explicit factory gate
passes separately. Strict native/browser all-target Clippy and formatting pass.

Actual Chromium also executes four publication/replacement cases from the Cargo
WebAssembly factory artifact with the local selected image. This is execution of
the production factory, not a rendered-game or public-site package comparison.
Private commands, exit receipts, source hashes and reference provenance are in
`.scratch/script-rng-implementation-root-20261018/`.

Human01's first random call still has no qualified initial engine state or
preceding engine-consumer history. This change therefore does not silently seed
that unchanged map. Automatic source-profile selection, secondary game users,
exceptional native real behavior, original bit-exact real observations, ordered
all-consumer playback, paired gameplay and the 100-consecutive original baseline
remain open. No new original runtime run was needed for this implementation.

## Unmodified Human01 startup checkpoints (2026-10-18)

A bounded debugger observation of the selected 1.29b executable now captures
four real-return bit patterns and their primary pre/post states while the
unchanged Human01 map loads. The first three calls have the argument pair from
the retained recreation frontier. Their bridge backtraces are retained, but an
argument match alone does not identify an exact runtime JASS source span. The
checkpoint image still shows the chapter loading screen; this is not a rendered
gameplay or chapter-completion result.

The frontend primary state matches the constructor's source-derived seed
packing, without the script seed setter's warmup. Starting the selected map
replaces the owner twice, then an engine caller invokes the primary seed helper.
Static decoding of that observed caller shows a branch between a loaded seed
and an instruction immediate, followed by secondary initialization. The observed
run takes the loaded-seed path. No JASS seed setter or integer wrapper is recorded
before these four real calls. That does not mean the engine has made no draws.

After the reseed, 37 primary draw writes precede the first recorded real entry.
Executing the selected seed/draw instructions reproduces those primary states,
then each captured real result and post-state exactly. The writer stops occur
inside the draw helper, so their saved stack words are not function-entry
arguments or caller return addresses. The consuming engine calls still need
qualification. In particular, 37 is an observed history for this run, not a
universal warmup count or a production initialization rule.

The existing production `ObjectHost` checkpoint test also passes on native and
actual WASI with this private history. Its reference retains the previous 2,842
selected-code checkpoints and adds 41 replay rows: a synthetic explicit seed
call sharing the first observed primary draw, 36 synthetic integer advances
checked against the remaining observed draw states, and the four native real
results and post-states. These advances reproduce primary state; they do not
claim that the original called the integer wrapper. Replay secondary setup is
synthetic and does not establish the original secondary owners or state.

The debugger fixture first checks pointer arguments, state writes, returned
register bits and clean detach. Runtime observations verify the complete image
identity, loaded image span and selected entry bytes before arming traps. Earlier
failed attempts, commands, bounded logs, unchanged-map provenance, source windows,
captures and native/WASI exit receipts remain local in
`.scratch/script-rng-initial-state-root-20261018/`. The successful observation
detaches cleanly and its isolated container is deliberately stopped and preserved.
It runs under Wine/Xvfb/software Mesa and is not native Windows ground truth;
debugger intrusion and incomplete thread/watch coverage remain limitations.

This closes the absence of original real bits for these four checkpoints only.
It changes no production initialization behavior and commits no original seed,
state tuple, table, output sequence or asset. Engine seed provenance, complete
consumer ordering, secondary consumers, repeated unmodified runs, native Windows
comparison, paired gameplay and the 100-consecutive original baseline remain
open. The public site was not rebuilt.

## Startup consumer identities (2026-10-18)

A second fresh, unchanged Human01 run records the actual return-address and
argument slots from the draw helper's frame. Every captured draw call is checked
against its direct-call bytes in the selected image, and one backtrace is retained
per distinct caller. This run has a different engine seed from the preceding run.
Its four real results and primary states also match the selected-code reference
and the existing production-host replay on native and actual WASI. There are now
eight raw real checkpoints across these two runs, not eight repeated observations
of one seeded sequence.

The 37 draws before the first recorded real entry split into two caller paths:

- Nineteen come from the player-slot race-resolution loop. Its preference and
  resolved-race fields match the registered `SetPlayerRacePreference` and
  `GetPlayerRace` wrappers, and its random branch matches the explicit local
  `common.j` random-race flag. Observed slot indices are retained privately.
- Eighteen use a fraction/range helper reached through the registered
  `CreateUnit` wrapper. The captured callback and virtual-method chain reaches
  a method whose selected-image RTTI identifies `CAbilityWander`. The method has
  a conditional early return; its caller also tests unit/component state before
  reaching it. The retained recreation prefix executes 155 `CreateUnit` calls,
  so one draw per created unit would not reproduce this observed history.

Static analysis also follows the engine seed's local accumulator: initialization
to zero, conditional combination with decoded per-slot values, and rotation before
the later primary reseed. The semantic origin of those values remains unresolved.
Neither a captured seed nor the 37-draw total becomes a production default.

Private evidence, RTTI relations, bounded source windows, unchanged-map hashes,
caller frames, captures and successful native/WASI replay receipts are in
`.scratch/script-rng-consumer-order-root-20261018/`. The debugger detaches cleanly;
the isolated container is stopped and preserved. These remain intrusive Wine
observations, with no native Windows, complete thread coverage or gameplay claim.
The next integration needs the source-bound race inputs and the executed units'
ability associations and branch conditions. A generic startup skip or an
unconditional `CreateUnit` consumption rule would discard those relationships.

## Wander ability source association (2026-10-18)

The native binding is now more specific than a class-name match. The selected
`CAbilityWander` RTTI vtable contains both the observed range method and a code
getter returning `Awan`. The supplied ability table carries that alias/code pair.
A separate wander-related row remains a different code; a text search for
"wander" is not sufficient to choose the native class.

The production map, object-table, overlay and script readers join the unchanged
Human01 inputs. Four named ability/unit table members are independently extracted
from the supplied base and expansion archives and are byte-identical between
them. This establishes equality for those members, not a general archive-priority
rule or proof of either archive's release. The map's actual unit overrides must
be applied: stock-only lookup refuses a custom rawcode instead of resolving it.

Across the script's 155 literal `CreateUnit` sites and 53 distinct unit rawcodes,
18 resulting ability lists contain `Awan`, all in `CreateNeutralPassive`. The
metadata identifies the list as an `abilityList` column, and the existing overlay
reader preserves the map's authored values and bases. This source count agrees
with the 18 recorded native wander draws. It is a static source association,
not a captured mapping from every native runtime handle to its rawcode.

The same source join and a synthetic scanner check pass on native and actual
WASI, with warning-denied harness builds and identical join rows. Failed
stock-only lookup, the raw archive CLI's refusal of the map wrapper, and a
standalone WASI dependency-path correction are retained alongside the successful
receipts in `.scratch/script-rng-wander-source-root-20261018/`. No new original
runtime run was needed, and no original payload is published.

Production behavior is unchanged. Fresh-unit flag/component conditions, wander
expiry and movement, engine seed inputs and the complete race-preference view
still need integration. The source association does not authorize an unconditional
draw for every unit or replace the remaining gameplay and baseline gates.

## Startup inputs and owned-factory boundary (2026-10-18)

A third fresh, unchanged Human01 run captures the complete race-preference view
at the observed resolver entry and the fresh component/unit fields at each
wander entry. The source loop processes 24 rows within the captured engine array
bound of 28; 19 rows take the random-race path. The reset method's field stores
agree with the registered preference setter and race getter. Its RTTI identifies
a player class, but its virtual reset path is not established as a constructor.
The observed script-player contract exposes 16 slots: that domain must not be
used to infer the engine race-loop extent or mint extra script player handles.

All 18 captured wander entries have the expected class vtable. Their unit
rawcodes, read through the registered type getter's field relation, match the
source-derived ability join in order. The captured counter and branch fields
permit the fresh-unit draw path. This qualifies those entries, not the meaning
of every unit flag, later movement/expiry behavior or other initial unit states.
No resolved-race results after the complete loop were captured.

The four additional raw real results and primary states match selected-code
execution and the existing production-host history replay on native and actual
WASI, with 2,883 replay rows per target. There are now **12 raw real checkpoints
across three fresh unmodified Wine runs**. These checks supply explicit private
history; they do not execute the complete map through the startup factory.

A separate private experiment does execute the unchanged map through the real
startup factory, VM and single owned object host. Source-qualified race inputs
and the actual retained unit definitions drive the ordered consumers. It checks
19 race and 18 wander primary-state checkpoints, then matches the first recorded
original script real result and its state. It does not use a fixed draw skip.
However, the required four-result gate **fails after one match** on both native
and actual WASI: execution refuses `TriggerRegisterTimerEvent` in Blizzard.j.
The native process exits 101 and the WASI process exits 134. Neither is a passing
factory gate. A missing-seed fixture also refuses before initialization.

The private adapter compensates for the script seed setter's warmup by reusing
its first draw for race resolution. It does not reproduce engine secondary-state
setup and is **not a production engine initializer**. Its other unit catalog is
an explicitly selected compatibility input, not proof of target catalog fidelity.
Production startup remains unseeded; no captured seed, state tuple, source table
or output sequence is published.

Commands, immutable failed gates, source fingerprints and the review receipt
remain local in `.scratch/script-rng-startup-inputs-root-20261018/`. The debugger
detaches cleanly and the reference container is stopped and preserved. The
chapter-loading capture supplies no rendered gameplay claim. These are intrusive
Wine observations, without native Windows or complete thread coverage.

The next actual factory boundary needs timed-trigger registration, scheduling
and callback delivery through the existing arena, clock and VM, including
lifetime, conditions/actions, periodic ordering, bounded work and context cleanup.
A registration-only stub would conceal that missing behavior. Proper engine RNG
initialization, secondary consumers, broader wander states, paired gameplay,
public-site validation and the 100-consecutive original baseline remain open.

The subsequent owned timed-trigger implementation passes registration and tests
condition/action delivery in the published VM. Repeating the unchanged-map
factory experiment on native and actual WASI reaches a later unsupported call,
`TriggerRegisterUnitInRange`, at Blizzard span `82885..82941`. The required RNG
gate still fails after one of four exact real results; neither exit 101 nor exit
134 is accepted as a passing gate. The private primary-only initialization and
compatibility catalog are unchanged. This advances the missing-native boundary
without qualifying engine initialization or complete RNG consumer parity.


## Secondary real consumer trace correction (2026-11-13)

The current host already connects `AIsb` swing-start rolls through
`orb_swing_start` to `draw_random_secondary_real`. Its caller log mislabeled those
calls as secondary dice and retained only the unchanged primary word. The log now
distinguishes `SecondaryReal` and records the selected secondary post-draw word
for both secondary call kinds. Generator arithmetic and draw ordering are unchanged.

Fresh bounded objdump inspection of the selected SHA-256-qualified 1.29.2.9231
image rechecks the call at `0xc9f35d` to `0x69a030`, whose admitted owner/channel
path uses the selected secondary generator. This is static native-code evidence,
not a new original-client execution. REA's file-header observation
`ev_d6ef7de70a29cb3cd3012fc21ee7709660e7b3d8ff4f7cf5d1009ecd4af20655`
confirms input identity only; it does not establish the helper's semantics.
The bounded disassembly and detailed earlier binding are separate observations.
The fresh local disassembly receipt is `/tmp/pc3-sol61-03-rng-native.json`;
it contains the exact commands and pre/post image identity and is not committed.

Mixed-consumer and actual orb/combat synthetic regressions compare caller order,
post-draw words and complete retained state, including refusal and reseed behavior;
see [slice-rng.md](slice-rng.md#current-correction-2026-11-13). This closes a trace
identity/visibility defect in an existing consumer. It adds no newly qualified
engine initializer or consumer. The semantic source of the per-slot seed inputs,
full engine owner lifecycle, complete draw history and native tick parity remain
unresolved; the earlier capture does not justify an invented seed or fixed skip.

The earlier private `.scratch/script-rng-*` receipts are not present in the
current main checkout. The bounded selected-image objdump inspection does not
recover the missing startup input provenance. Resolving engine initialization
requires that caller/input evidence; replaying the historical observed seed or
draw total would bypass the question.


## Engine/script initializer distinction rechecked (2026-11-13)

Fresh bounded selected-image disassembly makes the remaining initializer gap
concrete. The engine path at `0x51c924..0x51c959` selects a seed, calls the primary
seed helper, then forwards that same input to `0x6647c0`. That wrapper calls
`0x69a0d0` before transferring to another subsystem. The related path at
`0x51bf61..0x51bf7d` likewise passes the same loaded local to both seed calls.
Neither reviewed prefix advances the primary between those calls.

The JASS setter at `0x4a99a0..0x4a99c7` instead seeds the primary, calls the
primary draw helper once, and tail-transfers its result to `0x69a0d0`. The latter
seeds a local generator from its argument, advances that local generator in its
loop and packs each secondary entry from the successive local result. Therefore
reusing the script setter for engine initialization changes both primary state
and the secondary seed input on these reviewed paths. This is static code
reasoning on the identified image, not a new startup runtime observation.

The exact commands and bounded windows are retained in the same private
`/tmp/pc3-sol61-03-rng-native.json` receipt. Raw call/pointer scans used to select
these windows are candidate discovery, not a complete caller graph. Selection
of the engine branch and semantic provenance of its loaded seed remain open.
The current production host continues to admit explicit script reseeding only;
no initializer is installed from a captured seed, branch immediate or fixed
warmup. The needed next integration is a source-qualified engine seed input and
owner lifecycle, with separate raw-seed initialization and consumer execution.


The unresolved contribution is narrowed to the payload obtained by `0x5acc80`
at `0x51c212`: a selected session record supplies the bounded payload, then two
`0x45c310` calls decode its values. After the decode-completion check, the first
result feeds the XOR/rotation accumulator at `0x51c2a9..0x51c2b8`. The getter's
copying relationship is visible at `0x5accd4..0x5accfc`; the semantic writer and
origin of that record payload are not qualified here. Those are the next
provenance boundary, rather than the primary seed-packing arithmetic.

## Engine seed provenance and startup consumers (2026-12-27)

Fresh native-code analysis of `Warcraft III.exe` `1.29.2.9231` (SHA-256
`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`) closes the
previously open seed-input, startup-consumer, and secondary-channel questions
(evidence label: `native-code`; runtime end-to-end map parity remains tracked
separately):

- **Per-slot input producer (`0x58d9bb` / `0x58f138` -> `0x51f450` / `0x51f730`):**
  Calls `0x796c90` (`KERNEL32.dll!GetTickCount`) and serializes
  `{ u32 tick_count, u32 race_pref }` via two `CDataStore::Put(u32)` (`0x45d0b0`)
  calls into the NetPlayer 8-byte extra-data buffer (`+0x29=8`, `+0x2a=bytes`).
- **Host accumulator (`0x51c10d..0x51c313`):** Initializes `acc = 0u32`; for
  each active slot `1..=28` with two decoded `u32` words (`0x5acc80` +
  `0x45c310` x2), updates `acc = (acc ^ word0).rotate_left(3)` (`0x51c2a9..0x51c2b8`).
- **Fixed Random Seed branch (`0x51c924..0x51c959`):** Tests map/game flag
  `[map_info+0x38] & 0x8000`; when set, passes the literal `'war3'`
  (`0x77617233`) to both `0x9892a0` (primary) and `0x6647c0` -> `0x69a0d0`
  (45 secondary streams `0..44`); otherwise passes `acc` to both without a
  warmup draw.
- **24-row player race resolution (`0x47ea50`):** For each slot `0..24`, forces
  `(pref & 0x40) | 1` when `0x7fb2b0(&player[+0xf0]) != 0`, strips `0x40`
  (`RACE_PREF_USER_SELECTABLE`), and when `(stripped & 0x20) != 0`
  (`RACE_PREF_RANDOM`) draws once from `0x480dd0` and sets
  `resolved_race = ((u64(draw) * 4) >> 32) + 1` (`1..=4`). Fixed preferences
  map through the 5-entry table at `0xe6e5ac` (`0x1->1`, `0x2->2`, `0x4->4`,
  `0x8->3`, `0x10->5`) without drawing.
- **`CAbilityWander` (`0xbe6cb0` / `0xbe6fb0`):** Skips when `CAbilityMove`
  has flag `(+0x20 >> 9) & 1 != 0`, when `(unit[+0x20] & 0x200) == 0`, or when
  `(unit[+0x164] & 0x20000000) != 0 && unit[+0x40c] <= 0` (returning
  `[0x10db058] = 0.01f` without drawing). Otherwise draws unconditionally from
  primary via `0x991460(&out, &(hi - lo), primary) + lo` (`lo = 5.0f` from
  `0x41dcb0`, `hi = 10.0f` from `0x41dca0`) and clamps with `max(dur, 0.01f)`.
- **Secondary RNG 45-channel block (`0x699fd0` die, `0x69a030` real, `ch < 0x2d`):**
  Direct calls span channels `2` (`CAbilityAttack` initial `0xd01c1` scan on
  unit add, artillery, miss/evasion/curse/bash/crit), `3` (bash/crit), `4`
  (Blizzard/RainOfFire), `8` (`CAbilityWander` target offset), `9`
  (`CAbilityAttack` `ReactionDelay`), `11` (cargo drop/battlestations), `14`
  (Dark Conversion), `16` (Rejuvenation), `18` (Monsoon/Starfall drain), `20`
  (Rain of Chaos), `21` (Alarm), `22` (Death and Decay AoE), `23` (Balls of
  Fire/Death and Decay/Flame Strike), `27` (Locust), `28` (Monsoon), `29`
  (Stone Skin), `30` (Tornado Wander), `35` (`ChooseRandomItem` die), `36`
  (`CAbilitySpellEffectBonus` orb), `37` (Creep Sleep), `38` (Phoenix Fire die),
  `39` (Stampede die+real), `40` (Demolish/War Stomp), `41` (Cluster Rockets),
  `42` (Volcano die+real), and `43` (Defend/MagicDefense/PassiveDefense).
