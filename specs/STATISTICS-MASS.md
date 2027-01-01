# Board statistics: material quantities and mass

`Measurements::mass` and `DetailedStatistics::mass` give the volume, mass, centre, inertia and heat capacity of the bare
finished board, by layer, by material and as a whole, with its silkscreen and surface finish (`finished`) and without. The
areas are those of [STATISTICS.md](STATISTICS.md).

Sources: `crates/ecad-model/src/statistics/mass.rs`, `inside.rs`, `plating.rs` and `solids.rs`, the moments in `area.rs`.
Tests: `crates/ecad-model/tests/statistics/mass.rs` and those in `solids.rs`.

## PV-STAT-21 Material quantities and mass

- **21.1** Each layer of the stack-up is a prism: its finished area times its thickness. The area of copper is that of
  PV-STAT-1.2 to 1.5. That of a dielectric, a bonding film or a stiffener is the board less the holes and plated edges
  that pass it. That of a solder mask is PV-STAT-2.1 and 2.3, and that of a coverlay is the same where a solder mask layer
  has its openings. A mask has its thickness everywhere: what lies in the step beside a track does not count. An area with
  a stack of its own counts with its own layers, in rows with `stack_region`, and the stack of the board counts with the
  rest, so each place counts once, also without an outline. Of areas that overlap the first one has the place. A
  thickness that the reader filled in (`FabricationData::assumed_layers`) is unknown.
- **21.2** The body of the board is its copper, dielectrics, bonding films, stiffeners, solder mask and coverlay, with what
  closes its holes. The totals of the body are the structural subtotal: `volume_mm3`, `whole`, `heat_capacity_j_k`, the
  known parts of these, and the shares. Silkscreen and surface finish are not in it, as in PV-STAT-5.1. They have a row with
  their area, a volume where the source has their thickness, and count in 21.10. Solder paste is not on a bare board: it has
  no row and lifts nothing.
- **21.3** Copper outside the layers is in `interconnects`, by kind:
  - The wall of a plated hole lies around the finished hole and takes the place of laminate. Its thickness is
    `Plating::hole_wall`, or half the difference of two stated diameters. It is what lies between the hole before
    plating (13.15) and the finished opening (13.5), so a hole of which one of these is unknown has an unknown wall: one
    with the basis `Unspecified`, with diameters that contradict each other, or with two that are equal. In a copper layer only the part of the
    wall that is not copper of the layer already counts, so that no copper counts twice. Only what is on the board
    counts. A wider unplated hole at the same centre is a back drill (22.1). It takes the wall on the layers of its span
    and between them and the next, so that the wall ends at the last copper layer that it reaches (13.20). It cuts the
    laminate to the same depth. When nothing says whether a hole is plated (22.1) its copper is unknown, and so is that of a
    hole whose layers are unknown (13.2).
  - A cap lies inside the finished hole, flush with the outer face of the copper at each end, with the thickness
    `Plating::cap`. That copper is then not in the layer. Its volume is unknown when the hole is not deep enough for it
    (16.7).
  - A filled hole is filled between its caps, or from face to face. A plug has no known depth, and so no known volume.
  - Copper on a plated edge lies inside the outline as a band of its thickness. Over a part of a contour the band has
    round ends. The two ends of that part have to lie within 10 µm of the contour, and the tolerance of the areas for
    its chords. The edge has no place where an end lies further away, where the contour passes an end twice, and where
    the part has no length.
  - Vias are through, blind, buried or micro as `Board::via_kind` has it. The holes of pads are component holes. A hole
    of artwork is what its record says, a via by PV-STAT-16.1, and else `other_hole`. A hole that a pad and a via share
    is a component hole. Microvias are those of 13.3.
- **21.4** The space beside the copper of a layer that has a dielectric, film or stiffener on both faces is not empty: what
  is pressed onto it flows in. Its volume is the drilled board less the copper, times the thickness of the copper. The
  thicknesses of a stack-up are those of the finished layers, so this volume comes on top of the dielectrics. It has a row
  of its own, `gap_fill`. Beside a bonding film it is that film. Beside a prepreg it is resin whose share and figures no
  source gives, so its density is unknown.
