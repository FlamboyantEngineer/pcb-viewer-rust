# Newstroke glyphs

`newstroke.txt` holds glyphs of **Newstroke**, a stroke font by Vladimir Uryvaev
(vovanius@bk.ru, <http://vovanium.ru/sledy/newstroke/en>). KiCad draws its text with this font and
keeps its sources in `tools/newstroke/`. The readme there says "Released under CC0 licence"
([CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/), a public domain dedication).

The table is made from three of those source files by this repository's own script,
[`tools/newstroke.py`](../../tools/newstroke.py). They were read at commit
`9ab32ac040101d415e80e5c63f852bafc63c7b66` (2026-12-21) of <https://gitlab.com/kicad/code/kicad>:

| File | SHA-256 |
| --- | --- |
| `font.kicad_sym` | `f1a714b7e1d78a7d62bd332d50edc41dd3cfa7d5b76638c26fcf95750259d867` |
| `symbol.kicad_sym` | `d8ffa0cefcc89f5b64681e368b2fe33e2eb33fc949204eeb14aa22fafa71a769` |
| `charlist.txt` | `4526352ba07854edf69af0e77c719b425f4829a81004efc99b9d8600715abf41` |

KiCad's build makes a C++ source from the same files, `common/newstroke_font.cpp`, whose header
names the GPL. An earlier version of this table was read from that file. The table made from the CC0
sources is the same byte for byte, and nothing here depends on the generated file any more.

To make it again, download the three files into an empty directory:

```sh
base=https://gitlab.com/kicad/code/kicad/-/raw/9ab32ac040101d415e80e5c63f852bafc63c7b66/tools/newstroke
for file in font.kicad_sym symbol.kicad_sym charlist.txt; do
  curl --fail --output "/tmp/newstroke/$file" "$base/$file"
done
python3 crates/ecad-draw/tools/newstroke.py /tmp/newstroke crates/ecad-draw/src/font/newstroke.txt
```

The table keeps the characters U+0020 to U+052F (Latin, Greek, Cyrillic) and U+2000 to U+23FF
(punctuation, arrows, mathematical and technical symbols), one per line as `<hex code point>
<glyph string>`. The Chinese, Japanese and Korean glyphs are left out; they carry other terms.
