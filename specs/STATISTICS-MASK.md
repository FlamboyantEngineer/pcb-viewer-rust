# Solder mask statistics

`Measurements::mask` (feature `statistics`) gives the openings, webs and coverage of the solder mask on each side. The
shared measures are in [STATISTICS.md](STATISTICS.md), PV-STAT-7.

Sources: `crates/ecad-model/src/statistics/mask.rs`, `artwork.rs` and `measure.rs`. Tests:
`crates/ecad-model/tests/statistics/mask.rs`.

## PV-STAT-17 Solder mask openings, webs and coverage

- **17.1** The openings of a side are the artwork of PV-STAT-2.1, turned round for a layer of
  `StatisticsOptions::inverted`, inside the board. Of one that crosses the profile, the part on the board counts. Drilled
  holes are not taken out of openings. An opening is one connected piece: artwork that overlaps or shares an edge is one.
  Without an outline all artwork counts.
- **17.2** `opening_count`, `opening_area_mm2`, `opening_areas_mm2` (PV-STAT-7.1) and `opening_perimeter_mm` (7.3) are those
  of these pieces. Where an opening is cut by the profile, the cut is part of its perimeter.
- **17.3** `opening_widths` has the widths of the openings (7.5): the spread and the intervals from samples every
  `DetailOptions::sample_mm`, whose weights are lengths of boundary, and the narrowest place of all. Widths above
  `DetailOptions::reach_mm` are left out. Every width and distance is rounded as in 7.14.
- **17.4** `web_widths` has the widths of the mask between two openings or two edges of one (7.5, gaps). The gap has mask
  over its whole width: where the profile, a cut-out, an area without mask (2.7) or an unplated hole that is not closed
  lies between, there is no web. The narrowest web is also looked for as the shortest way between two separate openings. It
  counts when it runs over mask alone, wherever between the two a cut-out or hole lies.
- **17.5** `min_opening_to_profile_um` is the shortest way from an opening to an edge of the board or of a cut-out, and 0 where
  an opening reaches it. `min_mask_to_profile_um` is the same from the finished mask. It is 0 unless openings run along the
  whole profile. Where an area with a stack of its own begins the board goes on, so its border is no edge.
- **17.6** The areas of a side, all less the drilled holes that open the outer copper (1.4):
  - `exposed_copper_mm2`: finished copper in the openings and in areas without mask (2.2, 2.7)
  - `exposed_substrate_mm2`: the board there without copper
  - `mask_over_copper_mm2`: the other finished copper
  - `mask_over_substrate_mm2`: the mask on the board without copper
  - `mask_over_holes_mm2`: the mask over the mouths of drilled holes (2.3)

  Together with the holes that no mask spans they are the area of the board. With
  `StatisticsOptions::subtract_holes` off, holes count as board and the last one is 0. Where edges of mask and copper lie on
  each other, rounding can leave some 0.001 mm² of substrate.
- **17.7** `pads` sorts the lands of the outer copper that are pads by PV-STAT-23.3. An opening shows a land when the
  two overlap by more than a strip as wide as `StatisticsOptions::tolerance` (1 µm) along the edge of the land. By the
  same strip:
  - `copper_defined`: the land lies wholly in its openings, also where the two are equal
  - `mask_defined`: otherwise, when its openings lie wholly on the land
  - `mixed`: any other land with an opening
  - `unclassified`: no opening shows the land

  Lands and openings are compared as drawn, also beyond the edge of the board, so a pad over the edge is sorted by the
  opening that goes around it. A land that shows in no opening on the board is `unclassified`. A mask of
  `StatisticsOptions::inverted` has no openings beyond the board: there both end at the profile, and no edge on the
  profile counts in 17.8.

  Only the land itself counts, not a zone or track on it. `against_source` counts those that the source calls the other way
  round (`LandRecord::definition`). `openings_without_land` counts the openings that show no identified land, a via's
  included. `pads` is `None` with the note `unknown-lands` when the outer copper has graphics and
  no identified land on a board without pads, vias, tracks and zones.
- **17.8** `expansion` is measured outwards from the edges of the pads of 17.7 to the edges of their openings. For the
  parts of the edge of a pad that lie in its openings it is the distance to the nearest edge of them, above 0. For the
  parts of the edge of its openings that lie on the pad it is the distance to the nearest edge of the pad, below 0. An
  even margin so has one value, at corners too. It is taken at the ends and the middle of each edge and every
  `sample_mm`. `min_um` and `max_um` are the extremes of all pads; `median_um` is the median over the pads of the median of
  each. A pad without an opening has none.
- **17.9** `min_unrelated_copper_um` is the shortest way from an opening to finished copper that does not belong in it:
  - Where lands with nets are in the opening: copper of other nets, and copper without a net that the opening does not show.
  - Otherwise: copper of any net that the opening does not show at all, and connected pieces of copper without a net that it
    does not show. The note `unknown-nets` counts these openings.

  It is 0, at a place in the largest overlap, where an opening shows copper of another net than its lands have.
- **17.10** `opening_windows` and `exposed_copper_windows` have one entry for each size of `DetailOptions::windows_mm`.
  The windows are squares side by side from the lower left corner of the box around the board (7.6), and the same ones
  count as in PV-STAT-12.1, by `DetailOptions::window_board_percent`. `percent` is the covered area in a window by the
  area of the board in it that has the outer copper layer (1.7), with drilled holes counted as board. It is `None` in a
  window that does not count, and without board that has the layer. The mean and the extremes are those of the windows
  with a value. The mean does not weigh the windows. The places of an extreme are two corners of its window. The notes
  on sizes are those of PV-STAT-12.10, each once for both sides.
- **17.11** A side without solder mask in the source is `None`, with the note `no-mask`. A side with a mask layer and
  nothing on it has 0 openings. Without an outline the areas of 17.6 other than those of copper, the distances of 17.5 and
  the windows are unknown, with the note `no-outline`. A mask that is drawn the other way round is `None` then, with
  `inverted-layer`. The codes of 1.6 apply to the mask layer too.
- **17.12** `opening_widths` and `web_widths` have a `completeness` (PV-STAT-7.10) that counts samples. The shortest way of
  17.4 between two openings has no reach. When it is above the reach it is `Exact` only if no opening can have a web
  between two of its own edges; else it stands beside a `LowerBound`. One opening that does not turn back towards itself
  (14.15) has no pair.
- **17.13** The openings of many lands can be one piece. A land, and the copper of a net, is compared only with the parts of
  an opening that are near it, as in 16.12, so the time grows with the number of lands and not with its square.
