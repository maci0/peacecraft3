# war3map.wtg / war3map.wct lowering to JASS

`pcx_trig::lower::lower(&Wtg, &Wct, &Catalog)` writes the JASS for the editor's GUI
triggers of one map: a `globals` block, `InitGlobals`, `InitCustomTriggers`,
`RunInitializationTriggers`, and per trigger an actions function, a conditions
function when conditions exist, an `InitTrig_` function and one wrapper per code or
boolexpr parameter. Custom-text triggers emit their WCT block verbatim. Names come from
`UI\TriggerData.txt` (`ScriptName` alias when authored), preset code text from
`[TriggerParams]`, and variable types from `[TriggerTypes]`.

`pcx_play::editor_triggers` is the explicit editor-source path:
- `compile_editor_triggers` parses, lowers and compiles WTG/WCT member bytes.
- `compile_editor_map_scripts` reads `war3map.wtg` and `war3map.wct` from an archive through
  `Map::extract_checked` with the caller's `ReadBudget`. It never reads `war3map.j`.
Admission does not call either function.

## Script source at runtime (measured in source)

- `pcx_play::map_admission` calls `map_scripts_import::import_map_scripts`.
- `import_map_scripts` requires the `war3map.j` member and fails with
  `MissingScriptMember` when it is absent. It never reads `war3map.wtg` or
  `war3map.wct`.
- Therefore the executed script for every map admitted today is the compiled
  `war3map.j`, which the editor writes beside the trigger graph. The WTG is editor
  source.
- The explicit path is caller-selected. Admission does not call it, so selecting it
  changes no loaded script.
- `pcx_play::map_scripts_import` keeps its `war3map.j` behavior: a map with compiled
  JASS never falls back to the lowered graph.

## Evidence used

Ground truth is the `war3map.j` the editor wrote for each shipped map, carried in the
same archive. These are observations from the local 1.29b install, not committed.

- Human01: `MapInitializationEvent` has no `TriggerRegister` call. The trigger runs
  from `RunInitializationTriggers` via `ConditionalTriggerExecute`.
- Disabled triggers keep a `trigger gg_trg_X` declaration and emit no functions or
  `InitTrig` call. The 2002 script also omits disabled events and conditions:
  Human04 `ArthasEmptyCrates` (disabled condition and event) matches exactly in
  `InitTrig` and `Conditions`.
- Disabled actions are omitted (Human05Interlude Scene1; Human09 and others).
- An initially-off trigger calls `DisableTrigger` right after `CreateTrigger`.
- Statements keep file order within a kind. The file groups ECAs by kind, not necessarily
  events first.
- `IfThenElse` writes `if ( Trig_X_FuncNNNC() ) then`, branch actions inline. `ReturnAction`
  writes `return`.
- `ForLoopA` writes `bj_forLoopAIndex` / `bj_forLoopAIndexEnd` (declared in `Blizzard.j`)
  around `loop` / `exitwhen` / `endloop`.
- `ForLoopVar` writes the declared integer as the index. The end value stays in
  the `exitwhen`. The body is the single wrapped action, inlined. A non-integer
  index is refused. No shipped campaign map contains this action.
- A `boolcall` argument is a direct wrapper call. A `boolexpr` argument is
  `Condition(function F)`.
- `TriggerRegisterVariableEvent` takes its variable as a quoted `udg_` name.
- Numeric literals are written raw; four-character object codes quoted; `boolean`
  literals raw.
- WCT custom text: the block holds the editor's full text for the trigger, its
  actions function and `InitTrig_` function, with one NUL inside the length. Human06
  `Malganis Continuously Attacks Buildings` matches exactly.
- Uninitialized `string` globals are `""`. TriggerTypeDefaults has no `string` entry.
  This comes from one map's output (WarCraftIIICredits `CreditMusic`), which matches exactly.
- Trailing whitespace in a trigger name is dropped from the identifier. Leading
  whitespace becomes `_`.
- An initially-off map-initialization trigger is not in `RunInitializationTriggers`
  (NightElf05 `The Dragons`, the only shipped case).
- Initial values are `[TriggerParams]` preset keys (`UnitNull`, `Player03`) or
  literals of the variable's base type.
- `CommentString` is a no-op stub in Blizzard.j (its comment says so). The lowering writes
  each line of its text as a `//` comment, the same form the editor writes for it in
  Human06. Both forms are excluded from the differential.
