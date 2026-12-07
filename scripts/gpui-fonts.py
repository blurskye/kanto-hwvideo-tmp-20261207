#!/usr/bin/env python3
"""Make the GPUI app's static fonts from the faces the web app bundles.

GPUI 0.2.1 on Linux ignores variable-font weights, so Inter is cut into static
instances at the weights the interface uses. Each face gets its own family name, so an installed Inter or
JetBrains Mono never takes its place. Inter keeps the web's letter spacing
(-0.005em) in its advances, because GPUI has no letter spacing.

  uv run --with fonttools==4.60.1 --with brotli==1.1.0 python3 scripts/gpui-fonts.py
"""
from pathlib import Path
from tempfile import TemporaryDirectory

from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parents[1]
WEB = ROOT / "frontends/graphical/shared/assets/fonts"
OUT = ROOT / "frontends/native/desktop/assets/fonts"
SANS = "Kanto Inter"
MONO = "Kanto JetBrains Mono"
LETTER_SPACING_EM = -0.005


def rename(font, family, style, weight, italic):
    names = font["name"]
    for record in list(names.names):
        if record.nameID in (1, 2, 3, 4, 6, 16, 17, 21, 22, 25):
            names.removeNames(nameID=record.nameID)
    full = f"{family} {style}"
    postscript = f"{family}-{style}".replace(" ", "")
    for name_id, value in ((1, family), (2, style), (3, postscript), (4, full), (6, postscript)):
        names.setName(value, name_id, 3, 1, 0x409)
    os2 = font["OS/2"]
    os2.usWeightClass = weight
    # Italic, bold and regular bits; GPUI matches on the weight class and this.
    os2.fsSelection &= ~0b1100001
    os2.fsSelection |= 0b1 if italic else (0b1000000 if weight == 400 else 0)
    font["head"].macStyle = 0b10 if italic else 0
    font["post"].italicAngle = font["post"].italicAngle if italic else 0


def track(font, em):
    delta = round(em * font["head"].unitsPerEm)
    metrics = font["hmtx"].metrics
    for glyph, (advance, lsb) in metrics.items():
        # Marks and other zero- or near-zero-width glyphs keep their advance.
        if advance > 4 * abs(delta):
            metrics[glyph] = (advance + delta, lsb)


def inter(out, source, weight, style, italic):
    font = TTFont(WEB / source, recalcTimestamp=False)
    font.flavor = None
    # opsz 14 is Inter's text size; 13px interface text is drawn with it.
    axes = {"wght": weight}
    if "opsz" in [axis.axisTag for axis in font["fvar"].axes]:
        axes["opsz"] = 14
    font = instantiateVariableFont(font, axes, inplace=False)
    track(font, LETTER_SPACING_EM)
    rename(font, SANS, style, weight, italic)
    font.save(out / f"KantoInter-{style}.ttf")


def mono(out, source, weight, style):
    font = TTFont(WEB / source, recalcTimestamp=False)
    font.flavor = None
    rename(font, MONO, style, weight, False)
    font.save(out / f"KantoJetBrainsMono-{style}.ttf")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=OUT) as staging:
        out = Path(staging)
        inter(out, "InterVariable.woff2", 400, "Regular", False)
        # The mock sets 450 on tabs and sidebar rows.
        inter(out, "InterVariable.woff2", 450, "Book", False)
        inter(out, "InterVariable.woff2", 500, "Medium", False)
        inter(out, "InterVariable.woff2", 600, "SemiBold", False)
        inter(out, "InterVariable-Italic.woff2", 400, "Italic", True)
        mono(out, "JetBrainsMono-Regular.woff2", 400, "Regular")
        mono(out, "JetBrainsMono-Medium.woff2", 500, "Medium")
        for licence in ("Inter-LICENSE.txt", "JetBrainsMono-LICENSE.txt"):
            (out / licence).write_bytes((WEB / licence).read_bytes())
        for face in sorted(out.iterdir()):
            face.replace(OUT / face.name)


if __name__ == "__main__":
    main()
