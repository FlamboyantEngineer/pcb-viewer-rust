# Statistics of via protection

`DetailedStatistics::protection`, or `Measurements::protection`, gives how vias are closed and which lie in pads.

Sources: `crates/ecad-model/src/statistics/protection.rs`. Tests: `crates/ecad-model/tests/statistics_protection.rs`.

## PV-STAT-16 Via protection and vias in pads

- **16.1** Vias are the `Via` objects, the holes that their record calls a via or a microvia, and the holes without a
  stated use whose protection or tenting is stated. A `Via` at the place of an equal hole of a pad is one via. Plated
  holes of `Board::holes` without any of it are `unidentified_holes` and in no other count.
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
  vias and its own do not count, nor does a pad that only the land of the via meets. A land that is artwork without a
  stated use may be its own: the via is then `undetermined`, unless it meets a pad too. When the via has another land of
  its own (PV-STAT-15.2), such a land is a pad, or that of another via. The lands of a side are unknown when it has copper
  artwork and no land at all on a board without pads, vias, tracks and zones; `count`, `both` and `exposed` need both
  sides. `exposed` are those that the artwork opens in full or in part on the side of a pad.
- **16.6** The fill of a via is its finished area times its depth (PV-STAT-13.5, 13.6), by `Plating::fill` and span. A
  plug has no stated depth and no volume.
- **16.7** The cap is the copper over the finished opening at both ends, without the copper beside it: its area is twice
  the opening, its volume that times `Plating::cap`. Sums hold the vias with known values, and `unknown` and
  `unknown_caps` count the others. They are `None` when no value is known, and when no via has a stated protection:
  silence is not the same as no fill.
- **16.8** `fill_mm3_per_cm2` is the known fill of the vias on the board over its area and `local_fill_mm3` its peak in
  the windows of PV-STAT-13.10, with the fill of a via at its centre. The notes are:

  | Code | What |
  | --- | --- |
  | `model.statistics.unidentified-hole` | A plated hole that may be a via |
  | `model.statistics.via-protection` | A via of which nothing is stated |
  | `model.statistics.no-mask` | A side without a solder mask layer |
  | `model.statistics.no-lands` | A side whose lands are unknown |
  | `model.statistics.land-function` | A via in a land without a stated use |
  | `model.statistics.fill-volume` | A filled via of unknown size or depth |
  | `model.statistics.plug-depth` | A plugged via, whose plug has no stated depth |
  | `model.statistics.fill-material` | The material of the fill is not stated |
  | `model.statistics.cap-thickness` | The thickness of the caps is not stated |
  | `model.statistics.window-board` | A size of window of which none holds enough board |
