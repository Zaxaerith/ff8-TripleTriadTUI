#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""High-precision FFRK/pixel-art image to .px v3 sprite converter & 4-panel PS1 QA preview generator.

Upgraded from QBT .px v2 pipeline for Triple Triad TUI (.px v3 · 4:5 portrait · <=24 colors):
  1. Image I/O: uses Pillow when installed (PNG/JPG/WebP), and includes a built-in pure-stdlib
     PNG decoder/encoder (8-bit RGBA/RGB/Indexed+tRNS/Grayscale) so PNG conversion and 4-panel
     QA export work out-of-the-box with zero mandatory third-party packages (Python 3.5+).
  2. Smart background removal: native alpha cleanup OR 4-border BFS flood-fill on solid/chroma-key
     backgrounds with interior chroma hole removal & 1px anti-aliased fringe/de-spill cleanup.
  3. Tight crop + safe-zone-aware 4:5 placement (--anchor safe default): biases framing slightly
     lower-right/lower-center to keep the top-left four-way rank safe zone (8x12 on 32x40, 5x6 on
     16x20) clean while preserving character heads and weapons.
  4. Crisp feature-preserving scaling (--mode nearest default for native 16-bit FFRK pixel sheets;
     also supports auto | dominant | box) to 32x40 (Detail) and 16x20 (Board).
  5. Perceptual CIE Lab K-Means++ quantization to <=24 colors (preserving darkest outline and
     brightest highlight anchors with sqrt-frequency weighting) + semantic readable ASCII keys.
  6. ADR-014 honest provenance headers:
       - --source adapted-ffrk : writes unofficial fan adaptation disclaimer (NEVER GPL SPDX!)
       - --source original-ttt : writes '# SPDX-License-Identifier: GPL-3.0-only'
  7. Exports a 4-panel HD visual QA PNG to target/art_preview/<stem>_qa.png:
       [1] Original Source | [2] 32x40 on PS1 Blue Gradient (+ safe zone) |
       [3] 32x40 on PS1 Red Gradient | [4] 16x20 Blue/Red Board + Halfblock Sim + Palette Bar.
