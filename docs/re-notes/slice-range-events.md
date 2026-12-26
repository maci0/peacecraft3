# TriggerRegisterUnitInRange

No code change. Registration and deferred firing are already in this crate.

`ObjectHost::register_unit_in_range` stores the trigger, the `Entry::Unit`, the executed finite real, and an optional filter, then returns an event. The call does not move the unit or run the filter. A missing `unit_in_range` budget leaves the native unsupported. Negative finite ranges are retained and later refused.

`ObjectHost::poll_unit_ranges` samples `ExecutedUnit::position` (the accepted position, not the `CreateUnit` request) and the candidate catalog collision already stored on that record. The tested radius is the script real plus that candidate collision. The anchor collision is not added. Hidden candidates are omitted. A hidden anchor still delivers a shown candidate. An outside-to-inside edge emits one `UnitRangeEntry`. A later poll of the same pair does not. `begin_unit_range_entry` and `begin_unit_range_trigger` then run the filter, then the trigger conditions and actions. `MapScriptSession::advance_unit_ranges` is the session caller. Startup does not flush at registration.

## Evidence

Code at this commit: `range_event_host.rs`, `unit_range_runtime_host.rs`, and the existing tests in `range_event_tests.rs` and `unit_range_runtime_tests.rs`. Positions are the public `ExecutedUnit::position` field written by placement. No `unit_host` edit is required.

The comparison with one instrumented Human01 run is the 2026-10-18 probe in [script-unit-world.md](script-unit-world.md#one-bounded-range-probe-2026-10-18): deferred delivery, final-position sampling, candidate-only collision versus `IsUnitInRange`, and filter versus condition context. That note is a prior runtime observation. This pass did not re-read the logs or launch the game. The inclusive equality, registration order, and per-tick cadence in the poll are labeled shortcuts there, not a decoded native formula.

## Refused

Not invented, and not changed: an equality rule, a poll interval, spatial order, dead or sleeping or paused or locust eligibility, re-testing a false filter that already joined membership, destroy-time registration cleanup, adding the anchor collision, or falling back to `CreateUnit` x/y when `position` is absent.

## Native `IsUnitInRange`, `IsUnitInRangeXY`, and `IsUnitInRangeLoc` (native-code, Legacy 1.29.2.9231)

Selected input: `Warcraft III.exe` Legacy `1.29.2.9231`, SHA-256
`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`.

- `IsUnitInRange` (`0x499db0` -> `0x7ff5d0`), `IsUnitInRangeLoc` (`0x499e00` -> `0x7ff460`), and `IsUnitInRangeXY` (`0x499e70` -> `0x7ff460`) resolve unit handles through `0x483940` and location handles through `0x4823e0`. Null or removed handles return `false`. Hidden units resolve through `0x483940` identically to shown units.
- All three normalize distances and coordinates into the 1/32 pathing-grid coordinate space (exponent adjustment `0xfd800000` with underflow threshold `0x03000000` after subtracting map origin `[0x115e9ec]+0x70/+0x74`), using the native software-float helpers (`0x9a01c0` add, `0x9a00b0` sub, `0x99ffe0` mul, `0x9a1110` squared distance).
- `IsUnitInRange` (`0x7ff5d0`) sums `norm(d) + norm(col_other) + norm(col_unit)` and clamps to `max(sum, [0x10db0a4])` (`0.49f` normalized = `15.68` world units in 1.29.2.9231) before squaring.
- `IsUnitInRangeXY` and `IsUnitInRangeLoc` (`0x7ff460`) square `norm(d) + norm(col_unit)` directly without the `0x10db0a4` floor.
- Both helpers return `true` when `radius_sq > dist_sq` or `|dist_sq - radius_sq| < [0x10db054]` (`0.001f` normalized squared in 1.29.2.9231).
- `unit_group_range::Rules::read` decodes the scale instructions, call graph, minimum-radius floor, and squared-distance tolerance directly from the image; no scalar constant is hard-coded in production.
- Remaining sub-tick detail: `0x7ff5d0` and `0x7ff460` receive `flag = 1` from the JASS natives, evaluating sub-frame extrapolated position `pos + vel * dt` (`0x8ae7c0` -> `0x613110`); stationary units are identical to accepted position, while mid-tick moving sub-frame extrapolation remains open.
