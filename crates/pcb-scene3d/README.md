# pcb-scene3d

A 3D scene from a board: body, copper, coatings and component models from STEP, IGES, VRML and STL files.
Writes GLB. `contact` finds where the bodies of an assembly touch, nearly touch or overlap, and `spacing` the shortest
clearance and creepage between two nets, with packages and housings around the board or without.

With STEP it also repairs models from code: read an inventory, fetch a few faces, close a hole, sew in or
replace geometry, split a solid, and accept the outcome once it has been read back and checked
([`edit`](src/edit.rs), [example](examples/modeledit.rs)). A program that must not hang on a damaged file reads STEP in
a process of its own ([`step::worker`](src/step/worker.rs)). Boards with their components go out as one STEP file
([`export`](src/export.rs)).

Features, all off by default: `step` (STEP and IGES models, pulls in the `truck` crates), `glb` (GLB export),
`liberation-fonts` (outline board text, 0.8 MB), `kicad` (finds the model files a KiCad board names),
`picture` (pictures of models without a graphics card), `serde` (saves layer names, reports, and what a model holds).

- Specification: [SCENE](../../specs/SCENE.md), [ANALYSIS-GEOMETRY](../../specs/ANALYSIS-GEOMETRY.md), [EXPORT](../../specs/EXPORT.md),
  [SPACING](../../specs/SPACING.md),
  [MODELS](../../specs/MODELS.md), [MODEL-EDIT](../../specs/MODEL-EDIT.md),
  [REFINE](../../specs/REFINE.md),
  [CONTACTS](../../specs/CONTACTS.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
