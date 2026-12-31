# Specifications

What the crates of this repository promise, one file per area. Every numbered line is one behaviour
that can be checked. The code and its tests are the evidence; when they and a specification differ,
one of them has a bug.

Start with [CONVENTIONS.md](CONVENTIONS.md) when you write a reader or a renderer.

| File | Area | Crate |
| --- | --- | --- |
| [CONVENTIONS.md](CONVENTIONS.md) | Units, axes, component frames, text, layers, polarity | `ecad-model` |
| [BOARD.md](BOARD.md) | The board model | `ecad-model` |
| [SCHEMATIC.md](SCHEMATIC.md) | The schematic model and sheet hierarchy | `ecad-model` |
| [LENGTHS.md](LENGTHS.md) | Track lengths and delays | `ecad-model` |
| [IMPEDANCE.md](IMPEDANCE.md) | Impedance of tracks and pairs, and sizes for it | `ecad-model` |
| [STATISTICS.md](STATISTICS.md) | Areas, drill list, holes to plug, thickness and build | `ecad-model`, `ecad-draw` |
| [STATISTICS-PROFILE.md](STATISTICS-PROFILE.md) | Outline: sizes, contours, corners, necks and centre | `ecad-model` |
| [STATISTICS-COPPER.md](STATISTICS-COPPER.md) | Copper cover, boundaries, pieces and islands | `ecad-model` |
| [STATISTICS-DENSITY.md](STATISTICS-DENSITY.md) | Local copper cover and balance of opposing layers | `ecad-model` |
| [STATISTICS-DRILLING.md](STATISTICS-DRILLING.md) | Holes, slots and vias: kinds, finished sizes, depths, walls, spacing | `ecad-model` |
| [STATISTICS-CONDUCTORS.md](STATISTICS-CONDUCTORS.md) | Widths of conductors and copper, clearances | `ecad-model` |
| [STATISTICS-RINGS.md](STATISTICS-RINGS.md) | Annular rings and antipads | `ecad-model` |
| [STATISTICS-PROTECTION.md](STATISTICS-PROTECTION.md) | How vias are closed, and vias in pads | `ecad-model` |
| [STATISTICS-MASK.md](STATISTICS-MASK.md) | Openings and webs of the solder mask | `ecad-model` |
| [STATISTICS-LEGEND.md](STATISTICS-LEGEND.md) | Strokes, texts and clearances of the silkscreen | `ecad-model` |
| [STATISTICS-CONSTRUCTION.md](STATISTICS-CONSTRUCTION.md) | Thickness, symmetry and data of the stack-up | `ecad-model` |
| [STATISTICS-SPANS.md](STATISTICS-SPANS.md) | Via spans, stacked and staggered vias | `ecad-model` |
| [STATISTICS-MASS.md](STATISTICS-MASS.md) | Material quantities, mass, inertia and heat capacity | `ecad-model` |
| [STATISTICS-NETWORKS.md](STATISTICS-NETWORKS.md) | Copper, lengths and test access of nets | `ecad-model` |
| [STATISTICS-PADS.md](STATISTICS-PADS.md) | Pads by kind, shape and size, and their pitch | `ecad-model` |
| [STATISTICS-PASTE.md](STATISTICS-PASTE.md) | Openings of the paste artwork and what they cover | `ecad-model` |
| [RATSNEST.md](RATSNEST.md) | Missing connections and jumper wires | `ecad-model`, `ecad-draw`, `ecad-egui` |
| [JSON.md](JSON.md) | Saved designs | `ecad-model` |
| [NETS.md](NETS.md) | Schematic nets, buses and navigation | `ecad-project` |
| [PROJECT.md](PROJECT.md) | Components, variants, bill of materials, checks | `ecad-project` |
| [ELECTRICAL.md](ELECTRICAL.md) | Electrical properties of pins, parts and nets | `ecad-model`, `ecad-project` |
| [EDIT.md](EDIT.md) | Many changes at once, merged with a board that changed | `ecad-edit` |
| [DRAWING.md](DRAWING.md) | Display lists and picking | `ecad-draw` |
| [FONTS.md](FONTS.md) | Text layout and fonts | `ecad-draw` |
| [SVG.md](SVG.md) | SVG output | `ecad-svg` |
| [RASTER.md](RASTER.md) | Captures and pixel checks | `ecad-raster` |
| [VIEW-2D.md](VIEW-2D.md) | 2D view, selection looks | `ecad-egui` |
| [VIEW-3D.md](VIEW-3D.md) | 3D view | `ecad-scene`, `ecad-egui` |
| [ASSEMBLY.md](ASSEMBLY.md) | Moving and aligning boards and parts in the 3D view | `ecad-scene`, `ecad-egui` |
| [GENERATE.md](GENERATE.md) | Generators of parts drawn in copper: parameters, values and results | `ecad-generate` |
| [FIELDS.md](FIELDS.md) | Sampled fields: values, colour scales, heatmaps and probes | `ecad-field`, `ecad-scene`, `ecad-egui` |
| [FIELDS-SECTIONS.md](FIELDS-SECTIONS.md) | Cuts, values on planes, lines of equal value, section view | `ecad-field`, `ecad-scene`, `ecad-egui` |
| [FIELDS-VECTORS.md](FIELDS-VECTORS.md) | Arrows, surface currents and field lines | `ecad-field`, `ecad-scene`, `ecad-egui` |
| [FIELDS-REVIEW.md](FIELDS-REVIEW.md) | Playing frames, comparing fields, saved views | `ecad-field`, `ecad-scene`, `ecad-egui` |
| [FIELDS-DIAGNOSTICS.md](FIELDS-DIAGNOSTICS.md) | Edges, samples, gaps, hotspots, profiles, pictures to take again | `ecad-field`, `ecad-scene`, `ecad-egui` |
| [MATERIALS.md](MATERIALS.md) | Materials of solids and interfaces between them in the 3D view | `ecad-scene`, `ecad-egui` |
| [SCENE.md](SCENE.md) | 3D scene and GLB | `pcb-scene3d` |
| [ANALYSIS-GEOMETRY.md](ANALYSIS-GEOMETRY.md) | The board as closed solids, for analysis | `pcb-scene3d` |
| [SPACING.md](SPACING.md) | Clearance and creepage between nets, through holes and over edges, with packages and housings | `pcb-scene3d`, `ecad-scene`, `ecad-egui` |
| [MODELS.md](MODELS.md) | STEP, IGES, VRML and STL loaders | `pcb-scene3d` |
| [IGES.md](IGES.md) | IGES models written as STEP | `pcb-scene3d` |
| [EXPORT.md](EXPORT.md) | Boards and models as one STEP file | `pcb-scene3d` |
| [MODEL-EDIT.md](MODEL-EDIT.md) | Reading, repairing and replacing component models in parts | `pcb-scene3d`, `ecad-scene`, `ecad-egui` |
| [REFINE.md](REFINE.md) | Finishes for the colours of supplied models, and writing taken off them | `pcb-scene3d` |
| [MEASURE.md](MEASURE.md) | Distances, angles, radii, areas and clearances in 3D | `pcb-scene3d`, `ecad-scene`, `ecad-egui` |
| [CONTACTS.md](CONTACTS.md) | Contacts, gaps and overlaps of the bodies of an assembly | `pcb-scene3d`, `ecad-scene`, `ecad-egui` |
| [LIMITS.md](LIMITS.md) | Limits and what happens at them | all |

## Numbers

`PV-<AREA>-<n>` is a section and `PV-<AREA>-<n>.<m>` one requirement in it. A behaviour change updates its
requirement in the same pull request. New requirements go at the end of their section; numbers
are not reused.
