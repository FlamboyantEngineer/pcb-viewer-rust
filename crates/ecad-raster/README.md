# ecad-raster

Board pictures drawn on the CPU, with highlighted nets and flat masks, and checks that measure on the
pixels: return path, crosstalk, board edge, courtyards and keep-outs. Also whole schematic sheets and
board views as pictures of a chosen size.

Features, all off: `serde` for requests and reports as JSON, `images` for pictures embedded in sheets,
`svg` to draw SVG documents and `scene3d` to draw a board with its 3D models.

- Specification: [RASTER](../../specs/RASTER.md)
- Part of [PCB Viewer Rust](../../README.md), which has pictures, examples and the build steps.

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
