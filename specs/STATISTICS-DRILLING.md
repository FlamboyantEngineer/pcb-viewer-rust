# Statistics of holes, slots and vias

`DetailedStatistics::drilling`, or `Measurements::drilling`, gives the holes of a board by kind, size, depth and place.

Sources: `crates/ecad-model/src/statistics/drilling.rs`, `holes.rs` and `boxes.rs`. Tests:
`crates/ecad-model/tests/statistics_drilling.rs`.

A hole counts once (PV-STAT-3.2). Its nominal size is the one that the source gives. The records are those of
`Board::fabrication` (`HoleRecord`).

## PV-STAT-13 Holes, slots and vias

- **13.1** `classes` counts round holes and slots by plating, span and use. The use is the one that the record states.
  Without it a `Via` is a via and the plated hole of a `Pad` takes a component lead. Any other hole has no known use: its
  size and place prove nothing, except for a back drill (13.12). The hole of a pad that a `Via` has too is one hole for a
  lead, and it counts as a via with the protection of that object in `via_reach` and in the other statistics of vias. A
  hole with no stated use whose protection or tenting is stated counts as a via in `via_reach` and in the other statistics
  of vias, because only vias have these.
- **13.2** Plating and span are unknown for a hole of `Board::holes` whose record has `Evidence::Unknown` for them. Pads,
  vias and holes without a record are as the model says. On a board of two copper layers every span is known.
- **13.3** `reach` and `via_reach` count through, blind and buried holes by the ends of the span. A span that is given
  from the bottom up is the same span. A microvia is one that the record calls so, or a via whose span `Board::via_spans`
  lists as one. The size alone makes none. Microvias are also in the count of their span.
- **13.4** `distinct_diameters` counts the nominal diameters of round holes, `distinct_finished_diameters` the known
  finished ones and `distinct_spans` the known pairs of layers.
- **13.5** The finished width of a hole is, in this order: `HoleRecord::finished`; its diameter when the basis is
  `Finished` or the hole has no plating; its diameter less twice `Plating::hole_wall` when the basis is `Drilled`. A hole
  without a record has the finished diameter that the model gives (`Drill::diameter`). A plated hole is of unknown size
  when its record has the basis `Unspecified`, or `Drilled` without a thickness of the wall. A finished slot is shorter
  than the drilled one by as much as it is narrower. The distributions of nominal sizes are fields of their own and need
  none of this.
- **13.6** The depth goes from the outer face of the first copper layer to that of the last, over the stack-up. A
  thickness of 0, and one in `FabricationData::assumed_layers`, is unknown. A through hole on a board whose stack-up lacks
  a thickness has the thickness that the source states: `FabricationData::thickness`, else `Board::thickness`. The latter
  does not count when it is exactly 1.6 mm, because readers put this value where their source has none, or when there are
  assumed layers, because it can be the sum with them. A hole with its centre in one of `Board::stack_regions` has the
  depth of that stack, between the outermost copper layers there that its span has. With fewer than two of them, or an
  unknown thickness between them, or areas that overlap and do not agree, it has none. Every other depth is unknown. The
  ratios divide the depth by the finished and by the nominal width.
- **13.7** Distances between holes are exact at nominal size: that of the centre lines of the two holes less both radii.
  The centre line of a slot joins the centres of its round ends. Pairs whose walls are at most 1 nm apart meet. They are in
  `meeting_pairs` and in no distance. Holes are compared only when their spans share a dielectric, so stacked vias are not,
  and back drills are left out. The centre of a slot is its middle.
- **13.8** `profile_clearance_um` goes from the wall to the outlines, `cutout_clearance_um` to the cut-outs, for holes with
  their centre on the board. A hole that touches or crosses an edge is counted (`holes_on_profile`, `holes_on_cutouts`)
  and has no distance. Curves have chords at most `StatisticsOptions::tolerance` away. Without cut-outs, and without an
  outline, there is no such distance.
- **13.9** The opening of a hole has the finished width `w` and length `l`: its area is `π w² / 4 + (l - w) w`, the room
  in it the area times the depth, and its wall `(π w + 2 (l - w))` times the depth. A fill does not count against the
  room. A sum holds the holes with known values. It is `None` when there are holes and none has one. A hole of
  unknown plating counts as an unknown one of both wall sums. The centre lines of slots are `l - w`, the same before and
  after plating. `rows` has the values by size, plating, span and use, with the slots of PV-STAT-3.3 together.
- **13.10** `density_per_cm2` is the number of holes over the area of the board (PV-STAT-1.1). `local_density` is the
  largest number of hole centres in a square window over the area of the board in that window, for each side in
  `DetailOptions::windows_mm`. The windows start at the lower left corner of the board and move by half their side. A window
  counts when the board fills at least `DetailOptions::window_board_percent` of it, as in PV-STAT-12. A size without
  such a window has no peak. Only holes with their centre on the board, or within 2 µm of its edge, count in both;
  `off_board` counts the others. Without an outline every hole counts, over the area of the whole window.
- **13.11** `unknown_finished`, `unknown_depth`, `unknown_plating`, `unknown_function` and `reach.unknown` count holes, not
  rows. The notes repeat them:

  | Code | What |
  | --- | --- |
  | `model.statistics.finished-size` | A plated hole whose finished size is not stated |
  | `model.statistics.hole-depth` | A hole without a known depth |
  | `model.statistics.hole-span` | A hole whose layers are not stated |
  | `model.statistics.hole-plating` | A hole whose plating is not stated |
  | `model.statistics.hole-function` | A hole whose use is not stated |
  | `model.statistics.no-drill` | A via without a drill diameter, which is no hole |
  | `model.statistics.no-outline` | No outline, so no distance to the edge and no mean density |
  | `model.statistics.hole-off-board` | A hole beside the board, in no density |
  | `model.statistics.window-board` | A size of window of which none holds enough board |

- **13.12** A back drill is a hole that the record calls so, or an unplated hole with the centre of a plated one of a
  smaller diameter, on a part of its layers. It widens a hole that is there already, so it counts in `back_drills` and has
  its rows in `classes` and `rows` with this use. It is in no other figure. The figures of the plated hole are those
  before back drilling.
