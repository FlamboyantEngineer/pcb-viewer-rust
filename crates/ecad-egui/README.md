# ecad-egui

Interactive egui viewers: a 2D view for boards and sheets, and a 3D board view with OpenGL or WebGL 2.

Features, all off by default: `liberation-fonts` (bundled fonts, 0.8 MB), `step` (STEP models, pulls in
the `truck` crates), `images` (PNG, JPEG and BMP pictures on sheets), `legend` (layer list, needs the
`rusty-components` checkout).

- Specification: [VIEW-2D](../../specs/VIEW-2D.md), [VIEW-3D](../../specs/VIEW-3D.md),
  [FIELDS](../../specs/FIELDS.md),
  [FIELDS-SECTIONS](../../specs/FIELDS-SECTIONS.md),
  [FIELDS-REVIEW](../../specs/FIELDS-REVIEW.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
