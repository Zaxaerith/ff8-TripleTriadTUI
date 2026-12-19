#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""QA validator, PS1 gradient Halfblock terminal previewer, and PNG sheet exporter
for Triple Triad TUI (.px v3) pixel sprite assets.

Supports:
  - .px v3 single-file multi-resolution format:
      * Header: format: px3, slug, source (adapted-ffrk | original-ttt), style, optional id (0..=109)
      * License discipline: original-ttt requires GPL-3.0-only SPDX; adapted-ffrk forbids GPL SPDX
        and requires an unofficial fan adaptation disclaimer comment.
      * Inline ---palette--- with up to 24 semantic single-ASCII keys ('.' reserved for transparent)
      * Rectangular even-height grid sections ---WxH---:
          - cards/*.px       : requires ---32x40--- and ---16x20---
          - ui/card_back*.px : requires ---32x40--- and ---16x20---
          - portraits/*.px  : requires ---24x30---
          - fallback/*.px   : requires both card grids, or both HD map grids for world_map_original
          - elements/*.px    : requires ---8x8---
          - maps/*.px        : even-height ---WxH--- (e.g. ---64x36---)
  - Top-left rank safe-zone occlusion audit for cards/*.px:
      * 32x40: top-left 8x12 region (warns if opaque ratio > 25%)
      * 16x20: top-left 5x6 region  (warns if opaque ratio > 30%)
  - --check / --strict: Full zero-dependency validation across assets/sprites/**.
  - --terminal [SELECTORS...]: 24-bit ANSI Halfblock preview with PS1 Blue/Red vertical gradient.
  - --sheet <png>: Pure-stdlib PNG preview sheet compositing sprites over PS1 Blue & Red gradients.

Compatible with Python 3.5+ with zero mandatory third-party packages.
"""

import argparse
import ctypes
import io
import json
import os
import re
import struct
import sys
import zlib
from pathlib import Path

try:
    from PIL import Image, ImageDraw, ImageFont

    HAS_PIL = True
except ImportError:
    HAS_PIL = False


SPDX_LINE = "# SPDX-License-Identifier: GPL-3.0-only"
SPDX_TOKEN = "SPDX-License-Identifier: GPL-3.0-only"
TRANSPARENT_KEY = "."
MAX_COLORS_PX3 = 24
VALID_SOURCES = ("adapted-ffrk", "adapted-ff8-ps1", "original-ttt")
ADAPTED_SOURCES = ("adapted-ffrk", "adapted-ff8-ps1")

SLUG_RE = re.compile(r"^[a-z0-9]+(?:_[a-z0-9]+)*$")
CARD_FILENAME_RE = re.compile(r"^(\d{3})_([a-z0-9]+(?:_[a-z0-9]+)*)\.px$")
HEX_COLOR_RE = re.compile(r"^#([0-9A-Fa-f]{6})$")
GRID_HEADER_RE = re.compile(r"^---(\d+)x(\d+)---$")

# Top-left four-way rank safe zones (width, height, warn_threshold)
SAFE_ZONE_32X40 = (8, 12, 0.25)
SAFE_ZONE_16X20 = (5, 6, 0.30)

# Authentic 1999 PS1 FFVIII POLY_G4 vertical card gradients (docs/06-tui-and-visual-design.md)
# Blue (Player):   #C0E0FF -> #6888C8 -> #304080
# Red  (Opponent): #FFC0E0 -> #C46078 -> #803040
# Dim  (Disabled): #607080 -> #3C4860 -> #182040
GRADIENT_STOPS = {
    "blue": ((192, 224, 255), (104, 136, 200), (48, 64, 128)),
    "red": ((255, 192, 224), (196, 96, 120), (128, 48, 64)),
    "dim": ((96, 112, 128), (60, 72, 96), (24, 32, 64)),
}

BG_MODES = ("blue", "red", "dim", "subtle", "transparent")
SUBTLE_BG = (30, 34, 46)


def configure_terminal_io():
    """Ensure UTF-8 output and ANSI VT processing on Windows consoles (Python 3.5+ safe)."""
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    elif hasattr(sys.stdout, "buffer"):
        sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    elif hasattr(sys.stderr, "buffer"):
        sys.stderr = io.TextIOWrapper(sys.stderr.buffer, encoding="utf-8", errors="replace")
    if os.name == "nt":
        try:
            kernel32 = ctypes.windll.kernel32
            handle = kernel32.GetStdHandle(-11)  # STD_OUTPUT_HANDLE
            mode = ctypes.c_ulong()
            if kernel32.GetConsoleMode(handle, ctypes.byref(mode)):
                kernel32.SetConsoleMode(handle, mode.value | 0x0004)
        except Exception:
            pass


def repo_root():
    return Path(__file__).resolve().parent.parent


def default_sprites_dir():
    return repo_root() / "assets" / "sprites"


def parse_hex_rgb(text):
    m = HEX_COLOR_RE.match(text.strip())
    if not m:
        return None
    h = m.group(1)
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16))


def rgb_luma(rgb):
    return 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]


def sample_vertical_gradient(bg_mode, y, height):
    """Return background RGB for pixel row y (0..height-1) under the chosen bg_mode."""
    if bg_mode == "transparent":
        return None
    if bg_mode == "subtle":
        return SUBTLE_BG
    stops = GRADIENT_STOPS.get(bg_mode)
    if stops is None:
        return SUBTLE_BG
    top, mid, bot = stops
    t = 0.0 if height <= 1 else float(y) / float(height - 1)
    if t <= 0.5:
        u = t * 2.0
        c0, c1 = top, mid
    else:
        u = (t - 0.5) * 2.0
        c0, c1 = mid, bot
    return (
        int(round(c0[0] + (c1[0] - c0[0]) * u)),
        int(round(c0[1] + (c1[1] - c0[1]) * u)),
        int(round(c0[2] + (c1[2] - c0[2]) * u)),
    )


class SpriteAsset(object):
    """Parsed .px v3 sprite asset with validation diagnostics."""

    def __init__(self, path, category="other"):
        self.path = path
        self.category = category  # "card" | "element" | "ui" | "map" | "other"
        self.format_tag = ""
        self.card_id = None
        self.slug = ""
        self.source = ""
        self.style = ""
        self.header_comments = []
        self.palette = {}  # key -> (R, G, B)
        self.grids = {}  # (w, h) -> list[str]
        self.grid_order = []  # list[(w, h)]
        self.errors = []
        self.warnings = []
        self.safe_zone_stats = {}  # "32x40" / "16x20" -> (opaque, total, ratio)

    def effective_colors(self):
        merged = {TRANSPARENT_KEY: None}
        merged.update(self.palette)
        return merged

    @property
    def colors_used(self):
        used = set()
        for rows in self.grids.values():
            for row in rows:
                for ch in row:
                    if ch != TRANSPARENT_KEY:
                        used.add(ch)
        return used

    def grid_coverage(self, dims):
        rows = self.grids.get(dims)
        if not rows:
            return 0.0
        total = sum(len(r) for r in rows)
        if total == 0:
            return 0.0
        opaque = sum(1 for r in rows for ch in r if ch != TRANSPARENT_KEY)
        return float(opaque) / float(total)

    @property
    def primary_dims(self):
        if (32, 40) in self.grids:
            return (32, 40)
        if (8, 8) in self.grids:
            return (8, 8)
        if self.grid_order:
            return self.grid_order[0]
        return (0, 0)

    @property
    def secondary_dims(self):
        if (16, 20) in self.grids:
            return (16, 20)
        if len(self.grid_order) >= 2:
            return self.grid_order[1]
        return None


def classify_sprite_path(path, sprites_dir):
    """Determine logical sprite category from its relative path under assets/sprites/."""
    try:
        rel = path.resolve().relative_to(sprites_dir.resolve())
        parts = rel.parts
    except ValueError:
        parts = path.parts
    if len(parts) >= 2:
        folder = parts[0].lower()
        if folder == "cards":
            return "card"
        if folder == "elements":
            return "element"
        if folder == "ui":
            return "ui"
        if folder == "maps":
            return "map"
        if folder == "portraits":
            return "portrait"
        if folder == "fallback":
            return "fallback"
    if CARD_FILENAME_RE.match(path.name):
        return "card"
    return "other"


def _compute_safe_zone(rows, sz_w, sz_h):
    opaque = 0
    total = sz_w * sz_h
    for y in range(min(sz_h, len(rows))):
        row = rows[y]
        for x in range(min(sz_w, len(row))):
            if row[x] != TRANSPARENT_KEY:
                opaque += 1
    ratio = float(opaque) / float(total) if total > 0 else 0.0
    return opaque, total, ratio


def parse_px3_file(path, sprites_dir=None):
    """Parse and validate a single .px v3 file."""
    base_dir = sprites_dir if sprites_dir is not None else default_sprites_dir()
    category = classify_sprite_path(path, base_dir)
    fallback_badge = category == "fallback" and path.stem != "world_map_original"
    sprite = SpriteAsset(path=path, category=category)

    try:
        raw_text = path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        sprite.errors.append("Failed to read UTF-8 file: {0}".format(exc))
        return sprite

    raw_lines = raw_text.splitlines()
    if not raw_lines:
        sprite.errors.append("Empty .px file")
        return sprite

    meta = {}
    section = "header"
    seen_palette = False
    current_grid_dims = None

    for lineno, line in enumerate(raw_lines, start=1):
        stripped = line.strip()

        if stripped == "---palette---":
            if section != "header" or seen_palette:
                sprite.errors.append("Line {0}: unexpected '---palette---' marker".format(lineno))
            seen_palette = True
            section = "palette"
            continue

        grid_match = GRID_HEADER_RE.match(stripped)
        if grid_match:
            gw = int(grid_match.group(1))
            gh = int(grid_match.group(2))
            if gw < 2 or gh < 2 or (gh % 2 != 0):
                sprite.errors.append(
                    "Line {0}: invalid grid dimensions {1}x{2} (width>=2, even height>=2 required)".format(
                        lineno, gw, gh
                    )
                )
            dims = (gw, gh)
            if dims in sprite.grids:
                sprite.errors.append("Line {0}: duplicate grid section '---{1}x{2}---'".format(lineno, gw, gh))
            else:
                sprite.grids[dims] = []
                sprite.grid_order.append(dims)
            current_grid_dims = dims
            section = "grid"
            continue

        if section == "header":
            if not stripped:
                continue
            if stripped.startswith("#"):
                sprite.header_comments.append(stripped)
                continue
            if ":" not in line:
                sprite.errors.append("Line {0}: invalid header line {1!r}".format(lineno, line))
                continue
            k, v = line.split(":", 1)
            k = k.strip()
            v = v.strip()
            if k in meta:
                sprite.errors.append("Line {0}: duplicate metadata key '{1}'".format(lineno, k))
            meta[k] = v
        elif section == "palette":
            if not stripped or stripped.startswith("#"):
                continue
            if "=" not in stripped:
                sprite.errors.append(
                    "Line {0}: invalid ---palette--- entry {1!r} (expected KEY=#RRGGBB)".format(lineno, line)
                )
                continue
            pkey, pval = stripped.split("=", 1)
            pkey = pkey.strip()
            pval_parts = pval.strip().split()
            pval_clean = pval_parts[0] if pval_parts else ""
            if len(pkey) != 1 or not (33 <= ord(pkey) <= 126):
                sprite.errors.append(
                    "Line {0}: invalid palette key {1!r} (must be single printable ASCII char)".format(
                        lineno, pkey
                    )
                )
                continue
            if pkey == TRANSPARENT_KEY:
                sprite.errors.append(
                    "Line {0}: '.' is reserved for transparent background and must not be redefined".format(
                        lineno
                    )
                )
                continue
            rgb = parse_hex_rgb(pval_clean)
            if rgb is None:
                sprite.errors.append(
                    "Line {0}: invalid hex color {1!r} for key '{2}' (expected #RRGGBB)".format(
                        lineno, pval_clean, pkey
                    )
                )
                continue
            if pkey in sprite.palette:
                sprite.errors.append("Line {0}: duplicate palette key '{1}'".format(lineno, pkey))
                continue
            sprite.palette[pkey] = rgb
        elif section == "grid":
            if current_grid_dims is not None:
                sprite.grids[current_grid_dims].append(line)

    # Validate format header
    sprite.format_tag = meta.get("format", "")
    if sprite.format_tag != "px3":
        sprite.errors.append(
            "Header 'format' must be 'px3', got {0!r}".format(sprite.format_tag or "<missing>")
        )

    # Validate source & license header discipline (ADR-014)
    sprite.source = meta.get("source", "")
    if sprite.source not in VALID_SOURCES:
        sprite.errors.append(
            "Header 'source' must be one of {0}, got {1!r}".format(VALID_SOURCES, sprite.source or "<missing>")
        )
    else:
        first_line = raw_lines[0].strip()
        if sprite.source == "original-ttt":
            if first_line != SPDX_LINE:
                sprite.errors.append(
                    "source=original-ttt must have '{0}' on line 1, got {1!r}".format(SPDX_LINE, first_line)
                )
        elif sprite.source in ADAPTED_SOURCES:
            if SPDX_TOKEN in raw_text:
                sprite.errors.append(
                    "source={0} MUST NOT contain '{1}' (ADR-014 copyright red-line)".format(
                        sprite.source, SPDX_TOKEN
                    )
                )
            comment_blob = " ".join(sprite.header_comments).lower()
            has_disclaimer = (
                "not covered by gpl" in comment_blob
                or "unofficial" in comment_blob
                or "non-commercial" in comment_blob
            )
            if not has_disclaimer:
                sprite.errors.append(
                    "source={0} must include an unofficial/non-commercial fan adaptation disclaimer comment".format(
                        sprite.source
                    )
                )
    if category in ("portrait", "fallback") and sprite.source != "original-ttt":
        sprite.errors.append("Portrait and fallback assets must use source: original-ttt")

    # Validate slug & style
    sprite.slug = meta.get("slug", "")
    if not sprite.slug:
        sprite.errors.append("Missing required header field 'slug'")
    elif not SLUG_RE.match(sprite.slug):
        sprite.errors.append("Header 'slug' must be lowercase snake_case, got {0!r}".format(sprite.slug))
    elif sprite.slug != path.stem:
        sprite.errors.append(
            "Header slug '{0}' does not match filename stem '{1}'".format(sprite.slug, path.stem)
        )

    sprite.style = meta.get("style", "")
    if not sprite.style:
        sprite.warnings.append("Missing optional header field 'style'")

    # Card-specific ID and filename validation
    if category == "card":
        if "id" not in meta or meta["id"] == "":
            sprite.errors.append("Card sprite missing required header field 'id' (0..=109)")
        else:
            try:
                cid = int(meta["id"])
                if not (0 <= cid <= 109):
                    sprite.errors.append("Card header 'id' must be in 0..=109, got {0}".format(cid))
                else:
                    sprite.card_id = cid
            except ValueError:
                sprite.errors.append("Card header 'id' must be an integer, got {0!r}".format(meta["id"]))

        m_name = CARD_FILENAME_RE.match(path.name)
        if not m_name:
            sprite.errors.append(
                "Card filename '{0}' must follow '{{id:03d}}_{{name}}.px'".format(path.name)
            )
        elif sprite.card_id is not None:
            file_id = int(m_name.group(1))
            if file_id != sprite.card_id:
                sprite.errors.append(
                    "Card filename ID ({0:03d}) != header id ({1})".format(file_id, sprite.card_id)
                )
    elif "id" in meta and meta["id"] != "":
        try:
            sprite.card_id = int(meta["id"])
        except ValueError:
            sprite.errors.append("Header 'id' must be an integer, got {0!r}".format(meta["id"]))

    # Validate inline palette
    if not seen_palette:
        sprite.errors.append("Missing required '---palette---' section")
    elif not sprite.palette:
        sprite.errors.append("Section '---palette---' defines 0 colors")
    elif len(sprite.palette) > MAX_COLORS_PX3:
        sprite.errors.append(
            "Section '---palette---' defines {0} colors (max {1})".format(
                len(sprite.palette), MAX_COLORS_PX3
            )
        )
    if category == "fallback" and len(sprite.palette) > 20:
        sprite.errors.append("Fallback palette must define at most 20 colors")

    # Validate required grid sections per category
    if not sprite.grids:
        sprite.errors.append("No pixel grid sections (---WxH---) found")

    if category == "card":
        if (32, 40) not in sprite.grids:
            sprite.errors.append("Card sprite missing required '---32x40---' section")
        if (16, 20) not in sprite.grids:
            sprite.errors.append("Card sprite missing required '---16x20---' section")
    elif category == "element":
        if (8, 8) not in sprite.grids:
            sprite.errors.append("Element icon sprite missing required '---8x8---' section")
    elif category == "ui" and (path.stem == "card_back" or path.stem.startswith("card_back_")):
        if (32, 40) not in sprite.grids:
            sprite.errors.append("{0} missing required '---32x40---' section".format(path.name))
        if (16, 20) not in sprite.grids:
            sprite.errors.append("{0} missing required '---16x20---' section".format(path.name))
    elif category == "portrait" and set(sprite.grids) != {(24, 30)}:
        sprite.errors.append("Portrait must contain exactly one ---24x30--- section")
    elif category == "fallback":
        expected = {(32, 40), (16, 20)} if fallback_badge else {(160, 90), (96, 54)}
        if set(sprite.grids) != expected:
            sprite.errors.append("Fallback must contain exactly these grid sizes: {0}".format(sorted(expected)))

    # Validate exact dimensions & defined palette characters for every grid
    active_colors = sprite.effective_colors()
    for dims in sprite.grid_order:
        gw, gh = dims
        rows = sprite.grids[dims]
        label = "{0}x{1}".format(gw, gh)
        if len(rows) != gh:
            sprite.errors.append("Section ---{0}--- has {1} rows, expected {2}".format(label, len(rows), gh))
        unknown_keys = set()
        for r_idx, row in enumerate(rows, start=1):
            if len(row) != gw:
                sprite.errors.append(
                    "Section ---{0}--- row {1} has width {2}, expected {3}".format(label, r_idx, len(row), gw)
                )
            for ch in row:
                if ch != TRANSPARENT_KEY and ch not in active_colors:
                    unknown_keys.add(ch)
        if unknown_keys:
            sprite.errors.append(
                "Section ---{0}--- contains undefined palette keys: {1}".format(label, sorted(unknown_keys))
            )

        # Coverage & transparent background checks
        cov = sprite.grid_coverage(dims)
        if cov == 0.0:
            sprite.errors.append("Section ---{0}--- is completely transparent (0% opaque)".format(label))
        elif (category in ("card", "element", "portrait") or fallback_badge) and cov == 1.0:
            sprite.errors.append(
                "Section ---{0}--- is 100% opaque (must preserve '.' transparent background for PS1 gradient)".format(
                    label
                )
            )
        elif category == "card" and (cov < 0.12 or cov > 0.88):
            sprite.warnings.append(
                "Section ---{0}--- opaque coverage {1:.1f}% outside typical card range 12%..88%".format(
                    label, cov * 100.0
                )
            )
        elif category == "element" and (cov < 0.15 or cov > 0.90):
            sprite.warnings.append(
                "Section ---{0}--- opaque coverage {1:.1f}% outside typical element range 15%..90%".format(
                    label, cov * 100.0
                )
            )

    # Check total used colors <= 24
    used = sprite.colors_used
    if len(used) > MAX_COLORS_PX3:
        sprite.errors.append(
            "Uses {0} colors (max {1} for .px v3): {2}".format(len(used), MAX_COLORS_PX3, sorted(used))
        )
    if category == "fallback" and len(used) > 20:
        sprite.errors.append("Fallback grids must use at most 20 colors")

    # Fallback category emblems leave the rank area completely transparent.
    if category == "card" or fallback_badge:
        for dims, safe_zone in (((32, 40), SAFE_ZONE_32X40), ((16, 20), SAFE_ZONE_16X20)):
            rows = sprite.grids.get(dims, [])
            if len(rows) != dims[1]:
                continue
            label = "{0}x{1}".format(*dims)
            sz_w, sz_h, thresh = safe_zone
            op, tot, ratio = _compute_safe_zone(rows, sz_w, sz_h)
            sprite.safe_zone_stats[label] = (op, tot, ratio)
            if fallback_badge and op:
                sprite.errors.append("{0} fallback rank safe zone contains {1} opaque pixels".format(label, op))
            elif ratio > thresh:
                sprite.warnings.append(
                    "{0} top-left {1}x{2} rank safe-zone occlusion is {3:.1f}% ({4}/{5}px > {6:.0f}%)".format(
                        label, sz_w, sz_h, ratio * 100.0, op, tot, thresh * 100.0
                    )
                )

    return sprite


def load_all_sprites(sprites_dir):
    """Recursively discover and parse all .px files under assets/sprites/."""
    global_errors = []
    if not sprites_dir.is_dir():
        return [], ["Missing sprites directory: {0}".format(sprites_dir)]

    px_files = sorted(sprites_dir.rglob("*.px"), key=lambda p: p.as_posix())
    if not px_files:
        return [], ["No .px files found under {0}".format(sprites_dir)]

    sprites = [parse_px3_file(p, sprites_dir) for p in px_files]

    seen_card_ids = {}
    seen_slugs = {}
    for sp in sprites:
        if sp.category == "card" and sp.card_id is not None:
            if sp.card_id in seen_card_ids:
                msg = "Duplicate card id {0}: {1} and {2}".format(
                    sp.card_id, seen_card_ids[sp.card_id].name, sp.path.name
                )
                global_errors.append(msg)
                sp.errors.append(msg)
            else:
                seen_card_ids[sp.card_id] = sp.path
        if sp.slug:
            key = (sp.category, sp.slug)
            if key in seen_slugs:
                msg = "Duplicate slug '{0}' in category '{1}': {2} and {3}".format(
                    sp.slug, sp.category, seen_slugs[key].name, sp.path.name
                )
                global_errors.append(msg)
                sp.errors.append(msg)
            else:
                seen_slugs[key] = sp.path

    cat_order = {"card": 0, "ui": 1, "element": 2, "map": 3, "portrait": 4, "fallback": 5, "other": 6}
    sprites.sort(
        key=lambda s: (
            cat_order.get(s.category, 9),
            s.card_id if s.card_id is not None else 9999,
            s.path.name,
        )
    )
    return sprites, global_errors


def render_halfblock_lines(rows, colors, bg_mode="blue"):
    """Render a pixel grid as 24-bit ANSI Halfblock lines with optional PS1 vertical gradient."""
    height = len(rows)
    width = len(rows[0]) if height > 0 else 0
    lines = []

    for y in range(0, height, 2):
        top_row = rows[y]
        bot_row = rows[y + 1] if y + 1 < height else TRANSPARENT_KEY * width
        top_bg = sample_vertical_gradient(bg_mode, y, height)
        bot_bg = sample_vertical_gradient(bg_mode, min(height - 1, y + 1), height)
        buf = []
        for x in range(width):
            t_col = colors.get(top_row[x])
            b_col = colors.get(bot_row[x])
            eff_t = t_col if t_col is not None else top_bg
            eff_b = b_col if b_col is not None else bot_bg

            if eff_t is None and eff_b is None:
                buf.append("\x1b[0m ")
            elif eff_t is not None and eff_b is None:
                buf.append("\x1b[49;38;2;{0};{1};{2}m\u2580".format(eff_t[0], eff_t[1], eff_t[2]))
            elif eff_t is None and eff_b is not None:
                buf.append("\x1b[49;38;2;{0};{1};{2}m\u2584".format(eff_b[0], eff_b[1], eff_b[2]))
            else:
                buf.append(
                    "\x1b[38;2;{0};{1};{2};48;2;{3};{4};{5}m\u2580".format(
                        eff_t[0], eff_t[1], eff_t[2], eff_b[0], eff_b[1], eff_b[2]
                    )
                )
        buf.append("\x1b[0m")
        lines.append("".join(buf))
    return lines


def print_terminal_preview(sprites, bg_mode="blue"):
    """Print 24-bit ANSI Halfblock previews for selected .px v3 sprites."""
    for sp in sprites:
        colors = sp.effective_colors()
        p_dims = sp.primary_dims
        s_dims = sp.secondary_dims
        p_rows = sp.grids.get(p_dims, [])
        s_rows = sp.grids.get(s_dims, []) if s_dims else []

        id_part = "#{0:03d} ".format(sp.card_id) if sp.card_id is not None else ""
        title = " {0}{1} [{2} | {3} | {4}/{5}c | bg={6}] ".format(
            id_part, sp.slug, sp.category, sp.source, len(sp.colors_used), MAX_COLORS_PX3, bg_mode
        )
        keys_label = "Palette ({0}): ".format(len(sp.colors_used))
        visible_swatch_len = len(keys_label) + max(0, len(sp.colors_used) * 2 - 1)

        hb_primary = render_halfblock_lines(p_rows, colors, bg_mode)
        hb_secondary = render_halfblock_lines(s_rows, colors, bg_mode) if s_rows else []

        left_w = p_dims[0]
        right_w = max(20, (s_dims[0] + 4) if s_dims else 20)
        total_rows = max(len(hb_primary), len(hb_secondary) + 5)
        inner_w = max(left_w + right_w, len(title), visible_swatch_len)

        print("\u250c\u2500{0}{1}\u2500\u2510".format(title, "\u2500" * max(0, inner_w - len(title))))

        swatch_parts = []
        for k in sorted(sp.colors_used):
            rgb = colors.get(k)
            if rgb is not None:
                fg = "16;18;28" if rgb_luma(rgb) > 135 else "242;246;255"
                swatch_parts.append(
                    "\x1b[38;2;{0};48;2;{1};{2};{3}m{4}\x1b[0m".format(fg, rgb[0], rgb[1], rgb[2], k)
                )
        swatch_line = " ".join(swatch_parts)

        sec_start = 2
        sec_end = sec_start + len(hb_secondary) - 1
        cov_row_1 = sec_end + 2 if hb_secondary else 2
        cov_row_2 = cov_row_1 + 1
        sz_row = cov_row_2 + 1

        for r_idx in range(total_rows):
            left = hb_primary[r_idx] if r_idx < len(hb_primary) else (" " * left_w)
            if s_dims and r_idx == 1:
                right = "  {0}x{1} Board".format(s_dims[0], s_dims[1]).ljust(right_w)
            elif s_dims and sec_start <= r_idx <= sec_end:
                right = "  " + hb_secondary[r_idx - sec_start] + (" " * max(0, right_w - 2 - s_dims[0]))
            elif r_idx == cov_row_1:
                right = "  {0}x{1}: {2:4.1f}%".format(
                    p_dims[0], p_dims[1], sp.grid_coverage(p_dims) * 100.0
                ).ljust(right_w)
            elif s_dims and r_idx == cov_row_2:
                right = "  {0}x{1}: {2:4.1f}%".format(
                    s_dims[0], s_dims[1], sp.grid_coverage(s_dims) * 100.0
                ).ljust(right_w)
            elif r_idx == sz_row and "32x40" in sp.safe_zone_stats:
                _, _, ratio = sp.safe_zone_stats["32x40"]
                right = "  SafeTL: {0:4.1f}%".format(ratio * 100.0).ljust(right_w)
            else:
                right = " " * right_w
            pad = " " * max(0, inner_w - left_w - right_w)
            print("\u2502 {0}{1}{2} \u2502".format(left, right, pad))

        tail_pad = " " * max(0, inner_w - visible_swatch_len)
        print("\u2502 {0}{1}{2} \u2502".format(keys_label, swatch_line, tail_pad))
        print("\u2514{0}\u2518".format("\u2500" * (inner_w + 2)))


def _png_chunk(chunk_type, data):
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def write_rgba_png(path, width, height, pixels):
    """Write a compliant 8-bit RGBA PNG using pure Python stdlib (zlib + struct)."""
    stride = width * 4
    raw_scanlines = bytearray()
    for y in range(height):
        raw_scanlines.append(0)
        start = y * stride
        raw_scanlines.extend(pixels[start : start + stride])

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw_scanlines), 9)
    png_bytes = (
        b"\x89PNG\r\n\x1a\n"
        + _png_chunk(b"IHDR", ihdr)
        + _png_chunk(b"IDAT", idat)
        + _png_chunk(b"IEND", b"")
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png_bytes)


def export_contact_sheet_png(output_path, sprites, scale=6, columns=5):
    """Pure-stdlib PNG contact sheet rendering each sprite on PS1 Blue and PS1 Red gradients."""
    if not sprites:
        raise ValueError("No sprites to export")
    scale = max(1, scale)
    cols = max(1, min(columns, len(sprites)))
    rows_n = (len(sprites) + cols - 1) // cols

    cell_w_px = 32 * 2 + 6  # Blue + gap + Red
    cell_h_px = 40 + 6
    img_w = cols * cell_w_px * scale
    img_h = rows_n * cell_h_px * scale

    outer_rgba = (16, 18, 26, 255)
    canvas = bytearray(bytes(outer_rgba) * (img_w * img_h))

    def blit_grid_with_bg(grid, colors, ox_px, oy_px, bg_mode):
        gh = len(grid)
        for gy, row in enumerate(grid):
            bg_rgb = sample_vertical_gradient(bg_mode, gy, gh) or SUBTLE_BG
            for gx, ch in enumerate(row):
                rgb = colors.get(ch)
                px_r, px_g, px_b = rgb if rgb is not None else bg_rgb
                for sy in range(scale):
                    py = (oy_px + gy) * scale + sy
                    row_off = py * img_w * 4
                    for sx in range(scale):
                        px = (ox_px + gx) * scale + sx
                        off = row_off + px * 4
                        canvas[off] = px_r
                        canvas[off + 1] = px_g
                        canvas[off + 2] = px_b
                        canvas[off + 3] = 255

    for idx, sp in enumerate(sprites):
        colors = sp.effective_colors()
        dims = sp.primary_dims
        grid = sp.grids.get(dims, [])
        if not grid:
            continue
        gw, gh = dims
        c = idx % cols
        r = idx // cols
        base_x = c * cell_w_px + 2
        base_y = r * cell_h_px + 3
        off_x = max(0, (32 - gw) // 2)
        off_y = max(0, (40 - gh) // 2)
        blit_grid_with_bg(grid, colors, base_x + off_x, base_y + off_y, "blue")
        blit_grid_with_bg(grid, colors, base_x + 32 + 2 + off_x, base_y + off_y, "red")

    write_rgba_png(output_path, img_w, img_h, canvas)


def parse_selectors(raw_items):
    out = []
    for item in raw_items:
        for part in item.split(","):
            cleaned = part.strip()
            if cleaned:
                out.append(cleaned)
    return out


def filter_sprites(sprites, selectors):
    flat = parse_selectors(selectors)
    if not flat:
        return list(sprites), []
    selected = []
    missing = []
    seen = set()
    for sel in flat:
        sel_clean = sel.strip().lstrip("#").lower()
        matched = False
        for sp in sprites:
            id_match = sp.card_id is not None and sel_clean.isdigit() and sp.card_id == int(sel_clean)
            slug_match = (
                sp.slug.lower() == sel_clean
                or sp.path.stem.lower() == sel_clean
                or sp.category.lower() == sel_clean
            )
            if id_match or slug_match:
                if sp.path not in seen:
                    selected.append(sp)
                    seen.add(sp.path)
                matched = True
        if not matched:
            missing.append(sel)
    return selected, missing


def run_check(sprites, global_errors, strict=False):
    for err in global_errors:
        print("[GLOBAL] ERROR: {0}".format(err))

    print(
        "{0:>5}  {1:<20} {2:<8} {3:<13} {4:<11} {5:>6} {6:>6} {7:>7}  STATUS".format(
            "ID", "SLUG", "CAT", "SOURCE", "GRIDS", "COLORS", "COVP", "SAFETL"
        )
    )
    print("-" * 92)

    failed = 0
    warned = 0
    for sp in sprites:
        id_txt = "#{0:03d}".format(sp.card_id) if sp.card_id is not None else "-"
        grid_txt = ",".join("{0}x{1}".format(w, h) for w, h in sp.grid_order)
        if len(grid_txt) > 11:
            grid_txt = grid_txt[:11]
        col_txt = "{0:2d}/{1}".format(len(sp.colors_used), MAX_COLORS_PX3)
        p_dims = sp.primary_dims
        cov_txt = "{0:5.1f}%".format(sp.grid_coverage(p_dims) * 100.0) if p_dims != (0, 0) else "  N/A "
        if "32x40" in sp.safe_zone_stats:
            sz_txt = "{0:5.1f}%".format(sp.safe_zone_stats["32x40"][2] * 100.0)
        else:
            sz_txt = "   -  "

        has_err = bool(sp.errors) or (strict and bool(sp.warnings))
        status = "FAIL" if has_err else ("WARN" if sp.warnings else "PASS")
        if has_err:
            failed += 1
        elif sp.warnings:
            warned += 1

        print(
            "{0:>5}  {1:<20} {2:<8} {3:<13} {4:<11} {5:>6} {6:>6} {7:>7}  {8}".format(
                id_txt,
                (sp.slug or sp.path.name)[:20],
                sp.category[:8],
                (sp.source or "-")[:13],
                grid_txt,
                col_txt,
                cov_txt,
                sz_txt,
                status,
            )
        )
        for err in sp.errors:
            print("       ERROR: {0}".format(err))
        for warn in sp.warnings:
            print("       WARN : {0}".format(warn))

    total_errors = len(global_errors) + sum(len(s.errors) for s in sprites)
    if strict:
        total_errors += sum(len(s.warnings) for s in sprites)

    orig_count = sum(1 for s in sprites if s.source == "original-ttt")
    ffrk_count = sum(1 for s in sprites if s.source == "adapted-ffrk")
    ps1_count = sum(1 for s in sprites if s.source == "adapted-ff8-ps1")
    print("-" * 92)
    print(
        "Checked {0} .px v3 sprite(s) (original-ttt={1}, adapted-ffrk={2}, adapted-ff8-ps1={3}): "
        "{4} passed, {5} failed, {6} warning(s).".format(
            len(sprites), orig_count, ffrk_count, ps1_count, len(sprites) - failed, failed, warned
        )
    )
    return 0 if total_errors == 0 else 1


def build_arg_parser():
    parser = argparse.ArgumentParser(
        description="Triple Triad TUI .px v3 sprite QA validator, Halfblock previewer, and PNG sheet exporter."
    )
    parser.add_argument(
        "--sprites-dir",
        type=Path,
        default=default_sprites_dir(),
        help="Path to assets/sprites directory (default: <repo>/assets/sprites)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Validate all .px v3 sprites under assets/sprites/**",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Treat warnings (including safe-zone occlusion) as failures during --check",
    )
    parser.add_argument(
        "--terminal",
        nargs="*",
        metavar="ID_OR_SLUG",
        help="Print 24-bit ANSI Halfblock previews in terminal (omit selectors for all)",
    )
    parser.add_argument(
        "--bg",
        choices=BG_MODES,
        default="blue",
        help="Background compositing mode for --terminal (default: blue PS1 gradient)",
    )
    parser.add_argument(
        "--ids",
        nargs="+",
        metavar="ID_OR_SLUG",
        help="Comma- or space-separated selectors (IDs, slugs, or category: card/element/ui)",
    )
    parser.add_argument(
        "--sheet",
        type=Path,
        metavar="OUTPUT_PNG",
        help="Export a pure-stdlib PNG contact sheet (PS1 Blue + Red gradient pairs)",
    )
    parser.add_argument(
        "--scale",
        type=int,
        default=6,
        help="Integer pixel scale for --sheet PNG export (default: 6)",
    )
    parser.add_argument(
        "--cols",
        type=int,
        default=5,
        help="Columns in --sheet PNG export (default: 5)",
    )
    return parser


def main(argv=None):
    configure_terminal_io()
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if not args.check and args.terminal is None and args.sheet is None:
        args.check = True

    sprites, global_errors = load_all_sprites(args.sprites_dir)
    exit_code = 0

    if args.check:
        code = run_check(sprites, global_errors, strict=args.strict)
        exit_code = max(exit_code, code)

    if args.terminal is not None:
        selectors = args.terminal if args.terminal else (args.ids or [])
        selected, missing = filter_sprites(sprites, selectors)
        if missing:
            print("ERROR: No sprites matched selectors: {0}".format(missing), file=sys.stderr)
            exit_code = 1
        elif not selected:
            print("ERROR: No sprites available to preview.", file=sys.stderr)
            exit_code = 1
        else:
            if args.check:
                print()
            print_terminal_preview(selected, bg_mode=args.bg)

    if args.sheet is not None:
        selectors = args.ids if args.ids is not None else (args.terminal or [])
        selected, missing = filter_sprites(sprites, selectors)
        if missing:
            print("ERROR: No sprites matched selectors: {0}".format(missing), file=sys.stderr)
            exit_code = 1
        elif not selected:
            print("ERROR: No sprites available to export.", file=sys.stderr)
            exit_code = 1
        else:
            export_contact_sheet_png(args.sheet, selected, scale=args.scale, columns=args.cols)
            print("[SHEET] Exported {0} sprite(s) to {1}".format(len(selected), args.sheet))

    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
