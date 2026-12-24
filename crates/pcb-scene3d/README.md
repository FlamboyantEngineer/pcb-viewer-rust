# pcb-scene3d

A 3D scene from a board: body, copper, coatings and component models from STEP, VRML and STL files.
Writes GLB. `contact` finds where the bodies of an assembly touch, nearly touch or overlap.

Features, all off by default: `step` (STEP models, pulls in the `truck` crates), `glb` (GLB export),
`liberation-fonts` (outline board text, 0.8 MB), `kicad` (finds the model files a KiCad board names),
`picture` (pictures of models without a graphics card), `serde` (saves layer names).

- Specification: [SCENE](../../specs/SCENE.md), [MODELS](../../specs/MODELS.md),
  [CONTACTS](../../specs/CONTACTS.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
