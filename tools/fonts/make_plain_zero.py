"""Makes the tiny "plain zero" fonts that web/css/app.css carries as data: URLs.

Why: IBM Plex Mono draws its zero with a dot inside. In the medium and
semi-bold weights at 10 to 12 px the dot fills the hole and the zero reads
as an 8 or a 9. The font has a zero without the dot (glyph zero.alt02,
feature ss04), but the copy Google Fonts serves has that feature stripped,
so CSS cannot switch it on. This script cuts that one glyph out of the
original font and maps it to the digit zero; app.css then lays it over the
Google font for U+0030 only, in the weights 500 and 600.

Source font: npm package @ibm/plex-mono (fonts/complete/woff2).
IBM Plex is Copyright 2017 IBM Corp., SIL Open Font License 1.1; "Plex" is
a reserved font name, so the cut-down font is named "GTOpen Zero". The
copyright and license lines stay in the font's name table.

Use:  pip install fonttools brotli
      python tools/fonts/make_plain_zero.py IBMPlexMono-SemiBold.woff2 SemiBold
      python tools/fonts/make_plain_zero.py IBMPlexMono-Medium.woff2 Medium
Prints the base64 text for the src: url(data:font/woff2;base64,...) line.
"""
import base64
import io
import sys

from fontTools import subset
from fontTools.ttLib import TTFont


def main():
    src, style = sys.argv[1], sys.argv[2]
    font = TTFont(src)
    for table in font["cmap"].tables:
        if 0x30 in table.cmap:
            table.cmap[0x30] = "zero.alt02"
    opts = subset.Options()
    opts.layout_features = []
    opts.name_IDs = [0, 1, 2, 4, 6, 13, 14]
    opts.notdef_outline = False
    opts.hinting = False
    sub = subset.Subsetter(opts)
    sub.populate(unicodes=[0x30])
    sub.subset(font)
    for rec in font["name"].names:
        if rec.nameID in (1, 4):
            rec.string = f"GTOpen Zero {style}"
        elif rec.nameID == 6:
            rec.string = f"GTOpenZero-{style}"
    font.flavor = "woff2"
    out = io.BytesIO()
    font.save(out)
    print(base64.b64encode(out.getvalue()).decode())


if __name__ == "__main__":
    main()
