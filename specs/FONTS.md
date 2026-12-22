# Text and fonts

How `ecad-draw` lays out and draws text. Anchors, angles and mirroring are in PV-CONV-5.

Sources: `crates/ecad-draw/src/font.rs`, `crates/ecad-draw/src/font/`,
`crates/ecad-draw/src/lettering.rs`, `crates/ecad-egui/src/fonts.rs`. Tests:
`crates/ecad-draw/tests/board_text.rs`.

## PV-FONT-1 Stroke font

- **1.1** The built-in stroke font is Newstroke, always available. It covers U+0020 to U+052F and
  U+2000 to U+23FF. Chinese, Japanese and Korean characters are not included. A missing character
  draws as `?`.
- **1.2** The pen is `TextStyle::thickness`; when 0, an eighth of the height, or a fifth when bold.
  Italic text leans by an eighth.
- **1.3** Lines are 1.61 heights apart, times `line_spacing`.
- **1.4** `~{text}` draws a bar above, `_{text}` a subscript and `^{text}` a superscript. In Altium net
  names a backslash after a letter draws a bar over it. A tab advances to a multiple of 4 characters.
- **1.5** `width` sets the glyph width when it differs from the height.

## PV-FONT-2 Outline fonts

- **2.1** `TextStyle::font` names the font. `FontFamily::from_name` maps it to sans, serif, mono or
  stroke. There is no lookup of installed fonts by name.
- **2.2** With the feature `liberation-fonts`, Liberation Sans and Liberation Serif are bundled
  (0.8 MB). They have the widths of Arial and Times New Roman.
- **2.3** Without the feature, renderers use their own font and the width is estimated.
- **2.4** Bold is drawn by thickening and italic by slanting the regular face.
- **2.5** No monospaced face is bundled.
- **2.6** There is no kerning, no ligatures and no right-to-left shaping.

## PV-FONT-3 Who draws what

| Output | Stroke text | Outline text with `liberation-fonts` | Without |
| --- | --- | --- | --- |
| `ecad-svg` | paths | filled paths for Altium board text, `<text>` for the rest | `<text>` |
| `ecad-raster` | strokes | filled outlines (always bundled) | does not apply |
| `ecad-egui` 2D | strokes | filled shapes for Altium board text, bundled fonts for the rest | egui's own font |
| `pcb-scene3d` | ribbons | outlines for Altium board text | stroke font |

- **3.1** `ecad_egui::fonts::install` adds the bundled fonts to an egui context without changing the
  fonts of the host's own text. The 2D view calls it on its first frame.
- **3.2** On Windows it also uses the installed Courier New for tables with fixed columns.
- **3.3** KiCad board text with an outline font is drawn with the stroke font in 3D.
- **3.4** Mirrored outline text, and outline text in a view from below, is reflected about its anchor
  in every output, as stroke text is.
