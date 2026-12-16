# Newstroke glyphs

`newstroke.txt` holds the glyph table of the **Newstroke** stroke font by Vladimir Uryvaev
(vovanius@bk.ru), the font KiCad draws its text with. The font's own readme releases it under
the Creative Commons CC0 1.0 Universal public domain dedication
(<https://creativecommons.org/publicdomain/zero/1.0/>); see `tools/newstroke/README.txt` in
KiCad's sources and <http://vovanium.ru/sledy/newstroke/en>.

The table keeps the glyphs of U+0020–U+052F (Latin, Greek, Cyrillic) and U+2000–U+23FF
(punctuation, arrows, mathematical and technical symbols), one glyph per line as
`<hex code point> <glyph string>`, extracted from the generated font table in KiCad 10. No
KiCad program code is used; the CJK glyphs, which carry other terms, are left out.
