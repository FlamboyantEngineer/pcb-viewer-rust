# Pad geometry and pitch

`Measurements::pads` (feature `statistics`) counts the pads of each side by type, shape and size and measures how close they
are.

Sources: `crates/ecad-model/src/statistics/pads.rs`. Tests: `crates/ecad-model/tests/statistics/pads.rs`.

## PV-STAT-23 Pads and pitch

- **23.1** The pads of a side are the lands on its outer copper layer that are not lands of vias: those of `Board::pads`, and
  the graphics that `Board::fabrication` records as lands. A pad with copper on both sides counts on both. A pad without
  copper there, such as an opening of the stencil, does not count, and neither does one in an area whose own stack lacks
  the layer.
- **23.2** The mounting type is `Pad::kind`. For a recorded land it comes from its function: a hole for a lead or a castellated
  hole is `ThroughHole`, a surface mounted or BGA land `SurfaceMount`, an edge contact `Connector`. A thermal land, a test
  point, a fiducial and a mechanical land are `ThroughHole` or `NonPlated` with a hole of their own, and `SurfaceMount`
  without one.
- **23.3** A recorded land without a function takes its type from its hole. The hole of a via makes it a via, and that
  of a component a `ThroughHole` pad. A hole known to be unplated makes it `NonPlated`. With any other hole it can be a
  pad or a via: it counts in `unidentified_lands` and nowhere else. Without a hole it is a pad of `Unknown` type. A hole
  belongs to the land of PV-STAT-15.2, and 16.1 says whether it is that of a via. Whether a hole is known to be unplated
  is that of 13.2. All statistics take a land for a pad, for that of a via or for neither by this rule.
- **23.4** `sizes` counts the pads by type, shape and the two sides before the pad was turned, the shorter one first, to 1 µm.
  Shapes that are drawn alike have one name: an oval with equal sides is `Round`, and a rounded rectangle is `Rectangle`
  without a radius and `Oval` when its corners meet. A `Custom` pad has the size of its box in its own frame, and so has a
  flash that the source describes piece by piece. A land that was drawn and not flashed is `Unknown`, with its box on the board.
- **23.5** `bga`, `thermal` and `test` count the pads whose `LandRecord::function` says so. They are `None` when no pad
  does and the function of at least one is unknown, which `function_unknown` counts, or there are `unidentified_lands`, or
  the reader cannot tell this function from others (`FabricationData::unstated`). A number beside unknown ones is the
  least that there can be. Names of parts and nets say nothing here, and neither does `Board::test_points`, which lists
  every pin of a netlist and not the test pads.
- **23.6** `area_mm2` is the spread of the copper of each pad as drawn, with its hole. A land drawn as a ring around its hole
  has the area of a full one (15.2).
- **23.7** `exposed_mm2` is the finished copper that is in a pad and in an opening of the solder mask, on the board and without
  the holes. Pads that overlap count once. It is `None` when the source has no solder mask on that side.
- **23.8** The pitch of a pad is the distance from its centre of area to the nearest one of another pad on the same side, to
  0.1 µm. Pads whose copper touches, also across others, are one land in several pieces: `touching` counts them, and nothing
  is measured among them.
- **23.9** The spacing of a pad is the distance from its edge to the nearest edge of another such pad, to 0.1 µm. It can be to
  another pad than the pitch.
- **23.10** `any` measures among all pads of the side, and `same_component` among those of one part: the component of the pad,
  or the designator in `LandRecord::pin`. It is `None` when no pad names a part, and `component_unknown` counts the pads that
  name none. `measured` is the number of pads that have another one to be measured to. Each has the pitches in the intervals
  of `DetailOptions::pitch_intervals_mm`, and the least pitch and spacing with their two places and pads.
- **23.11** A side is `None` when the board has no pads, vias, tracks or zones, has artwork there and no recorded land on
  that side: its pads are unknown, whatever is known of the other side. A side without copper has 0 pads, and so has the
  side of a design whose only copper is a drawing. The notes say what is unknown:

  | Code | What |
  | --- | --- |
  | `model.statistics.no-pads-identified` | Sides whose artwork has no identified pad |
  | `model.statistics.pad-or-via` | Lands that can be a pad or a via |
  | `model.statistics.pad-function` | Pads of an unknown function |
  | `model.statistics.pad-component` | Pads that name no part |
  | `model.statistics.no-mask` | Sides with pads and without a solder mask |

- **23.12** With the feature `serde` the statistics are saved and read back as JSON.
