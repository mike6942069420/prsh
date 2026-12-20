"""Draws the README's header, logo-light.svg and logo-dark.svg, next to this file: the icon of the
VS Code extension (editors/vscode/icon.png), then "prsh" and its tagline. The text is in Inter (SIL
Open Font License 1.1), as outlines, so it looks the same everywhere. Run it from the repository,
with fontTools and the Inter font:

    nix shell --impure --expr 'with (builtins.getFlake "nixpkgs").legacyPackages.${builtins.currentSystem};
      python3.withPackages (ps: [ ps.fonttools ])' --command python3 .github/logo.py \
      $(nix build --no-link --print-out-paths nixpkgs#inter)/share/fonts/truetype/Inter.ttc
"""

import sys
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTCollection

TAGLINE = "Python as your shell"
NAVY, YELLOW, BLUE = "#1e2433", "#ffd43b", "#4b8bbe"  # the icon's, which are Python's

fonts = {f["name"].getDebugName(4): f for f in TTCollection(sys.argv[1]).fonts}
bold, medium = fonts["Inter Bold"], fonts["Inter Medium"]


def glyph(font, ch, scale, x, y):
    """The outline of `ch` with its origin at (x, y) on the baseline, and its advance."""
    glyphs = font.getGlyphSet()
    name = font.getBestCmap()[ord(ch)]
    pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
    glyphs[name].draw(TransformPen(pen, (scale, 0, 0, -scale, x, y)))
    return pen.getCommands(), glyphs[name].width * scale


def text(font, s, size, x, y):
    """The outlines of `s`, starting at (x, y), and where it ends."""
    scale = size / font["head"].unitsPerEm
    paths = []
    for ch in s:
        path, advance = glyph(font, ch, scale, x, y)
        if path:
            paths.append(path)
        x += advance
    return " ".join(paths), x


def fit(font, ch, box):
    """The outline of `ch`, as large as fits in the box, centered in it."""
    glyphs = font.getGlyphSet()
    bounds = BoundsPen(glyphs)
    glyphs[font.getBestCmap()[ord(ch)]].draw(bounds)
    x0, y0, x1, y1 = bounds.bounds
    left, top, right, bottom = box
    scale = min((bottom - top) / (y1 - y0), (right - left) / (x1 - x0))
    x = (left + right) / 2 - (x0 + x1) / 2 * scale
    y = (top + bottom) / 2 + (y0 + y1) / 2 * scale
    return glyph(font, ch, scale, x, y)[0]


# The icon, drawn on 240 units as in icon.png, then scaled to 160 pixels.
icon = f"""<g transform="translate(0 20) scale({160 / 240})">
  <rect width="240" height="240" rx="44" fill="{NAVY}"/>
  <path fill="{YELLOW}" d="{fit(bold, "$", (36, 58, 106, 182))}"/>
  <path fill="{BLUE}" d="{fit(bold, "@", (114, 70, 210, 178))}"/>
</g>"""
name, name_end = text(bold, "prsh", 104, 196, 100)
# The tagline as wide as the name.
_, width = text(medium, TAGLINE, 100, 0, 0)
tagline, tagline_end = text(medium, TAGLINE, 100 * (name_end - 200) / width, 200, 162)
width = round(max(name_end, tagline_end) + 10)

for mode, fg, sub in [("light", NAVY, "#57606a"), ("dark", "#f0f6fc", "#9198a1")]:
    svg = f"""<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="200" viewBox="0 0 {width} 200" role="img" aria-label="prsh: {TAGLINE}">
<!-- The text is Inter (SIL Open Font License 1.1), as outlines. Made by logo.py. -->
{icon}
<path fill="{fg}" d="{name}"/>
<path fill="{sub}" d="{tagline}"/>
</svg>
"""
    (Path(__file__).parent / f"logo-{mode}.svg").write_text(svg)