- **21.5** A density is `MaterialProperties::density_g_cm3` of the layer. Copper without one has the constant of copper,
  8.96 g/cm³, and so has all plated copper: its material is specified, only its figure is not. With
  `DetailOptions::typical_materials`, which is off by default, a material without a density gets that of
  `StackEntry::known_material`, and `gap_fill` that of the prepreg beside it. `density_source` marks such figures as
  `typical`, and `is_estimated` a result with one. A surface finish has a rule of its own (21.17). A specific heat is one that the source gives by its own name in
  `MaterialProperties::other`, with `specificheat` in the name and a value in J/(g·K), J/(kg·K) or kJ/(kg·K), where °C can
  stand for K. A number without a unit is not used, nor is one with a separator, such as `1,100`, which can mean two
  values. Copper without one has 0.385 J/(g·K). There are no published
  specific heats to fall back on.
- **21.6** `volume_mm3` and `whole` are known only when every part of the body is: `whole` needs all volumes and
  densities. `known_volume_mm3` and `known` always have the sum of the known parts. `MassTotals::known_is_estimated`
  records a typical density or nominal finish thickness used in that mass even when the total is incomplete. `without_density` and
  `without_specific_heat` have the volume of the parts that lack one, and its share of `known_volume_mm3`. A part of
  unknown volume is in neither. `MaterialMass::area_mm2` is the area of the layers of the material, and `None` when that
  of one is unknown.
- **21.7** The mass over the area is that of the board over the area inside its outlines (PV-STAT-1.1). The shares of the
  mass are those of all copper, and of dielectrics, bonding films and `gap_fill`; solder mask, coverlay, stiffeners and what
  fills holes are the rest. Both and the heat capacity need the mass of the whole board. `known_heat_capacity_j_k` is that
  of the parts of which all figures are known.
- **21.8** X and Y are those of the board. Heights are over the middle of the structural layers of the board, positive
  toward the top. An area with a stack of its own has the heights of `StackRegion::top`. The inertia is about the centre of
  mass: `moments_g_mm2` about X, Y and Z, `products_g_mm2` the elements xy, xz and yz of the tensor, and the principal
  moments from the smallest up with the direction cosines of their axes. The largest part of the first two axes is
  positive, and the third follows from them by the right hand. The integrals are exact for the polygons of the areas.
  A coating lies at its height in the stack-up everywhere. The height of one that lies on a coating of unknown thickness is
  unknown.
- **21.9** What is unknown, and why. Each has a note `model.statistics.<code>`:

  | Code | What is unknown |
  | --- | --- |
  | `stack-up` | All volumes: the source has no stack-up. The usual one that `Board::stack` makes up gives no quantities |
  | `copper-layer` | The total: a copper layer is not in the stack-up |
  | `thickness` | The volume of a layer whose thickness the source does not give. The centre and the inertia are unknown too, unless it is a coating |
  | `outline` | The areas of all layers but copper |
  | `layer-area` | The area of a coating without artwork |
  | `hole-wall` | The copper in plated holes, or in those that may be plated, with their number |
  | `edge-plating`, `cap`, `fill`, `plug` | The volume of these, with their number |
  | `density`, `specific-heat` | The mass or the heat capacity of a part |
  | `gap-fill` | The mass of what lies beside inner copper |
  | `coating` | Totals of `finished`: silkscreen, finish or a solder mask outside the stack-up lacks a figure |
  | `missing-dielectric` | The volume of the board: the stack-up leaves out a dielectric (21.16) |
  | `wall-finish` | The finish in plated holes and on plated edges that may have some (21.14, 21.15) |
  | `thin-films` | Nothing: silkscreen and finish are in `finished` only |

  What PV-STAT-1.6 lists is missing in the areas here too.
- **21.10** `finished` has the totals of the finished board: the structural subtotal with silkscreen and surface finish.
  `legend` and `surface_finish` have each of the two by itself, and are `None` when the board has none. The finish lies on
  the exposed copper of PV-STAT-2.2, outside its outer face, at the height that the copper has in each area with a stack of
  its own. An area in which no more than a hair of 4 nm of it lies needs no height. There is none over an open hole, also with `StatisticsOptions::subtract_holes` off. Its density and specific heat
  are those of `FabricationData::finishes`, and 21.17 where that has no density. `plated_finish` has the finish on the walls of
  holes and on plated edges (21.14, 21.15), which counts in `finished` too and is in no row of a layer.
