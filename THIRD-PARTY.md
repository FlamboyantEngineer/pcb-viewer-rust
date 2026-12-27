# Third-party material

What this repository contains that others made. Crates from crates.io are not listed; Cargo records
their licenses.

| Material | Where | Origin | License |
| --- | --- | --- | --- |
| Liberation Sans Regular and Liberation Serif Regular, 2.1.5 | `crates/ecad-draw/fonts/` | The Liberation Fonts project. Copyright Google 2010, Red Hat 2012 | [SIL Open Font License 1.1](crates/ecad-draw/fonts/OFL.txt) |
| Newstroke glyph table | `crates/ecad-draw/src/font/newstroke.txt` | Vladimir Uryvaev, made from the font's sources in KiCad's `tools/newstroke` | CC0 1.0, see the [notice](crates/ecad-draw/src/font/NOTICE.md) |
| Default colours of schematics and boards | `SheetTheme::kicad` in `crates/ecad-draw/src/sheet.rs`; `layer_color` and `BoardColors::kicad` in `crates/ecad-draw/src/board/colors.rs` | The values of KiCad's default theme ("KiCad Default"), used so that a design looks as it does there | Colour values only; no code or file of KiCad's |
| Colour maps Viridis, Magma and Twilight, 33 colours of each | `crates/ecad-field/src/palette.rs` | Viridis and Magma by Nathaniel J. Smith, Stéfan van der Walt and Eric Firing; Twilight by Bastian Bechtold. Sampled in equal steps from the tables in Matplotlib 3.11.2, `lib/matplotlib/_cm_listed.py` | CC0 1.0 |

The Liberation fonts are compiled in only with the feature `liberation-fonts`, which is
on by default in `ecad-raster` only. A program that ships them passes the font license on. Newstroke is always compiled
in and asks for nothing.

The package of a crate has the notices that belong to it, and `scripts/check-packages.py` checks that.

The demo design in `examples/` and the pictures in `docs/images/` were made for this repository and
are under its own license.

## Code written in place of a crate

Where a small part of a crate was all this repository used, that part is written here and the crate
is no longer a dependency. Each row names the crate, its version and the files and lines the code
follows, so that a correction made there can be carried over. The file's own comments repeat the
lines function by function.

| Our code | What it does | Follows | How it was made | License of the source |
| --- | --- | --- | --- | --- |
| `crates/ecad-draw/src/truetype.rs` | Reads glyph outlines, advances and line metrics of the bundled TrueType fonts | `ttf-parser` 0.25.1: `src/lib.rs` 469-478 (transform), 1499-1546 (ascender, descender), 1839-1851 (character lookup); `src/tables/head.rs` 32-77; `hhea.rs` 21-42; `maxp.rs` 17-27; `hmtx.rs` 86-99; `loca.rs` 25-103; `os2.rs` 372-395; `post.rs` 334-356; `cmap/mod.rs` 61-85; `cmap/format4.rs` 21-102; `cmap/format12.rs` 36-68; `glyf.rs` 75-137 (contours), 162-206 (components), 239-381 and 484-571 (points), 432-481 (outline) | Rewritten in this repository's style with the same steps, not copied. A test holds a digest of every glyph outline and advance of both fonts, taken from the crate's output | MIT OR Apache-2.0. Copyright (c) 2018 Yevhenii Reizner. [Notice](crates/ecad-draw/third-party-licenses/ttf-parser-LICENSE-MIT) |
| `crates/pcb-scene3d/src/step/exchange.rs` | Reads the records of a STEP file | `ruststep` 0.4.0: `src/parser/token.rs` (words, numbers, names, strings); `src/parser/exchange/parameter.rs`, `data.rs` and `mod.rs` (parameters, records, sections); `src/ast/mod.rs` (the records) | Written new in one pass over the bytes, with the same grammar. Compared with the crate on 319 models | Apache-2.0. Toshiki Teramura and Yoshinori Tanimura. [License](LICENSE-APACHE) |
| `crates/pcb-scene3d/src/step/convert.rs` | Makes curves and surfaces from these records | `truck-stepio` 0.3.0: `src/in/mod.rs` 650-868 (points, directions, frames), 902-1131 and 1172-1190 (curves, knots), 1273-1423 (conics), 1546-1973 (surfaces), 1988-2046 (swept surfaces), 2210-2328 and 2380-2384 (the curve of an edge) | Rewritten in this repository's style with the same arithmetic. A parabola is not read as a hyperbola, the ends of an open conic are computed and not searched, and the parts of a complex spline may have any order. 315 of 319 models kept every triangle and edge bit for bit; the other 4 have hyperbolas | Apache-2.0. Yoshinori Tanimura. [License](LICENSE-APACHE) |
| `crates/pcb-scene3d/src/step/geometry.rs` | The kinds of curves and surfaces, and the sphere with the parameters of STEP | `truck-stepio` 0.3.0: `src/in/alias.rs` 17-33, 114-118, 140-147, 167-173, 192-195, 213-218 (types), 234 and 241-318 (sphere) | The types without the curves in the plane of a surface; the sphere's methods as they were | Apache-2.0. Yoshinori Tanimura. [License](LICENSE-APACHE) |

To bring such code up to date: get the listed version and the newer one of the crate (crates.io
keeps every version, or the crate's repository at the tag of that version), compare the files and
lines named above, carry over what changed, then move the version in this table and in the header
of our file. For `truetype.rs`, take the new digests from the crate's output for the same fonts. For
the three files of `pcb-scene3d`, compare the triangles of a set of models before and after.
