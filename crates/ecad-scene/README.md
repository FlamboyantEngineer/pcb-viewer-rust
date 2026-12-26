# ecad-scene

3D scenes of boards and models without a window: placed instances, the camera, clipping and sections,
picking, alignment by faces and edges, measuring, and clearances. It depends on no user interface and no
graphics library, so a service or an agent gets the same numbers as a person in front of the view.
`ecad-egui` draws these scenes and has the same types under its own paths.

| Feature | What it adds |
| --- | --- |
| `serde` | Saves and reads cameras, layers, poses, sections, dimensions and names |
| `step` | Loads STEP models |
| `liberation-fonts` | Outline text of a board in Liberation Sans and Serif |

- Specifications: [assemblies](../../specs/ASSEMBLY.md), [measurement](../../specs/MEASURE.md),
  [contacts](../../specs/CONTACTS.md), [3D view](../../specs/VIEW-3D.md),
  [sections](../../specs/FIELDS-SECTIONS.md)
- Part of [PCB Viewer Rust](../../README.md).

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
