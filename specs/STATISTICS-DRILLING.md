# Statistics of holes, slots and vias

`DetailedStatistics::drilling`, or `Measurements::drilling`, gives the holes of a board by kind, size, depth and place.

Sources: `crates/ecad-model/src/statistics/drilling.rs`, `back_drills.rs`, `holes.rs`, `coincident.rs` and `boxes.rs`.
Tests: `crates/ecad-model/tests/statistics/drilling.rs` and `back_drills.rs`.

A hole counts once, whatever number of objects describe it (PV-STAT-3.4). Its nominal size is the one that the source gives. The
records are those of `Board::fabrication` (`HoleRecord`).

## PV-STAT-13 Holes, slots and vias

- **13.1** `classes` counts round holes and slots by plating, span and use. The use is the one that the record states.
  Without it a `Via` is a via and the plated hole of a `Pad` takes a component lead. Any other hole has no known use:
  its size and place prove nothing, except for a back drill (13.12). The hole of a pad that a `Via` has too is one hole
  for a lead, and it counts as a via with the protection of that object in `via_reach` and in the other statistics of
  vias. A hole with no stated use counts as a via in `via_reach` and in the other statistics of vias when 16.1 says so:
  its protection or tenting is stated, or it ends inside the board. Its use in `classes` and `rows` stays unknown.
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
  thickness of 0, and one in `FabricationData::assumed_layers`, is unknown, and so is the depth past a dielectric that
  the stack-up leaves out (5.6). A through hole on a board whose stack-up lacks a thickness has the thickness that the
  source states: `FabricationData::thickness`, else `Board::thickness`. The latter does not count when it is exactly 1.6
  mm and the stack-up is not complete (19.7), because readers put this value where their source has none, or when there are assumed layers, because it can be
  the sum with them. A hole with its centre in one of `Board::stack_regions` has the depth of that stack, between the
  outermost copper layers there that its span has. A hole in one copper layer alone has the thickness of that. With fewer
  than two of the layers of a longer span, or an unknown thickness between them, or
  areas that overlap and do not agree, it has none. Every other depth is unknown. The ratios divide the depth by the
  finished and by the nominal width.
- **13.7** Distances between holes are exact at nominal size: that of the centre lines of the two holes less both radii.
  The centre line of a slot joins the centres of its round ends. Pairs whose walls are at most 1 nm apart, before the
  rounding of 7.14, meet. They are in `meeting_pairs` and in no distance. Holes are compared only when their spans share
  a dielectric, so stacked vias are not, and back drills are left out. The centre of a slot is its middle.
- **13.8** `profile_clearance_um` goes from the wall to the outlines, `cutout_clearance_um` to the cut-outs, for holes with
  their centre on the board, at nominal size. A hole that touches or crosses an edge is counted (`holes_on_profile`,
  `holes_on_cutouts`) and has no distance. Curves have chords at most `StatisticsOptions::tolerance` away. Without
  cut-outs, and without an outline, there is no such distance.
- **13.9** The opening of a hole has the finished width `w` and length `l`: its area is `π w² / 4 + (l - w) w`, the room
  in it the area times the depth, and its wall `(π w + 2 (l - w))` times the depth. A fill does not count against the
  room. The sums of room and walls have back drilled holes as they are after back drilling (13.20). A sum holds the
  holes with known values. It is `None` when there are holes and none has one, and when it is 0 beside an unknown one,
  as when the only known holes are drilled away. Room that several finished openings have in common, as of a counterbore
  and the hole in it or of slots that cross, counts once in the sum for the board. The rows have the whole room of each
  hole, and the sums of openings and walls too. What a hole has in common with a back drill, or with a hole that one
  widens, still counts in both, beyond what 13.20 counts once. A hole of unknown plating counts as an unknown one of
  both wall sums.
  The centre lines of slots are `l - w`, the same before and after plating. `rows` has the values by size, plating,
  span, use and depth (13.14), with the slots of PV-STAT-3.3 together. The middle one of them stands for the row, here
  as in the drill list.