- Some 2002 scripts end a function with `endfunction` followed by a comment on the same
  line, and some use bare-CR line endings. The differential accepts both.

## String literals

WTG string values are decoded text. Each character the lexer defines an escape for
is written in that escape, using `pcx_script::Esc` (`\" \\ \b \t \r \n \f`). The
output re-lexes to the input: `lower_wtg` checks a quote literal through
`pcx_script::lex`. The 2002 scripts write backslashes doubled, which matches.
`[TriggerParams]` backquoted text is already JASS-escaped and is emitted raw.

## Differential

`crates/pcx-trig/tests/lower_differential.rs` (ignored; needs `PEACECRAFT3_LEGACY_DIR`,
`PEACECRAFT3_TRIGGER_EDITION` and `PEACECRAFT3_TRIGGER_VERSION`) compares each generated
`Trig_*_Actions`, `Trig_*_Conditions`, `InitTrig_*`, `InitGlobals`, `InitCustomTriggers`
and `RunInitializationTriggers` with the editor's function of the same name. Whitespace
is removed and wrapper numbers are normalized.

Result on the 44 shipped maps (11,201 compared bodies):

- **10,622 exact.**
- **567 drift-only.** Matched only after two named normalizations: a TriggerData
  `ScriptName` alias (for example `ForGroupBJ` for `ForGroup`) written under the plain
  name in the 2002 output, and `.blp` textures in TriggerData versus `.tga` in the
  2002 output. Reported separately and never counted as exact.
- **5 residual, all listed:**
  - 4 `InitCustomTriggers` (Human01, Human02, Human07, Undead02): call order only. The cause
    is unestablished. One trigger sits among another category's triggers in the editor
    order (`Destroy TalkThornby`, Human01), which suggests a WTG re-save after compilation.
    Unverified.
  - 1 `InitGlobals` (Human06): an editor loop default-initializes an integer array (`i>1`
    bound). Declared arrays have no size in the v4 WTG, and most maps with uninitialized
    arrays (Human01, Human05, Orc02 and others) match exactly with no loop, so the loop has
    no WTG source.
- Excluded by design: `CommentString` statements, in both forms. Seven Human06 bodies
  differ only in that form (the editor writes `//text`). Blizzard.j defines `CommentString`
  as a no-op stub, so the form is not a behavior difference.

The 2002 script predates the 1.29b TriggerData, so drift is not evidence of a lowering
error. Drift is also not evidence of 1.29 editor behavior.

## Census

`lower_original.rs` (ignored): all 44 `war3map.wtg` in the Legacy install lower, 0 refused.

## Explicit VM comparison

`crates/pcx-play/tests/editor_trigger_vm.rs` runs the lowered output and a hand-written
script with the same behavior in the VM under one recording host. The recording host
logs every native call with code arguments named by their function. The test asserts
the same native trace, the same final `udg_Count` (6), and that the disabled trigger
is absent. It covers globals, actions, events, init order and disabled triggers. It
also covers one `CustomScriptCode` action: the stored string is emitted verbatim
into the actions function, so the lowered and hand-written traces share the extra
`DisplayTextToPlayer(Player(0), "custom")` call. No shipped map contains
`CustomScriptCode` (probe count 0), so that leg is synthetic coverage only.

The second test in that file covers the forms the editor expands into control
flow — the conditional action (`IfThenElse`), the numeric loop (`ForLoopA`) and
the loop over a declared integer (`ForLoopVar`). For those the desugar must
reproduce the editor's compiled script *exactly*, and the test asserts the
lowered source equals the hand-written script byte for byte before comparing
the two traces. The synthetic graph is one trigger with a timer event and those
three actions; the hand-written script is the editor's shape for it, with the
loop's index globals declared by `Blizzard.j` the way the game declares them.
Both programs make the same nine native calls in the same order and leave
`udg_Count` at 3, `bj_forLoopAIndex` at 4 and `bj_forLoopAIndexEnd` at 3.

It does not cover timers firing, condition evaluation, or the native game.

## Refused (named, whole map)