"""

import argparse
import math
import random
import struct
import sys
import tempfile
import zlib
from collections import Counter, deque
from pathlib import Path

try:
    from PIL import Image as PilImage

    HAS_PIL = True
except ImportError:
    PilImage = None
    HAS_PIL = False

_TOOLS_DIR = Path(__file__).resolve().parent
if str(_TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(_TOOLS_DIR))

import sprite_qa  # noqa: E402


SPDX_LINE = "# SPDX-License-Identifier: GPL-3.0-only"
ADAPTED_FFRK_HEADER = (
    "# Unofficial fan adaptation from FFRK reference sprite — NOT covered by GPL-3.0-only",
    "# Source reference: The Spriters Resource (Final Fantasy Record Keeper)",
)
ADAPTED_FF8_PS1_HEADER = (
    "# Unofficial fan adaptation from FFVIII PS1 card reference — NOT covered by GPL-3.0-only",
    "# Source reference: Final Fantasy VIII (1999 PS1) Triple Triad card sprite",
)
TRANSPARENT_KEY = "."
MAX_COLORS_PX3 = 24
LARGE_DIMS = (32, 40)
SMALL_DIMS = (16, 20)


# ---------------------------------------------------------------------------
# Lightweight RGBA Canvas (Zero-Dependency Core + Pillow Interop)
# ---------------------------------------------------------------------------


class RgbaCanvas(object):
    """Simple RGBA raster buffer (width, height, bytearray of len w*h*4)."""

    def __init__(self, width, height, data=None):
        self.width = int(width)
        self.height = int(height)
        if data is None:
            self.data = bytearray(self.width * self.height * 4)
        else:
            self.data = bytearray(data)

    def copy(self):
        return RgbaCanvas(self.width, self.height, self.data)

    def get_pixel(self, x, y):
        off = (y * self.width + x) * 4
        return (self.data[off], self.data[off + 1], self.data[off + 2], self.data[off + 3])

    def set_pixel(self, x, y, rgba):
        if 0 <= x < self.width and 0 <= y < self.height:
            off = (y * self.width + x) * 4
            self.data[off] = rgba[0]
            self.data[off + 1] = rgba[1]
            self.data[off + 2] = rgba[2]
            self.data[off + 3] = rgba[3]

    def fill_rect(self, x0, y0, x1, y1, rgba):
        x0 = max(0, x0)
        y0 = max(0, y0)
        x1 = min(self.width - 1, x1)
        y1 = min(self.height - 1, y1)
        r, g, b, a = rgba
        for y in range(y0, y1 + 1):
            row_off = y * self.width * 4
            for x in range(x0, x1 + 1):
                off = row_off + x * 4
                self.data[off] = r
                self.data[off + 1] = g
                self.data[off + 2] = b
                self.data[off + 3] = a

    def draw_rect_outline(self, x0, y0, x1, y1, rgba):
        for x in range(x0, x1 + 1):
            self.set_pixel(x, y0, rgba)
            self.set_pixel(x, y1, rgba)
        for y in range(y0, y1 + 1):
            self.set_pixel(x0, y, rgba)
            self.set_pixel(x1, y, rgba)

    def crop(self, box):
        x0, y0, x1, y1 = box
        x0 = max(0, min(self.width, x0))
        y0 = max(0, min(self.height, y0))
        x1 = max(x0, min(self.width, x1))
        y1 = max(y0, min(self.height, y1))
        nw = x1 - x0
        nh = y1 - y0
        out = bytearray(nw * nh * 4)
        for y in range(nh):
            src_start = ((y0 + y) * self.width + x0) * 4
            dst_start = y * nw * 4
            out[dst_start : dst_start + nw * 4] = self.data[src_start : src_start + nw * 4]
        return RgbaCanvas(nw, nh, out)

    def alpha_bbox(self, threshold=1):
        min_x = self.width
        min_y = self.height
        max_x = -1
        max_y = -1
        for y in range(self.height):
            row_off = y * self.width * 4
            for x in range(self.width):
                if self.data[row_off + x * 4 + 3] >= threshold:
                    if x < min_x:
                        min_x = x
                    if y < min_y:
                        min_y = y
                    if x > max_x:
                        max_x = x
                    if y > max_y:
                        max_y = y
        if max_x < min_x or max_y < min_y:
            return None
        return (min_x, min_y, max_x + 1, max_y + 1)

    def resize_nearest(self, new_w, new_h):
        out = bytearray(new_w * new_h * 4)
        for ty in range(new_h):
            sy = min(self.height - 1, int((ty + 0.5) * self.height / float(new_h)))
            for tx in range(new_w):
                sx = min(self.width - 1, int((tx + 0.5) * self.width / float(new_w)))
                s_off = (sy * self.width + sx) * 4
                d_off = (ty * new_w + tx) * 4
                out[d_off : d_off + 4] = self.data[s_off : s_off + 4]
        return RgbaCanvas(new_w, new_h, out)

    def blit_over(self, src, ox, oy):
        """Alpha-composite src onto self at (ox, oy)."""
        for sy in range(src.height):
            dy = oy + sy
            if dy < 0 or dy >= self.height:
                continue
            for sx in range(src.width):
                dx = ox + sx
                if dx < 0 or dx >= self.width:
                    continue
                s_off = (sy * src.width + sx) * 4
                sa = src.data[s_off + 3]
                if sa == 0:
                    continue
                d_off = (dy * self.width + dx) * 4
                if sa == 255:
                    self.data[d_off : d_off + 4] = src.data[s_off : s_off + 4]
                else:
                    inv = 255 - sa
                    self.data[d_off] = (src.data[s_off] * sa + self.data[d_off] * inv) // 255
                    self.data[d_off + 1] = (src.data[s_off + 1] * sa + self.data[d_off + 1] * inv) // 255
                    self.data[d_off + 2] = (src.data[s_off + 2] * sa + self.data[d_off + 2] * inv) // 255
                    self.data[d_off + 3] = 255

    def save_png(self, path):
        sprite_qa.write_rgba_png(path, self.width, self.height, self.data)


def _paeth_predictor(a, b, c):
    p = a + b - c
    pa = abs(p - a)
    pb = abs(p - b)
    pc = abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def decode_png_stdlib(path):
    """Pure-stdlib PNG decoder supporting 8-bit Gray/RGB/Indexed/GrayA/RGBA non-interlaced PNGs."""
    raw = path.read_bytes()
    if not raw.startswith(b"\x89PNG\r\n\x1a\n"):
        raise ValueError("Not a PNG file (install Pillow to decode JPG/WebP): {0}".format(path))

    pos = 8
    width = 0
    height = 0
    bit_depth = 0
    color_type = 0
    interlace = 0
    palette = []
    trns = b""
    idat_parts = []

    while pos + 8 <= len(raw):
        length, ctype = struct.unpack(">I4s", raw[pos : pos + 8])
        pos += 8
        cdata = raw[pos : pos + length]
        pos += length + 4  # skip CRC
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, _comp, _filt, interlace = struct.unpack(">IIBBBBB", cdata)
        elif ctype == b"PLTE":
            for i in range(0, len(cdata), 3):
                palette.append((cdata[i], cdata[i + 1], cdata[i + 2]))
        elif ctype == b"tRNS":
            trns = cdata
        elif ctype == b"IDAT":
            idat_parts.append(cdata)
        elif ctype == b"IEND":
            break

    if interlace != 0:
        raise ValueError("Interlaced PNG requires Pillow: {0}".format(path))
    if bit_depth != 8:
        raise ValueError("Bit depth {0} PNG requires Pillow: {1}".format(bit_depth, path))

    bpp_map = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}
    if color_type not in bpp_map:
        raise ValueError("Unsupported PNG color type {0}: {1}".format(color_type, path))
    bpp = bpp_map[color_type]
    stride = width * bpp

    decompressed = zlib.decompress(b"".join(idat_parts))
    unfiltered = bytearray(height * stride)

    in_off = 0
    for y in range(height):
        filt = decompressed[in_off]
        in_off += 1
        row_start = y * stride
        prev_start = (y - 1) * stride
        for i in range(stride):
            x_val = decompressed[in_off + i]
            a = unfiltered[row_start + i - bpp] if i >= bpp else 0
            b = unfiltered[prev_start + i] if y > 0 else 0
            c = unfiltered[prev_start + i - bpp] if (y > 0 and i >= bpp) else 0
            if filt == 0:
                val = x_val
            elif filt == 1:
                val = (x_val + a) & 0xFF
            elif filt == 2:
                val = (x_val + b) & 0xFF
            elif filt == 3:
                val = (x_val + ((a + b) >> 1)) & 0xFF
            elif filt == 4:
                val = (x_val + _paeth_predictor(a, b, c)) & 0xFF
            else:
                raise ValueError("Unsupported PNG filter {0}".format(filt))
            unfiltered[row_start + i] = val
        in_off += stride

    rgba = bytearray(width * height * 4)
    if color_type == 6:
        rgba[:] = unfiltered
    elif color_type == 2:
        for idx in range(width * height):
            s = idx * 3
            d = idx * 4
            rgba[d] = unfiltered[s]
            rgba[d + 1] = unfiltered[s + 1]
            rgba[d + 2] = unfiltered[s + 2]
            rgba[d + 3] = 255
    elif color_type == 3:
        for idx in range(width * height):
            pi = unfiltered[idx]
            pr, pg, pb = palette[pi] if pi < len(palette) else (0, 0, 0)
            pa = trns[pi] if pi < len(trns) else 255
            d = idx * 4
            rgba[d] = pr
            rgba[d + 1] = pg
            rgba[d + 2] = pb
            rgba[d + 3] = pa
    elif color_type == 0:
        for idx in range(width * height):
            v = unfiltered[idx]
            d = idx * 4
            rgba[d] = v
            rgba[d + 1] = v
            rgba[d + 2] = v
            rgba[d + 3] = 255
    elif color_type == 4:
        for idx in range(width * height):
            v = unfiltered[idx * 2]
            a = unfiltered[idx * 2 + 1]
            d = idx * 4
            rgba[d] = v
            rgba[d + 1] = v
            rgba[d + 2] = v
            rgba[d + 3] = a

    return RgbaCanvas(width, height, rgba)


def load_image_rgba(path):
    """Load an image into RgbaCanvas (Pillow if installed, pure-stdlib PNG decoder otherwise)."""
    if HAS_PIL:
        with PilImage.open(str(path)) as src:
            rgba = src.convert("RGBA")
            return RgbaCanvas(rgba.size[0], rgba.size[1], rgba.tobytes())
    return decode_png_stdlib(path)


# ---------------------------------------------------------------------------
# Color Math: sRGB <-> CIE Lab (D65) & Chroma-Key Helpers
# ---------------------------------------------------------------------------


def rgb_to_lab(rgb):
    r = rgb[0] / 255.0
    g = rgb[1] / 255.0
    b = rgb[2] / 255.0

    r = ((r + 0.055) / 1.055) ** 2.4 if r > 0.04045 else r / 12.92
    g = ((g + 0.055) / 1.055) ** 2.4 if g > 0.04045 else g / 12.92
    b = ((b + 0.055) / 1.055) ** 2.4 if b > 0.04045 else b / 12.92

    x = (r * 0.4124564 + g * 0.3575761 + b * 0.1804375) / 0.95047
    y = (r * 0.2126729 + g * 0.7151522 + b * 0.0721750) / 1.00000
    z = (r * 0.0193339 + g * 0.1191920 + b * 0.9503041) / 1.08883

    def f(t):
        return t ** (1.0 / 3.0) if t > 0.008856 else (7.787 * t) + (16.0 / 116.0)

    fx, fy, fz = f(x), f(y), f(z)
    return ((116.0 * fy) - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))


def lab_dist_sq(c1, c2):
    dl = c1[0] - c2[0]
    da = c1[1] - c2[1]
    db = c1[2] - c2[2]
    return (dl * dl * 1.15) + (da * da) + (db * db)


def weighted_rgb_dist(c1, c2):
    rmean = (c1[0] + c2[0]) * 0.5
    dr = c1[0] - c2[0]
    dg = c1[1] - c2[1]
    db = c1[2] - c2[2]
    w_r = 2.0 + rmean / 256.0
    w_g = 4.0
    w_b = 2.0 + (255.0 - rmean) / 256.0
    return math.sqrt((w_r * dr * dr + w_g * dg * dg + w_b * db * db) / 3.0)


def rgb_luma(rgb):
    return 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]


def rgb_hsv(rgb):
    r, g, b = rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0
    mx = max(r, g, b)
    mn = min(r, g, b)
    df = mx - mn
    if df == 0:
        h = 0.0
    elif mx == r:
        h = (60.0 * ((g - b) / df) + 360.0) % 360.0
    elif mx == g:
        h = (60.0 * ((b - r) / df) + 120.0) % 360.0
    else:
        h = (60.0 * ((r - g) / df) + 240.0) % 360.0
    s = 0.0 if mx == 0 else df / mx
    return (h, s, mx)


def is_chroma_key_color(rgb):
    h, s, v = rgb_hsv(rgb)
    if s < 0.65 or v < 0.55:
        return False
    return (85.0 <= h <= 160.0) or (280.0 <= h <= 335.0) or (165.0 <= h <= 195.0)


def parse_hex_color(text):
    rgb = sprite_qa.parse_hex_rgb(text)
    if rgb is None:
        raise ValueError("Invalid hex color '{0}' (expected #RRGGBB)".format(text))
    return rgb


def format_hex(rgb):
    return "#{0:02X}{1:02X}{2:02X}".format(rgb[0], rgb[1], rgb[2])


# ---------------------------------------------------------------------------
# Stage 1: Background Removal & Anti-Aliased Fringe Cleanup
# ---------------------------------------------------------------------------


def detect_border_bg_color(canvas):
    w, h = canvas.width, canvas.height
    corners = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)]
    transparent_corners = sum(1 for cx, cy in corners if canvas.get_pixel(cx, cy)[3] < 128)
    if transparent_corners >= 3:
        return True, (0, 0, 0)

    border_samples = []
    step_x = max(1, w // 32)
    step_y = max(1, h // 32)
    for x in range(0, w, step_x):
        for y in (0, h - 1):
            r, g, b, a = canvas.get_pixel(x, y)
            if a >= 128:
                border_samples.append((r, g, b))
    for y in range(0, h, step_y):
        for x in (0, w - 1):
            r, g, b, a = canvas.get_pixel(x, y)
            if a >= 128:
                border_samples.append((r, g, b))

    if not border_samples:
        return True, (0, 0, 0)

    bins = Counter(((r // 8) * 8, (g // 8) * 8, (b // 8) * 8) for r, g, b in border_samples)
    top_bin, _ = bins.most_common(1)[0]
    cluster = [
        c
        for c in border_samples
        if abs(c[0] - top_bin[0]) <= 12 and abs(c[1] - top_bin[1]) <= 12 and abs(c[2] - top_bin[2]) <= 12
    ]
    avg_r = int(round(sum(c[0] for c in cluster) / float(len(cluster))))
    avg_g = int(round(sum(c[1] for c in cluster) / float(len(cluster))))
    avg_b = int(round(sum(c[2] for c in cluster) / float(len(cluster))))
    return False, (avg_r, avg_g, avg_b)


def remove_background(
    canvas,
    bg_mode="auto",
    bg_color_override=None,
    bg_tol=38.0,
    interior_bg="auto",
    defringe=True,
):
    w, h = canvas.width, canvas.height
    has_alpha_bg, detected_bg = detect_border_bg_color(canvas)

    if bg_mode == "alpha" or (bg_mode == "auto" and has_alpha_bg and bg_color_override is None):
        out = canvas.copy()
        if defringe:
            data = out.data
            for i in range(0, len(data), 4):
                if data[i + 3] < 140:
                    data[i] = 0
                    data[i + 1] = 0
                    data[i + 2] = 0
                    data[i + 3] = 0
                else:
                    data[i + 3] = 255
        return out, None

    bg_rgb = bg_color_override if bg_color_override is not None else detected_bg
    raw = bytearray(canvas.data)
    n = w * h
    bg_mask = bytearray(n)
    visited = bytearray(n)
    queue = deque()

    def matches_bg(idx, tol):
        off = idx * 4
        if raw[off + 3] < 128:
            return True
        c = (raw[off], raw[off + 1], raw[off + 2])
        return weighted_rgb_dist(c, bg_rgb) <= tol

    for x in range(w):
        for y in (0, h - 1):
            idx = y * w + x
            if not visited[idx] and matches_bg(idx, bg_tol):
                visited[idx] = 1
                bg_mask[idx] = 1
                queue.append(idx)
    for y in range(h):
        for x in (0, w - 1):
            idx = y * w + x
            if not visited[idx] and matches_bg(idx, bg_tol):
                visited[idx] = 1
                bg_mask[idx] = 1
                queue.append(idx)

    while queue:
        idx = queue.popleft()
        x = idx % w
        y = idx // w
        if x > 0:
            ni = idx - 1
            if not visited[ni] and matches_bg(ni, bg_tol):
                visited[ni] = 1
                bg_mask[ni] = 1
                queue.append(ni)
        if x + 1 < w:
            ni = idx + 1
            if not visited[ni] and matches_bg(ni, bg_tol):
                visited[ni] = 1
                bg_mask[ni] = 1
                queue.append(ni)
        if y > 0:
            ni = idx - w
            if not visited[ni] and matches_bg(ni, bg_tol):
                visited[ni] = 1
                bg_mask[ni] = 1
                queue.append(ni)
        if y + 1 < h:
            ni = idx + w
            if not visited[ni] and matches_bg(ni, bg_tol):
                visited[ni] = 1
                bg_mask[ni] = 1
                queue.append(ni)

    do_interior = interior_bg == "on" or (interior_bg == "auto" and is_chroma_key_color(bg_rgb))
    if do_interior:
        tight_tol = bg_tol * 0.60
        for idx in range(n):
            if not bg_mask[idx] and matches_bg(idx, tight_tol):
                bg_mask[idx] = 1

    if defringe:
        is_chroma = is_chroma_key_color(bg_rgb)
        fringe_tol = bg_tol * (1.75 if is_chroma else 1.25)
        fringe_remove = []
        bg_h = rgb_hsv(bg_rgb)[0]

        for idx in range(n):
            if bg_mask[idx]:
                continue
            x = idx % w
            y = idx // w
            touches_bg = (
                (x > 0 and bg_mask[idx - 1])
                or (x + 1 < w and bg_mask[idx + 1])
                or (y > 0 and bg_mask[idx - w])
                or (y + 1 < h and bg_mask[idx + w])
            )
            if not touches_bg:
                continue
            off = idx * 4
            c = (raw[off], raw[off + 1], raw[off + 2])
            if raw[off + 3] < 160:
                fringe_remove.append(idx)
                continue
            d_bg = weighted_rgb_dist(c, bg_rgb)
            if d_bg <= fringe_tol:
                fringe_remove.append(idx)
                continue
            if is_chroma:
                ch, cs, cv = rgb_hsv(c)
                h_diff = min(abs(ch - bg_h), 360.0 - abs(ch - bg_h))
                if h_diff < 22.0 and cs > 0.45 and cv > 0.40 and d_bg <= bg_tol * 2.4:
                    fringe_remove.append(idx)

        for idx in fringe_remove:
            bg_mask[idx] = 1

        if is_chroma:
            repairs = []
            for idx in range(n):
                if bg_mask[idx]:
                    continue
                x = idx % w
                y = idx // w
                touches_bg = (
                    (x > 0 and bg_mask[idx - 1])
                    or (x + 1 < w and bg_mask[idx + 1])
                    or (y > 0 and bg_mask[idx - w])
                    or (y + 1 < h and bg_mask[idx + w])
                )
                if not touches_bg:
                    continue
                off = idx * 4
                c = (raw[off], raw[off + 1], raw[off + 2])
                ch, cs, _ = rgb_hsv(c)
                h_diff = min(abs(ch - bg_h), 360.0 - abs(ch - bg_h))
                if h_diff < 28.0 and cs > 0.35:
                    best_nb = None
                    best_score = -1.0
                    for dx, dy in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                        nx, ny = x + dx, y + dy
                        if 0 <= nx < w and 0 <= ny < h:
                            nidx = ny * w + nx
                            if not bg_mask[nidx]:
                                noff = nidx * 4
                                nc = (raw[noff], raw[noff + 1], raw[noff + 2])
                                nd = weighted_rgb_dist(nc, bg_rgb)
                                if nd > best_score:
                                    best_score = nd
                                    best_nb = nc
                    if best_nb is not None and best_score > weighted_rgb_dist(c, bg_rgb) + 25.0:
                        repairs.append((idx, best_nb))
            for idx, nc in repairs:
                off = idx * 4
                raw[off] = nc[0]
                raw[off + 1] = nc[1]
                raw[off + 2] = nc[2]

    for idx in range(n):
        off = idx * 4
        if bg_mask[idx]:
            raw[off] = 0
            raw[off + 1] = 0
            raw[off + 2] = 0
            raw[off + 3] = 0
        else:
            raw[off + 3] = 255

    return RgbaCanvas(w, h, raw), bg_rgb


# ---------------------------------------------------------------------------
# Stage 2 & 3: Tight Crop + Safe-Zone-Aware 4:5 Sampling
# ---------------------------------------------------------------------------


def tight_crop_rgba(canvas):
    bbox = canvas.alpha_bbox(threshold=128)
    if bbox is None:
        raise ValueError("Image became completely transparent after background removal; try lowering --bg-tol")
    return canvas.crop(bbox)


def _cluster_medoid(cluster):
    n = float(len(cluster))
    mr = sum(c[0] for c in cluster) / n
    mg = sum(c[1] for c in cluster) / n
    mb = sum(c[2] for c in cluster) / n
    return min(cluster, key=lambda c: (c[0] - mr) ** 2 + (c[1] - mg) ** 2 + (c[2] - mb) ** 2)


def _pick_dominant_color(pixels):
    if len(pixels) == 1:
        return pixels[0]
    bins = {}
    for c in pixels:
        key = (c[0] >> 4, c[1] >> 4, c[2] >> 4)
        bins.setdefault(key, []).append(c)
    top_cluster = max(bins.values(), key=len)
    return _cluster_medoid(top_cluster)


def _pick_feature_preserving_color(pixels):
    if len(pixels) <= 2:
        return pixels[0]
    bins = {}
    for c in pixels:
        key = (c[0] >> 4, c[1] >> 4, c[2] >> 4)
        bins.setdefault(key, []).append(c)
    ranked = sorted(bins.values(), key=len, reverse=True)
    dom_cluster = ranked[0]
    n_total = float(len(pixels))
    dom_rgb = _cluster_medoid(dom_cluster)
    if len(dom_cluster) / n_total >= 0.70 or len(ranked) < 2:
        return dom_rgb

    dom_luma = rgb_luma(dom_rgb)
    for sec in ranked[1:4]:
        frac = len(sec) / n_total
        if frac < 0.16:
            continue
        sec_rgb = _cluster_medoid(sec)
        sec_luma = rgb_luma(sec_rgb)
        if sec_luma >= 215.0 and (sec_luma - dom_luma) >= 75.0 and frac >= 0.20:
            return sec_rgb
        if sec_luma <= 48.0 and (dom_luma - sec_luma) >= 95.0 and frac >= 0.24:
            return sec_rgb
    return dom_rgb


def map_source_to_rect_grid(
    cropped,
    target_w,
    target_h,
    margin=1,
    anchor="safe",
    mode="nearest",
):
    """Map cropped RGBA foreground onto a target_w x target_h grid.

    anchor modes:
      - 'safe'        : bias slightly lower-center / lower-right so top-left rank safe zone
                        (8x12 on 32x40, 5x6 on 16x20) remains uncluttered.
      - 'center'      : exact center inside breathing margins.
      - 'bottom'      : horizontally centered, bottom-aligned.
      - 'bottom-right': right- and bottom-biased for maximum top-left clearance.
    """
    cw, ch = cropped.width, cropped.height
    eff_margin = max(0, min(margin, min(target_w, target_h) // 6))

    # Reserve subtle top/left breathing room in 'safe' anchor mode for FF8 rank cross
    if anchor == "safe":
        top_pad = max(eff_margin, int(round(target_h * 0.12)))
        bot_pad = max(1, eff_margin)
        left_pad = max(eff_margin, int(round(target_w * 0.10)))
        right_pad = max(1, eff_margin)
    elif anchor == "bottom-right":
        top_pad = max(eff_margin, int(round(target_h * 0.15)))
        bot_pad = max(1, eff_margin)
        left_pad = max(eff_margin, int(round(target_w * 0.14)))
        right_pad = max(1, eff_margin)
    else:
        top_pad = eff_margin
        bot_pad = eff_margin
        left_pad = eff_margin
        right_pad = eff_margin

    inner_w = max(2, target_w - left_pad - right_pad)
    inner_h = max(2, target_h - top_pad - bot_pad)

    scale = min(float(inner_w) / float(cw), float(inner_h) / float(ch))
    fit_w = max(1, min(inner_w, int(round(cw * scale))))
    fit_h = max(1, min(inner_h, int(round(ch * scale))))

    if anchor == "safe":
        # Center inside the shifted safe frame, nudged +1px right/down when slack exists
        slack_x = inner_w - fit_w
        slack_y = inner_h - fit_h
        off_x = left_pad + (slack_x + 1) // 2
        off_y = top_pad + (slack_y * 2) // 3
    elif anchor == "bottom-right":
        off_x = target_w - right_pad - fit_w
        off_y = target_h - bot_pad - fit_h
    elif anchor == "bottom":
        off_x = (target_w - fit_w) // 2
        off_y = target_h - bot_pad - fit_h
    else:
        off_x = (target_w - fit_w) // 2
        off_y = (target_h - fit_h) // 2

    off_x = max(0, min(target_w - fit_w, off_x))
    off_y = max(0, min(target_h - fit_h, off_y))

    grid = [[None for _ in range(target_w)] for _ in range(target_h)]

    if mode == "nearest":
        for ty in range(fit_h):
            sy = min(ch - 1, int((ty + 0.5) * ch / float(fit_h)))
            for tx in range(fit_w):
                sx = min(cw - 1, int((tx + 0.5) * cw / float(fit_w)))
                r, g, b, a = cropped.get_pixel(sx, sy)
                if a >= 128:
                    grid[off_y + ty][off_x + tx] = (r, g, b)
        return grid

    cov_thresh = 0.34 if target_w >= 32 else 0.30
    for ty in range(fit_h):
        sy0 = int(math.floor(ty * ch / float(fit_h)))
        sy1 = min(ch, max(sy0 + 1, int(math.ceil((ty + 1) * ch / float(fit_h)))))
        for tx in range(fit_w):
            sx0 = int(math.floor(tx * cw / float(fit_w)))
            sx1 = min(cw, max(sx0 + 1, int(math.ceil((tx + 1) * cw / float(fit_w)))))
            opaque = []
            total = (sx1 - sx0) * (sy1 - sy0)
            for sy in range(sy0, sy1):
                for sx in range(sx0, sx1):
                    r, g, b, a = cropped.get_pixel(sx, sy)
                    if a >= 128:
                        opaque.append((r, g, b))
            if not opaque or (float(len(opaque)) / float(total)) < cov_thresh:
                continue
            if mode == "box":
                n_op = float(len(opaque))
                grid[off_y + ty][off_x + tx] = (
                    int(round(sum(c[0] for c in opaque) / n_op)),
                    int(round(sum(c[1] for c in opaque) / n_op)),
                    int(round(sum(c[2] for c in opaque) / n_op)),
                )
            elif mode == "dominant":
                grid[off_y + ty][off_x + tx] = _pick_dominant_color(opaque)
            else:
                grid[off_y + ty][off_x + tx] = _pick_feature_preserving_color(opaque)

    return grid


# ---------------------------------------------------------------------------
# Stage 4: Perceptual CIE Lab K-Means++ Quantization (<= 24 Colors)
# ---------------------------------------------------------------------------


def _kmeans_lab_anchored(counts, lab_cache, k):
    rng = random.Random(42)
    items = list(counts.items())
    weights = [math.sqrt(cnt) for _, cnt in items]
    labs = [lab_cache[c] for c, _ in items]

    darkest_i = min(range(len(items)), key=lambda i: labs[i][0])
    brightest_i = max(range(len(items)), key=lambda i: labs[i][0])

    centroids = [labs[darkest_i]]
    pinned_count = 1
    if brightest_i != darkest_i and lab_dist_sq(labs[brightest_i], labs[darkest_i]) > 100.0:
        centroids.append(labs[brightest_i])
        pinned_count = 2

    while len(centroids) < k:
        scores = []
        for i, lb in enumerate(labs):
            d2 = min(lab_dist_sq(lb, ctr) for ctr in centroids)
            scores.append(d2 * weights[i])
        best_i = max(range(len(scores)), key=lambda i: scores[i])
        if scores[best_i] <= 1e-6:
            break
        centroids.append(labs[best_i])

    n_clusters = len(centroids)
    assignments = [0] * len(items)
    for _ in range(20):
        changed = False
        for i, lb in enumerate(labs):
            best_c = min(range(n_clusters), key=lambda ci: lab_dist_sq(lb, centroids[ci]))
            if assignments[i] != best_c:
                assignments[i] = best_c
                changed = True
        if not changed:
            break

        for ci in range(n_clusters):
            members = [i for i, a in enumerate(assignments) if a == ci]
            if not members:
                continue
            if ci == 0:
                members_sorted = sorted(members, key=lambda idx: labs[idx][0])
                core = members_sorted[: max(1, len(members_sorted) // 2)]
                wsum = sum(weights[idx] for idx in core)
                centroids[ci] = (
                    sum(labs[idx][0] * weights[idx] for idx in core) / wsum,
                    sum(labs[idx][1] * weights[idx] for idx in core) / wsum,
                    sum(labs[idx][2] * weights[idx] for idx in core) / wsum,
                )
            elif ci == 1 and pinned_count == 2:
                members_sorted = sorted(members, key=lambda idx: labs[idx][0], reverse=True)
                core = members_sorted[: max(1, len(members_sorted) // 2)]
                wsum = sum(weights[idx] for idx in core)
                centroids[ci] = (
                    sum(labs[idx][0] * weights[idx] for idx in core) / wsum,
                    sum(labs[idx][1] * weights[idx] for idx in core) / wsum,
                    sum(labs[idx][2] * weights[idx] for idx in core) / wsum,
                )
            else:
                wsum = sum(weights[idx] for idx in members)
                centroids[ci] = (
                    sum(labs[idx][0] * weights[idx] for idx in members) / wsum,
                    sum(labs[idx][1] * weights[idx] for idx in members) / wsum,
                    sum(labs[idx][2] * weights[idx] for idx in members) / wsum,
                )

    result_rgbs = []
    seen = set()
    for ci in range(n_clusters):
        members = [i for i, a in enumerate(assignments) if a == ci]
        if not members:
            continue
        if ci == 0 or (ci == 1 and pinned_count == 2):
            best_m = min(members, key=lambda idx: lab_dist_sq(labs[idx], centroids[ci]))
            rgb = items[best_m][0]
        else:
            wsum = float(sum(items[idx][1] for idx in members))
            rgb = (
                max(0, min(255, int(round(sum(items[idx][0][0] * items[idx][1] for idx in members) / wsum)))),
                max(0, min(255, int(round(sum(items[idx][0][1] * items[idx][1] for idx in members) / wsum)))),
                max(0, min(255, int(round(sum(items[idx][0][2] * items[idx][1] for idx in members) / wsum)))),
            )
        if rgb not in seen:
            seen.add(rgb)
            result_rgbs.append(rgb)

    _ = rng
    result_rgbs.sort(key=lambda c: (rgb_to_lab(c)[0], c))
    return result_rgbs


def quantize_grids_perceptual(grid_large, grid_small, max_colors=MAX_COLORS_PX3):
    max_colors = max(2, min(MAX_COLORS_PX3, max_colors))
    counts = Counter()
    for row in grid_large:
        for c in row:
            if c is not None:
                counts[c] += 1
    for row in grid_small:
        for c in row:
            if c is not None:
                counts[c] += 2

    unique_colors = list(counts.keys())
    if not unique_colors:
        raise ValueError("No opaque pixels survived sampling")

    lab_cache = {c: rgb_to_lab(c) for c in unique_colors}
    if len(unique_colors) <= max_colors:
        palette_rgbs = sorted(unique_colors, key=lambda c: (lab_cache[c][0], c))
    else:
        palette_rgbs = _kmeans_lab_anchored(counts, lab_cache, max_colors)

    pal_labs = [rgb_to_lab(c) for c in palette_rgbs]

    def map_grid(grid):
        mapped_cache = {}
        out = []
        for row in grid:
            mrow = []
            for c in row:
                if c is None:
                    mrow.append(None)
                else:
                    idx = mapped_cache.get(c)
                    if idx is None:
                        clab = lab_cache[c]
                        idx = min(range(len(pal_labs)), key=lambda i: lab_dist_sq(clab, pal_labs[i]))
                        mapped_cache[c] = idx
                    mrow.append(idx)
            out.append(mrow)
        return out

    idx_large = map_grid(grid_large)
    idx_small = map_grid(grid_small)

    used_indices = set()
    for g in (idx_large, idx_small):
        for row in g:
            for v in row:
                if v is not None:
                    used_indices.add(v)
    ordered_used = sorted(used_indices, key=lambda i: (rgb_to_lab(palette_rgbs[i])[0], palette_rgbs[i]))
    remap = {old: new for new, old in enumerate(ordered_used)}
    final_pal = [palette_rgbs[i] for i in ordered_used]

    def remap_grid(g):
        return [[None if v is None else remap[v] for v in row] for row in g]

    return final_pal, remap_grid(idx_large), remap_grid(idx_small)


def apply_exterior_outline(palette_rgbs, idx_grid, outline_mode="darken"):
    h = len(idx_grid)
    w = len(idx_grid[0]) if h > 0 else 0
    if h == 0 or w == 0:
        return palette_rgbs, idx_grid

    dark_idx = min(range(len(palette_rgbs)), key=lambda i: rgb_luma(palette_rgbs[i]))
    if rgb_luma(palette_rgbs[dark_idx]) > 48.0:
        if len(palette_rgbs) < MAX_COLORS_PX3:
            palette_rgbs = list(palette_rgbs) + [(20, 22, 34)]
            dark_idx = len(palette_rgbs) - 1
        else:
            r, g, b = palette_rgbs[dark_idx]
            palette_rgbs = list(palette_rgbs)
            palette_rgbs[dark_idx] = (max(12, int(r * 0.5)), max(14, int(g * 0.5)), max(20, int(b * 0.55)))

    out = [list(row) for row in idx_grid]
    if outline_mode == "wrap":
        to_wrap = []
        for y in range(h):
            for x in range(w):
                if idx_grid[y][x] is not None:
                    continue
                if (
                    (x > 0 and idx_grid[y][x - 1] is not None)
                    or (x + 1 < w and idx_grid[y][x + 1] is not None)
                    or (y > 0 and idx_grid[y - 1][x] is not None)
                    or (y + 1 < h and idx_grid[y + 1][x] is not None)
                ):
                    to_wrap.append((x, y))
        for x, y in to_wrap:
            out[y][x] = dark_idx
        return palette_rgbs, out

    for y in range(h):
        for x in range(w):
            val = idx_grid[y][x]
            if val is None or val == dark_idx:
                continue
            touches_transparent = (
                x == 0
                or x == w - 1
                or y == 0
                or y == h - 1
                or idx_grid[y][x - 1] is None
                or idx_grid[y][x + 1] is None
                or idx_grid[y - 1][x] is None
                or idx_grid[y + 1][x] is None
            )
            if not touches_transparent:
                continue
            if rgb_luma(palette_rgbs[val]) < 115.0:
                out[y][x] = dark_idx
    return palette_rgbs, out


# ---------------------------------------------------------------------------
# Semantic ASCII Key Assignment & .px v3 Serialization
# ---------------------------------------------------------------------------


def assign_semantic_keys(palette_rgbs):
    used = {TRANSPARENT_KEY}
    assigned = []
    fallback_pool = list("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789")

    def claim(candidates):
        for ch in candidates:
            if ch not in used:
                used.add(ch)
                return ch
        for ch in fallback_pool:
            if ch not in used:
                used.add(ch)
                return ch
        raise RuntimeError("Exhausted ASCII palette key pool")

    for idx, rgb in enumerate(palette_rgbs):
        h, s, v = rgb_hsv(rgb)
        luma = rgb_luma(rgb)
        if idx == 0 and luma < 65.0:
            key = claim(["K", "k", "D"])
        elif s < 0.16:
            if luma >= 220.0:
                key = claim(["W", "w", "S", "L"])
            elif luma >= 155.0:
                key = claim(["S", "w", "L", "W"])
            elif luma >= 95.0:
                key = claim(["M", "L", "S", "D"])
            elif luma >= 50.0:
                key = claim(["D", "l", "M", "k"])
            else:
                key = claim(["K", "k", "D"])
        else:
            if h < 18.0 or h >= 342.0:
                key = claim(["R", "r", "d", "a", "m"] if luma >= 110 else ["r", "d", "R", "m"])
            elif h < 42.0:
                if s < 0.45 and luma >= 150:
                    key = claim(["f", "F", "I", "s"])
                elif luma >= 150:
                    key = claim(["O", "X", "f", "n", "y"])
                else:
                    key = claim(["N", "n", "J", "x", "o"])
            elif h < 68.0:
                key = claim(["Y", "y", "X", "o", "I"] if luma >= 145 else ["o", "y", "H", "N"])
            elif h < 155.0:
                key = claim(["G", "g", "E", "H", "e", "u"] if luma >= 120 else ["e", "g", "u", "H", "q"])
            elif h < 195.0:
                key = claim(["C", "T", "c", "t", "Q"] if luma >= 145 else ["t", "T", "c", "b"])
            elif h < 252.0:
                key = claim(["B", "Q", "c", "b", "U", "j"] if luma >= 110 else ["b", "U", "j", "B"])
            elif h < 305.0:
                key = claim(["P", "p", "V", "v"] if luma >= 125 else ["V", "v", "p", "P"])
            else:
                key = claim(["A", "a", "m", "P", "R"] if luma >= 145 else ["m", "a", "d", "p"])
        assigned.append((key, rgb))
    return assigned


def grid_indices_to_lines(idx_grid, keys):
    return ["".join(TRANSPARENT_KEY if v is None else keys[v] for v in row) for row in idx_grid]


def normalize_card_slug(card_id, raw_slug):
    slug = raw_slug.strip().lower()
    prefix = "{0:03d}_".format(card_id)
    if not slug.startswith(prefix):
        slug = prefix + slug
    return slug


def format_px_v3(
    card_id,
    slug,
    source,
    style,
    keyed_palette,
    lines_32x40,
    lines_16x20,
):
    if source not in sprite_qa.VALID_SOURCES:
        raise ValueError("Invalid source '{0}' (expected one of {1})".format(source, sprite_qa.VALID_SOURCES))

    out = []
    if source == "original-ttt":
        out.append(SPDX_LINE)
    elif source == "adapted-ff8-ps1":
        out.extend(ADAPTED_FF8_PS1_HEADER)
    else:
        out.extend(ADAPTED_FFRK_HEADER)

    out.append("format: px3")
    if card_id is not None:
        out.append("id: {0}".format(card_id))
    out.append("slug: {0}".format(slug))
    out.append("source: {0}".format(source))
    out.append("style: {0}".format(style))
    out.append("---palette---")
    for key, rgb in keyed_palette:
        out.append("{0}={1}".format(key, format_hex(rgb)))
    out.append("---32x40---")
    out.extend(lines_32x40)
    out.append("---16x20---")
    out.extend(lines_16x20)
    return "\n".join(out) + "\n"


# ---------------------------------------------------------------------------
# Stage 6: Built-In 5x7 Pixel Font & 4-Panel PS1 Blue/Red Gradient QA PNG
# ---------------------------------------------------------------------------


_FONT_5X7 = {
    " ": ("00000", "00000", "00000", "00000", "00000", "00000", "00000"),
    "!": ("00100", "00100", "00100", "00100", "00100", "00000", "00100"),
    "#": ("01010", "11111", "01010", "01010", "11111", "01010", "00000"),
    "%": ("11001", "11010", "00100", "01000", "10110", "00110", "00000"),
    "(": ("00010", "00100", "01000", "01000", "01000", "00100", "00010"),
    ")": ("01000", "00100", "00010", "00010", "00010", "00100", "01000"),
    "+": ("00000", "00100", "00100", "11111", "00100", "00100", "00000"),
    "-": ("00000", "00000", "00000", "11111", "00000", "00000", "00000"),
    ".": ("00000", "00000", "00000", "00000", "00000", "01100", "01100"),
    "/": ("00001", "00010", "00100", "00100", "01000", "10000", "00000"),
    ":": ("00000", "00100", "00100", "00000", "00100", "00100", "00000"),
    "=": ("00000", "00000", "11111", "00000", "11111", "00000", "00000"),
    "[": ("01110", "01000", "01000", "01000", "01000", "01000", "01110"),
    "]": ("01110", "00010", "00010", "00010", "00010", "00010", "01110"),
    "_": ("00000", "00000", "00000", "00000", "00000", "00000", "11111"),
    "|": ("00100", "00100", "00100", "00100", "00100", "00100", "00100"),
    "0": ("01110", "10001", "10011", "10101", "11001", "10001", "01110"),
    "1": ("00100", "01100", "00100", "00100", "00100", "00100", "01110"),
    "2": ("01110", "10001", "00001", "00110", "01000", "10000", "11111"),
    "3": ("11110", "00001", "00001", "01110", "00001", "00001", "11110"),
    "4": ("00010", "00110", "01010", "10010", "11111", "00010", "00010"),
    "5": ("11111", "10000", "11110", "00001", "00001", "10001", "01110"),
    "6": ("01110", "10000", "11110", "10001", "10001", "10001", "01110"),
    "7": ("11111", "00001", "00010", "00100", "01000", "01000", "01000"),
    "8": ("01110", "10001", "10001", "01110", "10001", "10001", "01110"),
    "9": ("01110", "10001", "10001", "01111", "00001", "00010", "01100"),
    "A": ("01110", "10001", "10001", "11111", "10001", "10001", "10001"),
    "B": ("11110", "10001", "10001", "11110", "10001", "10001", "11110"),
    "C": ("01110", "10001", "10000", "10000", "10000", "10001", "01110"),
    "D": ("11100", "10010", "10001", "10001", "10001", "10010", "11100"),
    "E": ("11111", "10000", "10000", "11110", "10000", "10000", "11111"),
    "F": ("11111", "10000", "10000", "11110", "10000", "10000", "10000"),
    "G": ("01110", "10001", "10000", "10111", "10001", "10001", "01110"),
    "H": ("10001", "10001", "10001", "11111", "10001", "10001", "10001"),
    "I": ("01110", "00100", "00100", "00100", "00100", "00100", "01110"),
    "J": ("00111", "00010", "00010", "00010", "10010", "10010", "01100"),
    "K": ("10001", "10010", "10100", "11000", "10100", "10010", "10001"),
    "L": ("10000", "10000", "10000", "10000", "10000", "10000", "11111"),
    "M": ("10001", "11011", "10101", "10101", "10001", "10001", "10001"),
    "N": ("10001", "11001", "10101", "10011", "10001", "10001", "10001"),
    "O": ("01110", "10001", "10001", "10001", "10001", "10001", "01110"),
    "P": ("11110", "10001", "10001", "11110", "10000", "10000", "10000"),
    "Q": ("01110", "10001", "10001", "10001", "10101", "10010", "01101"),
    "R": ("11110", "10001", "10001", "11110", "10100", "10010", "10001"),
    "S": ("01111", "10000", "10000", "01110", "00001", "00001", "11110"),
    "T": ("11111", "00100", "00100", "00100", "00100", "00100", "00100"),
    "U": ("10001", "10001", "10001", "10001", "10001", "10001", "01110"),
    "V": ("10001", "10001", "10001", "10001", "10001", "01010", "00100"),
    "W": ("10001", "10001", "10001", "10101", "10101", "11011", "10001"),
    "X": ("10001", "10001", "01010", "00100", "01010", "10001", "10001"),
    "Y": ("10001", "10001", "01010", "00100", "00100", "00100", "00100"),
    "Z": ("11111", "00001", "00010", "00100", "01000", "10000", "11111"),
}


def draw_pixel_text(canvas, x, y, text, rgba, scale=1):
    cx = x
    for ch in text:
        glyph = _FONT_5X7.get(ch.upper(), _FONT_5X7[" "])
        for gy, row in enumerate(glyph):
            for gx, bit in enumerate(row):
                if bit == "1":
                    canvas.fill_rect(
                        cx + gx * scale,
                        y + gy * scale,
                        cx + (gx + 1) * scale - 1,
                        y + (gy + 1) * scale - 1,
                        rgba,
                    )
        cx += 6 * scale


def _draw_checkerboard(width, height, tile=8):
    c1 = (32, 36, 48, 255)
    c2 = (44, 50, 66, 255)
    cv = RgbaCanvas(width, height)
    for y in range(0, height, tile):
        for x in range(0, width, tile):
            col = c2 if ((x // tile) + (y // tile)) % 2 == 1 else c1
            cv.fill_rect(x, y, min(width - 1, x + tile - 1), min(height - 1, y + tile - 1), col)
    return cv


def _render_grid_on_ps1_gradient(lines, colors_map, bg_mode, scale, show_safe_zone=False):
    gh = len(lines)
    gw = len(lines[0]) if gh > 0 else 0
    cv = RgbaCanvas(gw * scale, gh * scale)
    for y, row in enumerate(lines):
        bg_rgb = sprite_qa.sample_vertical_gradient(bg_mode, y, gh) or sprite_qa.SUBTLE_BG
        for x, ch in enumerate(row):
            rgb = colors_map.get(ch)
            pr, pg, pb = rgb if rgb is not None else bg_rgb
            cv.fill_rect(x * scale, y * scale, (x + 1) * scale - 1, (y + 1) * scale - 1, (pr, pg, pb, 255))

    if show_safe_zone and gw == 32 and gh == 40:
        sz_w, sz_h, _ = sprite_qa.SAFE_ZONE_32X40
        cv.draw_rect_outline(0, 0, sz_w * scale - 1, sz_h * scale - 1, (255, 240, 120, 255))
    return cv


def render_four_panel_qa_png(
    output_path,
    original_canvas,
    card_id,
    slug,
    source,
    style,
    keyed_palette,
    lines_32,
    lines_16,
    mode,
    anchor,
    scale=6,
):
    """Render 4-panel HD visual QA PNG with authentic PS1 Blue & Red vertical gradients:
    [1] Original Source | [2] 32x40 PS1 Blue (+ 8x12 safe zone) |
    [3] 32x40 PS1 Red   | [4] 16x20 Board (Blue & Red) + Palette Swatch Strip.
    """
    scale = max(4, scale)
    p_w = 32 * scale  # 192px at 6x
    p_h = 40 * scale  # 240px at 6x
    p4_w = max(p_w, 16 * scale * 2 + 12)

    pad = 16
    gap = 14
    header_h = 30
    caption_h = 18
    swatch_h = 48

    total_w = pad + p_w + gap + p_w + gap + p_w + gap + p4_w + pad
    total_h = pad + header_h + p_h + caption_h + 14 + swatch_h + pad

    bg_outer = (16, 19, 28, 255)
    border_col = (140, 150, 172, 255)
    text_main = (238, 242, 255, 255)
    text_dim = (176, 186, 208, 255)

    canvas = RgbaCanvas(total_w, total_h)
    canvas.fill_rect(0, 0, total_w - 1, total_h - 1, bg_outer)

    id_str = "#{0:03d} ".format(card_id) if card_id is not None else ""
    title = "{0}{1} [PX3 | {2} | {3}/24C | MODE={4} | ANCHOR={5}]".format(
        id_str, slug, source, len(keyed_palette), mode, anchor
    )
    title_scale = 2 if (len(title) * 12 + 2 * pad) <= total_w else 1
    title_y = pad + (6 if title_scale == 2 else 10)
    draw_pixel_text(canvas, pad, title_y, title, text_main, scale=title_scale)

    y0 = pad + header_h
    colors_map = {TRANSPARENT_KEY: None}
    for k, rgb in keyed_palette:
        colors_map[k] = rgb

    # Panel 1: Original image over checkerboard
    x1 = pad
    checker = _draw_checkerboard(p_w, p_h, tile=8)
    canvas.blit_over(checker, x1, y0)
    ow, oh = original_canvas.width, original_canvas.height
    fit_ratio = min(float(p_w - 8) / float(ow), float(p_h - 8) / float(oh))
    rw = max(1, int(round(ow * fit_ratio)))
    rh = max(1, int(round(oh * fit_ratio)))
    orig_fit = original_canvas.resize_nearest(rw, rh)
    canvas.blit_over(orig_fit, x1 + (p_w - rw) // 2, y0 + (p_h - rh) // 2)
    canvas.draw_rect_outline(x1, y0, x1 + p_w - 1, y0 + p_h - 1, border_col)
    draw_pixel_text(canvas, x1 + 2, y0 + p_h + 5, "1. ORIG ({0}X{1})".format(ow, oh), text_dim, scale=1)

    # Panel 2: 32x40 on PS1 Blue Gradient + Safe Zone (cards only)
    x2 = x1 + p_w + gap
    blue_32 = _render_grid_on_ps1_gradient(
        lines_32, colors_map, "blue", scale, show_safe_zone=(card_id is not None)
    )
    canvas.blit_over(blue_32, x2, y0)
    canvas.draw_rect_outline(x2, y0, x2 + p_w - 1, y0 + p_h - 1, (192, 224, 255, 255))
    cov32 = sum(1 for r in lines_32 for ch in r if ch != TRANSPARENT_KEY) / float(32 * 40)
    draw_pixel_text(
        canvas, x2 + 2, y0 + p_h + 5, "2. 32X40 PS1 BLUE COV {0:.0f}%".format(cov32 * 100.0), text_dim, scale=1
    )

    # Panel 3: 32x40 on PS1 Red Gradient
    x3 = x2 + p_w + gap
    red_32 = _render_grid_on_ps1_gradient(lines_32, colors_map, "red", scale, show_safe_zone=False)
    canvas.blit_over(red_32, x3, y0)
    canvas.draw_rect_outline(x3, y0, x3 + p_w - 1, y0 + p_h - 1, (255, 192, 224, 255))
    draw_pixel_text(canvas, x3 + 2, y0 + p_h + 5, "3. 32X40 PS1 RED", text_dim, scale=1)

    # Panel 4: 16x20 Board (Blue + Red side-by-side)
    x4 = x3 + p_w + gap
    canvas.fill_rect(x4, y0, x4 + p4_w - 1, y0 + p_h - 1, (24, 28, 40, 255))
    b16 = _render_grid_on_ps1_gradient(lines_16, colors_map, "blue", scale, show_safe_zone=False)
    r16 = _render_grid_on_ps1_gradient(lines_16, colors_map, "red", scale, show_safe_zone=False)
    gap16 = 8
    pair_w = b16.width + gap16 + r16.width
    px_start = x4 + max(0, (p4_w - pair_w) // 2)
    py_start = y0 + max(0, (p_h - b16.height) // 2)
    canvas.blit_over(b16, px_start, py_start)
    canvas.blit_over(r16, px_start + b16.width + gap16, py_start)
    canvas.draw_rect_outline(x4, y0, x4 + p4_w - 1, y0 + p_h - 1, border_col)
    draw_pixel_text(canvas, x4 + 2, y0 + p_h + 5, "4. 16X20 BOARD BLUE+RED", text_dim, scale=1)

    # Bottom Palette Swatch Strip (up to 24 colors in 2 rows of 12)
    sy_base = y0 + p_h + caption_h + 10
    col_step = max(68, (total_w - 2 * pad) // 12)
    for idx, (key, rgb) in enumerate(keyed_palette):
        row_i = idx // 12
        col_i = idx % 12
        sx = pad + col_i * col_step
        sy = sy_base + row_i * 24
        canvas.fill_rect(sx, sy, sx + 18, sy + 18, (rgb[0], rgb[1], rgb[2], 255))
        canvas.draw_rect_outline(sx, sy, sx + 18, sy + 18, (110, 120, 144, 255))
        fg = (16, 18, 28, 255) if rgb_luma(rgb) > 135 else (244, 248, 255, 255)
        draw_pixel_text(canvas, sx + 7, sy + 6, key, fg, scale=1)
        draw_pixel_text(canvas, sx + 22, sy + 6, format_hex(rgb)[1:], text_dim, scale=1)

    canvas.save_png(output_path)


# ---------------------------------------------------------------------------
# End-to-End Conversion Entrypoint
# ---------------------------------------------------------------------------


def convert_image_to_px3(
    input_path,
    card_id,
    slug,
    source,
    style,
    out_px_path,
    preview_path=None,
    crop_rect=None,
    bg_mode="auto",
    bg_color=None,
    bg_tol=38.0,
    interior_bg="auto",
    defringe=True,
    margin=1,
    anchor="safe",
    mode="nearest",
    max_colors=MAX_COLORS_PX3,
    outline=False,
    outline_mode="darken",
    scale=6,
):
    orig = load_image_rgba(input_path)
    if crop_rect is not None:
        cx, cy, cw, ch = crop_rect
        orig = orig.crop((cx, cy, cx + cw, cy + ch))

    cleaned, _ = remove_background(
        orig,
        bg_mode=bg_mode,
        bg_color_override=bg_color,
        bg_tol=bg_tol,
        interior_bg=interior_bg,
        defringe=defringe,
    )
    cropped = tight_crop_rgba(cleaned)

    grid_32 = map_source_to_rect_grid(
        cropped, LARGE_DIMS[0], LARGE_DIMS[1], margin=margin, anchor=anchor, mode=mode
    )
    small_margin = 1 if margin >= 1 else 0
    grid_16 = map_source_to_rect_grid(
        cropped, SMALL_DIMS[0], SMALL_DIMS[1], margin=small_margin, anchor=anchor, mode=mode
    )

    pal_rgbs, idx_32, idx_16 = quantize_grids_perceptual(grid_32, grid_16, max_colors=max_colors)

    if outline:
        pal_rgbs, idx_32 = apply_exterior_outline(pal_rgbs, idx_32, outline_mode=outline_mode)
        pal_rgbs, idx_16 = apply_exterior_outline(pal_rgbs, idx_16, outline_mode=outline_mode)

    keyed_palette = assign_semantic_keys(pal_rgbs)
    keys = [k for k, _ in keyed_palette]
    lines_32 = grid_indices_to_lines(idx_32, keys)
    lines_16 = grid_indices_to_lines(idx_16, keys)

    px_text = format_px_v3(card_id, slug, source, style, keyed_palette, lines_32, lines_16)
    out_px_path.parent.mkdir(parents=True, exist_ok=True)
    out_px_path.write_text(px_text, encoding="utf-8")

    if preview_path is not None:
        render_four_panel_qa_png(
            preview_path,
            orig,
            card_id=card_id,
            slug=slug,
            source=source,
            style=style,
            keyed_palette=keyed_palette,
            lines_32=lines_32,
            lines_16=lines_16,
            mode=mode,
            anchor=anchor,
            scale=scale,
        )

    return px_text, keyed_palette, lines_32, lines_16


# ---------------------------------------------------------------------------
# Built-In Zero-Residue Self-Test
# ---------------------------------------------------------------------------


def _build_synthetic_ffrk_sprite():
    """Build a synthetic 32x40 16-bit style hero on transparent/chroma background for self-testing."""
    cv = RgbaCanvas(36, 44)
    # Solid magenta chroma-key backdrop to test BFS flood-fill + interior removal + defringe
    cv.fill_rect(0, 0, 35, 43, (255, 0, 255, 255))

    ink = (20, 22, 34, 255)
    hair = (112, 74, 48, 255)
    hair_hi = (158, 108, 72, 255)
    skin = (244, 206, 174, 255)
    fur = (238, 240, 246, 255)
    jacket = (36, 40, 52, 255)
    silver = (196, 208, 224, 255)
    blade_hi = (246, 250, 255, 255)
    belt = (164, 128, 74, 255)

    # Head + hair (center)
    cv.fill_rect(12, 8, 21, 13, hair)
    cv.fill_rect(14, 7, 19, 9, hair_hi)
    cv.fill_rect(13, 13, 20, 19, skin)
    cv.set_pixel(15, 16, ink)
    cv.set_pixel(19, 16, ink)
    # Fur collar & jacket
    cv.fill_rect(11, 20, 22, 22, fur)
    cv.fill_rect(12, 23, 21, 31, jacket)
    cv.fill_rect(12, 29, 21, 30, belt)
    # Legs with magenta gap in between
    cv.fill_rect(12, 32, 15, 39, jacket)
    cv.fill_rect(18, 32, 21, 39, jacket)
    # Gunblade angled up-right
    for i in range(14):
        cv.fill_rect(22 + i // 2, 22 - i, 24 + i // 2, 23 - i, silver)
        cv.set_pixel(23 + i // 2, 22 - i, blade_hi)
    return cv


def run_self_test():
    print("[SELF-TEST] Starting img2px.py (.px v3) end-to-end verification (temp dir only)...")
    with tempfile.TemporaryDirectory(prefix="ttt_img2px_test_") as tmp:
        tmp_dir = Path(tmp)
        cards_dir = tmp_dir / "cards"
        cards_dir.mkdir(parents=True, exist_ok=True)
        src_png = tmp_dir / "synthetic_ffrk.png"
        _build_synthetic_ffrk_sprite().save_png(src_png)

        # Test 1: adapted-ffrk conversion (must NOT carry GPL SPDX!)
        out_ffrk = cards_dir / "109_squall.px"
        out_qa = tmp_dir / "109_squall_qa.png"
        text_ffrk, pal_ffrk, _, _ = convert_image_to_px3(
            input_path=src_png,
            card_id=109,
            slug="109_squall",
            source="adapted-ffrk",
            style="16-bit Pixel",
            out_px_path=out_ffrk,
            preview_path=out_qa,
            mode="nearest",
            anchor="safe",
            max_colors=24,
        )
        if sprite_qa.SPDX_TOKEN in text_ffrk:
            print("[SELF-TEST] FAIL: adapted-ffrk output unexpectedly contained GPL SPDX!", file=sys.stderr)
            return 1

        parsed_ffrk = sprite_qa.parse_px3_file(out_ffrk, tmp_dir)
        if parsed_ffrk.errors:
            print("[SELF-TEST] FAIL: sprite_qa rejected adapted-ffrk output: {0}".format(parsed_ffrk.errors), file=sys.stderr)
            return 1

        # Verify no magenta leaked into palette
        for k, rgb in pal_ffrk:
            if weighted_rgb_dist(rgb, (255, 0, 255)) < 60.0:
                print("[SELF-TEST] FAIL: chroma-key magenta leaked into key {0}={1}".format(k, rgb), file=sys.stderr)
                return 1

        # Verify 4-panel PNG is readable back by stdlib PNG decoder
        qa_back = decode_png_stdlib(out_qa)
        if qa_back.width < 700 or qa_back.height < 280:
            print("[SELF-TEST] FAIL: unexpected QA PNG size {0}x{1}".format(qa_back.width, qa_back.height), file=sys.stderr)
            return 1

        # Test 2: original-ttt conversion (MUST carry GPL SPDX!)
        out_orig = cards_dir / "000_geezard.px"
        text_orig, _, _, _ = convert_image_to_px3(
            input_path=src_png,
            card_id=0,
            slug="000_geezard",
            source="original-ttt",
            style="16-bit Pixel",
            out_px_path=out_orig,
            preview_path=None,
            mode="nearest",
            anchor="safe",
            max_colors=24,
        )
        if not text_orig.startswith(SPDX_LINE):
            print("[SELF-TEST] FAIL: original-ttt output missing GPL SPDX line 1!", file=sys.stderr)
            return 1
        parsed_orig = sprite_qa.parse_px3_file(out_orig, tmp_dir)
        if parsed_orig.errors:
            print("[SELF-TEST] FAIL: sprite_qa rejected original-ttt output: {0}".format(parsed_orig.errors), file=sys.stderr)
            return 1

        print(
            "[SELF-TEST] PASS: adapted-ffrk + original-ttt .px v3 verified "
            "({0}/24 colors, 32x40 cov={1:.1f}%, safeTL={2:.1f}%, QA PNG {3}x{4}).".format(
                len(pal_ffrk),
                parsed_ffrk.grid_coverage((32, 40)) * 100.0,
                parsed_ffrk.safe_zone_stats.get("32x40", (0, 1, 0.0))[2] * 100.0,
                qa_back.width,
                qa_back.height,
            )
        )
    return 0


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_crop_arg(text):
    parts = [p.strip() for p in text.split(",")]
    if len(parts) != 4:
        raise ValueError("--crop expects x,y,w,h")
    vals = [int(p) for p in parts]
    if vals[2] <= 0 or vals[3] <= 0:
        raise ValueError("--crop width and height must be positive")
    return tuple(vals)


def build_arg_parser():
    parser = argparse.ArgumentParser(
        description="Convert an FFRK sprite or original pixel-art PNG into a .px v3 sprite + 4-panel PS1 QA PNG."
    )
    parser.add_argument(
        "input",
        nargs="?",
        type=Path,
        help="Input image path (e.g. local_art_scratch/squall.png — NEVER commit raw PNGs!)",
    )
    parser.add_argument("--id", type=int, dest="card_id", help="Canonical FF8 Card ID (0..=109)")
    parser.add_argument("--slug", type=str, help="Card slug (e.g. 109_squall or squall)")
    parser.add_argument(
        "--source",
        choices=sprite_qa.VALID_SOURCES,
        default="adapted-ffrk",
        help="ADR-014 provenance tag (default: adapted-ffrk; use original-ttt ONLY for original art)",
    )
    parser.add_argument(
        "--style",
        type=str,
        default="16-bit Pixel",
        help="Sprite style metadata tag (default: '16-bit Pixel')",
    )
    parser.add_argument(
        "--out",
        type=Path,
        help="Output .px path (default: assets/sprites/cards/{id:03d}_{name}.px)",
    )
    parser.add_argument(
        "--preview",
        type=Path,
        help="Output 4-panel PS1 Blue/Red QA PNG path (default: target/art_preview/<stem>_qa.png)",
    )
    parser.add_argument("--no-preview", action="store_true", help="Disable writing the 4-panel QA PNG")
    parser.add_argument(
        "--crop",
        type=str,
        help="Optional x,y,w,h frame crop before background removal (useful for FFRK sprite sheets)",
    )
    parser.add_argument(
        "--bg-mode",
        choices=("auto", "alpha", "flood"),
        default="auto",
        help="Background removal strategy (default: auto)",
    )
    parser.add_argument("--bg-color", type=str, help="Explicit chroma-key background hex (#RRGGBB)")
    parser.add_argument("--bg-tol", type=float, default=38.0, help="Background flood-fill tolerance (default: 38.0)")
    parser.add_argument(
        "--interior-bg",
        choices=("auto", "on", "off"),
        default="auto",
        help="Remove enclosed chroma-key holes (default: auto)",
    )
    parser.add_argument("--no-defringe", action="store_true", help="Disable 1px halo / chroma-spill cleanup")
    parser.add_argument("--margin", type=int, default=1, help="Outer margin in pixels (default: 1)")
    parser.add_argument(
        "--anchor",
        choices=("safe", "center", "bottom", "bottom-right"),
        default="safe",
        help="Framing anchor (default: safe — shifts slightly lower-right to avoid top-left rank safe zone)",
    )
    parser.add_argument(
        "--mode",
        choices=("nearest", "auto", "dominant", "box"),
        default="nearest",
        help="Resampling mode (default: nearest — crisp 16-bit feature preservation for FFRK sources)",
    )
    parser.add_argument(
        "--colors",
        type=int,
        default=MAX_COLORS_PX3,
        help="Maximum inline palette colors (2..24, default: 24)",
    )
    parser.add_argument("--outline", action="store_true", help="Darken exterior silhouette boundary pixels ONLY")
    parser.add_argument(
        "--outline-mode",
        choices=("darken", "wrap"),
        default="darken",
        help="Exterior outline strategy when --outline is set (default: darken)",
    )
    parser.add_argument("--scale", type=int, default=6, help="Integer pixel scale for 4-panel QA PNG (default: 6)")
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run built-in zero-residue conversion & sprite_qa verification in a temporary directory",
    )
    return parser


def main(argv=None):
    sprite_qa.configure_terminal_io()
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.input is None:
        parser.error("Input image path is required unless --self-test is specified.")
    if args.card_id is None:
        parser.error("--id is required (0..=109).")
    if not (0 <= args.card_id <= 109):
        parser.error("--id must be in 0..=109.")
    if not args.slug:
        parser.error("--slug is required.")
    if not args.input.is_file():
        print("ERROR: Input image not found: {0}".format(args.input), file=sys.stderr)
        return 1

    norm_slug = normalize_card_slug(args.card_id, args.slug)
    root = sprite_qa.repo_root()
    out_px = args.out if args.out is not None else (root / "assets" / "sprites" / "cards" / (norm_slug + ".px"))

    if args.no_preview:
        preview_path = None
    elif args.preview is not None:
        preview_path = args.preview
    else:
        preview_path = root / "target" / "art_preview" / (out_px.stem + "_qa.png")

    bg_rgb = parse_hex_color(args.bg_color) if args.bg_color else None
    crop_rect = parse_crop_arg(args.crop) if args.crop else None

    _, keyed_palette, _, _ = convert_image_to_px3(
        input_path=args.input,
        card_id=args.card_id,
        slug=norm_slug,
        source=args.source,
        style=args.style,
        out_px_path=out_px,
        preview_path=preview_path,
        crop_rect=crop_rect,
        bg_mode=args.bg_mode,
        bg_color=bg_rgb,
        bg_tol=args.bg_tol,
        interior_bg=args.interior_bg,
        defringe=not args.no_defringe,
        margin=args.margin,
        anchor=args.anchor,
        mode=args.mode,
        max_colors=args.colors,
        outline=args.outline,
        outline_mode=args.outline_mode,
        scale=args.scale,
    )

    checked = sprite_qa.parse_px3_file(out_px)
    sz = checked.safe_zone_stats.get("32x40", (0, 96, 0.0))[2] * 100.0
    print(
        "[IMG2PX] Wrote {0} (px3 | source={1} | {2}/24 colors | 32x40 cov={3:.1f}% | safeTL={4:.1f}%)".format(
            out_px, args.source, len(keyed_palette), checked.grid_coverage((32, 40)) * 100.0, sz
        )
    )
    if preview_path is not None:
        print("[IMG2PX] Wrote 4-panel PS1 Blue/Red QA preview: {0}".format(preview_path))

    if checked.errors:
        print("[IMG2PX] QA VALIDATION FAILED:", file=sys.stderr)
        for err in checked.errors:
            print("  ERROR: {0}".format(err), file=sys.stderr)
        return 1
    for warn in checked.warnings:
        print("  WARN : {0}".format(warn))
    print("[IMG2PX] QA PASS (0 errors).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
