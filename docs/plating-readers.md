# What readers have to give for plating

The solids of [ANALYSIS-GEOMETRY.md](../specs/ANALYSIS-GEOMETRY.md) take plating from fields of the
board that no reader sets, because no format that they read states them. This page says which, and what the
file formats hold. A board without these fields reads and saves as before.

Pictures need less. When a file says only that the edge is plated, a reader sets `BuildOptions::edge_plating`, and the
2D and 3D views show plating where copper of one net reaches the edge on both sides, or else on the whole outline
([PV-DRAW-9](../specs/DRAWING.md)). That is an estimate: analysis, statistics and distances do not use it.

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
layer name or a row of holes at the edge is not one. When the file says that there is plating and not where, the reader sets `BuildOptions::edge_plating`, adds a
`Diagnostic` and leaves the list empty.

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
- The reader sets `BuildOptions::edge_plating` and reports `kicad.pcb.unsupported`. It cannot know whether the flag means
  the whole outline, or the cut-outs too.

## Altium

- No flag or record for plated edges or for the fill's conductivity is known to the reader. This was looked for in the
  reader and in Altium's public documentation, not in a file made for the purpose. Altium's own
  [guide](https://resources.altium.com/p/guide-pcb-edge-plating-rf-design) has the designer run a polygon over the edge and
  write a note for the fabricator, so a board from Altium shows no plating unless a program sets
  `Board::build` or `Board::plated_edges`. Copper at the edge alone proves nothing.
- Work for the reader: a sample board with edge plating and one with a filled via of each material, and
  a look at what differs in the file.

## Gerber and ODB++

- Gerber: `.FileFunction,Profile,P` says that the profile is plated, `NP` that it is not. The aperture
  functions `CastellatedPad` and `CastellatedDrill` mark castellations. The profile holds for all its
  contours; parts of an edge cannot be told apart. KiCad writes `Profile,NP` for every board, also with
  `edge_plating`, so `NP` from KiCad proves nothing.
- The Gerber reader sets `BuildOptions::edge_plating` from `Profile,P` and from `EdgePlating` of a job file, which KiCad
  writes, and reports `gerber.layers.edge-plating`.
- ODB++: features have the attribute `.rout_plated`. KiCad writes it for plated slots only, and never for the edge, so the
  reader takes nothing from it.
