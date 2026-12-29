# Paste statistics

`Measurements::paste` (feature `statistics`) gives the apertures of the paste artwork on each side and what they cover of the
pads. The shared measures are in [STATISTICS.md](STATISTICS.md), PV-STAT-7.

Sources: `crates/ecad-model/src/statistics/paste.rs`, `artwork.rs` and `measure.rs`. Tests:
`crates/ecad-model/tests/statistics/paste.rs`.

## PV-STAT-24 Paste artwork and pad coverage

- **24.1** The paste artwork of a side is what is drawn on its paste layer with the apertures of the pads
  (`Pad::paste_polygons`), without overlaps. An aperture is a connected piece of it that has a part on the board, and counts
  whole. `aperture_count`, `aperture_areas_mm2` (PV-STAT-7.1) and `aperture_perimeter_mm` (7.3) are theirs.
- **24.2** `covered_mm2` is the paste on the face of the side (1.8): the board less open holes, with the mask that spans holes.
  `uncovered_mm2` is the rest of the face. The percentages are shares of the face.
- **24.3** `aperture_widths` has the widths of the apertures (7.5) and `min_spacing_um` the shortest way between two of them.
- **24.4** `pads` compares the apertures with the lands of the outer copper that are pads by PV-STAT-23.3, and with the
  graphics of the last kind below. The surface pads among them are those that paste can be missing on:
  - lands that the source calls surface mounted, ball grid or thermal (`LandRecord::function`)
  - without a function, a pad of the kind `Smd` without a hole
  - without a function, a graphic without a hole that passes its layer. The hole of a land is one that its centre lies in,
    or one with its own centre in the land, as for the nets (PV-STAT-22.4)
  - without a function, a graphic with the centres of several holes in it: a pad for heat with vias under it

  Leads in holes, contacts, test points, fiducials, half holes and mechanical lands are not. `pads.pads` lists every surface pad,
  and every other pad that has paste on it. `without_paste` counts the surface pads that no aperture overlaps.
  `apertures_per_pad` is the spread of the counts in the list, and `apertures_without_pad` counts the apertures that
  overlap no land. Overlaps of 0.000001 mm² or less are rounding.
- **24.5** The area of an aperture is shared out over the lands that it overlaps, in proportion to its area on each.
  `ratio_percent` is the area of the apertures that a pad gets so by the area of its copper as drawn, with holes.
  `overlap_percent` is the area of its copper under paste by the same. The spreads leave out pads without paste. Those of
  thermal pads are only of lands with the function `Thermal`. When no listed pad has a function the note `unknown-functions`
  says that thermal pads are not told apart.
- **24.6** `outside_pads_mm2` is the area of the apertures that lies on none of the lands of 24.4.
- **24.7** A side is `None`, with the note `no-paste`, when the source has neither a paste layer nor a pad with paste there. Its
  pads are not counted as pads without paste. `pads` is `None`, with the note `unknown-lands`, when the outer copper has
  graphics and no identified land. Without an outline the rest of the face and the percentages are `None`, with the note
  `no-outline`.
- **24.8** `aperture_widths` has a `completeness` (PV-STAT-7.10) that counts samples. Without an aperture there is no pair.
- **24.9** `Measurements::paste_surfaces` gives `covered_mm2` and `uncovered_mm2` of 24.2 alone, with the notes on objects of
  the paste layers that have no area. It looks at no aperture and no pad.
