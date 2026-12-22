#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Generator for the 8bitdo4linux controller artwork.

Single source of truth: writes controller-{front,back,top}[-dark].svg and
hotspots.json, so the hit-test shapes always match the drawing.
Original vector work built from simple geometry; positions and proportions
were measured on the device's layout renders, nothing was traced or embedded.
"""
import json
import math
import os

OUT = os.path.dirname(os.path.abspath(__file__))
W = 900
CX = W / 2
VIEW_H = {"front": 700, "back": 700, "top": 430}

# --------------------------------------------------------------------------
# palettes: every role has a hex value that is unique inside its theme, so an
# app can recolour by plain string replacement (see README.md)
PALETTES = {
    "light": {
        "outline": "#3d3846",
        "body": "#f6f5f4",
        "body-shade": "#deddda",
        "body-hi": "#fefefe",
        "well": "#e8e7e4",
        "shoulder": "#ecebe8",
        "trigger": "#e2e0dd",
        "part": "#2e2b33",
        "part-hi": "#45414c",
        "part-rim": "#17151a",
        "key": "#fcfcfb",
        "key-edge": "#9a9996",
        "key-glyph": "#77767b",
        "home-ring": "#8f8e8b",
        "detail": "#c0bfbc",
        "label": "#b5b3b0",
        "led-off": "#5e5c64",
        "led-on": "#3584e4",
        "pin": "#c8a84a",
        "acc-a": "#33d17a",
        "acc-b": "#ed333b",
        "acc-x": "#33b6e4",
        "acc-y": "#f5d000",
    },
    "dark": {
        "outline": "#0d0c10",
        "body": "#46434e",
        "body-shade": "#312f37",
        "body-hi": "#4d4a55",
        "well": "#3b3842",
        "shoulder": "#524f5a",
        "trigger": "#5a5762",
        "part": "#1c1a1f",
        "part-hi": "#2f2c33",
        "part-rim": "#0a090c",
        "key": "#605d68",
        "key-edge": "#211f25",
        "key-glyph": "#c0bfbc",
        "home-ring": "#9a9996",
        "detail": "#35323b",
        "label": "#77747f",
        "led-off": "#77767b",
        "led-on": "#62a0ea",
        "pin": "#b89a40",
        "acc-a": "#57e389",
        "acc-b": "#ff6a6a",
        "acc-x": "#62c6f0",
        "acc-y": "#f8e45c",
    },
}
for _n, _p in PALETTES.items():
    assert len(set(_p.values())) == len(_p), f"palette {_n} has duplicate colours"
assert PALETTES["light"].keys() == PALETTES["dark"].keys()

SW_BODY = 3.0   # silhouette
SW = 2.0        # parts


# --------------------------------------------------------------------------
# geometry helpers
def mirror(p):
    return (W - p[0], p[1])


def mx(x):
    return W - x


def bez(seg, t):
    p0, c1, c2, p3 = seg
    u = 1 - t
    return tuple(u**3 * p0[i] + 3 * u * u * t * c1[i] + 3 * u * t * t * c2[i] + t**3 * p3[i]
                 for i in (0, 1))


def f(v):
    s = f"{v:.2f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def pt(p):
    return f"{f(p[0])},{f(p[1])}"


def sym_path(half):
    """half: right-half cubic segments from top centre to bottom centre."""
    d = [f"M{pt(half[0][0])}"]
    d += [f"C{pt(c1)} {pt(c2)} {pt(p3)}" for _, c1, c2, p3 in half]
    d += [f"C{pt(mirror(c2))} {pt(mirror(c1))} {pt(mirror(p0))}" for p0, c1, c2, _ in reversed(half)]
    return " ".join(d) + " Z"


def sym_poly(half, n=40):
    right = [bez(s, i / n) for s in half for i in range(n)] + [half[-1][3]]
    return right + [mirror(p) for p in reversed(right)][1:]


def segs_path(segs, close=True):
    d = [f"M{pt(segs[0][0])}"] + [f"C{pt(c1)} {pt(c2)} {pt(p3)}" for _, c1, c2, p3 in segs]
    return " ".join(d) + (" Z" if close else "")


def segs_poly(segs, n=24):
    return [bez(s, i / n) for s in segs for i in range(n)]


def mirror_segs(segs):
    return [tuple(mirror(p) for p in s) for s in segs]


def top_y(poly, x):
    ys = []
    for i in range(len(poly)):
        (x0, y0), (x1, y1) = poly[i], poly[(i + 1) % len(poly)]
        if (x0 <= x < x1) or (x1 <= x < x0):
            ys.append(y0 + (x - x0) / (x1 - x0) * (y1 - y0))
    return min(ys) if ys else None


def visible_band(shape, occluders, step=2.0):
    """polygon of the part of `shape` sticking out above all occluders."""
    xs = [p[0] for p in shape]
    tops, bots = [], []
    x = min(xs) + 0.01
    while x < max(xs):
        t = top_y(shape, x)
        b = [v for v in (top_y(o, x) for o in occluders) if v is not None]
        if t is not None and b and min(b) > t + 0.5:
            tops.append((x, t))
            bots.append((x, min(b)))
        x += step
    return tops + bots[::-1]


def rrect(x, y, w, h, r):
    if isinstance(r, (int, float)):
        r = (r, r, r, r)
    tl, tr, br, bl = r
    s = f"M{f(x + tl)},{f(y)} H{f(x + w - tr)} "
    if tr:
        s += f"A{f(tr)},{f(tr)} 0 0 1 {f(x + w)},{f(y + tr)} "
    s += f"V{f(y + h - br)} "
    if br:
        s += f"A{f(br)},{f(br)} 0 0 1 {f(x + w - br)},{f(y + h)} "
    s += f"H{f(x + bl)} "
    if bl:
        s += f"A{f(bl)},{f(bl)} 0 0 1 {f(x)},{f(y + h - bl)} "
    s += f"V{f(y + tl)} "
    if tl:
        s += f"A{f(tl)},{f(tl)} 0 0 1 {f(x + tl)},{f(y)} "
    return s + "Z"


def rect_poly(x, y, w, h):
    return [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]


# --------------------------------------------------------------------------
# stroke font for the few labels: unit height 1, centred on 0,0
FONT = {
    "L": "M-.28,-.5 V.5 H.3",
    "T": "M-.34,-.5 H.34 M0,-.5 V.5",
    "B": "M-.28,.5 V-.5 H.06 A.24,.24 0 0 1 .06,-.02 H-.28 M.06,-.02 H.1 A.26,.26 0 0 1 .1,.5 H-.28",
    "R": "M-.28,.5 V-.5 H.06 A.25,.25 0 0 1 .06,0 H-.28 M.02,0 L.32,.5",
    "P": "M-.28,.5 V-.5 H.06 A.25,.25 0 0 1 .06,0 H-.28",
    "1": "M-.22,-.26 L.08,-.5 V.5",
    "2": "M-.3,-.26 A.3,.26 0 1 1 .24,-.02 L-.32,.5 H.34",
    "4": "M.16,.5 V-.5 L-.34,.22 H.36",
    "A": "M-.38,.5 L0,-.5 L.38,.5 M-.24,.16 H.24",
    "X": "M-.34,-.5 L.34,.5 M.34,-.5 L-.34,.5",
    "Y": "M-.38,-.5 L0,.02 L.38,-.5 M0,.02 V.5",
}
ADV = 0.82


def text_path(s):
    """returns list of (dx, path) per glyph for a string centred on 0."""
    n = len(s)
    return [((i - (n - 1) / 2) * ADV, FONT[ch]) for i, ch in enumerate(s)]


class Doc:
    def __init__(self, pal, view):
        self.p, self.view = pal, view
        self.out, self.hot = [], []

    def c(self, role):
        return self.p[role]

    def add(self, *s):
        self.out.extend(x for x in s if x)

    def path(self, d, fill, stroke="outline", sw=SW, extra=""):
        st = (f' stroke="{self.c(stroke)}" stroke-width="{f(sw)}" stroke-linejoin="round"'
              if stroke else "")
        return f'<path d="{d}" fill="{self.c(fill) if fill else "none"}"{st}{extra}/>'

    def circle(self, cx, cy, r, fill, stroke="outline", sw=SW, extra=""):
        st = f' stroke="{self.c(stroke)}" stroke-width="{f(sw)}"' if stroke else ""
        return (f'<circle cx="{f(cx)}" cy="{f(cy)}" r="{f(r)}" '
                f'fill="{self.c(fill) if fill else "none"}"{st}{extra}/>')

    def line(self, d, role, sw, extra=""):
        return (f'<path d="{d}" fill="none" stroke="{self.c(role)}" stroke-width="{f(sw)}" '
                f'stroke-linecap="round" stroke-linejoin="round"{extra}/>')

    def label(self, s, x, y, h, role, sw):
        out = []
        for dx, d in text_path(s):
            out.append(self.line(d, role, sw / h,
                                 extra=f' transform="translate({f(x + dx * h)},{f(y)}) scale({f(h)})"'))
        return "".join(out)

    def hs_circle(self, id_, cx, cy, r, **meta):
        self.hot.append(dict(id=id_, view=self.view, shape="circle",
                             cx=round(cx, 1), cy=round(cy, 1), r=round(r, 1), **meta))

    def hs_poly(self, id_, poly, **meta):
        self.hot.append(dict(id=id_, view=self.view, shape="polygon",
                             points=[[round(x, 1), round(y, 1)] for x, y in poly], **meta))

    def hs_rect(self, id_, x, y, w, h, **meta):
        self.hot.append(dict(id=id_, view=self.view, shape="rect", x=round(x, 1), y=round(y, 1),
                             w=round(w, 1), h=round(h, 1), **meta))

    def svg(self, title):
        return (f'<?xml version="1.0" encoding="UTF-8"?>\n'
                f'<!-- SPDX-License-Identifier: GPL-3.0-or-later. Original artwork for 8bitdo4linux. -->\n'
                f'<svg xmlns="http://www.w3.org/2000/svg" version="1.1" '
                f'viewBox="0 0 {W} {VIEW_H[self.view]}">\n<title>{title}</title>\n'
                + "\n".join(self.out) + "\n</svg>\n")


# --------------------------------------------------------------------------
# silhouette shared by front and back (right half, top centre -> bottom centre)
BODY_HALF = [
    ((450, 47), (520, 47), (580, 47), (614, 50)),
    ((614, 50), (690, 56), (780, 78), (812, 104)),
    ((812, 104), (845, 130), (868, 200), (880, 290)),
    ((880, 290), (892, 370), (902, 470), (898, 540)),
    ((898, 540), (894, 600), (870, 640), (830, 656)),
    ((830, 656), (815, 662), (800, 666), (792, 662)),
    ((792, 662), (784, 658), (700, 520), (672, 492)),
    ((672, 492), (650, 472), (630, 465), (590, 465)),
    ((590, 465), (540, 465), (500, 465), (450, 465)),
]
BODY_D = sym_path(BODY_HALF)
BODY_POLY = sym_poly(BODY_HALF)
LIP = 9  # visible thickness under the face

# soft highlight on the upper face
FACE_HI = [
    ((450, 58), (520, 58), (580, 58), (612, 61)),
    ((612, 61), (700, 68), (784, 92), (804, 114)),
    ((804, 114), (790, 116), (700, 98), (612, 100)),
    ((612, 100), (560, 102), (500, 104), (450, 104)),
]

# shoulder bumper, front view, player's right; drawn behind the body
BUMPER_FRONT_R = [
    ((602, 62), (604, 42), (640, 33), (690, 33)),
    ((690, 33), (752, 34), (804, 58), (828, 106)),
    ((828, 106), (812, 124), (720, 90), (602, 62)),
]


def body(d):
    d.add('<g id="body">',
          d.path(BODY_D, "body-shade", sw=SW_BODY, extra=f' transform="translate(0,{LIP})"'),
          d.path(BODY_D, "body", sw=SW_BODY),
          d.path(sym_path(FACE_HI), "body-hi", stroke=None),
          '</g>')


# --------------------------------------------------------------------------
# front view
def front_bumpers(d):
    for side, segs in (("rb", BUMPER_FRONT_R), ("lb", mirror_segs(BUMPER_FRONT_R))):
        d.add(d.path(segs_path(segs), "shoulder", extra=f' id="btn-{side}"'))
        d.hs_poly(f"btn-{side}", visible_band(segs_poly(segs), [BODY_POLY]),
                  player_side="right" if side == "rb" else "left")


def stick(d, id_stick, id_btn, cx, cy):
    d.add(f'<g id="{id_stick}">',
          d.circle(cx, cy, 73, "well", stroke=None),
          d.circle(cx, cy + 3, 66, "outline", stroke=None, extra=' opacity="0.16"'),
          f'<g id="{id_btn}">',
          d.circle(cx, cy, 64, "part-rim", stroke="outline", sw=SW),
          d.circle(cx, cy, 52, "part", stroke=None),
          d.circle(cx, cy, 52, None, stroke="part-hi", sw=2),
          d.circle(cx, cy + 2, 39, "part-rim", stroke=None, extra=' opacity="0.6"'),
          d.circle(cx, cy, 38, "part-hi", stroke=None),
          '</g></g>')
    d.hs_circle(id_stick, cx, cy, 73)
    d.hs_circle(id_btn, cx, cy, 64)


def dpad(d, cx, cy):
    hw, L, rr = 28.5, 77.5, 9
    d.add('<g id="dpad">', d.circle(cx, cy, 89, "well", stroke=None))
    cross = (f"M{f(cx - hw)},{f(cy - L + rr)} A{rr},{rr} 0 0 1 {f(cx - hw + rr)},{f(cy - L)} "
             f"H{f(cx + hw - rr)} A{rr},{rr} 0 0 1 {f(cx + hw)},{f(cy - L + rr)} V{f(cy - hw)} "
             f"H{f(cx + L - rr)} A{rr},{rr} 0 0 1 {f(cx + L)},{f(cy - hw + rr)} V{f(cy + hw - rr)} "
             f"A{rr},{rr} 0 0 1 {f(cx + L - rr)},{f(cy + hw)} H{f(cx + hw)} V{f(cy + L - rr)} "
             f"A{rr},{rr} 0 0 1 {f(cx + hw - rr)},{f(cy + L)} H{f(cx - hw + rr)} "
             f"A{rr},{rr} 0 0 1 {f(cx - hw)},{f(cy + L - rr)} V{f(cy + hw)} H{f(cx - L + rr)} "
             f"A{rr},{rr} 0 0 1 {f(cx - L)},{f(cy + hw - rr)} V{f(cy - hw + rr)} "
             f"A{rr},{rr} 0 0 1 {f(cx - L + rr)},{f(cy - hw)} H{f(cx - hw)} Z")
    d.add(d.path(cross, "outline", stroke=None, extra=' transform="translate(0,4)" opacity="0.16"'),
          d.path(cross, "part-rim", stroke=None))
    # arms: inset faces, each its own element
    ins = 5
    arms = {
        "btn-up": (cx - hw + ins, cy - L + ins, 2 * hw - 2 * ins, L - hw - ins + 1, (rr - 3, rr - 3, 0, 0), (0, -1)),
        "btn-down": (cx - hw + ins, cy + hw - 1, 2 * hw - 2 * ins, L - hw - ins + 1, (0, 0, rr - 3, rr - 3), (0, 1)),
        "btn-left": (cx - L + ins, cy - hw + ins, L - hw - ins + 1, 2 * hw - 2 * ins, (rr - 3, 0, 0, rr - 3), (-1, 0)),
        "btn-right": (cx + hw - 1, cy - hw + ins, L - hw - ins + 1, 2 * hw - 2 * ins, (0, rr - 3, rr - 3, 0), (1, 0)),
    }
    for id_, (x, y, w, h, r, (dx, dy)) in arms.items():
        ax, ay = cx + dx * 52, cy + dy * 52
        px, py = -dy, dx  # perpendicular
        tri = (f"M{f(ax + dx * 9)},{f(ay + dy * 9)} L{f(ax - dx * 5 + px * 10)},{f(ay - dy * 5 + py * 10)} "
               f"L{f(ax - dx * 5 - px * 10)},{f(ay - dy * 5 - py * 10)} Z")
        d.add(f'<g id="{id_}">', d.path(rrect(x, y, w, h, r), "part", stroke=None),
              d.path(tri, "part-hi", stroke=None), '</g>')
        d.hs_poly(id_, rect_poly(*{
            "btn-up": (cx - hw, cy - L, 2 * hw, L - hw),
            "btn-down": (cx - hw, cy + hw, 2 * hw, L - hw),
            "btn-left": (cx - L, cy - hw, L - hw, 2 * hw),
            "btn-right": (cx + hw, cy - hw, L - hw, 2 * hw)}[id_]))
    d.add(d.path(rrect(cx - hw + ins, cy - hw + ins - 1, 2 * (hw - ins), 2 * (hw - ins) + 2, 0), "part", stroke=None),
          d.circle(cx, cy, 17, "part-rim", stroke=None, extra=' opacity="0.7"'),
          d.circle(cx, cy + 1.5, 15, "part-hi", stroke=None),
          d.path(cross, None, stroke="outline", sw=SW),
          '</g>')


def face_buttons(d, cx, cy):
    off, r = 64.5, 31
    for key, (dx, dy) in {"y": (0, -off), "x": (-off, 0), "b": (off, 0), "a": (0, off)}.items():
        x, y = cx + dx, cy + dy
        d.add(f'<g id="btn-{key}">',
              d.circle(x, y + 4, r, "outline", stroke=None, extra=' opacity="0.2"'),
              d.circle(x, y, r, "part-rim"),
              d.circle(x, y - 2, r - 5, "part", stroke=None),
              d.label(key.upper(), x, y - 1, 27, f"acc-{key}", 5.2),
              '</g>')
        d.hs_circle(f"btn-{key}", x, y, r)


STAR = " ".join(
    ("M" if i == 0 else "L") + f"{f(math.cos(-math.pi / 2 + i * math.pi / 5) * (8 if i % 2 == 0 else 3.6))},"
    f"{f(math.sin(-math.pi / 2 + i * math.pi / 5) * (8 if i % 2 == 0 else 3.6) + 0.6)}"
    for i in range(10)) + " Z"


def key(d, id_, x, y, r, glyph, gsw=1.8):
    d.add(f'<g id="{id_}">',
          d.circle(x, y + 3, r, "outline", stroke=None, extra=' opacity="0.14"'),
          d.circle(x, y, r, "key", stroke="key-edge", sw=SW),
          d.line(glyph, "key-glyph", gsw, extra=f' transform="translate({f(x)},{f(y)})"') if glyph else "",
          '</g>')
    d.hs_circle(id_, x, y, r)


def centre_cluster(d):
    key(d, "btn-select", 333, 133, 21.5, "M-8,0 H8", 2.6)
    key(d, "btn-start", 567, 133, 21.5, "M-8,0 H8 M0,-8 V8", 2.6)
    # home: grey ring + light cap with a neutral house glyph
    hx, hy = 450, 133
    d.add('<g id="btn-home">',
          d.circle(hx, hy + 3, 29, "outline", stroke=None, extra=' opacity="0.14"'),
          d.circle(hx, hy, 28.5, "home-ring", stroke="key-edge", sw=SW),
          d.circle(hx, hy, 21, "key", stroke=None),
          d.line("M-9,-1 L0,-9 L9,-1 M-6.5,-3 V8 H6.5 V-3", "key-glyph", 2.4,
                 extra=f' transform="translate({hx},{hy})"'),
          '</g>')
    d.hs_circle("btn-home", hx, hy, 28.5)
    key(d, "btn-share", 389, 200, 22, rrect(-7.5, -7.5, 15, 15, 3.5), 2.2)
    key(d, "btn-star", 511, 200, 22, STAR, 2.0)
    d.add(d.circle(450, 200, 5, "led-off", stroke=None, extra=' id="led-status"'))
    # profile pill + three vertical profile LEDs
    d.add('<g id="btn-profile">',
          d.path(rrect(428, 267, 44, 25, 12.5), "outline", stroke=None, extra=' opacity="0.14"'),
          d.path(rrect(428, 264, 44, 25, 12.5), "key", stroke="key-edge", sw=SW),
          '</g>')
    d.hs_rect("btn-profile", 428, 264, 44, 25)
    for i, y in enumerate((336.5, 353.5, 371)):
        d.add(d.circle(450, y, 4.5, "led-off", stroke=None, extra=f' id="led-{i + 1}"'))


def front(pal):
    d = Doc(pal, "front")
    front_bumpers(d)
    body(d)
    stick(d, "stick-left", "btn-l3", 190, 210)
    dpad(d, 326, 353.5)
    stick(d, "stick-right", "btn-r3", 574, 353.5)
    face_buttons(d, 710, 210)
    centre_cluster(d)
    return d


# --------------------------------------------------------------------------
# back view: seen from behind, so the player's right hand is on the image LEFT
BACK_TRIGGER_IMGLEFT = [  # player's RT
    ((96, 128), (88, 100), (96, 56), (140, 45)),
    ((140, 45), (176, 37), (206, 44), (210, 66)),
    ((210, 66), (214, 92), (210, 120), (200, 134)),
    ((200, 134), (172, 142), (122, 142), (96, 128)),
]
BACK_BUMPER_IMGLEFT = [  # player's RB
    ((200, 64), (204, 40), (236, 31), (268, 32)),
    ((268, 32), (290, 33), (296, 48), (290, 62)),
    ((290, 62), (282, 74), (240, 74), (200, 64)),
]
PADDLE_IMGLEFT = [  # player's right paddle, PR
    ((216, 290), (240, 288), (272, 288), (290, 291)),
    ((290, 291), (302, 294), (302, 306), (302, 318)),
    ((302, 318), (302, 334), (302, 350), (286, 356)),
    ((286, 356), (262, 362), (250, 376), (240, 400)),
    ((240, 400), (232, 420), (216, 424), (208, 410)),
    ((208, 410), (196, 384), (192, 340), (200, 306)),
    ((200, 306), (203, 296), (208, 291), (216, 290)),
]


def back(pal):
    d = Doc(pal, "back")
    body(d)
    # bumpers sit on the top edge, partly behind the triggers
    for side, segs, ps in (("rb", BACK_BUMPER_IMGLEFT, "right"),
                           ("lb", mirror_segs(BACK_BUMPER_IMGLEFT), "left")):
        d.add(d.path(segs_path(segs), "outline", stroke=None, extra=' transform="translate(0,4)" opacity="0.16"'),
              d.path(segs_path(segs), "shoulder", extra=f' id="btn-{side}"'))
        d.hs_poly(f"btn-{side}", segs_poly(segs, 12), player_side=ps)
    # grip seams
    seam = [((158, 136), (140, 300), (112, 500), (88, 640))]
    for s in (seam, mirror_segs(seam)):
        d.add(d.line(segs_path(s, close=False), "detail", 2))
    # triggers in front of the shell
    for side, segs, ps in (("rt", BACK_TRIGGER_IMGLEFT, "right"),
                           ("lt", mirror_segs(BACK_TRIGGER_IMGLEFT), "left")):
        d.add(f'<g id="trigger-{side}">',
              d.path(segs_path(segs), "outline", stroke=None, extra=' transform="translate(0,5)" opacity="0.16"'),
              d.path(segs_path(segs), "trigger", extra=f' id="btn-{side}"'),
              '</g>')
        poly = segs_poly(segs)
        d.hs_poly(f"btn-{side}", poly, player_side=ps)
        d.hs_poly(f"trigger-{side}", poly, player_side=ps)
    # trigger-stop slide switches (decorative)
    for x, knob_left in ((315, True), (585, False)):
        kx = x - 15 if knob_left else x + 15
        d.add('<g class="deco">',
              d.path(rrect(x - 30, 138, 60, 25, 12.5), "well", stroke="key-edge", sw=SW),
              d.circle(kx, 150.5, 10.5, "key", stroke="key-edge", sw=1.5),
              d.circle(x - 17 if knob_left else x + 17, 128, 2.5, "detail", stroke=None),
              d.line(f"M{x - 8},128 H{x + 8}" if knob_left else f"M{x - 8},128 H{x + 8}", "detail", 4),
              '</g>')
    # label area (decorative)
    d.add(d.path(rrect(338, 198, 224, 92, 6), "well", stroke=None))
    # paddles
    for id_, segs, ps, lx in (("btn-pr", PADDLE_IMGLEFT, "right", 345),
                              ("btn-pl", mirror_segs(PADDLE_IMGLEFT), "left", 557)):
        d.add(f'<g id="{id_}">',
              d.path(segs_path(segs), "outline", stroke=None, extra=' transform="translate(0,4)" opacity="0.16"'),
              d.path(segs_path(segs), "trigger"),
              '</g>',
              d.label("P1" if id_ == "btn-pr" else "P2", lx, 328, 15, "label", 3.6))
        d.hs_poly(id_, segs_poly(segs, 10), player_side=ps)
    # BT / 2.4G mode switch and pogo pins (decorative)
    d.add('<g class="deco">',
          d.path(rrect(433, 334, 34, 18, 9), "well", stroke="key-edge", sw=1.5),
          d.circle(442, 343, 7, "key", stroke="key-edge", sw=1.2),
          d.line("M-3,-4 L3,2 L0,5 V-5 L3,-2 L-3,4", "label", 1.4, extra=' transform="translate(422,343)"'),
          d.line("M-4,2 A5,5 0 0 1 4,2 M-7,-1 A9,9 0 0 1 7,-1", "label", 1.4,
                 extra=' transform="translate(480,344)"'),
          '</g>')
    for x in (417, 450, 483):
        d.add(d.circle(x, 383, 6.5, "pin", stroke="key-edge", sw=1.2),
              d.circle(x, 383, 2.5, "home-ring", stroke=None))
    return d


# --------------------------------------------------------------------------
# top view: looking at the top edge, front face down; player's left on the left
TOP_HALF = [
    ((450, 142), (560, 142), (626, 142), (648, 140)),
    ((648, 140), (704, 128), (744, 40), (802, 37)),
    ((802, 37), (856, 34), (898, 120), (898, 200)),
    ((898, 200), (898, 292), (846, 357), (782, 357)),
    ((782, 357), (700, 357), (560, 352), (450, 352)),
]


def top(pal):
    d = Doc(pal, "top")
    # stick tops and face buttons peeking out below the front edge
    for x in (182, 577):
        d.add(d.path(rrect(x - 26, 340, 52, 50, 4), "home-ring", stroke="outline", sw=SW),
              d.path(rrect(x - 52, 386, 104, 25, 12), "part", stroke="outline", sw=SW))
    for x in (652, 718, 784):
        d.add(d.path(rrect(x - 28, 340, 56, 28, 10), "part", stroke="outline", sw=SW))
    d.add('<g id="body">',
          d.path(sym_path(TOP_HALF), "body-shade", sw=SW_BODY, extra=' transform="translate(0,6)"'),
          d.path(sym_path(TOP_HALF), "body", sw=SW_BODY),
          '</g>')
    # grip bulb seam lines
    d.add(d.line("M108,40 C140,56 162,80 176,100", "detail", 2),
          d.line("M792,40 C760,56 738,80 724,100", "detail", 2))
    for side in ("l", "r"):
        def X(x, w=0):
            return x if side == "l" else W - x - w
        t, b, k = f"btn-{side}t", f"btn-{side}b", f"btn-{side}4"
        ps = "left" if side == "l" else "right"
        # LB: wide plate, top-inner corner cut out by L4
        lb_x, lb_y, lb_w, lb_h = X(75, 203), 222, 203, 90
        d.add(d.path(rrect(lb_x, lb_y + 4, lb_w, lb_h, (4, 4, 26, 26)), "outline", stroke=None,
                     extra=' opacity="0.14"'),
              d.path(rrect(lb_x, lb_y, lb_w, lb_h, (4, 4, 26, 26) if side == "l" else (4, 4, 26, 26)),
                     "shoulder", extra=f' id="{b}"'),
              d.label(f"{side.upper()}B", X(75, 125) + 62, 272, 20, "label", 4.2))
        lt_x, lt_y, lt_w, lt_h = X(75, 125), 95, 125, 124
        l4_x, l4_y, l4_w, l4_h = X(200, 78), 192, 78, 58
        d.add(d.path(rrect(lt_x, lt_y + 4, lt_w, lt_h, (28, 28, 4, 4)), "outline", stroke=None,
                     extra=' opacity="0.14"'),
              f'<g id="trigger-{side}t">',
              d.path(rrect(lt_x, lt_y, lt_w, lt_h, (28, 28, 4, 4)), "trigger", extra=f' id="{t}"'),
              '</g>',
              d.label(f"{side.upper()}T", lt_x + lt_w / 2, 158, 20, "label", 4.2),
              d.path(rrect(l4_x, l4_y + 3, l4_w, l4_h, 10), "outline", stroke=None, extra=' opacity="0.14"'),
              d.path(rrect(l4_x, l4_y, l4_w, l4_h, 10), "key", extra=f' id="{k}"'),
              d.label(f"{side.upper()}4", l4_x + l4_w / 2, 221, 14, "label", 3.4))
        d.hs_rect(t, lt_x, lt_y, lt_w, lt_h, player_side=ps)
        d.hs_rect(f"trigger-{side}t", lt_x, lt_y, lt_w, lt_h, player_side=ps)
        d.hs_rect(k, l4_x, l4_y, l4_w, l4_h, player_side=ps)
        if side == "l":
            lb_poly = [(75, 222), (200, 222), (200, 250), (278, 250), (278, 312), (75, 312)]
        else:
            lb_poly = [(W - x, y) for x, y in [(75, 222), (200, 222), (200, 250), (278, 250), (278, 312), (75, 312)]]
        d.hs_poly(b, lb_poly, player_side=ps)
    # top edge details: LED slots, pair button, USB-C, mic/LED hole, seam (decorative)
    d.add('<g class="deco">',
          d.path(rrect(339, 243, 22, 9, 4.5), "detail", stroke=None),
          d.path(rrect(539, 243, 22, 9, 4.5), "detail", stroke=None),
          d.circle(387, 247, 12, "key", stroke="key-edge", sw=SW),
          d.path(rrect(417, 238, 66, 19, 9.5), "part-rim", stroke="key-edge", sw=SW),
          d.path(rrect(427, 245, 46, 5, 2.5), "part-hi", stroke=None),
          d.circle(514, 247, 4.5, "part-rim", stroke=None),
          d.line("M300,264 H600", "detail", 2),
          '</g>')
    return d


def main():
    hot_all = []
    for theme, pal in PALETTES.items():
        for view, fn in (("front", front), ("back", back), ("top", top)):
            d = fn(pal)
            name = f"controller-{view}{'' if theme == 'light' else '-dark'}.svg"
            with open(os.path.join(OUT, name), "w") as fh:
                fh.write(d.svg(f"Game controller, {view} view"))
            if theme == "light":
                hot_all += d.hot
    meta = {
        "viewBox": {v: [0, 0, W, h] for v, h in VIEW_H.items()},
        "note": ("Shapes in viewBox units of the matching controller-<view>.svg (light and dark "
                 "share geometry). Back view is seen from behind: the player's right hand is on "
                 "the image's left. player_side names the hand a control belongs to."),
        "hotspots": hot_all,
    }
    with open(os.path.join(OUT, "hotspots.json"), "w") as fh:
        json.dump(meta, fh, indent=1)
    print("ok", len(hot_all), "hotspots")


if __name__ == "__main__":
    main()
