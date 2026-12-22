# Controller artwork for 8bitdo4linux

Original vector artwork of an Ultimate-2-style wireless pad in three views,
each in a light and a dark variant. Licence: GPL-3.0-or-later, same as the app.
It is original work: drawn from simple geometry by `gen.py`. Positions and
proportions were measured on the device's layout renders. Nothing was traced
or embedded, and there are no logos or brand names.

## Files

| File | viewBox | Content |
|---|---|---|
| `controller-front.svg` / `-dark.svg` | `0 0 900 700` | face, sticks, D-pad, ABXY, centre cluster, bumpers |
| `controller-back.svg` / `-dark.svg` | `0 0 900 700` | triggers, bumpers, PR/PL paddles, trigger-stop and mode switches (decorative); the paddles are lettered P1 (right) and P2 (left) like the button list |
| `controller-top.svg` / `-dark.svg` | `0 0 900 430` | top edge: LT/LB/L4 and RT/RB/R4, USB-C |
| `hotspots.json` | | hit-test shapes per id and view, in viewBox units |
| `gen.py` | | generator, the single source of truth (`python3 gen.py`) |
| `render.py` | | previews: `python3 render.py [ref-dir]` writes into `preview/` |

The SVGs are plain SVG 1.1: no `width` or `height`, no filters, no gradients,
no fonts, no external references. Labels are stroked paths. They render with
librsvg (`rsvg-convert`), and `Gdk.Texture.new_from_file` /
`GdkPixbuf.Pixbuf.new_from_file_at_size` load them (checked).

## Element ids

Front: `btn-a` `btn-b` `btn-x` `btn-y`, `btn-up` `btn-down` `btn-left` `btn-right`
(each D-pad arm is its own group), `stick-left` (group containing `btn-l3`),
`stick-right` (containing `btn-r3`), `btn-select` (−), `btn-home`, `btn-start` (+),
`btn-share` (square / screenshot), `btn-star` (star), `btn-profile` (pill),
`btn-lb` `btn-rb`. Decorative ids that an app may recolour: `led-status`,
`led-1` `led-2` `led-3` (profile LEDs, top to bottom), `dpad`, `body`.

Back: `trigger-lt` (group containing `btn-lt`), `trigger-rt` (containing `btn-rt`),
`btn-lb` `btn-rb`, `btn-pl` `btn-pr`. The back is **seen from behind**, so the
player's right hand appears on the image's left: PR, RT and RB are on the left
of the picture, PL, LT and LB on the right. Every hotspot in `hotspots.json` has
`player_side` set, so the app does not need to work out the mirroring.

Top: `trigger-lt`/`btn-lt`, `btn-lb`, `btn-l4`, `trigger-rt`/`btn-rt`, `btn-rb`, `btn-r4`
(L4/R4 sit on the inner side between trigger and bumper, and are only visible here).

The triggers do not appear in the front view, because they are hidden behind
the bumpers on the real device. Use the back or top view for them.

## hotspots.json

```json
{"viewBox": {"front": [0,0,900,700], "back": [...], "top": [0,0,900,430]},
 "hotspots": [
   {"id": "btn-a", "view": "front", "shape": "circle", "cx": 710, "cy": 274.5, "r": 31},
   {"id": "btn-profile", "view": "front", "shape": "rect", "x": 428, "y": 264, "w": 44, "h": 25},
   {"id": "btn-lb", "view": "top", "shape": "polygon", "points": [[75,222], ...], "player_side": "left"}]}
```

Entries are listed in paint order. Where shapes overlap (back view: a bumper
sits partly behind its trigger; front: a stick ring contains its L3/R3 cap), hit-test
in **reverse** order and stop at the first match. The light and dark files share
the same geometry.

## Palette and recolouring

Every colour role uses one hex value that occurs nowhere else in its theme.
To recolour, replace the hex string in the SVG text before loading it, for
example `svg.replace("#f6f5f4", accent_body)`. Highlights are not part of the
art: the app draws them on top from `hotspots.json`. To tint a single element,
replace the `fill` inside its `id` element.

| Role | Light | Dark | Used for |
|---|---|---|---|
| outline | `#3d3846` | `#0d0c10` | silhouette and part outlines |
| body | `#f6f5f4` | `#46434e` | shell |
| body-shade | `#deddda` | `#312f37` | thickness lip under the shell |
| body-hi | `#fefefe` | `#4d4a55` | soft highlight on the upper face |
| well | `#e8e7e4` | `#3b3842` | stick and D-pad recesses, switch tracks, label area |
| shoulder | `#ecebe8` | `#524f5a` | bumpers |
| trigger | `#e2e0dd` | `#5a5762` | triggers, paddles |
| part | `#2e2b33` | `#1c1a1f` | stick caps, D-pad faces, ABXY caps |
| part-hi | `#45414c` | `#2f2c33` | stick tops, D-pad arrows, USB-C tongue |
| part-rim | `#17151a` | `#0a090c` | stick rims, D-pad body, ABXY rims |
| key | `#fcfcfb` | `#605d68` | −, +, Home cap, square, star, profile, L4/R4 |
| key-edge | `#9a9996` | `#211f25` | edges of the small keys and switches |
| key-glyph | `#77767b` | `#c0bfbc` | glyphs on the small keys |
| home-ring | `#8f8e8b` | `#9a9996` | Home ring, stick shafts (top), pin centres |
| detail | `#c0bfbc` | `#35323b` | seams, LED slots |
| label | `#b5b3b0` | `#77747f` | LT/LB/L4/P1/P2 lettering, switch icons |
| led-off | `#5e5c64` | `#77767b` | status and profile LEDs |
| led-on | `#3584e4` | `#62a0ea` | reserved for the app (to light an LED) |
| pin | `#c8a84a` | `#b89a40` | pogo pins |
| acc-a / acc-b / acc-x / acc-y | `#33d17a` `#ed333b` `#33b6e4` `#f5d000` | `#57e389` `#ff6a6a` `#62c6f0` `#f8e45c` | ABXY letters |

Soft shadows are the `outline` colour drawn at opacity 0.14 to 0.22.

To change the art, edit `gen.py` and run `python3 gen.py && python3 render.py`.
The generator checks that the palette values are unique.
