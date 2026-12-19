#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Convert the local, unlabeled FFVIII map into the two world-map px3 grids."""

from pathlib import Path
import math

from img2px import RgbaCanvas, decode_png_stdlib, draw_pixel_text
from sprite_qa import write_rgba_png


ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "target/tmp/ff8_world_map_clean.png"
OUTPUT = ROOT / "assets/sprites/maps/ff8_world.px"
PREVIEW = ROOT / "target/art_preview/world_map_preview.png"
DIMS = ((160, 90), (96, 54))
SOURCE_DIMS = (900, 650)

# Cool sea and ice, muted temperate greens, dry olive and ochre relief.
PALETTE = {
    "D": "172D4D", "O": "385675", "C": "557B99", "B": "8DAAB9",
    "K": "35413E", "R": "55564A", "T": "777367", "A": "A28A61",
    "Y": "C6A76F", "H": "DCC38B", "G": "415F4A", "L": "587753",
    "M": "78935F", "P": "A0AF80", "U": "89905E", "V": "A9A675",
    "I": "8398AB", "S": "B7C5CF", "W": "E3EAE9", "N": "091422",
    "E": "BAC7D0", "F": "72859C",
}
COLORS = {key: tuple(bytes.fromhex(value)) + (255,) for key, value in PALETTE.items()}

# Representative terrestrial rule-region pins, measured on the unlabeled 900x650 source.
SOURCE_ANCHORS = (
    ("balamb", (500, 235)),
    ("galbadia", (260, 290)),
    ("dollet", (350, 190)),
    ("fh", (509, 323)),
    ("trabia", (545, 120)),
    ("centra", (469, 509)),
    ("esthar", (730, 310)),
)
BRIDGE = ((421, 323), (597, 323))
LUNAR_ANCHOR = (145, 8)


def map_geometry(width, height):
    scale = height / SOURCE_DIMS[1]
    return (width - SOURCE_DIMS[0] * scale) / 2, scale


def project(point, width, height):
    left, scale = map_geometry(width, height)
    x, y = point
    return int(left + (x + 0.5) * scale), int((y + 0.5) * scale)


def source_kind(rgb):
    r, g, b = rgb
    if b > max(r, g) + 25 and r < 165 and g < 175:
        return "sea" if r < 62 and g < 85 else "coast"
    return "land"


def mean_rgb(samples):
    return tuple(sum(pixel[channel] for pixel in samples) / len(samples) for channel in range(3))


def terrain_color(rgb, sx, sy):
    r, g, b = rgb
    light = (r + g + b) / 3
    if sy < 195 and ((b > r + 5 and b >= g - 8) or min(rgb) > 145):
        if light > 188:
            return "W"
        return "S" if light > 125 else "I"
    if light < 68:
        return "K"
    if max(rgb) - min(rgb) < 42:
        return "R" if light < 105 else "T"
    if r >= g * 0.98:
        if light < 90:
            return "R"
        if light < 117:
            return "A"
        return "Y" if light < 154 else "H"
    if g < 112:
        return "G"
    if g < 142:
        return "L"
    if sy > 390 or (sx > 575 and sy > 260):
        return "U" if g < 171 else "V"
    return "M" if g < 176 else "P"


def sample_map(source, width, height):
    """5x5 area sampling with separate land/shore coverage, without dithering."""
    left, scale = map_geometry(width, height)
    grid = []
    for y in range(height):
        row = []
        for x in range(width):
            land, coast = [], []
            for j in range(5):
                sy = int((y + (j + 0.5) / 5) / scale)
                for i in range(5):
                    sx = math.floor((x + (i + 0.5) / 5 - left) / scale)
                    if not (0 <= sx < source.width):
                        continue
                    rgb = source.get_pixel(sx, sy)[:3]
                    kind = source_kind(rgb)
                    if kind == "land":
                        land.append(rgb)
                    elif kind == "coast":
                        coast.append(rgb)

            if len(land) >= 10:
                color = terrain_color(mean_rgb(land), (x + 0.5 - left) / scale, (y + 0.5) / scale)
            elif len(land) + len(coast) >= 7:
                light = mean_rgb(coast + land)[1]
                color = "B" if light >= 142 else "C" if light >= 100 else "O"
            else:
                color = "D"
            row.append(color)
        grid.append(row)
    return grid


def add_bridge(grid, width, height):
    # The source's one-pixel-wide dotted railway would disappear under area sampling.
    start, y = project(BRIDGE[0], width, height)
    end, _ = project(BRIDGE[1], width, height)
    for x in range(start, end + 1):
        if grid[y][x] in "DOCB":
            grid[y][x] = "E" if (x - start) % 4 == 0 else "F"


