#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Renders previews with rsvg-convert: 2x PNGs, hotspot proof, 300 px thumbs,
and side-by-side / overlay comparisons with the layout reference renders."""
import json
import os
import subprocess
import sys

from PIL import Image

ART = os.path.dirname(os.path.abspath(__file__))
PRE = os.path.join(ART, "preview")
REF = sys.argv[1] if len(sys.argv) > 1 else None
os.makedirs(PRE, exist_ok=True)


def rsvg(src, dst, *args):
    subprocess.run(["nice", "rsvg-convert", *args, "-o", dst, src], check=True, timeout=60)


hot = json.load(open(os.path.join(ART, "hotspots.json")))
for view in ("front", "back", "top"):
    for suf in ("", "-dark"):
        n = f"controller-{view}{suf}"
        rsvg(os.path.join(ART, n + ".svg"), os.path.join(PRE, n + "@2x.png"), "-z", "2")
        rsvg(os.path.join(ART, n + ".svg"), os.path.join(PRE, n + "-300.png"), "-w", "300")
    # hotspot proof
    svg = open(os.path.join(ART, f"controller-{view}.svg")).read()
    marks = []
    for h in hot["hotspots"]:
        if h["view"] != view:
            continue
        st = 'fill="#ff0000" fill-opacity="0.12" stroke="#ff0000" stroke-width="1.5"'
        if h["shape"] == "circle":
            marks.append(f'<circle cx="{h["cx"]}" cy="{h["cy"]}" r="{h["r"]}" {st}/>')
        elif h["shape"] == "rect":
            marks.append(f'<rect x="{h["x"]}" y="{h["y"]}" width="{h["w"]}" height="{h["h"]}" {st}/>')
        else:
            pts = " ".join(f"{x},{y}" for x, y in h["points"])
            marks.append(f'<polygon points="{pts}" {st}/>')
    tmp = os.path.join(PRE, f".hot-{view}.svg")
    open(tmp, "w").write(svg.replace("</svg>", "\n".join(marks) + "\n</svg>"))
    rsvg(tmp, os.path.join(PRE, f"controller-{view}-hotspots@2x.png"), "-z", "2")
    os.remove(tmp)
    # comparison with the layout reference (1x, same pixel grid)
    if REF:
        ref = Image.open(os.path.join(REF, f"{view}.png")).convert("RGBA")
        one = os.path.join(PRE, f".1x-{view}.png")
        rsvg(os.path.join(ART, f"controller-{view}.svg"), one, "-w", "900", "-b", "#888888")
        mine = Image.open(one).convert("RGBA")
        os.remove(one)
        h = max(ref.height, mine.height)
        side = Image.new("RGBA", (1800, h), (136, 136, 136, 255))
        side.paste(ref, (0, 0))
        side.paste(mine, (900, 0))
        side.convert("RGB").save(os.path.join(PRE, f"compare-{view}.png"))
        m2 = Image.new("RGBA", ref.size, (136, 136, 136, 255))
        m2.paste(mine.crop((0, 0, 900, min(mine.height, ref.height))), (0, 0))
        Image.blend(ref, m2, 0.5).convert("RGB").save(os.path.join(PRE, f"overlay-{view}.png"))
print("rendered to", PRE)
