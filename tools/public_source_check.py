#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Public-source compliance, ADR-014 license provenance, binary red-line & DMCA strip gatekeeper.

Pure Python standard-library checker for Triple Triad TUI (TTT) — Python 3.5+ compatible:
  1. Binary media red-line: forbids raw image/audio/ROM/archive binaries (.png, .jpg, .mp3,
     .ogg, .tim, .psd, .iso, etc.) anywhere in the repository (outside .git/ and target/).
  2. Workspace hygiene: forbids stray root directories (target-ttt-*, target-worker-*,
     local_art_scratch/, assets_override/, site/, dist/, node_modules/).
  3. Nuanced SPDX & ADR-014 validation:
       - .rs, .py, .github/workflows/*.yml|*.yaml MUST include SPDX GPL-3.0-only header.
       - .px sprites with `source: original-ttt` MUST include SPDX GPL-3.0-only header.
       - .px sprites with `source: adapted-ffrk` MUST NOT contain GPL SPDX anywhere, MUST
         include an unofficial fan adaptation disclaimer comment, and MUST be registered
         in `assets/MANIFEST.toml` with `source = "adapted-ffrk"`.
  4. MANIFEST.toml integrity: validates 110 canonical cards (0..=109) + auxiliary assets
     and confirms 1:1 agreement between on-disk .px files and MANIFEST entries.
  5. --check-dmca-strip: dry-run verification confirming all adapted entries can
     be stripped while retaining the complete original card backs, elements,
     portraits and fallback assets.

Exit code: 0 if all checks pass, 1 if any check fails.
"""

import argparse
import io
import re
import sys
from pathlib import Path

try:
    import tomllib  # Python 3.11+
except ImportError:
    tomllib = None


SPDX_TOKEN = "SPDX-License-Identifier: GPL-3.0-only"
VALID_SOURCES = ("adapted-ffrk", "adapted-ff8-ps1", "original-ttt")
ADAPTED_SOURCES = ("adapted-ffrk", "adapted-ff8-ps1")
VALID_STATUSES = ("ready", "pilot", "planned")

DMCA_REQUIRED_GROUPS = (
    ("card_backs", "ui", ("card_back", "card_back_seed", "card_back_griever",
                           "card_back_ragnarok", "card_back_chocobo")),
    ("elements", "elements", ("earth", "fire", "water", "poison", "holy", "thunder", "wind", "ice")),
    ("portraits", "portraits", ("portrait_queen", "portrait_cc_jack", "portrait_cc_joker",
                                 "portrait_cc_club", "portrait_cc_diamond", "portrait_cc_spade",
                                 "portrait_cc_heart", "portrait_kadowaki", "portrait_cc_king",
                                 "portrait_cid", "portrait_squall", "portrait_laguna",
                                 "portrait_caraway", "portrait_edea", "portrait_ma_dincht",
                                 "portrait_ellone", "portrait_odine", "portrait_dobe")),
    ("fallback", "fallback", ("fallback_monster", "fallback_boss", "fallback_gf",
                               "fallback_character", "world_map_original")),
)

IGNORED_DIRS = {".git", "target", "__pycache__"}

FORBIDDEN_BINARY_EXTENSIONS = {
    ".png",
    ".jpg",
    ".jpeg",
    ".webp",
    ".gif",
    ".bmp",
    ".tga",
    ".ico",
    ".tim",
    ".tex",
    ".dds",
    ".psd",
    ".mp3",
    ".wav",
    ".ogg",
    ".flac",
    ".m4a",
    ".aac",
    ".mid",
    ".psf",
    ".minipsf",
    ".uasset",
    ".uexp",
    ".ubulk",
    ".pak",
    ".iso",
    ".bin",
    ".img",
    ".fbx",
    ".glb",
    ".gltf",
}

FORBIDDEN_ROOT_EXACT_DIRS = {
    "local_art_scratch",
    "assets_override",
    "site",
    "dist",
    "dist-private",
    "node_modules",
    "local",
}

FORBIDDEN_ROOT_PREFIXES = (
    "target-ttt-",
    "target-worker-",
    "target-qbt-",
)

PX_SOURCE_RE = re.compile(r"^\s*source:\s*([a-z0-9\-]+)\s*$")


def configure_stdio():
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    elif hasattr(sys.stdout, "buffer"):
        sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    elif hasattr(sys.stderr, "buffer"):
        sys.stderr = io.TextIOWrapper(sys.stderr.buffer, encoding="utf-8", errors="replace")


def rel_posix(path, root):
    return path.relative_to(root).as_posix()


def iter_repo_files(root):
    results = []
    stack = [root]
    while stack:
        current = stack.pop()
        for entry in sorted(current.iterdir(), key=lambda p: p.name):
            if entry.is_dir():
                if entry.name in IGNORED_DIRS:
                    continue
                stack.append(entry)
            elif entry.is_file():
                results.append(entry)
    return sorted(results, key=lambda p: p.relative_to(root).as_posix())


# ---------------------------------------------------------------------------
# Pure-Stdlib TOML Parser (Fallback for Python < 3.11)
# ---------------------------------------------------------------------------


def _strip_toml_comment(line):
    in_str = False
    escaped = False
    for idx, ch in enumerate(line):
        if in_str:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == '"':
                in_str = False
        else:
            if ch == '"':
                in_str = True
            elif ch == "#":
                return line[:idx]
    return line


def _split_toml_list(inner):
    items = []
    cur = []
    in_str = False
    escaped = False
    for ch in inner:
        if in_str:
            cur.append(ch)
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == '"':
                in_str = False
        else:
            if ch == '"':
                in_str = True
                cur.append(ch)
            elif ch == ",":
                token = "".join(cur).strip()
                if token:
                    items.append(token)
                cur = []
            else:
                cur.append(ch)
    tail = "".join(cur).strip()
    if tail:
        items.append(tail)
    return items


def _parse_toml_value(raw):
    val = raw.strip()
    if val == "true":
        return True
    if val == "false":
        return False
    if val.startswith('"') and val.endswith('"') and len(val) >= 2:
        inner = val[1:-1]
        return (
            inner.replace('\\"', '"')
            .replace("\\\\", "\\")
            .replace("\\n", "\n")
            .replace("\\t", "\t")
        )
    if val.startswith("[") and val.endswith("]"):
        inner = val[1:-1].strip()
        if not inner:
            return []
        return [_parse_toml_value(part) for part in _split_toml_list(inner)]
    try:
        return int(val)
    except ValueError:
        pass
    try:
        return float(val)
    except ValueError:
        pass
    raise ValueError("Unsupported TOML value: {0!r}".format(raw))


def parse_toml_fallback(text):
    """Parse the clean TOML subset used by assets/MANIFEST.toml (tables, array-of-tables, scalars, lists)."""
    data = {}
    current_table = data
    for lineno, raw_line in enumerate(text.splitlines(), start=1):
        cleaned = _strip_toml_comment(raw_line).strip()
        if not cleaned:
            continue
        if cleaned.startswith("[[") and cleaned.endswith("]]"):
            sec_name = cleaned[2:-2].strip()
            arr = data.setdefault(sec_name, [])
            if not isinstance(arr, list):
                raise ValueError("Line {0}: '{1}' is not an array-of-tables".format(lineno, sec_name))
            item = {}
            arr.append(item)
            current_table = item
        elif cleaned.startswith("[") and cleaned.endswith("]"):
            sec_name = cleaned[1:-1].strip()
            tbl = data.setdefault(sec_name, {})
            if not isinstance(tbl, dict):
                raise ValueError("Line {0}: '{1}' is not a table".format(lineno, sec_name))
            current_table = tbl
        elif "=" in cleaned:
            k, v = cleaned.split("=", 1)
            k = k.strip()
            current_table[k] = _parse_toml_value(v)
        else:
            raise ValueError("Line {0}: invalid TOML syntax: {1!r}".format(lineno, raw_line))
    return data


def load_manifest(manifest_path):
    text = manifest_path.read_text(encoding="utf-8")
    if tomllib is not None:
        return tomllib.loads(text)
    return parse_toml_fallback(text)


# ---------------------------------------------------------------------------
# Gate Checks
# ---------------------------------------------------------------------------


def parse_px_header_info(text):
    """Extract source tag, header comments, and whether GPL SPDX appears."""
    lines = text.splitlines()
    source = None
    comments = []
    for line in lines[:20]:
        s = line.strip()
        if s == "---palette---":
            break
        if s.startswith("#"):
            comments.append(s)
            continue
        m = PX_SOURCE_RE.match(line)
        if m:
            source = m.group(1)
    has_spdx_any = SPDX_TOKEN in text
    has_spdx_head = any(SPDX_TOKEN in l for l in lines[:6])
    comment_blob = " ".join(comments).lower()
    has_disclaimer = (
        "not covered by gpl" in comment_blob
        or "unofficial" in comment_blob
        or "non-commercial" in comment_blob
    )
    return source, has_spdx_any, has_spdx_head, has_disclaimer


def check_binary_redline(root, files):
    errors = []
    for path in files:
        rel = rel_posix(path, root)
        suffix = path.suffix.lower()
        if suffix in FORBIDDEN_BINARY_EXTENSIONS:
            errors.append("{0}: forbidden binary image/audio/media extension '{1}'".format(rel, suffix))
    return len(files), errors


def check_root_hygiene(root):
    errors = []
    for entry in sorted(root.iterdir(), key=lambda p: p.name):
        if not entry.is_dir():
            continue
        name = entry.name
        if name in FORBIDDEN_ROOT_EXACT_DIRS:
            errors.append("{0}/: prohibited stray/local directory in repository root".format(name))
        elif any(name.startswith(prefix) for prefix in FORBIDDEN_ROOT_PREFIXES):
            errors.append("{0}/: prohibited per-worker target directory (single target/ policy)".format(name))
    return errors


def check_spdx_and_provenance(root, files, manifest_by_path):
    code_checked = 0
    px_orig_checked = 0
    px_ffrk_checked = 0
    errors = []

    for path in files:
        rel = rel_posix(path, root)
        suffix = path.suffix.lower()
        is_workflow = rel.startswith(".github/workflows/") and suffix in {".yml", ".yaml"}

        if suffix in {".rs", ".py"} or is_workflow:
            code_checked += 1
            try:
                text = path.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError) as exc:
                errors.append("{0}: failed to read UTF-8 ({1})".format(rel, exc))
                continue
            head = [l.strip() for l in text.splitlines()[:6]]
            if not any(SPDX_TOKEN in l for l in head):
                errors.append("{0}: missing '{1}' header in first 6 lines".format(rel, SPDX_TOKEN))
        elif suffix == ".px":
            try:
                text = path.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError) as exc:
                errors.append("{0}: failed to read UTF-8 ({1})".format(rel, exc))
                continue

            source, has_spdx_any, has_spdx_head, has_disclaimer = parse_px_header_info(text)
            if source not in VALID_SOURCES:
                errors.append(
                    "{0}: missing or invalid 'source:' header (expected {1}, got {2!r})".format(
                        rel, VALID_SOURCES, source
                    )
                )
                continue

            if source == "original-ttt":
                px_orig_checked += 1
                if not has_spdx_head:
                    errors.append(
                        "{0}: source=original-ttt missing required '{1}' header".format(rel, SPDX_TOKEN)
                    )
            elif source in ADAPTED_SOURCES:
                px_ffrk_checked += 1
                if has_spdx_any:
                    errors.append(
                        "{0}: source={1} MUST NOT include '{2}' (ADR-014 violation)".format(
                            rel, source, SPDX_TOKEN
                        )
                    )
                if not has_disclaimer:
                    errors.append(
                        "{0}: source={1} missing non-commercial/unofficial adaptation disclaimer".format(
                            rel, source
                        )
                    )

            # Verify MANIFEST.toml registration
            entry = manifest_by_path.get(rel)
            if entry is None:
                errors.append("{0}: .px sprite is not registered in assets/MANIFEST.toml".format(rel))
            else:
                m_src = entry.get("source")
                if m_src != source:
                    errors.append(
                        "{0}: file source '{1}' disagrees with assets/MANIFEST.toml source '{2}'".format(
                            rel, source, m_src
                        )
                    )
                m_status = entry.get("status")
                if m_status not in ("ready", "pilot"):
                    errors.append(
                        "{0}: materialized file on disk has MANIFEST status '{1}' (expected 'ready' or 'pilot')".format(
                            rel, m_status
                        )
                    )

    return code_checked, px_orig_checked, px_ffrk_checked, errors


def check_manifest_integrity(root):
    errors = []
    manifest_path = root / "assets" / "MANIFEST.toml"
    if not manifest_path.is_file():
        return {}, {}, ["Missing assets/MANIFEST.toml"]

    try:
        data = load_manifest(manifest_path)
    except Exception as exc:
        return {}, {}, ["Failed to parse assets/MANIFEST.toml: {0}".format(exc)]

    if "meta" not in data or not isinstance(data["meta"], dict):
        errors.append("assets/MANIFEST.toml missing [meta] table")

    cards = data.get("cards", [])
    aux = data.get("auxiliary", [])
    if not isinstance(cards, list):
        errors.append("assets/MANIFEST.toml [[cards]] must be an array of tables")
        cards = []
    if not isinstance(aux, list):
        errors.append("assets/MANIFEST.toml [[auxiliary]] must be an array of tables")
        aux = []

    seen_ids = set()
    manifest_by_path = {}

    for idx, item in enumerate(cards):
        cid = item.get("id")
        slug = item.get("slug", "")
        path_str = item.get("path", "")
        source = item.get("source", "")
        status = item.get("status", "")

        if not isinstance(cid, int) or not (0 <= cid <= 109):
            errors.append("MANIFEST cards[{0}]: invalid id {1!r} (expected 0..=109)".format(idx, cid))
        elif cid in seen_ids:
            errors.append("MANIFEST cards[{0}]: duplicate card id {1}".format(idx, cid))
        else:
            seen_ids.add(cid)

        if source not in VALID_SOURCES:
            errors.append("MANIFEST card #{0} ({1}): invalid source {2!r}".format(cid, slug, source))
        if status not in VALID_STATUSES:
            errors.append("MANIFEST card #{0} ({1}): invalid status {2!r}".format(cid, slug, status))
        if not path_str or not path_str.startswith("assets/sprites/cards/") or not path_str.endswith(".px"):
            errors.append("MANIFEST card #{0} ({1}): invalid path {2!r}".format(cid, slug, path_str))
        else:
            if path_str in manifest_by_path:
                errors.append("MANIFEST duplicate path: {0}".format(path_str))
            manifest_by_path[path_str] = item
            disk_path = root / path_str
            if status in ("ready", "pilot") and not disk_path.is_file():
                errors.append("MANIFEST card #{0} marked '{1}' but missing on disk: {2}".format(cid, status, path_str))

    missing_ids = sorted(set(range(110)) - seen_ids)
    if missing_ids:
        errors.append(
            "MANIFEST [[cards]] missing {0} canonical card ID(s): {1}".format(len(missing_ids), missing_ids[:15])
        )

    required_aux = {
        "card_back",
        "earth",
        "fire",
        "water",
        "poison",
        "holy",
        "thunder",
        "wind",
        "ice",
        "world_map",
    }
    seen_aux = set()
    for idx, item in enumerate(aux):
        slug = item.get("slug", "")
        path_str = item.get("path", "")
        source = item.get("source", "")
        status = item.get("status", "")
        seen_aux.add(slug)

        if source not in VALID_SOURCES:
            errors.append("MANIFEST auxiliary[{0}] ({1}): invalid source {2!r}".format(idx, slug, source))
        if status not in VALID_STATUSES:
            errors.append("MANIFEST auxiliary[{0}] ({1}): invalid status {2!r}".format(idx, slug, status))
        if not path_str or not path_str.startswith("assets/sprites/") or not path_str.endswith(".px"):
            errors.append("MANIFEST auxiliary[{0}] ({1}): invalid path {2!r}".format(idx, slug, path_str))
        else:
            if path_str in manifest_by_path:
                errors.append("MANIFEST duplicate path: {0}".format(path_str))
            manifest_by_path[path_str] = item
            disk_path = root / path_str
            if status in ("ready", "pilot") and not disk_path.is_file():
                errors.append("MANIFEST auxiliary '{0}' marked '{1}' but missing on disk: {2}".format(slug, status, path_str))

    missing_aux = sorted(required_aux - seen_aux)
    if missing_aux:
        errors.append("MANIFEST [[auxiliary]] missing required entries: {0}".format(missing_aux))

    return data, manifest_by_path, errors


def check_dmca_strip_dry_run(root, files, manifest_data, manifest_by_path):
    """Dry-run simulation of one-click DMCA strip of all adapted entries."""
    errors = []

    manifest_ffrk_paths = sorted(
        p for p, entry in manifest_by_path.items() if entry.get("source") in ADAPTED_SOURCES
    )
    manifest_orig_paths = sorted(
        p for p, entry in manifest_by_path.items() if entry.get("source") == "original-ttt"
    )

    materialized_ffrk = []
    materialized_orig = []
    for path in files:
        if path.suffix.lower() != ".px":
            continue
        rel = rel_posix(path, root)
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        src, _, _, _ = parse_px_header_info(text)
        if src in ADAPTED_SOURCES:
            materialized_ffrk.append(rel)
            if rel not in manifest_ffrk_paths:
                errors.append(
                    "DMCA strip gap: on-disk adapted file '{0}' ({1}) is not marked adapted in MANIFEST.toml".format(
                        rel, src
                    )
                )
        elif src == "original-ttt":
            materialized_orig.append(rel)

    # Ensure every path selected by MANIFEST filter is strictly an assets/sprites/*.px file
    for p in manifest_ffrk_paths:
        if not p.startswith("assets/sprites/") or not p.endswith(".px"):
            errors.append(
                "DMCA strip scope leak: MANIFEST adapted-ffrk path '{0}' is outside assets/sprites/*.px".format(p)
            )
        if p in materialized_orig:
            errors.append(
                "DMCA strip collision: '{0}' is original-ttt on disk but adapted-ffrk in MANIFEST.toml".format(p)
            )

    # The optional adapted world map can be stripped. All other auxiliary artwork
    # must remain original, including the separate geometric world map fallback.
    for aux_item in manifest_data.get("auxiliary", []):
        if aux_item.get("slug") != "world_map" and aux_item.get("source") != "original-ttt":
            errors.append(
                "DMCA resilience: auxiliary asset '{0}' must be original-ttt (got '{1}')".format(
                    aux_item.get("slug"), aux_item.get("source")
                )
            )

    # Require each named asset on disk and in the retained original manifest set.
    # Header license and source/manifest agreement are checked by the provenance gate.
    remaining_px = set(materialized_orig) - set(manifest_ffrk_paths)
    registered_remaining = remaining_px & set(manifest_orig_paths)
    closure = []
    for name, folder, slugs in DMCA_REQUIRED_GROUPS:
        expected = {"assets/sprites/{0}/{1}.px".format(folder, slug) for slug in slugs}
        missing = sorted(expected - registered_remaining)
        if missing:
            errors.append("DMCA fallback closure ({0}) missing retained original assets: {1}".format(
                name, ", ".join(missing)))
        closure.append("{0}={1}/{2}".format(name, len(expected & registered_remaining), len(expected)))

    summary = {
        "manifest_ffrk_total": len(manifest_ffrk_paths),
        "manifest_orig_total": len(manifest_orig_paths),
        "materialized_ffrk_to_strip": len(materialized_ffrk),
        "materialized_orig_preserved": len(remaining_px),
        "closure": ", ".join(closure),
    }
    return summary, errors


def run_checks(root, check_dmca_strip=False):
    files = iter_repo_files(root)

    manifest_data, manifest_by_path, manifest_errors = check_manifest_integrity(root)
    total_files, binary_errors = check_binary_redline(root, files)
    hygiene_errors = check_root_hygiene(root)
    code_n, orig_n, ffrk_n, spdx_errors = check_spdx_and_provenance(root, files, manifest_by_path)

    sections = [
        (
            "Binary media red-line (.png/.jpg/.mp3/.ogg/.tim/...)",
            "{0} files scanned".format(total_files),
            binary_errors,
        ),
        (
            "Workspace root hygiene (no target-ttt-*/local_art_scratch/)",
            "root directory checked",
            hygiene_errors,
        ),
        (
            "MANIFEST.toml integrity (110 cards + auxiliary registry)",
            "{0} registered asset paths".format(len(manifest_by_path)),
            manifest_errors,
        ),
        (
            "SPDX GPL-3.0-only & ADR-014 source provenance",
            "code/workflows={0}, original-ttt .px={1}, adapted-ffrk .px={2}".format(code_n, orig_n, ffrk_n),
            spdx_errors,
        ),
    ]

    if check_dmca_strip:
        dmca_summary, dmca_errors = check_dmca_strip_dry_run(root, files, manifest_data, manifest_by_path)
        sections.append(
            (
                "DMCA one-click strip dry-run (--check-dmca-strip)",
                "strip_planned={0}, strip_on_disk={1}, preserved_original_on_disk={2}, total_original_manifest={3}; {4}".format(
                    dmca_summary["manifest_ffrk_total"],
                    dmca_summary["materialized_ffrk_to_strip"],
                    dmca_summary["materialized_orig_preserved"],
                    dmca_summary["manifest_orig_total"],
                    dmca_summary["closure"],
                ),
                dmca_errors,
            )
        )

    total_errors = 0
    for title, summary, errs in sections:
        if errs:
            total_errors += len(errs)
            print("[FAIL] {0} ({1}) -> {2} issue(s):".format(title, summary, len(errs)))
            for err in errs:
                print("  - {0}".format(err))
        else:
            print("[PASS] {0} ({1})".format(title, summary))

    if total_errors:
        print("\nPUBLIC SOURCE CHECK FAILED: {0} issue(s) found.".format(total_errors))
        return 1

    print("\nPUBLIC SOURCE CHECK PASSED: all gates green.")
    return 0


def main(argv=None):
    configure_stdio()
    parser = argparse.ArgumentParser(
        description="Verify TTT public-source compliance, binary media red-lines, ADR-014 provenance, and DMCA strip readiness."
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="Repository root directory to inspect (default: TTT workspace root)",
    )
    parser.add_argument(
        "--check-dmca-strip",
        action="store_true",
        help="Run non-destructive DMCA strip dry-run verifying adapted-ffrk assets isolate cleanly from code and original-ttt assets",
    )
    args = parser.parse_args(argv)
    return run_checks(args.root.resolve(), check_dmca_strip=args.check_dmca_strip)


if __name__ == "__main__":
    raise SystemExit(main())
