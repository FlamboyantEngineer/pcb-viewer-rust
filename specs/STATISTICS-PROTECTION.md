# Statistics of via protection

`DetailedStatistics::protection`, or `Measurements::protection`, gives how vias are closed and which lie in pads.

Sources: `crates/ecad-model/src/statistics/protection.rs` and `inside.rs`. Tests:
`crates/ecad-model/tests/statistics/protection.rs`.

## PV-STAT-16 Via protection and vias in pads

- **16.1** Vias are the `Via` objects, the holes that their record calls a via or a microvia, and of the holes without a
  stated use those whose protection or tenting is stated, and those that end inside the board. Such a blind or buried
  hole has a known span, is not known to be unplated and is no back drill. A `Via` at the place of an equal hole of a
  pad is one via. Plated holes of `Board::holes` without any of it are `unidentified_holes` and in no other count.
- **16.2** What closes a via is `ViaProtection`, with the sides or ends that it has. Filled and capped vias are so on both
  sides. The mask over a via is stated by `Via::mask` where the via reaches the side and the board has a solder mask
  there, and by `HoleRecord::tented` for a hole. A via is `open` on a side where the mask is stated to be open and nothing
  is stated to close the hole: no fill, no cap, and no plug or cover on that side. It is `tented` where the mask is stated
  to cover it. A via can be in several counts. It is `unspecified` when the source states no protection and no mask on
  either side. `Via::mask` is what a reader found after the rules and defaults of the design.
- **16.3** `hole_artwork` compares the holes of vias, at nominal size, with the openings of the solder mask (PV-STAT-2.1)
  on each side that they reach: covered with at most 0.1 % of the area open, exposed with at most 0.1 % covered, else
  partial. `land_artwork` does the same with the land of the via together with its hole. The land of a hole is the one
  with the function `Via` within 2 µm of its centre. A via without a known land is not in it.
- **16.4** A via is conflicting when it is tented or covered on a side where the artwork opens the hole in full or in
  part; when it is stated to be open, without a cover on that side, where the artwork covers all of it; or when it is
  capped and neither filled nor plugged. A tented via under the opening of a pad is one of them: the tent will not be
  made.
- **16.5** A via is in a pad when more than 0.1 % of its hole lies in a land of an outer layer that it reaches. Lands of
  vias (23.3) and its own do not count, nor does a pad that only the land of the via meets. A land that is artwork
  without a stated use may be its own: the via is then `undetermined`, unless it meets a pad too. When the via has
  another land of its own (PV-STAT-15.2), such a land is a pad, or that of another via; where 23.3 cannot tell which, the
  via is `undetermined`. The lands of a side are unknown when it has copper artwork and no land at all on a board without
  pads, vias, tracks and zones; `count`, `both` and `exposed` need both sides. `exposed` are those that the artwork opens in full or in part on the side of a pad.
- **16.6** The fill of a via is its finished area times its depth (PV-STAT-13.5, 13.6) less the thickness of its caps, by
  `Plating::fill` and span. A plug has no stated depth and no volume.
- **16.7** The cap is the copper that closes the finished opening at both ends, without the copper beside it: its area
  is twice the opening, its volume that times `Plating::cap`. It lies inside the hole, flush with the outer face of the
  copper (21.3), so it takes its thickness from the depth of the fill at each end. Caps that are together thicker than the
  hole is deep cannot be there: their volume is unknown, and so is that of the fill. Sums hold the vias with known values,
  and `unknown` and `unknown_caps` count the others. They are `None` when no value is known, and when no via has a stated
  protection: silence is not the same as no fill.
- **16.8** `fill_mm3_per_cm2` is the known fill of the vias on the board over its area and `local_fill_mm3` its peak in
  the windows of PV-STAT-13.10, with the fill of a via at its centre. The notes are:

  | Code | What |
  | --- | --- |
  | `model.statistics.unidentified-hole` | A plated hole that may be a via |
  | `model.statistics.via-protection` | A via of which nothing is stated |
  | `model.statistics.no-mask` | A side without a solder mask layer |
  | `model.statistics.no-lands` | A side whose lands are unknown |
  | `model.statistics.land-function` | A via in a land without a stated use |
  | `model.statistics.fill-volume` | A filled via of unknown size or depth, or with caps of unknown thickness |
  | `model.statistics.plug-depth` | A plugged via, whose plug has no stated depth |
  | `model.statistics.fill-material` | The material of the fill is not stated |
  | `model.statistics.cap-thickness` | The thickness of the caps is not stated, or is more than a via has room for |
  | `model.statistics.window-board` | A size of window of which none holds enough board |

- **16.9** `capacity_mm3` is the room in a finished bore over its whole depth, before anything is in it, for the vias
  that are filled, capped or plugged, and for those of each row of `fills`. In a filled via it is the fill and the caps
  together. In one with caps and no fill `residual_void_mm3` is what the caps leave open, and in a plugged one that is
  unknown. A filled via has none. When a filled via has caps of an unknown thickness its room is known and its fill is
  not: it lies between 0 and the room. `HolesToPlug::volume_mm3` (4.3) is a room too, at the size of the source and
  before back drilling.
- **16.10** What is stated of a back drilled via is true of the barrel that is left (13.20). The fill ends with the
  barrel, and an end that a drill cut away has no cap. The wider opening is open, unless the back drill itself is stated
  to be filled. Of a barrel that is drilled away whole the room and the fill are 0, also where its size is unknown.
- **16.11** `depth_provenance` of `ProtectionStatistics` and of each row of `fills` says how the depths behind the room, the
  fill and the residual void are known, as in 13.24: that of the weakest via whose room is known. What is left of a back
  drilled via is at best inferred.
- **16.12** A field of vias whose openings are one piece takes time in proportion to their number: a hole is compared only
  with the openings near it.
