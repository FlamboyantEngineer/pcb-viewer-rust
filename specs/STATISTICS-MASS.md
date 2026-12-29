# Board statistics: material quantities and mass

`Measurements::mass` and `DetailedStatistics::mass` give the volume, mass, centre, inertia and heat capacity of the bare
finished board, by layer, by material and as a whole. The areas are those of [STATISTICS.md](STATISTICS.md).

Sources: `crates/ecad-model/src/statistics/mass.rs`, `plating.rs` and `solids.rs`, the moments of areas in `area.rs`.
Tests: `crates/ecad-model/tests/statistics_mass.rs` and those in `solids.rs`.

## PV-STAT-21 Material quantities and mass

- **21.1** Each layer of the stack-up is a prism: its finished area times its thickness. The area of copper is that of
  PV-STAT-1.2 to 1.5. That of a dielectric, a bonding film or a stiffener is the board less the holes and plated edges
  that pass it. That of a solder mask is PV-STAT-2.1 and 2.3, and that of a coverlay is the same where a solder mask layer
  has its openings. A mask has its thickness everywhere: what lies in the step beside a track does not count. An area with
  a stack of its own counts with its own layers, in rows with `stack_region`, and the stack of the board counts with the
  rest. A thickness that the reader filled in (`FabricationData::assumed_layers`) is unknown.
- **21.2** The body of the board is its copper, dielectrics, bonding films, stiffeners, solder mask and coverlay, with what
  closes its holes. Silkscreen and surface finish have a row with their area, and a volume where the source has their
  thickness, but are in no total, as in PV-STAT-5.1. Solder paste is not on a bare board and has no row.
- **21.3** Copper outside the layers is in `interconnects`, by kind:
  - The wall of a plated hole lies around the finished hole and takes the place of laminate. Its thickness is
    `Plating::hole_wall`. The diameter of a hole is that of the finished hole, unless its `HoleRecord` says that it is the
    tool or has a smaller finished diameter: then the wall lies inside it, and half the difference of two stated diameters
    is its thickness. In a copper layer only the part of the wall that is not copper of the layer already counts, so that
    no copper counts twice. Only what is on the board counts. A wider unplated hole at the same centre is a back drill
    (22.1). It takes the wall on the layers of its span and between them and the next, so that the wall ends at the last
    copper layer that it reaches. When nothing says whether a hole is plated (22.1) its copper is unknown.
  - A cap lies inside the finished hole, flush with the outer face of the copper at each end, with the thickness
    `Plating::cap`. That copper is then not in the layer.
  - A filled hole is filled between its caps, or from face to face. A plug has no known depth, and so no known volume.
  - Copper on a plated edge lies inside the outline as a band of its thickness. Over a part of a contour the band has round
    ends. The two ends of that part have to lie within 10 µm of the contour.
  - Vias are through, blind, buried or micro as `Board::via_kind` has it. The holes of pads are component holes. A hole of
    artwork is what its record says, a via when it ends inside the board, and else `other_hole`.
- **21.4** The space beside the copper of a layer that has a dielectric, film or stiffener on both faces is not empty: what
  is pressed onto it flows in. Its volume is the drilled board less the copper, times the thickness of the copper. The
  thicknesses of a stack-up are those of the finished layers, so this volume comes on top of the dielectrics. It has a row
  of its own, `gap_fill`. Beside a bonding film it is that film. Beside a prepreg it is resin whose share and figures no
  source gives, so its density is unknown.
- **21.5** A density is `MaterialProperties::density_g_cm3` of the layer. Copper without one has the constant of copper,
  8.96 g/cm³, and so has all plated copper: its material is specified, only its figure is not. With
  `DetailOptions::typical_materials`, which is off by default, a material without a density gets that of
  `StackEntry::known_material`, and `gap_fill` that of the prepreg beside it. `density_source` marks such figures as
  `typical`, and `is_estimated` a result with one. A specific heat is one that the source gives by its own name in
  `MaterialProperties::other`, with `specificheat` in the name and a value in J/(g·K), J/(kg·K) or kJ/(kg·K), where °C can
  stand for K. A number without a unit is not used. Copper without one has 0.385 J/(g·K). There are no published
  specific heats to fall back on.
- **21.6** `volume_mm3` and `whole` are known only when every part of the body is: `whole` needs all volumes and
  densities. `known_volume_mm3` and `known` always have the sum of the known parts. `without_density` and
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
  | `thin-films` | Nothing: it says that silkscreen or surface finish are in no total |

  What PV-STAT-1.6 lists is missing in the areas here too.

## Checked with

Six KiCad demo boards of two and four layers. The areas of the copper are those of `BoardStatistics`. None of the files states
a density or a plating. With both filled in and `typical_materials` on, the boards of 1.6 mm have 0.30 to 0.33 g/cm².
