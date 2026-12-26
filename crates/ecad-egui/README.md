# ecad-egui

Interactive egui viewers: a 2D view for boards and sheets, and a 3D board view with OpenGL or WebGL 2.

Features, all off by default: `liberation-fonts` (bundled fonts, 0.8 MB), `step` (STEP models, pulls in
the `truck` crates), `images` (PNG, JPEG and BMP pictures on sheets), `legend` (layer lists for
both views and the view of library parts, needs the `rusty-components` checkout), `serde` (saves the camera and the layers).

The 3D scenes, alignment and measuring come from [`ecad-scene`](../ecad-scene/README.md), for programs that have
no window. Its types are here under paths of this crate too.

- Specification: [VIEW-2D](../../specs/VIEW-2D.md), [VIEW-3D](../../specs/VIEW-3D.md),
  [FIELDS](../../specs/FIELDS.md),
  [FIELDS-SECTIONS](../../specs/FIELDS-SECTIONS.md),
  [FIELDS-REVIEW](../../specs/FIELDS-REVIEW.md),
  [CONTACTS](../../specs/CONTACTS.md),
  [MATERIALS](../../specs/MATERIALS.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
