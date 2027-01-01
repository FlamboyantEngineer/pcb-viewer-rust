# Statistics of the board profile

`Measurements::profile` gives the sizes, contours, corners, necks and centre of a finished board.

Sources: `crates/ecad-model/src/statistics/profile.rs`. Tests: `crates/ecad-model/tests/statistics/profile.rs`.

## PV-STAT-10 Board profile, cut-outs and dimensions

- **10.1** Contours are those of the finished board of PV-STAT-1.1, before drilling. An external contour is the edge around
  one connected piece, also of a piece that lies in a cut-out of another. An internal cut-out is a contour inside a piece.
  A cut-out over the edge (a notch) belongs to the external contour. Drilled holes and slots are no contours.
- **10.2** `width_mm`, `height_mm` and `bounding_mm2` are those of the upright box around all pieces, with the true extent
  of arcs. `gross_mm2` is the area inside the external contours, `cutout_mm2` that less the area of the board, so board
  inside a cut-out is not cut out. `bounding_fill_percent` is the gross area over the box.
- **10.3** `minimum_rectangle` has the smallest area of all rectangles around the board, and one of its sides lies on the
  convex hull. `width_mm` is its longer side. `orientation_deg` is the direction of that side, counter-clockwise from the
  X axis, from 0 up to and without 180, and for a square without 90. Arcs count with their true extent. Of several
  rectangles whose sides differ by less than 0.1 µm, or on a finished board of 10.5 by less than its chords do, the one that
  is turned least counts, so a disc is not turned.
- **10.4** `straight_edges` and `arcs` count the outlines and cut-outs as drawn. Lines that go on in one direction, and arcs
  that go on around one centre, are one: a circle is one arc. Pieces up to 1 µm long count as nothing. A curve that is
  drawn as short lines is not turned into an arc. Four or more lines of one length that turn by one angle of up to 20°
  give the note `model.statistics.chorded-curve`.
- **10.5** The lengths are those of the contours as drawn, with the true length of arcs. Where contours cross, repeat each
  other or lie off the board, the finished board has other contours than were drawn. The lengths, the box and the hull are then
  those of the finished board, with chords of `StatisticsOptions::tolerance`, and the note is
  `model.statistics.crossing-contours`.
- **10.6** The corner radii are the smallest radii of arcs. An arc that bends into the board, such as the corner of a
  cut-out or of a recess, is internal, and one that bends around the board is external. Corners without a radius, where the
  direction turns by more than 10°, are counted beside them in `sharp_internal_corners` and `sharp_external_corners`, and
  no radius of 0 stands for them.
- **10.7** `minimum_neck_mm` is the shortest way across the board between two places of its boundary that face each other
  (PV-STAT-7.5), including the webs beside cut-outs. Corners that point into the board count as well: from there the way
  goes to the nearest place of another edge or corner, where it is a shortest one at both ends. So the web beside a notch
  counts from its corner at right angles to its side, at any angle of the board. Samples lie
  `DetailOptions::sample_mm` apart, so a neck between two curves can come out larger by the square of that step over the
  radius. A board without a neck has its full width here. On a board that tapers it is the way between the two sides at
  the narrow end, where the circle of PV-STAT-7.5 touches them and the end, so it is longer than the end. A board where no two
  sides face each other, such as a triangle, has none, and the note `model.statistics.no-neck`.
- **10.8** `minimum_cutout_spacing_mm` and `minimum_cutout_to_edge_mm` are the shortest distances (PV-STAT-7.4) between two
  internal cut-outs, and from one to the external contour, of the same piece. They are `None` without such a pair.
  `centroid` is the centre of area of the board less its cut-outs.
- **10.9** `through_opening_mm2` is the area of the holes and slots that pass all copper layers there are at their place, at the
  size of the drill, before plating and filling. In a part of the board with a stack of its own those are the layers of that
  part. Holes that overlap count once, and only as far as they lie on the board. `substrate_mm2`
  is the area of the board less that. Blind and buried holes open nothing. Neither depends on `subtract_holes`.
- **10.10** Without a closed outline every figure is `None`, with the note `model.statistics.no-outline`.
