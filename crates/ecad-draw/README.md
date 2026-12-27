# ecad-draw

Display lists: a board or a sheet as layers of simple shapes, each tagged with the item it came from.
Answers pointer queries and makes triangles for GPU renderers.

Features: `liberation-fonts` (off) bundles two outline fonts, 0.8 MB; `images` (off) reads embedded pictures;
`serde` (off) writes a drawing as JSON.

- Specification: [DRAWING](../../specs/DRAWING.md), [FONTS](../../specs/FONTS.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

The fonts are under the [SIL Open Font License](fonts/OFL.txt), the stroke font is [CC0](src/font/NOTICE.md), and the font reader
follows `ttf-parser` ([notice](third-party-licenses/ttf-parser-LICENSE-MIT)).

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
