#!/usr/bin/env -S uv run --script
# /// script
# dependencies = ["fonttools==4.60.1", "brotli==1.1.0"]
# ///
"""Prepares a web font for the theme: a woff2 with the Latin letters of every Czech, Slovak and
English text and the full licence in its metadata, and the CSS with a fallback face of the same
widths, so the swap moves nothing.

    scripts/theme-font.py <font.ttf> <Family> <OFL.txt> <out-dir> [--weights 400:700]
                         [--axes SOFT=100,opsz=96] [--like serif|sans] [--no-kerning] [--no-ligatures]

Prints the CSS for src/styles/fonts.css. Needs the metric twins of Arial and Times New Roman
(fonts-liberation).
"""
import argparse
import re
import sys
from pathlib import Path
from xml.sax.saxutils import escape

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.ttLib.woff2 import WOFF2FlavorData
from fontTools.varLib.instancer import instantiateVariableFont

UNICODES = [*range(0x20, 0x7F), *range(0xA0, 0x180), 0x2BC, 0x2C7, 0x2D8, 0x2D9, 0x2DB, 0x2DD,
            *range(0x2010, 0x2016), *range(0x2018, 0x201F), 0x2022, 0x2026, 0x202F, 0x2032, 0x2033,
            0x20AC, 0x2122, 0x2190, 0x2191, 0x2192, 0x2193, 0x2212, 0x2009, 0x200A]
SAMPLE = ("Nejprodávanější tričko s kapsičkou, doručení do dvou pracovních dnů a vrácení zdarma. "
          "Vŕtačka s príklepom, ktorá zvládne aj betón. Najnižšia cena za 30 dní: 1 341,00 Kč ")
TWINS = {
    "sans": ("LiberationSans", {400: ["Arial"], 700: ["Arial Bold", "Arial-BoldMT"]}),
    "serif": ("LiberationSerif", {400: ["Times New Roman"],
                                  700: ["Times New Roman Bold", "TimesNewRomanPS-BoldMT"]}),
}


def width(font: TTFont, text: str) -> float:
    cmap, metrics = font.getBestCmap(), font["hmtx"]
    return sum(metrics[cmap[ord(c)]][0] for c in text) / font["head"].unitsPerEm


def licensed(text: str) -> WOFF2FlavorData:
    """The licence travels with every copy of the font (OFL, condition 2)."""
    data = WOFF2FlavorData()
    data.metaData = ('<?xml version="1.0" encoding="UTF-8"?><metadata version="1.0"><license '
                     'url="https://openfontlicense.org"><text lang="en">'
                     f"{escape(text)}</text></license></metadata>").encode()
    return data


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("font", type=Path)
    p.add_argument("family")
    p.add_argument("ofl", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--weights", default="400")
    p.add_argument("--axes", default="", help="values of the other axes, else the font's defaults")
    p.add_argument("--like", choices=TWINS, default="sans")
    p.add_argument("--no-kerning", action="store_true", help="a fifth less for a variable font")
    p.add_argument("--no-ligatures", action="store_true", help="a tenth less for a font with many")
    a = p.parse_args()
    if not re.fullmatch(r"[A-Za-z0-9 ]+", a.family):
        sys.exit("the family name takes letters, digits and spaces")
    low, _, high = a.weights.partition(":")
    low, high = int(low), int(high or low)

    font = TTFont(a.font, recalcTimestamp=False)
    license_text = a.ofl.read_text()
    if "SIL OPEN FONT LICENSE" not in license_text.upper():
        sys.exit(f"{a.ofl} is not the SIL Open Font License")
    for name in re.findall(r'Reserved Font Names? +"?([^".,\n]+)', license_text.split("-----")[0]):
        if name.strip().lower() in a.family.lower():
            sys.exit(f'"{name}" is a Reserved Font Name: a subset needs another name')
    missing = [chr(u) for u in range(0x100, 0x180) if u not in font.getBestCmap()
               and chr(u) in "áäčďéěíĺľňóôŕřšťúůýžÁÄČĎÉĚÍĹĽŇÓÔŔŘŠŤÚŮÝŽ"]
    if missing:
        sys.exit(f"the font has no {' '.join(missing)}")
    options = Options()
    options.flavor, options.layout_features = "woff2", ["mark", "mkmk", "ccmp", "locl", "tnum", "lnum"]
    if not a.no_ligatures:
        options.layout_features.append("liga")
    if not a.no_kerning:
        options.layout_features.append("kern")
    options.name_IDs = [0, 1, 2, 3, 4, 6, 13, 14]
    subsetter = Subsetter(options)
    subsetter.populate(unicodes=UNICODES)
    subsetter.subset(font)
    if "fvar" in font:
        limits = {axis.axisTag: axis.defaultValue for axis in font["fvar"].axes}
        chosen = dict(pair.split("=") for pair in a.axes.split(",") if pair)
        if unknown := chosen.keys() - limits.keys():
            sys.exit(f"the font has no axis {', '.join(sorted(unknown))}")
        limits.update({tag: float(value) for tag, value in chosen.items()})
        limits["wght"] = (low, high) if high > low else low
        font = instantiateVariableFont(font, limits)
    for record in font["name"].names:
        if record.nameID in (1, 3, 4, 6, 16, 25):
            record.string = a.family.replace(" ", "") if record.nameID == 6 else a.family
    font.flavor, font.flavorData = "woff2", licensed(license_text)
    name = f"{a.family.lower().replace(' ', '-')}-latin-ext.woff2"
    a.out.mkdir(parents=True, exist_ok=True)
    font.save(a.out / name)
    (a.out / f"OFL-{a.family.replace(' ', '')}.txt").write_text(license_text)

    weight = f"{low} {high}" if high > low else str(low)
    print(f'@font-face {{\n  font-family: {css(a.family)};\n  src: url("../fonts/{name}") format("woff2");\n'
          f"  font-weight: {weight};\n  font-display: swap;\n}}")
    twin, faces = TWINS[a.like]
    for step, locals_ in faces.items():
        if step > high if high > low else step != (700 if low >= 600 else 400):
            continue
        shown = instantiateVariableFont(TTFont(a.out / name), {"wght": step}) if high > low else font
        style = "Bold" if step == 700 else "Regular"
        reference = TTFont(next(Path("/usr/share/fonts").rglob(f"{twin}-{style}.ttf")))
        ratio = width(shown, SAMPLE) / width(reference, SAMPLE)
        em = shown["head"].unitsPerEm * ratio
        hhea = shown["hhea"]
        source = ", ".join(f'local("{n}")' for n in locals_)
        span = ("400 500" if step == 400 else "600 700") if high > low else weight
        print(f'@font-face {{\n  font-family: "{a.family} Fallback";\n  src: {source};\n'
              f"  font-weight: {span};\n  size-adjust: {ratio:.1%};\n"
              f"  ascent-override: {hhea.ascent / em:.1%};\n  descent-override: {-hhea.descent / em:.1%};\n"
              f"  line-gap-override: {hhea.lineGap / em:.0%};\n}}")
    print(f"/* {name}: {(a.out / name).stat().st_size / 1024:.1f} kB */", file=sys.stderr)


def css(family: str) -> str:
    return family if re.fullmatch(r"[A-Za-z]+", family) else f'"{family}"'


if __name__ == "__main__":
    main()