- In **version 4** (`lower`): the eight editor-expanded `*Multiple` forms
  (`AndMultiple`, `OrMultiple`, `IfThenElseMultiple`, `ForLoopAMultiple`,
  `ForLoopBMultiple`, `ForLoopVarMultiple`, `ForForceMultiple`,
  `ForGroupMultiple`), because version-4 `Eca` records carry no `child_ecas`.
  Probe counts over the 44 shipped v4 maps are 0 for each. Any call-shaped
  occurrence (inside a parameter `Sub`, or `AndMultiple`/`OrMultiple` in an
  action slot) is also refused in both v4 and v7, as is call-shaped
  `ForLoopVar`.
- `CustomScriptCode` is lowered verbatim as JASS into the actions function,
  mirroring `CommentString`'s text handling. No shipped map contains it (probe
  count 0), so this is synthetic coverage only.
- Run-on-initialization triggers: 0 occurrences in the shipped maps.
- Initially-off custom-text triggers (no shipped case; the editor text would decide).
- `MapInitializationEvent` combined with other enabled events.
- Trigger names that are empty/whitespace-only or collide after sanitizing.
- An initialized array variable (no shipped case).
- A declared name that is not a JASS identifier.
- Non-integer string literals (such as `"2.5"`, `"+5"`, `"1e2"`) or non-integer
  declared GUI variables as loop bounds, and invalid `InitGlobals` literals
  (non-finite reals such as `"NaN"`/`"inf"`, non-integer integers, invalid
  booleans).
- Nesting deeper than 64 (`NESTING_LIMIT`), which bounds recursion across both
  expressions and v7 child ECAs.

## Version 7 (`lower_v7`)

`pcx_trig::lower::lower_v7(&wtg_v7::WtgV7, &Wct, &Catalog)` shares the lowering
core with `lower` via borrowed v4/v7 views (`pcx_trig::wtg_v7` is now exported
from the crate root). Version-7 comment triggers (`is_comment != 0`) are skipped
in globals, functions, `InitCustomTriggers`, and `RunInitializationTriggers`.
WCT<->WTG alignment (`blocks.len() == triggers.len()`, `is_custom` matching
non-empty WCT text, zero ECAs on custom-text triggers) is enforced before
lowering.

The eight version-7 multi-action and compound-condition forms are lowered from
`child_ecas`:

- `AndMultiple` / `OrMultiple` (condition ECAs, group 0 conditions only):
  emitted as `Trig_<id>_FuncNNNC()` boolean wrappers with
  `if (not ...) then return false endif ... return true` /
  `if (...) then return true endif ... return false` (empty emits `return true`
  / `return false`).
- `IfThenElseMultiple` (group 0 conditions, group 1 THEN actions, group 2 ELSE
  actions): boolean condition wrapper plus `if (Trig_<id>_FuncNNNC()) then ...
  else ... endif`, preserving order within each branch even when groups are
  interleaved.
- `ForLoopAMultiple` / `ForLoopBMultiple` (group 0 actions): `bj_forLoopAIndex`
  / `bj_forLoopAIndexEnd` and `bj_forLoopBIndex` / `bj_forLoopBIndexEnd` loops
  with strict integer bound checks.
- `ForLoopVarMultiple` (group 0 actions): declared integer variable index
  (including array elements) with end value directly in `exitwhen`; non-variable
  and non-integer indices are refused.
