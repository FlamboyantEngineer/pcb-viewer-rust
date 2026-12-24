# What readers have to give for plating

The solids of [ANALYSIS-GEOMETRY.md](../specs/ANALYSIS-GEOMETRY.md) take plating from fields of the
board that no reader sets yet. This page says which, and what the file formats hold. It is a list of
work for the reader libraries. Nothing here changes how they read today: a board without these fields
reads, saves and looks as before.

## Fields

| Field | Meaning | When it is missing |
| --- | --- | --- |
| `Board::plated_edges` | The contour or the part of it that is plated, its layers, net and thickness | The edge is bare. No finding, because nothing says that there should be plating |
| `Board::plating.hole_wall` | Copper on the walls of holes | 20 µm, reported |
| `Board::plating.cap` | Copper over filled holes | 20 µm, reported when a hole is capped |
| `Board::plating.edge` | Copper on edges without a thickness of their own | 20 µm, reported when an edge is plated |
| `Board::plating.fill` | Whether fills and plugs conduct | Reported. The fill joins nothing |
| `StackEntry::thickness` | Height of copper and dielectric | 35 µm for copper, what is left of the board for dielectric, reported |
| `Drill::plated`, `Via::span`, `Via::protection` | As before | |

A castellated hole needs no field: it is a plated hole that the outline cuts. A reader must keep the
whole hole and the whole pad, and must not cut them at the outline.

A reader sets `plated_edges` only from a statement in the file. Copper up to the edge, a net name, a
layer name or a row of holes at the edge is not one. When the file says that there is plating and not where, the reader adds a `Diagnostic` and leaves the list
empty.

## KiCad

Checked in the source of KiCad (`master`, December 2026).

| In the file | Gives |
| --- | --- |
| `(edge_plating yes)` in `(setup (stackup …))` | That the board has plated edges. Not which, nor their net or thickness |
| `(property pad_prop_castellated)` in a pad | That the designer means a castellation. `Drill::plated` and the outline already give the geometry; it can confirm them |
| `(castellated_pads …)` in the stack-up | Nothing. KiCad skips it |
| `(filling …)`, `(capping …)` of vias | Read into `Via::protection`. The material is not in the file |

- KiCad has no thickness of hole walls in the board. It is a setting of the program,
  `HoleWallPlatingThickness`, 0.020 mm by default.
- Work for the reader: a diagnostic for `edge_plating`. To fill `plated_edges` from it, someone has to decide
  that the flag means the whole outline, and whether it includes the cut-outs. The reader cannot know.

## Altium

- No record for plated edges or for the fill's conductivity is known to the reader. This was looked for in the
  reader and in Altium's public documentation, not in a file made for the purpose.
- Work for the reader: a sample board with edge plating and one with a filled via of each material, and
  a look at what differs in the file.

## Gerber and ODB++

- Gerber: `.FileFunction,Profile,P` says that the profile is plated, `NP` that it is not. The aperture
  functions `CastellatedPad` and `CastellatedDrill` mark castellations. The profile holds for all its
  contours; parts of an edge cannot be told apart. KiCad writes `Profile,NP` for every board, also with
  `edge_plating`, so `NP` from KiCad proves nothing.
- ODB++: features have the attributes `.rout_plated` and `.plated_type`. They were seen by name in an
  exporter and need a check against the specification.
- Work for the reader: `Profile,P` to one `PlatedEdge` for each contour with `part: None`, through all layers, without a net.
