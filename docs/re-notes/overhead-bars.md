# Overhead health and mana bars

Image: Legacy `Warcraft III.exe` 1.29.2.9231, SHA-256
`3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`. Native code
evidence only (static disassembly), except where marked. No original-client run.

## Height above the unit

A unit stores its bar height at `+0x4d8`; `CUnit` vtable `0xe9c504` slot `+0xbc`
(`0x666940`) returns it. `0x67ddf0` computes it when the unit is made or changes form:

1. It asks for tag 4 (`stand`) plus the unit type's `Animprops`, not the unit's
   current property list.
2. `0x965990` with flags `0x18` keeps the commonest matching variants and takes the
   first. No match gives sequence 0.
3. `0x965840` multiplies that sequence's maximum extent by the model's scale. A
   model without sequences uses its own extent.
4. The height is the larger of maximum Y and maximum Z, plus 15 (`0xe9e758`). A
   value below 0 or above 800 (`0xe9e760`), or a unit without a model, gives 400.

Comparing Y with Z is what the code does (`maxss` at `0x67df06`). A building wider
than it is tall lifts its bar by its width.

Inferred: the scale at that moment is the unit's `modelScale`. The write that sets
it was not traced.

Items return 100 (`0x6c2ef0`), destructables 200 (`0x6cee50`), other widgets 80
(`0x6bde60`). The recreation draws bars for units only.

## Placement each frame

`0x5fe6f0` updates one widget's bars.

- `0x5f6cb0` requires both the control flag `+0x1bc` and the interface flag
  `+0x1c0`, so `EnableUserControl(false)`, `EnableUserUI(false)` and
  `ShowInterface(false)` each hide every bar.
- `0x5f6150` casts a ray from the camera to the unit's position raised by half the
  height, and `0x5f63c0` another to the full height. A terrain hit within 0.95
  (`0xe93fec`) of either distance hides the bars.
- The raised position is projected. A point on or outside the edge of the world view
  hides the bars.
- The point is moved inside the world view by half a bar width sideways and one bar
  height up and down (`0x5fea3a..0x5feac7`).
- The mana bar's top centre goes on the point. The HP bar's top centre goes 0.004
  above the mana bar's, which is one bar height. Without mana the HP bar's top is on
  the point.

Sizes are UI units. A window wider than 4:3 shows more of the UI space instead of
stretching it (see [glue coordinates](glue-coordinate-runtime.md)).

## Which units

`0x600e70` decides for each unit when the player asks for all bars. It skips a unit
that cannot be selected (`+0x20` bit 1 clear), is dead or not visible, or carries the
Tornado buff's flag (`+0x48c` bit `0x400`, set only by `CBuffTornado`). It does not
test invulnerability, so gold mines and Circles of Power get bars. Friend and enemy
masks (`0x10dc9b4`, `0x10dc9b8`) are all ones and never written.

## Not reproduced

- `[` shows friendly bars only and `]` enemy bars only (`0x5fcc88..0x5fccfc`).
- The unit under the pointer gets a name label 0.002 above its bar (`0x5faa10`,
  `0x5febef`), and its height counts when the bars are kept inside the view.
- The Tornado buff's skip.
- Bars over items and destructables.

## Evidence in the recreation

`HealthBarRules` reads the operands above from the selected executable.
`campaign_entry_gpu_tests::mounted_campaign_hud_and_research_states` writes
`bars-alt.png` and `bars-hover.png`; both were viewed for Prologue01, Prologue02 and
Human01 at 1280×960 on 30 December 2026. They were not compared with the original.