def add_lunar_inset(grid, width, height):
    def point(x, y):
        return int((x + 0.5) * width / 160), int((y + 0.5) * height / 90)

    def rect(x0, y0, x1, y1, color):
        left, top = point(x0, y0)
        right, bottom = point(x1, y1)
        for y in range(top, bottom + 1):
            grid[y][left:right + 1] = [color] * (right - left + 1)

    # Reserve an ocean-only rectangle in both resolutions, with a one-pixel silver border.
    left, top = point(132, 1)
    right, bottom = point(158, 15)
    for y in range(top, bottom + 1):
        for x in range(left, right + 1):
            if grid[y][x] != "D":
                raise ValueError("Lunar inset would obscure the source geography")
            grid[y][x] = "F" if x in (left, right) or y in (top, bottom) else "N"

    for x, y in ((136, 4), (143, 3), (151, 5), (155, 3), (135, 11), (151, 12), (155, 10)):
        sx, sy = point(x, y)
        if left < sx < right and top < sy < bottom:
            grid[sy][sx] = "S"

    # A small orbital station: two solar arrays connected to a bright central module.
    rect(138, 8, 152, 8, "F")
    rect(138, 7, 141, 9, "C")
    rect(149, 7, 152, 9, "C")
    rect(144, 7, 146, 9, "E")
    rect(145, 8, 145, 8, "W")


def anchors():
    return [(slug, project(p, *DIMS[0])) for slug, p in SOURCE_ANCHORS] + [("lunar", LUNAR_ANCHOR)]


def write_px(grids):
    lines = [
        "# Unofficial non-commercial fan adaptation of the FFVIII PS1 world map.",
        "# Source reference: Final Fantasy VIII (1999 PS1), local unlabeled world map; original IP belongs to Square Enix.",
        "format: px3", "slug: ff8_world", "source: adapted-ff8-ps1", "style: 16-bit HD World Map",
        "---palette---",
    ]
    # Sort keys for stable output on Python versions predating ordered dictionaries.
    lines.extend("{}=#{}".format(key, PALETTE[key]) for key in sorted(PALETTE))
    for (width, height), grid in zip(DIMS, grids):
        lines.append("---{}x{}---".format(width, height))
        lines.extend("".join(row) for row in grid)
    OUTPUT.write_text("\n".join(lines) + "\n", encoding="utf-8")


def grid_canvas(grid):
    width, height = len(grid[0]), len(grid)
    pixels = bytearray(channel for row in grid for key in row for channel in COLORS[key])
    return RgbaCanvas(width, height, pixels)


def export_preview(source, grids, pins):
    panel_w, panel_h = 660, 400
    bg, ink = (14, 24, 38, 255), (211, 224, 232, 255)
    sheet = RgbaCanvas(panel_w * 2, panel_h * 2)
    sheet.fill_rect(0, 0, sheet.width - 1, sheet.height - 1, bg)

    hd = grid_canvas(grids[0]).resize_nearest(640, 360)
    compact = grid_canvas(grids[1]).resize_nearest(576, 324)
    annotated = hd.copy()
    for slug, (x, y) in pins:
        x, y = x * 4 + 2, y * 4 + 2
        annotated.draw_rect_outline(x - 4, y - 4, x + 4, y + 4, (242, 215, 143, 255))
        label_x = x + 8 if slug != "lunar" else x - 38
        label_y = y - 10
        annotated.fill_rect(label_x - 2, label_y - 2, label_x + len(slug) * 6, label_y + 9, bg)
        draw_pixel_text(annotated, label_x, label_y, slug, ink)

    original = source.resize_nearest(round(source.width * 360 / source.height), 360)
    panels = (
        (original, "SOURCE - 900X650"), (hd, "PX3 - 160X90"),
        (compact, "PX3 - 96X54"), (annotated, "160X90 - REGION ANCHORS"),
    )
    for i, (image, title) in enumerate(panels):
        ox, oy = (i % 2) * panel_w, (i // 2) * panel_h
        draw_pixel_text(sheet, ox + 10, oy + 8, title, ink, scale=2)
        sheet.blit_over(image, ox + (panel_w - image.width) // 2, oy + 30)
    write_rgba_png(PREVIEW, sheet.width, sheet.height, sheet.data)


def main():
    source = decode_png_stdlib(SOURCE)
    if (source.width, source.height) != SOURCE_DIMS:
        raise ValueError("Expected the calibrated 900x650 source map")
    grids = []
    for width, height in DIMS:
        grid = sample_map(source, width, height)
        add_bridge(grid, width, height)
        add_lunar_inset(grid, width, height)
        grids.append(grid)

    pins = anchors()
    write_px(grids)
    export_preview(source, grids, pins)
    print("{} ({} colors)".format(OUTPUT, len(PALETTE)))
    print(PREVIEW)
    print("region      px_x px_y    u         v")
    for slug, (x, y) in pins:
        print("{:<10} {:>4} {:>4}  {:.8f} {:.8f}".format(slug, x, y, x / 159, y / 89))


if __name__ == "__main__":
    main()
