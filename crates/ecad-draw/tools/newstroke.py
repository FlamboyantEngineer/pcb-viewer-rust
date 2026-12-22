#!/usr/bin/env python3
"""Makes src/font/newstroke.txt from the sources of the Newstroke font.

    python3 newstroke.py DIRECTORY [OUTPUT]

DIRECTORY holds three files of the font, which its readme releases under CC0:
`font.kicad_sym` and `symbol.kicad_sym` (the drawn glyphs, one symbol each) and `charlist.txt`
(which character is made of which glyphs). NOTICE.md beside the table says where they come from.
Without OUTPUT the table is written to standard output.

A glyph is drawn on a grid of 1.27 mm with Y up and the baseline at 0. Its polylines are the
strokes. Pins that stand upright mark the left and right side bearing, the named pins are the
anchors at which accents are attached.

A line of the character list describes one character, counting up from `startchar`:

    + BASE ACCENT ABOVE=X    ACCENT is moved so that its anchor X meets ABOVE of BASE
    +w, +p                   as `+`, but the last part also sets the right (w) or left (p) bearing
    +( A, +| B, +) C         a ligature, its parts set side by side
    skipcodes N              N characters without a glyph: a box

An anchor written `-` is the origin of the part. A sign before a glyph's name turns or moves it
(TRANSFORMS).

In the table each number is one letter counted from `R`, Y down with the baseline at 9: first the
two bearings, then the points, with a space and `R` between strokes.
"""

import re
import sys
from pathlib import Path

GRID = 1.27
BASELINE = 9
# The characters kept: Latin, Greek and Cyrillic; punctuation, arrows, mathematics and technical.
KEPT = [range(0x20, 0x530), range(0x2000, 0x2400)]
BOX = [[(-7, 0), (-7, 21), (7, 21), (7, 0), (-7, 0)]]
BOX_BEARINGS = (-12, 12)

# Sign -> (factor of x, factor of y, y added).
TRANSFORMS = {
    "": (1, 1, 0),
    "!": (-1, 1, 0),
    # Half a turn about the middle of a small letter, a capital or an operator.
    "+": (-1, -1, 14),
    "%": (-1, -1, 21),
    "*": (-1, -1, 16),
    # Upside down about the same three lines.
    "-": (1, -1, 14),
    "=": (1, -1, 21),
    "~": (1, -1, 16),
    # Superscript and subscript, and the same mirrored.
    "^": (1, 1, 13),
    ".": (1, 1, -6),
    "`": (-1, 1, 13),
    ",": (-1, 1, -6),
}


class Glyph:
    """Strokes, side bearings and anchors, in grid units."""

    def __init__(self, strokes, bearings, anchors):
        self.strokes, self.bearings, self.anchors = strokes, bearings, anchors

    def map(self, sx, sy, dx, dy):
        def move(p):
            return (sx * p[0] + dx, sy * p[1] + dy)

        return Glyph(
            [[move(p) for p in s] for s in self.strokes],
            tuple(sorted(sx * x + dx for x in self.bearings)),
            {name: move(p) for name, p in self.anchors.items()},
        )


def parse(text):
    """An s-expression file as nested lists of strings."""
    stack = [[]]
    for token in re.findall(r'"(?:\\.|[^"\\])*"|[()]|[^\s()"]+', text):
        if token == "(":
            stack.append([])
        elif token == ")":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(token.strip('"'))
    return stack[0][0]


def children(node, kind):
    return [c for c in node if isinstance(c, list) and c[0] == kind]


def grid(value):
    return round(float(value) / GRID)


def symbols(path):
    """Every symbol of a library as a Glyph, by name."""
    out = {}
    for symbol in children(parse(path.read_text(encoding="utf-8")), "symbol"):
        strokes, uprights, anchors = [], [], {}
        for unit in children(symbol, "symbol"):
            for line in children(unit, "polyline"):
                points = children(children(line, "pts")[0], "xy")
                strokes.append([(grid(p[1]), grid(p[2])) for p in points])
            for pin in children(unit, "pin"):
                x, y, angle = children(pin, "at")[0][1:4]
                name = children(pin, "name")[0][1]
                anchors[name] = (grid(x), grid(y))
                if float(angle) == 90:
                    uprights.append(grid(x))
        bearings = (min(uprights), max(uprights)) if uprights else (0, 0)
        out[symbol[1]] = Glyph(strokes, bearings, anchors)
    return out


