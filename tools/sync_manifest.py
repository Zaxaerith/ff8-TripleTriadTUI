#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Synchronize `assets/MANIFEST.toml` deterministically from materialized `.px v3` files.

Designed so parallel art workers (`ttt art1`, `ttt art2`, `ttt art3`) can write
disjoint ranges of `assets/sprites/cards/*.px` (and `assets/sprites/maps/ff8_world.px`)
without concurrently editing `assets/MANIFEST.toml`. After art workers complete,
run `python tools/sync_manifest.py` to refresh `assets/MANIFEST.toml` 1:1 from
`assets/data/cards.v1.json`, on-disk `.px` headers, and optional external
`TTT_FFRK_COVERAGE_CSV` metadata.
"""

import csv
import json
import os
import sys
from pathlib import Path

_TOOLS_DIR = Path(__file__).resolve().parent
if str(_TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(_TOOLS_DIR))

import sprite_qa  # noqa: E402


AUXILIARY_SPECS = [
    ("card_back", "ui", "assets/sprites/ui/card_back.px", ["32x40", "16x20"], "Classic FFVIII Triple Triad symmetrical filigree & emblem card back"),
    ("fire", "element", "assets/sprites/elements/fire.px", ["8x8"], "Fire elemental badge (PS1 element bit 0)"),
    ("ice", "element", "assets/sprites/elements/ice.px", ["8x8"], "Ice elemental badge (PS1 element bit 1)"),
    ("thunder", "element", "assets/sprites/elements/thunder.px", ["8x8"], "Thunder elemental badge (PS1 element bit 2)"),
    ("earth", "element", "assets/sprites/elements/earth.px", ["8x8"], "Earth elemental badge (PS1 element bit 3)"),
    ("poison", "element", "assets/sprites/elements/poison.px", ["8x8"], "Poison elemental badge (PS1 element bit 4)"),
    ("wind", "element", "assets/sprites/elements/wind.px", ["8x8"], "Wind elemental badge (PS1 element bit 5)"),
    ("water", "element", "assets/sprites/elements/water.px", ["8x8"], "Water elemental badge (PS1 element bit 6)"),
    ("holy", "element", "assets/sprites/elements/holy.px", ["8x8"], "Holy elemental badge (PS1 element bit 7)"),
    ("world_map", "map", "assets/sprites/maps/ff8_world.px", ["160x90", "96x54"], "Original HD 8-region FFVIII world map canvas"),
]


def toml_escape(value):
    return str(value).replace("\\", "\\\\").replace('"', '\\"')


def load_external_coverage(csv_path):
    """Load 0-based card_id -> row from optional external coverage CSV if provided."""
    by_id = {}
    if csv_path is None:
        return by_id
    try:
        if not csv_path.is_file():
            return by_id
        with csv_path.open("r", encoding="utf-8-sig", newline="") as f:
            reader = csv.DictReader(f)
            for row in reader:
                try:
                    ttt_id = int(row["card_id"]) - 1
                except (KeyError, ValueError):
                    continue
                by_id[ttt_id] = row
    except OSError:
        return by_id
    return by_id


def parse_px_meta(path):
    parsed = sprite_qa.parse_px3_file(path)
    dims = ["{0}x{1}".format(w, h) for (w, h) in sorted(parsed.grids.keys(), reverse=True)]
    return parsed.source or "original-ttt", dims


def main():
    root = _TOOLS_DIR.parent
    cards_json = root / "assets" / "data" / "cards.v1.json"
    manifest_path = root / "assets" / "MANIFEST.toml"
    ext_csv_env = os.environ.get("TTT_FFRK_COVERAGE_CSV", "").strip()
    ext_csv = Path(ext_csv_env) if ext_csv_env else None

    catalog = json.loads(cards_json.read_text(encoding="utf-8"))
    cards = catalog["cards"]
    coverage = load_external_coverage(ext_csv)

    aux_entries = []
    ready_aux = 0
    for slug, cat, rel_path, default_dims, notes in AUXILIARY_SPECS:
        disk_path = root / rel_path
        if disk_path.is_file():
            src, dims = parse_px_meta(disk_path)
            status = "ready"
            ready_aux += 1
        else:
            src, dims = "original-ttt", default_dims
            status = "planned"
        aux_entries.append((slug, cat, rel_path, status, src, dims or default_dims, notes))

    card_entries = []
    ready_cards = 0
    ffrk_count = 0
    ps1_count = 0
    orig_card_count = 0

    for card in cards:
        cid = int(card["id"])
        slug = card["slug"]
        name_en = card["name_en"]
        level = int(card["level"])
        category = card["category"]
        rel_path = "assets/sprites/cards/{0}.px".format(slug)
        disk_path = root / rel_path
        cov = coverage.get(cid, {})
        ffrk_status = cov.get("ffrk_status", "")
        best_file = cov.get("best_file", "")

        if disk_path.is_file():
            src, dims = parse_px_meta(disk_path)
            status = "ready"
            ready_cards += 1
        else:
            status = "planned"
            if ffrk_status in ("exact", "shared_reference"):
                src = "adapted-ffrk"
            elif ffrk_status == "ps1_only":
                src = "adapted-ff8-ps1"
            else:
                src = "original-ttt"
            dims = ["32x40", "16x20"]

        if src == "adapted-ffrk":
            ffrk_count += 1
        elif src == "adapted-ff8-ps1":
            ps1_count += 1
        else:
            orig_card_count += 1

        if best_file:
            ref_note = "FFRKAssets: {0} ({1})".format(best_file, ffrk_status or "ref")
        elif ffrk_status == "ps1_only":
            ref_note = "FFRKAssets: ff8_original/FF8_PS1_Triple_Triad_Cards.png (ps1_only tile #{0})".format(cid)
        else:
            ref_note = "Original TTT sprite"

        card_entries.append((cid, slug, name_en, level, category, rel_path, status, src, dims or ["32x40", "16x20"], ref_note))

    lines = [
        "# SPDX-License-Identifier: GPL-3.0-only",
        "# Triple Triad TUI — Pixel Asset Provenance & DMCA Dual-Track Registry (ADR-014)",
        "# Auto-synchronized by `python tools/sync_manifest.py`.",
        "",
        "[meta]",
        "schema_version = 1",
        'format = "px3"',
        'baseline = "PS1_SLUS_00892"',
        'ffrk_source_base = "https://www.spriters-resource.com/mobile/finalfantasyrecordkeeper/"',
        "total_cards = {0}".format(len(cards)),
        "total_auxiliary = {0}".format(len(aux_entries)),
        "ready_cards = {0}".format(ready_cards),
        "ready_auxiliary = {0}".format(ready_aux),
        "ffrk_coverage_cards = {0}".format(ffrk_count),
        "ps1_adapted_cards = {0}".format(ps1_count),
        "original_gap_cards = {0}".format(orig_card_count),
        'notes = "Wave 3 full-catalog provenance registry (adapted-ffrk + adapted-ff8-ps1 are DMCA-strippable; original-ttt is GPL-3.0-only)."',
        "",
    ]

    for slug, cat, rel_path, status, src, dims, notes in aux_entries:
        dims_toml = ", ".join('"{0}"'.format(d) for d in dims)
        lines.extend([
            "[[auxiliary]]",
            'slug = "{0}"'.format(toml_escape(slug)),
            'category = "{0}"'.format(toml_escape(cat)),
            'path = "{0}"'.format(toml_escape(rel_path)),
            'status = "{0}"'.format(toml_escape(status)),
            'source = "{0}"'.format(toml_escape(src)),
            "dimensions = [{0}]".format(dims_toml),
            'notes = "{0}"'.format(toml_escape(notes)),
            "",
        ])

    for cid, slug, name_en, level, category, rel_path, status, src, dims, ref_note in card_entries:
        dims_toml = ", ".join('"{0}"'.format(d) for d in dims)
        lines.extend([
            "[[cards]]",
            "id = {0}".format(cid),
            'slug = "{0}"'.format(toml_escape(slug)),
            'name_en = "{0}"'.format(toml_escape(name_en)),
            "level = {0}".format(level),
            'category = "{0}"'.format(toml_escape(category)),
            'path = "{0}"'.format(toml_escape(rel_path)),
            'status = "{0}"'.format(toml_escape(status)),
            'source = "{0}"'.format(toml_escape(src)),
            "dimensions = [{0}]".format(dims_toml),
            'notes = "{0}"'.format(toml_escape(ref_note)),
            "",
        ])

    manifest_path.write_text("\n".join(lines), encoding="utf-8")
    print(
        "Synced {0}: cards={1}/{2} ready (adapted-ffrk={3}, adapted-ff8-ps1={4}, original-ttt={5}), aux={6}/{7} ready.".format(
            manifest_path.relative_to(root).as_posix(),
            ready_cards,
            len(cards),
            ffrk_count,
            ps1_count,
            orig_card_count,
            ready_aux,
            len(aux_entries),
        )
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