- **13.10** `density_per_cm2` is the number of holes over the area of the board (PV-STAT-1.1). `local_density` is the
  largest number of hole centres in a square window over the area of the board in that window, for each side in
  `DetailOptions::windows_mm`, each once. The windows start at the lower left corner of the board and move by half their
  side. A window counts when the board fills at least `DetailOptions::window_board_percent` of it, as in PV-STAT-12. A
  size without such a window has no peak. Only holes with their centre on the board, or within 2 µm of its edge, count in both;
  `off_board` counts the others. Without an outline every hole counts, over the area of the whole window.
- **13.11** `unknown_finished`, `unknown_depth`, `unknown_plating`, `unknown_function` and `reach.unknown` count holes, not
  rows. The notes repeat them:

  | Code | What |
  | --- | --- |
  | `model.statistics.finished-size` | A plated hole whose finished size is not stated |
  | `model.statistics.drilled-size` | A hole whose size before plating is not known (13.15) |
  | `model.statistics.hole-depth` | A hole without a known depth |
  | `model.statistics.hole-span` | A hole whose layers are not stated |
  | `model.statistics.hole-plating` | A hole whose plating is not stated |
  | `model.statistics.hole-function` | A hole whose use is not stated |
  | `model.statistics.no-drill` | A via without a drill diameter, which is no hole |
  | `model.statistics.no-outline` | No outline, so no distance to the edge and no mean density |
  | `model.statistics.hole-off-board` | A hole beside the board, in no density |
  | `model.statistics.window-board` | A size of window of which none holds enough board |
  | `model.statistics.conflicting-diameter` | A hole whose objects give it different diameters |
  | `model.statistics.conflicting-plating` | A hole that one object has as plated and another as unplated |
  | `model.statistics.conflicting-protection` | A hole that its objects close in different ways |
  | `model.statistics.conflicting-function` | A hole whose objects state different uses |
  | `model.statistics.conflicting-net` | A hole whose objects have different nets |

- **13.12** A back drill is a hole that the record calls so, or an unplated hole with the centre of a plated one of a
  smaller diameter, within 3 µm, on a part of its layers. Round holes and slots are compared by their centres. An unnamed one
  with the same layers as the plated hole is no back drill but the same opening (PV-STAT-3.4). It widens a hole that is there
  already, so it counts in `back_drills` and has
  its rows in `classes` and `rows` with this use. It is in no other count and in no distance between holes or to an edge.
  Rows, depths and ratios give each of the two as its own record has it, so those of the plated hole are before back
  drilling. `back_drilled` has the finished geometry of both together.
- **13.13** `shared_holes` lists each hole that several objects describe, with all of them and what they contradict each other
  in. A fact comes from the objects that state it, so a guess of a reader contradicts nothing.
  - Diameter: the hole has the largest one. Finished sizes that differ by more than 4 µm, tool sizes that do, a finished size
    above that of the tool, and a size of an unknown kind that is neither are a contradiction. The finished size is then
    unknown. The diameter of an object without a record is a finished one, and gives way to a stated one.
  - Plating: plated and unplated. It is then unknown, and areas take the hole as plated. A finished size below that of the
    tool and a use that needs plating show it also where the objects contradict each other in these.
  - Protection: two objects that state different closures or different tenting. Every closure that one states counts, because
    the model cannot say that a hole is not closed, and the tenting is unknown. The hole stays a via (13.1).
  - Function: different stated uses. `Microvia` and `PressFit` go with `Via` and `Component`, which say less. The use is then
    unknown.
  - Net: different nets. The hole then has no known net anywhere. An object without a net contradicts nothing, and the hole
    has the net of the others.
- **13.14** Holes of different depth are different rows, and holes of unknown depth have a row of their own. The order of the
  board changes no row, distribution or sum.