- **21.11** A total of `finished` is `None` when one part that is on the board lacks a figure that it needs, and
  `known_volume_mm3`, `known` and `known_heat_capacity_j_k` still have the sum of the known parts. A coating is on the board
  when
  - the source names its finish, for one side or in `Board::finish`. `None` and bare copper name none; OSP is a film.
  - its silkscreen has ink on the board, or a text that is not in the areas (PV-STAT-1.6), also when the stack-up does not
    list it.
  - its solder mask is a layer of the source, also when the stack-up does not list it. The structural subtotal is then
    without it.

  A coating that the source does not mention, or that covers nothing, is not missing. `provenance` tells how `whole` is
  known: assumed with a typical density, or with a hole whose plating or span is the usual one, and inferred with holes
  whose plating or span the reader inferred. A span that 13.2 takes as known is stated, and a plating that only the use
  or the finished size of a hole shows is inferred. A depth that stands in for unknown heights counts too (13.24).
- **21.12** `missing` lists each part that lacks figures, the coatings among them, with its layer and what it lacks: its
  area, thickness, volume, density or specific heat. An empty layer is not in it. It is not empty when a total of `finished`
  is `None`, unless the board has no outline or nothing on it.
- **21.13** The fill and the caps of a hole are those of PV-STAT-16.6 to 16.10, for all holes and not only for vias, and only
  what is on the board. The volume of a fill is unknown here when it is there: without a finished size, a depth, or the
  thickness of a cap. The solid parts of a board and the room in its open holes together are the volume inside its
  outlines, also with back drills.
- **21.14** The finish is plated or dipped after the solder mask, so it covers the copper wall of a hole that is open then.
  It has the thickness that the source gives for the finish, lies inside the finished opening and goes from end to end of
  the barrel, as back drills leave it (13.20).
  - Closed is a filled hole, and an end with a cap, a cover or a plug, one that the mask covers by its artwork, and one that
    lies inside the board. Where a side has no artwork of a mask, `HoleRecord::tented` tells it, and else it is unknown. An
    end that a back drill made is open. A hole of which all ends are closed has no finish inside.
  - A hole with one open end has finish on the whole wall. It is that of the side of the open end. With two open ends, or one
    that may be, the finish is known only when both sides have the same one.
  - The finish is unknown with a plug at one end and the other end open, with an unknown opening, plating or depth,
    without a thickness of the finish, and on a board without a stack-up. Then the totals of `plated_finish` and of
    `finished` are `None`, `missing` has a `SurfaceFinish` that lacks its volume, and the note is `wall-finish`.
  - A side for which the source names no finish, or bare copper, gives none.
- **21.15** A plated edge has the same finish as a band outside the outline, over the thickness of the stack that it bounds
  there. A solder mask does not cover it. An edge from the top to the bottom needs the same finish on both sides.
- **21.16** A stack-up that leaves out a dielectric (5.6) gives no volume and no mass of the board, and no heights.
  `missing` has a `Dielectric` without a thickness for it. Layers of known thickness have their volumes all the same.
- **21.17** A finish without a density in `FabricationData::finishes` gets that of its kind, `SurfaceFinish::known_material`
  (PV-BOARD-11.14), also with `typical_materials` off. `density_source` is then `typical` and the `provenance` of a total
  of `finished` with it is assumed. The structural subtotal and `is_estimated` do not change. A finish of a kind without a
  figure lacks its density. Nothing stands in for a specific heat that the source does not give.
- **21.18** A finish that is known by its name only has a density and no mass, because its thickness is unknown. With
  `DetailOptions::nominal_finish_thickness`, which is off by default, it gets `SurfaceFinish::nominal_thickness`
  (PV-BOARD-11.15), on the exposed copper and on walls. `has_nominal_thickness` of its row then tells it, and the totals with it are
  assumed, also where the density is stated. A stated thickness always wins.

## Checked with

Six KiCad demo boards of two and four layers. The areas of the copper are those of `BoardStatistics`. None of the files
states a density or a plating. With both filled in and `typical_materials` on, the boards of 1.6 mm have 0.30 to 0.33 g/cm².
