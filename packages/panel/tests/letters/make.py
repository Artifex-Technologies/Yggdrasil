#!/usr/bin/env python3
"""Makes the two fonts of letters.rs' tests: python3 make.py (needs fonttools). Every letter is a plain bar, each with a width of
its own, so nothing here comes from anybody's font.

system.ttf  what a system's font may have: ASCII, an e with an accent (not the accent alone) and the three dots; b and a space
            after it stand closer together
more.ttf    some letters of other scripts; the Arabic ones have forms for the beginning, the middle and the end of a word, and the
            accent stands on the letter before it, the Thai mark above it. Its lines are higher. The face U+1F600 has no outline, as in a font of coloured pictures.
"""

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables._k_e_r_n import KernTable_format_0


def bar(width, height):
    pen = TTGlyphPen(None)
    pen.moveTo((40, 0))
    pen.lineTo((40, height))
    pen.lineTo((width - 40, height))
    pen.lineTo((width - 40, 0))
    pen.closePath()
    return pen.glyph()


def font(name, letters, ascent, forms=(), features="", empty=(), closer=None):
    letters = sorted(set(letters))
    cmap = {ord(c): f"u{ord(c):04X}" for c in letters}
    names = [".notdef", *cmap.values(), *forms]
    widths = {n: 300 + 7 * i for i, n in enumerate(names)}
    if "u0301" in widths:
        widths["u0301"] = 0
    glyphs = {n: bar(max(w, 120), 1000 if n == ".notdef" else 600) for n, w in widths.items()}
    for c in [" ", *empty]:
        if ord(c) in cmap:
            glyphs[cmap[ord(c)]] = TTGlyphPen(None).glyph()
    b = FontBuilder(1000, isTTF=True)
    b.setupGlyphOrder(names)
    b.setupCharacterMap(cmap)
    b.setupGlyf(glyphs)
    b.setupHorizontalMetrics({n: (widths[n], 40 if glyphs[n].numberOfContours else 0) for n in names})
    b.setupHorizontalHeader(ascent=ascent, descent=-200)
    b.setupNameTable({"familyName": name, "styleName": "Regular"})
    b.setupOS2(sTypoAscender=ascent, sTypoDescender=-200, usWinAscent=ascent, usWinDescent=200)
    b.setupPost()
    if features:
        addOpenTypeFeaturesFromString(b.font, features)
    if closer:
        pairs = KernTable_format_0()
        pairs.coverage, pairs.kernTable = 1, closer
        b.font["kern"] = newTable("kern")
        b.font["kern"].version, b.font["kern"].kernTables = 0, [pairs]
    b.font["head"].created = b.font["head"].modified = 0
    b.font.recalcTimestamp = False
    b.save(f"{name}.ttf")


font("system", [chr(c) for c in range(32, 127)] + ["é", "…"], 800, closer={("u0062", "u0020"): -100})

ARABIC = "رسائل"
JOIN = [f"u{ord(c):04X}" for c in "سئل"]
AFTER = [f"u{ord(c):04X}" for c in "را"]
RULES = "languagesystem DFLT dflt;\nlanguagesystem arab dflt;\n"
for tag, of in {"init": JOIN, "medi": JOIN, "fina": JOIN + AFTER}.items():
    RULES += f"feature {tag} {{\n" + "".join(f"  sub {n} by {n}.{tag};\n" for n in of) + f"}} {tag};\n"
FORMS = [f"{n}.{t}" for t, of in {"init": JOIN, "medi": JOIN, "fina": JOIN + AFTER}.items() for n in of]
RULES += "feature mark {\n  pos u0E4C <-300 700 0 0>;\n} mark;\n"
OTHER = "Почта" + "Αρχεία" + "מסמכים" + ARABIC + "文档、「」" + "メール" + "메일" + "ไฟล์" + "e\u0301(" + "٣،" + "\U0001f600"
font("more", OTHER, 1050, FORMS, RULES, empty=["\U0001f600"])
