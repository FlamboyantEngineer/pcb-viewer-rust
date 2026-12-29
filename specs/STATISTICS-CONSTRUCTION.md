# Statistics of the stack-up

`Measurements::construction` counts the layers of the stack-up and gives their thickness, symmetry and data.

Sources: `crates/ecad-model/src/statistics/construction.rs`. Tests: `crates/ecad-model/tests/statistics_construction.rs`.

## PV-STAT-19 Stack-up thickness and symmetry

- **19.1** The figures are those of `Board::stackup` as the source has it. `ConstructionStatistics::copper_layers` is that of the
  board and known without a stack-up. When the stack-up has another number, the note is `model.statistics.stackup-copper`.
- **19.2** Without a stack-up `stack` is `None` (`model.statistics.no-stackup`). The usual build that `Board::stack` makes up
  gives no figure. Only its layers are counted, as assumed (19.9).
- **19.3** Dielectric layers are those of the material `Dielectric`: cores, prepregs and those that are called neither.
  Prepregs that follow each other are one prepreg region. `specified_plies` adds up the plies that
  `MaterialProperties::construction` states: glass styles of three to five digits joined by `/`, `+` or `,`, each with a
  number before `-`, `x` or `*`, or else once. `2-7628/2116` is three plies. A single style without a number, and any
  other text, states none. Layers without stated plies are counted in `dielectrics_without_plies`, and the sum is `None`
  when all are.
- **19.4** Materials are different when their names differ in letters or digits, whatever the case. Layers without a name are
  counted apart. Copper thicknesses are different when they are more than 1 µm above the thinnest of a group.
- **19.5** Copper and dielectric thicknesses are those of the finished layers in the stack-up. The total is `None` when
  one is unknown, and the extremes are of those that are known. A thickness of 0 is unknown, and so is one in
  `FabricationData::assumed_layers`, which the reader filled in.
- **19.6** `structural_mm` adds up copper, dielectrics, adhesives and stiffeners, and is `None` when one of them is unknown
  (`model.statistics.layer-thickness`). `coated_mm` adds the solder masks, coverlays and silkscreens that have a
  thickness. Those without one are left out and counted for each side in `coatings_without_thickness`. A coating lies on the
  side of its layer, else on that of its place beside the outer copper; one between copper layers is on neither side. Solder paste is no coating, and a
  surface finish does not count, because it lies only where the mask is open.
- **19.7** `declared_mm` is `FabricationData::thickness`, which is `Stated` in `declared_provenance`, else
  `Board::thickness`, which is `Inferred`. A `Board::thickness` of exactly 1.6 mm cannot be told from the one that
  readers assume, so it is `None` (`model.statistics.declared-thickness`), unless a complete stack-up is at most 0.16 mm
  thicker or thinner, with or without its solder masks. That is 10 %, which board houses commonly take as the tolerance
  of the finished thickness: a board that is ordered with 1.6 mm can have such a stack-up. With assumed layers it
  can be the sum with them and is `None` too, and so is the sum of a stack-up that lacks the thickness of a layer (5.5).
  A reader may itself add up the thickness from the layers of a complete one, and then the difference is 0. Differences
  are the declared thickness less the calculated one, and percent of the calculated one.
- **19.8** Opposing layers are the rows from the top copper to the bottom copper, paired from the outside in. A pair is of
  the same material when both are copper, or when kind (core or prepreg) and name agree. One known difference makes a
  mismatch. Where a name, or the kind of one of them, is missing the pair is unknown.
- **19.9** `LayerData` counts copper, dielectrics, adhesives, stiffeners, coverlays and solder masks by how their material
  and thickness are known: explicit in the source, assumed, or missing. Everything is assumed for a board without a
  stack-up, and the thickness of the layers in `FabricationData::assumed_layers`. Copper needs no name.
- **19.10** `regions` has the same figures for each of `Board::stack_regions`, with its area on the board. A layer without a
  name of its own takes the one in `StackRegion::materials`. The declared thickness holds for the main stack-up only.
- **19.11** Dielectrics without plies or without a named material have the notes `model.statistics.plies` and
  `model.statistics.dielectric-material`, with their number over the main stack-up and all regions.
- **19.12** Beside a total that is unknown there are the partial sum and the estimate, each by its name.
  `known_structural_mm` and `LayerThickness::known_um` add up the layers whose thickness the source gives, and
  `structural_without_thickness` and `unknown` count the others. `estimated_structural_mm` is the sum with the
  thicknesses in `FabricationData::assumed_layers`. It is `None` when there are none, or when a layer has no thickness
  even so.
- **19.13** Where two copper layers follow each other without a dielectric between them (5.6), `missing_dielectrics` counts
  the place. `structural_mm`, `coated_mm`, `estimated_structural_mm` and the total of the dielectrics are then `None`, and
  the partial sums stay. The note is `model.statistics.missing-dielectric`.
