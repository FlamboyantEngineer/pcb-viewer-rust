# ecad-svg

Boards and schematic sheets as SVG.

`PcbOptions` takes every option of a board drawing: side, layers, colours, a transparent page, pad numbers. `SvgOptions` writes
text as shapes, sets missing characters in your own fonts, and names the part, pad or net of each element.

Features: `liberation-fonts` (off) for outline text as wide as in the source tool, and as shapes on request.

- Specification: [SVG](../../specs/SVG.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
