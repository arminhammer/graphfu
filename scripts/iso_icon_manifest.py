#!/usr/bin/env python3
"""Generate the isometric icon-pack manifest for a directory of isometric SVG icons.

For every SVG under ``<pack>/svg`` this script rasterizes the icon (``rsvg-convert``) and finds the
footprint of the drawn object on the isometric floor: the leftmost and rightmost opaque columns of a
block-like icon are its left and right vertical edges, and the lowest opaque pixel on each is the
corner where that edge meets the floor. The midpoint of those two corners is the footprint center
(the anchor) and their distance is the projected footprint width. Both are written in the SVG's
own ``viewBox`` units, so the renderer can scale and place the icon over any node footprint.

The pack directory is usually a git submodule of the upstream icon repository, so nothing is
written into it: the manifest goes next to it as ``<pack>.json``, and each icon's ``file`` is
relative to the manifest's directory. Icons whose shape does not fit the model above (clouds,
people, conveyor belts) can be corrected in ``<pack>.overrides.json``; overrides are merged over
the measured values.

Usage::

    scripts/iso_icon_manifest.py assets/isometric/cloud-native-isometric-icons \\
        --attribution "Cloud Native isometric icons by Florian JUDITH and Marie DAO" \\
        [--sheet out.png]

Requires ``rsvg-convert`` and Pillow.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

from PIL import Image, ImageDraw

RASTER_WIDTH = 512
# Alpha above which a pixel counts as part of the object (baked-in shadows are mostly fainter).
ALPHA_THRESHOLD = 160
# Columns scanned inwards from each extreme edge when searching for the lowest opaque pixel.
EDGE_BAND = 3


def view_box(svg_path: Path) -> tuple[float, float, float, float]:
    root = ET.parse(svg_path).getroot()
    vb = root.get("viewBox")
    if vb:
        parts = [float(v) for v in re.split(r"[\s,]+", vb.strip())]
        if len(parts) == 4:
            return parts[0], parts[1], parts[2], parts[3]
    width = float(re.sub(r"[a-z%]+$", "", root.get("width", "0")))
    height = float(re.sub(r"[a-z%]+$", "", root.get("height", "0")))
    return 0.0, 0.0, width, height


def rasterize(svg_path: Path, out: Path) -> Image.Image:
    subprocess.run(
        ["rsvg-convert", "-w", str(RASTER_WIDTH), "-o", str(out), str(svg_path)],
        check=True,
    )
    return Image.open(out).convert("RGBA")


def lowest_opaque(alpha, width: int, height: int, columns: range) -> tuple[int, int] | None:
    best: tuple[int, int] | None = None
    for x in columns:
        if not 0 <= x < width:
            continue
        for y in range(height - 1, -1, -1):
            if alpha[x, y] >= ALPHA_THRESHOLD:
                if best is None or y > best[1]:
                    best = (x, y)
                break
    return best


def measure(img: Image.Image) -> dict | None:
    alpha = img.getchannel("A")
    bbox = alpha.point(lambda a: 255 if a >= ALPHA_THRESHOLD else 0).getbbox()
    if bbox is None:
        return None
    left, top, right, bottom = bbox
    px = alpha.load()
    w, h = img.size
    lp = lowest_opaque(px, w, h, range(left, left + EDGE_BAND))
    rp = lowest_opaque(px, w, h, range(right - 1, right - 1 - EDGE_BAND, -1))
    if lp is None or rp is None:
        return None
    return {
        "left": (left, lp[1]),
        "right": (right, rp[1]),
        "top": top,
        "bottom": bottom,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("pack", type=Path, help="icon pack directory (contains svg/)")
    parser.add_argument("--sheet", type=Path, help="write a contact sheet PNG for review")
    parser.add_argument("--attribution", default="", help="credit line the pack's license requires")
    args = parser.parse_args()

    pack: Path = args.pack.resolve()
    manifest_path = pack.with_name(pack.name + ".json")
    overrides_path = pack.with_name(pack.name + ".overrides.json")
    overrides = json.loads(overrides_path.read_text()) if overrides_path.exists() else {}

    icons: dict[str, dict] = {}
    tiles: list[Image.Image] = []
    with tempfile.TemporaryDirectory() as tmp:
        for svg in sorted((pack / "svg").rglob("*.svg")):
            key = svg.relative_to(pack / "svg").with_suffix("").as_posix()
            vx, vy, vw, vh = view_box(svg)
            try:
                img = rasterize(svg, Path(tmp) / "icon.png")
            except subprocess.CalledProcessError:
                print(f"skip {key}: rasterize failed", file=sys.stderr)
                continue
            m = measure(img)
            if m is None:
                print(f"skip {key}: empty", file=sys.stderr)
                continue
            scale = vw / img.size[0]
            (lx, ly), (rx, ry) = m["left"], m["right"]
            entry = {
                "file": svg.relative_to(pack.parent).as_posix(),
                "viewBox": [round(v, 4) for v in (vx, vy, vw, vh)],
                # The left and right floor corners of a footprint lie level with its center.
                "anchor": [round(vx + (lx + rx) / 2 * scale, 4), round(vy + (ly + ry) / 2 * scale, 4)],
                "footprintWidth": round((rx - lx) * scale, 4),
            }
            entry.update(overrides.get(key, {}))
            icons[key] = entry

            if args.sheet:
                tile = img.copy()
                d = ImageDraw.Draw(tile)
                ax = (entry["anchor"][0] - vx) / scale
                ay = (entry["anchor"][1] - vy) / scale
                half = entry["footprintWidth"] / scale / 2
                rhombus = [(ax - half, ay), (ax, ay - half * 0.57735), (ax + half, ay), (ax, ay + half * 0.57735)]
                d.polygon(rhombus, outline=(255, 0, 80, 255))
                d.ellipse([ax - 4, ay - 4, ax + 4, ay + 4], fill=(255, 0, 80, 255))
                bg = Image.new("RGBA", tile.size, (235, 240, 245, 255))
                bg.alpha_composite(tile)
                bg.thumbnail((180, 180))
                canvas = Image.new("RGB", (190, 210), (255, 255, 255))
                canvas.paste(bg.convert("RGB"), (5, 5))
                ImageDraw.Draw(canvas).text((5, 192), key[-30:], fill=(0, 0, 0))
                tiles.append(canvas)

    manifest = {
        "name": pack.name,
        "attribution": args.attribution,
        "icons": icons,
    }
    manifest_path.write_text(json.dumps(manifest, indent=1, sort_keys=True) + "\n")
    print(f"wrote {len(icons)} icons to {manifest_path}")

    if args.sheet and tiles:
        cols = 12
        rows = (len(tiles) + cols - 1) // cols
        sheet = Image.new("RGB", (cols * 190, rows * 210), (255, 255, 255))
        for i, tile in enumerate(tiles):
            sheet.paste(tile, ((i % cols) * 190, (i // cols) * 210))
        sheet.save(args.sheet)
        print(f"wrote contact sheet {args.sheet}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