- **13.15** `wall_clearance_um`, `profile_clearance_um` and `cutout_clearance_um` are at nominal size, and `*_basis` says what
  that size of the holes concerned is: `Finished`, `Drilled` or `Unspecified`. `bases` counts these for all holes.
  `finished_clearances` has the same distances between finished openings (13.5), and `drilled_clearances` between the holes
  before plating, which for plated ones are the outer boundaries of their barrels. The size before plating is the diameter
  when the basis is `Drilled`, or when it is beside a smaller finished one. Else it is the finished size, for a plated hole
  with twice `Plating::hole_wall`. Without that it is unknown (`unknown_drilled`), as for a hole of unknown plating. A hole
  of unknown size is in no distance of that boundary, and `HoleClearances::unknown` counts it. A distance between centres
  depends on no diameter.
- **13.20** `back_drilled` has one entry for each plated hole that back drills widen, with the owners of the hole and of
  the drills by the side they enter from. A drill enters from an end of the hole whose copper layer it removes. The
  source states the layers that it removes and not how far the tool goes. It counts up to the near face of the next
  copper layer that it leaves, where the barrel ends in 21.3 and 22.9 too. `least_depth_mm` is what its own layers take.
  So the depth is at best `Inferred` (`depth_basis`). `barrel_mm` goes from the outer face of the first layer that is
  left to that of the last. The plated wall is that of the finished hole over the barrel, and the enlarged wall that of
  the drills over their depth. At each depth the widest drill counts, and the ring where two widths meet is in no wall.
  The openings at the two ends are those of the widest drill there, or else of the finished hole. The room is that of
  the barrel and of the wider openings, so what both records share counts once. When one drill widens several plated
  holes at one place, one of them has the wider opening in its room and wall. What a drill has in common with a wider hole of
  its own (13.23) counts with that hole alone. A drill that removes all layers of a hole
  leaves a barrel of 0.
- **13.21** The barrel is unknown when the layers of the hole or of a drill are, when a drill reaches no end of the
  hole, when two drills meet and leave nothing between them, and when the stack-up does not give a depth that is needed.
  Nothing takes the figures before back drilling in its place. A drill of unknown or contradictory size leaves the opening,
  the room and the enlarged wall unknown, and one of unknown plating the enlarged wall. The notes are
  `model.statistics.back-drill-depth`, for a
  hole whose room is unknown, and `model.statistics.back-drill-hole`, for a back drill without a narrower plated hole at
  its centre. The latter is in `unmatched` and in no total.
- **13.22** The clearances of a back drill go from the wall of its opening to the nearest finished copper of any net on
  its layers, to the finished opening (13.5) of the nearest hole at another place that shares a dielectric with its depth,
  and to the edge of the board or of a cut-out. Of another back drilled hole only what is left of the barrel counts.
  `hole_clearance_basis` says what the diameter of that other hole is in the source. The clearances are 0 where the two
  touch, and `None` beyond `DetailOptions::reach_mm`. The rest of a land around the drill is copper that it touches. Each
  has a completeness (PV-STAT-7.10) that counts back drills. Unknown are drills of unknown layers or size in all three,
  layers of
  unknown copper, holes of unknown finished size that are within the reach at the size in the source, and all drills on a
  board without an outline.
- **13.23** All statistics take what back drills leave from one rule. A drill of known layers removes the wall and the
  lands on these. One of unknown layers leaves an unknown part: the barrel, its copper and its room are unknown, the hole
  has no ring (15.18), its joins and chains are uncertain (22.13, 20.10) and its clearances are undecided (14.17). A hole
  that the record calls a back drill is unplated, also where the record does not tell its plating. A wider hole of unknown
  plating over a plated one is taken as a back drill in `back_drilled`, whose basis is then `Assumed`, and is a matter of
  doubt in rings, joins, chains and clearances. What the reader took for its plating decides nothing. A wider unplated hole
  that takes all layers of a shorter plated one, and that no record names, is no back drill but a hole of its own. It leaves
  a barrel of 0 in `back_drilled`, and is
  not in its room.
- **13.24** `HoleRow::depth_provenance` and `DrillingStatistics::depth_provenance` say how depths are known, and with them
  the ratios, the room and the walls. A depth from the stack-up or from `FabricationData::thickness` is stated, one from
  `Board::thickness` inferred (19.7), and the span of the hole counts too (7.9). The weakest hole with a known depth decides,
  and in the total also `depth_basis` of what back drills leave. Holes of one depth are one row, however it is known.
