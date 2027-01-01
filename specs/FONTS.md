# Text and fonts

How `ecad-draw` lays out and draws text. Anchors, angles and mirroring are in PV-CONV-5.

Sources: `crates/ecad-draw/src/font/`,
`crates/ecad-draw/src/lettering.rs`, `crates/ecad-model/src/lettering.rs`, `crates/ecad-egui/src/fonts.rs`. Tests:
`crates/ecad-draw/tests/board_text.rs`, `crates/ecad-draw/tests/host_fonts.rs`.

## PV-FONT-1 Stroke font

- **1.1** The built-in stroke font is Newstroke, always available. It covers U+0020 to U+052F and
  U+2000 to U+23FF. Chinese, Japanese and Korean characters are not included. A missing character
  draws as `?`, unless a font of the host has it (2.12). `StrokeFont::has` tells.
- **1.2** The pen is `TextStyle::thickness`; when 0 or 1 nm (KiCad's "automatic"), an eighth of the
  height, or a fifth when bold. On sheets, KiCad text that is not bold takes the default line width
  instead of the eighth, at most a quarter of the height.
  Italic text leans by an eighth.
- **1.3** Lines are 1.61 heights apart, times `line_spacing`.
- **1.4** `~{text}` draws a bar above, `_{text}` a subscript and `^{text}` a superscript. In Altium net
  names a backslash after a letter draws a bar over it.
- **1.5** `width` sets the glyph width when it differs from the height.
- **1.6** A tab draws nothing and moves on to a stop. The stops are at the columns 4, 8, 12 and so
  on; the stop of column `c` lies `c - 1` glyph widths and one space from the start of the line. The
  tab takes the first stop whose column is greater than the number of characters before the tab and
  which lies to the right of the text so far. The characters after it count on from that column.
- **1.7** The glyphs are made from the font's own sources by `crates/ecad-draw/tools/newstroke.py`;
  the [notice](../crates/ecad-draw/src/font/NOTICE.md) says which.
- **1.8** `ecad_model::lettering` gives readers the advance of each character of U+0020 to U+007E and
  U+00A0 to U+00FF, equal to that of its glyph, and one glyph width for any other. Its `TextBox`
  leaves out the part of a line that lies behind a text, such as the bar of a dimension.
- **1.9** `lettering::text_graphics` gives a text as graphics: strokes of the pen, or areas for outline fonts. A knockout is a
  filled plate and its letters in clear polarity. Hidden text has none. `with_drawn_text` does it for a whole board and
  keeps the layer, place and height of each text in `FabricationData::drawn_texts`.

## PV-FONT-2 Outline fonts

- **2.1** `TextStyle::font` names the font. `FontFamily::from_name` maps it to sans, serif, mono or
  stroke. There is no lookup of installed fonts by name.
- **2.2** With the feature `liberation-fonts`, Liberation Sans and Liberation Serif are bundled
  (0.8 MB). They have the widths of Arial and Times New Roman.
- **2.3** Without the feature, renderers use their own font and the width is estimated.
- **2.4** Bold is drawn by thickening and italic by slanting the regular face.
- **2.5** No monospaced face is bundled, and the bundled sans face stands in. `lettering::set_mono` gives the process one (2.10).
- **2.6** There is no kerning, no ligatures and no right-to-left shaping.
- **2.7** In the bundled faces a tab is as wide as a space; other control characters have no glyph and
  no width.
- **2.8** The bundled faces are read by `crates/ecad-draw/src/truetype.rs`: static TrueType fonts with
  `glyf` outlines, character maps of formats 4 and 12, composite glyphs. It has no hinting,
  variations, CFF outlines or collections. Every glyph has the points and advance that `ttf-parser`
  0.25.1 gave, which a test pins.
- **2.9** `lettering::Typeface::parse` reads a font of that kind supplied by the caller. `lettering::Fonts` holds such
  fonts for one call, and `lettering::text_ink_with` sets monospace text in `Fonts::mono`.
- **2.10** `lettering::set_mono` takes such a font once for the whole process. Every picture then sets
  monospace text in it, unless the call names another. The first font stays; one that cannot be read
  is refused. `lettering::mono` gives its bytes to a renderer that reads fonts itself. Altium board text, which is ink in
  the drawing, is set in it too; `lettering::ink_with` and `board::board_drawing_with` take the `Fonts` of one call.
- **2.11** A character that the face of a text lacks is set in the first font of `Fonts::fallback` that has it, and is `?`
  when none has. Altium board text with such a character stays text in the drawing instead of ink, so that a renderer
  can do this, and so does any outline text on a negative plane. A knockout is ink in any case, with the fonts that
  `board::board_drawing_with` is given, and keeps a `?` for the rest.
- **2.12** Stroke text with a character that the stroke font lacks and a font of `Fonts::fallback` has is ink too: the
  whole text is set in sans letters as high and wide as the strokes, on their baselines. Its pen and
  a width to fill (`fit_width`) do not apply.
- **2.13** Without `liberation-fonts` the fonts of the host work alone: the first of `Fonts::fallback` then sets sans and
  serif text.

## PV-FONT-3 Who draws what

| Output | Stroke text | Outline text with `liberation-fonts` | Without |
| --- | --- | --- | --- |
| `ecad-svg` | paths | filled paths for Altium board text and on request for all, `<text>` for the rest | `<text>`, or paths in the fonts of the host |
| `ecad-raster` | strokes | filled outlines (on by default); monospace in the font of the caller or the process | strokes |
| `ecad-egui` 2D | strokes | filled shapes for Altium board text, bundled fonts for the rest | egui's own font |
| `pcb-scene3d` | ribbons | outlines | stroke font |

- **3.1** `ecad_egui::fonts::install` adds the bundled fonts to an egui context without changing the
  fonts of the host's own text. The 2D view calls it on its first frame.
- **3.2** On Windows it also uses the installed Courier New for tables with fixed columns.
- **3.3** KiCad knockout text with an outline font is drawn with the stroke font in 3D, and also in 2D where it has no
  frame.
- **3.4** Mirrored outline text, and outline text in a view from below, is reflected about its anchor
  in every output, as stroke text is.

## PV-FONT-4 Wrapped text boxes

- **4.1** `wrap_words` fills each line of the source text greedily: a word goes on the current line
  when the line, the gap before the word and the word are together no wider than the column less one
  pen. Otherwise it starts a new line and its gap is dropped.
- **4.2** A gap is a run of spaces, of any length. Inside a line it is kept as written; at the end of
  the text it is dropped. A gap before the first word counts like any other.
- **4.3** A space inside text markup (`~{…}`, `_{…}`, `^{…}`, also nested) does not separate words.
- **4.4** A word wider than the column is not broken.
- **4.5** Line breaks of the source stay, empty lines too.
