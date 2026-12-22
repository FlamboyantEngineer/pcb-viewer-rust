# Third-party material

What this repository contains that others made. Crates from crates.io are not listed; Cargo records
their licenses.

| Material | Where | Origin | License |
| --- | --- | --- | --- |
| Liberation Sans Regular and Liberation Serif Regular, 2.1.5 | `crates/ecad-draw/fonts/` | The Liberation Fonts project. Copyright Google 2010, Red Hat 2012 | [SIL Open Font License 1.1](crates/ecad-draw/fonts/OFL.txt) |
| Newstroke glyph table | `crates/ecad-draw/src/font/newstroke.txt` | Vladimir Uryvaev, made from the font's sources in KiCad's `tools/newstroke` | CC0 1.0, see the [notice](crates/ecad-draw/src/font/NOTICE.md) |
| Default colours of schematics and boards | `SheetTheme::kicad` in `crates/ecad-draw/src/sheet.rs`; `layer_color` and the background in `crates/ecad-draw/src/board.rs` | The values of KiCad's default theme ("KiCad Default"), used so that a design looks as it does there | Colour values only; no code or file of KiCad's |

The Liberation fonts are compiled in only with the feature `liberation-fonts`, which `ecad-raster`
always enables. A program that ships them passes the font license on. Newstroke is always compiled
in and asks for nothing.

The demo design in `examples/` and the pictures in `docs/images/` were made for this repository and
are under its own license.