- `ForForceMultiple` / `ForGroupMultiple` (group 0 actions): callback wrapper
  `Trig_<id>_FuncNNNA` emitted before the caller, with callee name and
  expected parameter type derived strictly from `Catalog` (the action's own
  `ScriptName` alias if authored, else its single-action counterpart `ForForce`
  / `ForGroup`'s `ScriptName` or name; `UnknownDefinition` if neither exists).

Malformed child group/kind combinations are refused even when the child ECA is
disabled; valid disabled child ECAs are omitted from the emitted JASS. Nested
wrappers are emitted strictly before any function that references them.
Synthetic tests in `crates/pcx-trig/tests/lower_wtg_v7.rs` verify exact JASS
output, wrapper ordering, `pcx_script::lex` + `pcx_script::parse_script`
roundtrips, and refusals.

## Not verified

- Athena and community GUI maps: no Athena or community `.w3x` is present in the local
  assets (`find` finds only a system icon). Not verified.
- No shipped version-7 `war3map.wtg` fixture is present in this checkout; `lower_v7`
  and the eight `*Multiple` constructs are verified by synthetic roundtrip tests only,
  not against a compiled TFT `war3map.j` differential.
- Version-7 `InitGlobals` array-size loops (`local integer i = 0`, `loop`,
  `exitwhen (i > <array_size>)`, `set udg_<name>[i] = <initial>`,
  `set i = i + 1`, `endloop`) and custom-text `run_on_init` triggers
  (`call ConditionalTriggerExecute(gg_trg_<id>)` in `RunInitializationTriggers`)
  are now lowered per `World Editor.exe` 1.29.2.9231 (`0x538f8e..0x5390c0`,
  `0x53c950`, `0x52aa70`; SHA-256
  `d198d2ca47fc29d4901f3de27ff17619824afef5af7e42b9ff17cbe03723d7b7`).
- Native runtime equivalence beyond the recording-host test.
- Init order (see residual).

## Provenance

- 2026-10-20: lowering module, catalog sections, synthetic and differential gates.
- Follow-up: WCT custom text, JASS string escaping via `pcx_script::Esc`,
  nesting bound, `pcx_play::editor_triggers`, and the VM comparison test. Evidence:
  the Legacy install's `war3map.j` and `war3map.wct` for the cited maps (local only).
- 2026-12-25: exported `pcx_trig::wtg_v7`, added `lower_v7` lowering for the eight
  `*Multiple` constructs, tightened loop-bound and `InitGlobals` literal validation,
  added `wtg_v7` minimum-wire-size count checks and exact error offsets, and added
  synthetic `pcx_script` lex/parse roundtrip tests (`crates/pcx-trig/tests/lower_wtg_v7.rs`).
  Evidence: synthetic fixtures only; no shipped v7 fixture available locally.

## Editor source and runtime differential (added)

- `compile_editor_map_scripts` (archive) and `compile_editor_triggers` (bytes) are tested
  in `crates/pcx-play/tests/editor_trigger_map.rs`. A map whose `war3map.j` is invalid JASS
  compiles through the editor path, which proves it is not read. A map without
  `war3map.wtg` is refused by member name.
- `crates/pcx-play/src/editor_trigger_runtime_tests.rs` runs the lowered graph and a
  hand-written script on the existing object arena, trigger host and timer host, with the
  same clock and firing budget. The graph has an initialized global, an enabled timer
  trigger, a trigger refused by a false condition, and a trigger accepted by a true
  condition. Both runs must deliver the same callbacks, condition results and final globals,
  and the final count must be 16.
- Evidence scope: a synthetic TriggerData, a synthetic Blizzard.j stub for
  `TriggerRegisterTimerEventSingle`, and a hand-written compiled script. This is the trigger
  host contract only, not the native game and not a shipped map.
- Object globals are bound by the editor path from the map's placement records
  (`pcx_play::editor_object_globals`). A lowered script's object-global references
  are read through the JASS lexer (so strings and comments are never mistaken for
  references) and resolved against `war3mapUnits.doo`, `war3map.w3r` and
  `war3map.doo`. The naming rules are evidence-derived: every `gg_unit_*`,
  `gg_rct_*` and `gg_dest_*` declaration in the compiled `war3map.j` of all 44
  shipped 1.29b campaign maps matches a record
  (`tests/editor_object_globals_differential.rs`, opt-in). Regions are bound with
  runtime assignment: `compile_editor_triggers_with_objects` declares each
  `gg_rct_*` and initializes it via `Rect(...)` in `InitGlobals` from the authored
  W3R bounds. Unit and destructable object globals are refused at compile time
  until their creation initializer is generated (`MissingInitialization`), rather
  than being left as null handles that look runnable. Duplicate unit/doodad
  `type`/`creation` identities and colliding sanitized region names are refused as
  ambiguous. `gg_snd_*` and `gg_cam_*` come from other map files and are refused
  as out of scope.
- The archive entry point also extracts optional `war3map.w3r` through the caller's
  checked member budget and supplies those records to the same binding path. It
  still does not read `war3map.j`. A synthetic archive with invalid compiled JASS
  executes region initialization and a trigger action that copies the real rect
  handle to a rect global; its native-call trace checks the authored coordinates.
- Region initialization supports an otherwise empty `InitGlobals`. Missing
  insertion points, missing records, ambiguous names and nonfinite bounds refuse
  instead of quietly returning a script with null globals. Region lookup uses an
  index rather than scanning all records for each reference.
- No stock map's full editor-source execution or unit/destructable creation order
  is qualified by these region tests. Those initializers remain required work.