class Font:
    def __init__(self, directory):
        directory = Path(directory)
        self.symbols = symbols(directory / "symbol.kicad_sym")
        self.symbols.update(symbols(directory / "font.kicad_sym"))
        self.list = (directory / "charlist.txt").read_text(encoding="utf-8")

    def part(self, reference):
        sign, name = re.fullmatch(r"([^A-Z0-9_]?)(.+)", reference).groups()
        sx, sy, dy = TRANSFORMS[sign]
        return self.symbols[name].map(sx, sy, 0, dy)

    def compose(self, words, bearing):
        """`BASE PART ANCHOR=ANCHOR PART …` as one glyph."""
        base = self.part(words[0])
        out = Glyph(list(base.strokes), base.bearings, base.anchors)
        for i, word in enumerate(words[1:], 1):
            # An anchor pair belongs to the part before it. One entry names a single anchor
            # ("SQUARE DOT CENTER"): the part stays where it is drawn.
            if "=" in word[1:] or (word in base.anchors and word not in self.symbols):
                continue
            part = self.part(word)
            if i + 1 < len(words) and "=" in words[i + 1][1:]:
                on_base, on_part = words[i + 1].split("=")
                (bx, by), (px, py) = (
                    glyph.anchors[a] if a != "-" else (0, 0)
                    for glyph, a in ((base, on_base), (part, on_part))
                )
                part = part.map(1, 1, bx - px, by - py)
            out.strokes += part.strokes
            left, right = out.bearings
            if bearing == "w":
                out.bearings = (left, part.bearings[1])
            elif bearing == "p":
                out.bearings = (part.bearings[0], right)
        return out

    def characters(self):
        """`(code point, Glyph)` in the order of the list."""
        code, ligature = 0, None
        for line in self.list.splitlines():
            words = line.split("#")[0].split()
            if not words or words[0] == "font" or words[0].startswith("//"):
                continue
            kind, *words = words
            if kind == "startchar":
                code = int(words[0])
            elif kind == "skipcodes":
                for _ in range(int(words[0])):
                    yield code, Glyph(BOX, BOX_BEARINGS, {})
                    code += 1
            elif code >= KEPT[-1].stop:
                return
            else:
                glyph = self.compose(words, kind[1:])
                if ligature is not None:
                    left, right = ligature.bearings
                    glyph = glyph.map(1, 1, right - glyph.bearings[0], 0)
                    glyph.strokes = ligature.strokes + glyph.strokes
                    glyph.bearings = (left, glyph.bearings[1])
                ligature = glyph if kind in ("+(", "+|") else None
                if ligature is None:
                    yield code, glyph
                    code += 1


def encode(glyph):
    def letter(value):
        return chr(ord("R") + value)

    lines = []
    for stroke in glyph.strokes:
        stroke = [p for i, p in enumerate(stroke) if i == 0 or p != stroke[i - 1]]
        # A stroke that starts where the last one ended goes on without lifting the pen.
        if lines and lines[-1][-1] == stroke[0]:
            lines[-1] = lines[-1] + stroke[1:]
        else:
            lines.append(stroke)
    return "".join(map(letter, glyph.bearings)) + " R".join(
        "".join(letter(x) + letter(BASELINE - y) for x, y in line) for line in lines
    )


def main(directory, output=None):
    table = "".join(
        f"{code:04X} {encode(glyph)}\n"
        for code, glyph in Font(directory).characters()
        if any(code in kept for kept in KEPT)
    )
    if output is None:
        sys.stdout.write(table)
    else:
        Path(output).write_text(table, encoding="ascii", newline="\n")


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    main(*sys.argv[1:])
