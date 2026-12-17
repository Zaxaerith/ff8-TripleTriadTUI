# SPDX-License-Identifier: GPL-3.0-only
"""
Zero-dependency Python 3 external TTI v1 reference bot for Triple Triad TUI (TTT).

Compatible with Python 3.5+ (standard library only; no Pillow/numpy).
Usage:
  Interactive TTI v1 stdio mode (mountable via `ttt --engine-p2`):
      ttt --engine-p2 "python tools/sample_tti_bot.py"
  Built-in self-test mode:
      python tools/sample_tti_bot.py --self-test
"""

import json
import os
import sys
import time

BOT_NAME = "sample-tti-bot 1.0"
BOT_AUTHOR = "Triple Triad TUI Contributors"

# PS1 SLUS-008.92 rule bitmask constants (Contract 1)
RULE_OPEN = 0x01
RULE_SAME = 0x02
RULE_PLUS = 0x04
RULE_RANDOM = 0x08
RULE_SUDDEN_DEATH = 0x10
RULE_SAME_WALL = 0x40
RULE_ELEMENTAL = 0x80
RULE_VALID_MASK = (
    RULE_OPEN
    | RULE_SAME
    | RULE_PLUS
    | RULE_RANDOM
    | RULE_SUDDEN_DEATH
    | RULE_SAME_WALL
    | RULE_ELEMENTAL
)

# TTPos single-char element mapping (Contract 4)
TTPOS_ELEM_MAP = {
    ".": "none",
    "F": "fire",
    "I": "ice",
    "T": "thunder",
    "E": "earth",
    "P": "poison",
    "W": "wind",
    "A": "water",
    "H": "holy",
}

VALID_PROFILES = ("ps1", "mod")
VALID_TRADES = ("none", "one", "diff", "dir", "all")

# Cardinal directions aligned with PS1 be_object2.c:
# 0=UP, 1=DOWN, 2=LEFT, 3=RIGHT; opposite is dir ^ 1.
DIR_KEYS = ("up", "down", "left", "right")
DIR_OFFSETS = (
    (0, -1),  # 0: UP
    (0, 1),   # 1: DOWN
    (-1, 0),  # 2: LEFT
    (1, 0),   # 3: RIGHT
)

FALLBACK_CARD = {
    "id": 0,
    "name_en": "Unknown",
    "level": 1,
    "ranks": {"up": 1, "right": 1, "down": 1, "left": 1},
    "element": "none",
}


def load_catalog():
    """Load the 110 canonical FFVIII cards from assets/data/cards.v1.json."""
    script_dir = os.path.dirname(os.path.abspath(__file__))
    path = os.path.abspath(os.path.join(script_dir, os.pardir, "assets", "data", "cards.v1.json"))
    if not os.path.isfile(path):
        return {}
    with open(path, "r", encoding="utf-8") as f:
        doc = json.load(f)
    catalog = {}
    for card in doc.get("cards", []):
        cid = int(card["id"])
        ranks = card["ranks"]
        catalog[cid] = {
            "id": cid,
            "name_en": card.get("name_en", "Card {}".format(cid)),
            "level": int(card.get("level", 1)),
            "element": str(card.get("element", "none")).lower(),
            # Store ranks in [up, down, left, right] order matching DIR_OFFSETS (opp = d ^ 1).
            "sides": (
                int(ranks["up"]),
                int(ranks["down"]),
                int(ranks["left"]),
                int(ranks["right"]),
            ),
        }
    return catalog


def get_card(catalog, cid):
    card = catalog.get(cid)
    if card is not None:
        return card
    return {
        "id": cid,
        "name_en": "Unknown",
        "level": 1,
        "element": "none",
        "sides": (1, 1, 1, 1),
    }


def neighbor_cell(cell, direction):
    row = cell // 3
    col = cell % 3
    dx, dy = DIR_OFFSETS[direction]
    nr = row + dy
    nc = col + dx
    if 0 <= nr < 3 and 0 <= nc < 3:
        return nr * 3 + nc
    return None


def flip_owner(owner):
    return "R" if owner == "B" else "B"


def element_modifier(rules, cell_elem, card_elem):
    if not (rules & RULE_ELEMENTAL) or cell_elem == "none":
        return 0
    return 1 if card_elem == cell_elem else -1


def parse_move_token(token):
    if "@" not in token:
        raise ValueError("invalid move token '{}' (expected <slot>@<cell>)".format(token))
    parts = token.split("@", 1)
    slot = int(parts[0])
    cell = int(parts[1])
    if not (0 <= slot < 5 and 0 <= cell < 9):
        raise ValueError("move '{}' out of range (slot 0..5, cell 0..9)".format(token))
    return (slot, cell)


def format_move(slot, cell):
    return "{}@{}".format(slot, cell)


def parse_board_str(board_str):
    tokens = board_str.split(",")
    if len(tokens) != 9:
        raise ValueError("board must have 9 comma-separated cells, got {}".format(len(tokens)))
    board = [None] * 9
    for idx, tok in enumerate(tokens):
        if tok == ".":
            continue
        if ":" in tok:
            main, origin_ch = tok.split(":", 1)
            if origin_ch not in ("b", "r"):
                raise ValueError("invalid origin suffix in board cell '{}'".format(tok))
            init_owner = origin_ch.upper()
        else:
            main = tok
            init_owner = None
        if len(main) < 2 or main[0] not in ("B", "R") or not main[1:].isdigit():
            raise ValueError("invalid board cell token '{}'".format(tok))
        owner = main[0]
        cid = int(main[1:])
        if not (0 <= cid < 110):
            raise ValueError("card id {} out of range 0..109".format(cid))
        board[idx] = {
            "card_id": cid,
            "owner": owner,
            "initial_owner": init_owner if init_owner is not None else owner,
        }
    return board


def parse_elements_str(elem_str):
    if len(elem_str) != 9:
        raise ValueError("elements field must be 9 chars, got {}".format(len(elem_str)))
    elems = []
    for ch in elem_str:
        if ch not in TTPOS_ELEM_MAP:
            raise ValueError("invalid element char '{}'".format(ch))
        elems.append(TTPOS_ELEM_MAP[ch])
    return elems


def parse_hand_str(hand_str, default_owner):
    if hand_str == "-":
        return []
    tokens = hand_str.split(",")
    if len(tokens) > 5:
        raise ValueError("hand has too many cards ({}, max 5)".format(len(tokens)))
    hand = []
    for tok in tokens:
        if tok == "?":
            hand.append(None)
            continue
        if ":" in tok:
            id_part, origin_ch = tok.split(":", 1)
            if origin_ch not in ("b", "r"):
                raise ValueError("invalid hand origin suffix in '{}'".format(tok))
            init_owner = origin_ch.upper()
        else:
            id_part = tok
            init_owner = default_owner
        if not id_part.isdigit():
            raise ValueError("invalid hand card token '{}'".format(tok))
        cid = int(id_part)
        if not (0 <= cid < 110):
            raise ValueError("card id {} out of range 0..109".format(cid))
        hand.append({"card_id": cid, "initial_owner": init_owner})
    return hand


def parse_ttpos(ttpos_str):
    fields = ttpos_str.split()
    if len(fields) != 6:
        raise ValueError("expected 6 TTPos fields, got {}".format(len(fields)))

    if "/" not in fields[0] or fields[0].count("/") != 1:
        raise ValueError("field 0 must be <board9>/<elements9>")
    board_str, elem_str = fields[0].split("/", 1)
    board = parse_board_str(board_str)
    cell_elements = parse_elements_str(elem_str)

    turn = fields[1]
    if turn not in ("B", "R"):
        raise ValueError("invalid turn '{}' (expected B or R)".format(turn))

    spec_parts = fields[2].split(":")
    if len(spec_parts) != 3:
        raise ValueError("invalid rules spec '{}'".format(fields[2]))
    rules_hex, profile, trade = spec_parts
    if not (1 <= len(rules_hex) <= 2):
        raise ValueError("invalid rules hex '{}'".format(rules_hex))
    rules = int(rules_hex, 16)
    if rules & (~RULE_VALID_MASK & 0xFF):
        raise ValueError("unsupported rule bits 0x{:02x}".format(rules))
    if profile not in VALID_PROFILES:
        raise ValueError("invalid profile '{}'".format(profile))
    if trade not in VALID_TRADES:
        raise ValueError("invalid trade rule '{}'".format(trade))

    sd_round = int(fields[3])
    if sd_round < 0:
        raise ValueError("invalid sudden_death_round '{}'".format(fields[3]))

    p_hand = parse_hand_str(fields[4], "B")
    o_hand = parse_hand_str(fields[5], "R")

    return {
        "board": board,
        "cell_elements": cell_elements,
        "turn": turn,
        "rules": rules,
        "profile": profile,
        "trade": trade,
        "sd_round": sd_round,
        "p_hand": p_hand,
        "o_hand": o_hand,
    }


def clone_board(board):
    return [dict(c) if c is not None else None for c in board]


def apply_placement(board, cell_elements, rules, profile, actor, init_owner, card_id, cell, catalog):
    """
    Apply a single placement to `board` in-place and return total enemy cards flipped.
    Implements PS1 Basic + Elemental (+/-1 unclamped 0..11) + Same / Same Wall + Plus + BFS Combo.
    """
    card = get_card(catalog, card_id)
    my_sides = card["sides"]
    my_mod = element_modifier(rules, cell_elements[cell], card["element"])

    board[cell] = {
        "card_id": card_id,
        "owner": actor,
        "initial_owner": init_owner,
    }

    flipped_special = []
    flipped_basic = []
    flipped_set = set()
    same_triggered = False
    plus_triggered = False

    # 1. Same & Same Wall (uses raw ranks, ignores element_mod per PS1 T1)
    if rules & RULE_SAME:
        same_wall = bool(rules & RULE_SAME_WALL)
        match_count = 0
        matched_enemy_cells = []
        ge_enemy_cells = []
        for d in range(4):
            nbr = neighbor_cell(cell, d)
            my_raw = my_sides[d]
            if nbr is None:
                if same_wall and my_raw == 10:
                    match_count += 1
                continue
            nb_slot = board[nbr]
            if nb_slot is None:
                continue
            nb_card = get_card(catalog, nb_slot["card_id"])
            nb_raw = nb_card["sides"][d ^ 1]
            if my_raw == nb_raw:
                match_count += 1
                if nb_slot["owner"] != actor:
                    matched_enemy_cells.append(nbr)
            if nb_slot["owner"] != actor and my_raw >= nb_raw:
                ge_enemy_cells.append(nbr)
        if match_count >= 2:
            targets = ge_enemy_cells if profile == "ps1" else matched_enemy_cells
            if targets:
                same_triggered = True
                for t in targets:
                    if t not in flipped_set:
                        board[t]["owner"] = actor
                        flipped_set.add(t)
                        flipped_special.append(t)

    # 2. Plus (uses raw ranks, ignores element_mod per PS1 T1)
    if rules & RULE_PLUS:
        buckets = {}  # sum -> list of (dir, nbr_cell, is_enemy)
        winning_sum = None
        max_count = 0
        for d in range(4):
            nbr = neighbor_cell(cell, d)
            if nbr is None:
                continue
            nb_slot = board[nbr]
            if nb_slot is None:
                continue
            nb_card = get_card(catalog, nb_slot["card_id"])
            s = my_sides[d] + nb_card["sides"][d ^ 1]
            lst = buckets.setdefault(s, [])
            lst.append((nbr, nb_slot["owner"] != actor))
            if len(lst) > max_count:
                max_count = len(lst)
                winning_sum = s

        plus_targets = []
        if profile == "ps1":
            if max_count >= 2 and winning_sum is not None:
                for nbr, is_enemy in buckets[winning_sum]:
                    if is_enemy:
                        plus_targets.append(nbr)
        else:
            for lst in buckets.values():
                if len(lst) >= 2:
                    for nbr, is_enemy in lst:
                        if is_enemy:
                            plus_targets.append(nbr)

        if plus_targets:
            plus_triggered = True
            for t in plus_targets:
                if t not in flipped_set:
                    board[t]["owner"] = actor
                    flipped_set.add(t)
                    flipped_special.append(t)

    # 3. Basic capture (uses Elemental +/-1, unclamped 0..11)
    for d in range(4):
        nbr = neighbor_cell(cell, d)
        if nbr is None:
            continue
        nb_slot = board[nbr]
        if nb_slot is None or nb_slot["owner"] == actor:
            continue
        nb_card = get_card(catalog, nb_slot["card_id"])
        nb_mod = element_modifier(rules, cell_elements[nbr], nb_card["element"])
        if (my_sides[d] + my_mod) > (nb_card["sides"][d ^ 1] + nb_mod):
            board[nbr]["owner"] = actor
            if nbr not in flipped_set:
                flipped_set.add(nbr)
                flipped_basic.append(nbr)

    # 4. Combo synchronous BFS waves (basic capture with Elemental +/-1)
    if same_triggered or plus_triggered:
        if profile == "ps1":
            frontier = list(flipped_special) + list(flipped_basic)
        else:
            frontier = list(flipped_special)
        while frontier:
            next_wave = []
            for src in frontier:
                src_card = get_card(catalog, board[src]["card_id"])
                src_sides = src_card["sides"]
                src_mod = element_modifier(rules, cell_elements[src], src_card["element"])
                for d in range(4):
                    nbr = neighbor_cell(src, d)
                    if nbr is None:
                        continue
                    nb_slot = board[nbr]
                    if nb_slot is None or nb_slot["owner"] == actor:
                        continue
                    nb_card = get_card(catalog, nb_slot["card_id"])
                    nb_mod = element_modifier(rules, cell_elements[nbr], nb_card["element"])
                    if (src_sides[d] + src_mod) > (nb_card["sides"][d ^ 1] + nb_mod):
                        board[nbr]["owner"] = actor
                        if nbr not in flipped_set:
                            flipped_set.add(nbr)
                            next_wave.append(nbr)
            frontier = next_wave

    return len(flipped_set)


class SampleTtiBot(object):
    """Minimal, fair, rule-aware 1-ply TTI v1 external engine."""

    def __init__(self, catalog):
        self.catalog = catalog
        # Strictly information-isolated BotView projection (zero access to hidden '?' cards).
        self.view = None
        self.multipv = 1
        self.defense_weight = 25

    def legal_moves(self):
        if self.view is None:
            return []
        board = self.view["board"]
        hand = self.view["my_hand"]
        moves = []
        for slot in range(len(hand)):
            for cell in range(9):
                if board[cell] is None:
                    moves.append((slot, cell))
        return moves

    def evaluate_move(self, slot, cell):
        """
        1-ply rule-aware heuristic strictly from visible `self.view`:
          1. Immediate flips (Basic + Elemental +/-1 + Same/SameWall/Plus + Combo)
          2. Elemental match (+1) / mismatch (-1) tile bonus
          3. Exposed-edge defense safety (high ranks on open edges, hide weak ranks on walls/filled cells)
          4. Positional structure (corners expose fewer sides; preserve higher-level cards when tied)
        Returns (score_float, flips_count).
        """
        view = self.view
        actor = view["turn"]
        rules = view["rules"]
        profile = view["profile"]
        cell_elements = view["cell_elements"]
        card_id = view["my_hand"][slot]
        card = get_card(self.catalog, card_id)

        sim_board = clone_board(view["board"])
        flips = apply_placement(
            sim_board,
            cell_elements,
            rules,
            profile,
            actor,
            actor,
            card_id,
            cell,
            self.catalog,
        )

        my_mod = element_modifier(rules, cell_elements[cell], card["element"])
        sides = card["sides"]

        # Exposed-edge defense on the placed card
        exposed_sides = 0
        exposed_rank_sum = 0
        weak_exposed_penalty = 0.0
        for d in range(4):
            nbr = neighbor_cell(cell, d)
            if nbr is not None and sim_board[nbr] is None:
                eff = sides[d] + my_mod
                exposed_sides += 1
                exposed_rank_sum += eff
                if eff <= 4:
                    weak_exposed_penalty += (5 - eff) * 0.25

        # Also check how safe our board presence is after this move (friendly exposed edges)
        def_scale = self.defense_weight / 100.0
        if exposed_sides == 0:
            defense_score = 1.2
        else:
            avg_exposed = exposed_rank_sum / float(exposed_sides)
            # Prefer higher average exposed rank and fewer open flanks
            defense_score = (avg_exposed - 5.0) * 0.35 - exposed_sides * 0.18 - weak_exposed_penalty

        # Corner bonus (2 edges safely walled) when not sacrificing captures
        is_corner = cell in (0, 2, 6, 8)
        corner_bonus = 0.18 if is_corner else (0.06 if cell == 4 else 0.0)

        # Elemental synergy bonus
        elem_bonus = 0.45 * my_mod

        # Slight economy tie-breaker: if two moves score equally, prefer spending a slightly
        # weaker card to keep stronger cards for late-game recaptures.
        total_rank = sum(sides)
        conservation = -0.015 * total_rank

        # Immediate flips dominate: each flip swings net score by +2 cards.
        score = (flips * 2.0) + elem_bonus + (defense_score * (1.0 + def_scale)) + corner_bonus + conservation
        return (score, flips)

    def _cmd_tti(self):
        return [
            "id name {}".format(BOT_NAME),
            "id author {}".format(BOT_AUTHOR),
            "option name MultiPV type spin default 1 min 1 max 10",
            "option name DefenseWeight type spin default 25 min 0 max 100",
            "ttiok",
        ]

    def _cmd_setoption(self, args):
        lower_args = [a.lower() for a in args]
        if "name" not in lower_args or "value" not in lower_args:
            return ["info string error: setoption requires 'name <N> value <V>'"]
        name_idx = lower_args.index("name")
        val_idx = lower_args.index("value")
        if val_idx <= name_idx + 1 or val_idx + 1 >= len(args):
            return ["info string error: malformed setoption syntax"]

        name = " ".join(args[name_idx + 1:val_idx]).lower()
        value = " ".join(args[val_idx + 1:])
        if name == "multipv":
            try:
                v = int(value)
                self.multipv = max(1, min(10, v))
                return []
            except ValueError:
                return ["info string error: invalid MultiPV value '{}'".format(value)]
        if name == "defenseweight":
            try:
                v = int(value)
                self.defense_weight = max(0, min(100, v))
                return []
            except ValueError:
                return ["info string error: invalid DefenseWeight value '{}'".format(value)]
        return ["info string warning: unknown option '{}'".format(name)]

    def _cmd_position(self, args):
        if not args or args[0].lower() != "ttpos":
            return ["info string error: expected 'position ttpos <ttpos> [pool <csv>] [moves <m>...]'"]

        rest = args[1:]
        if len(rest) < 6:
            return ["info string error: incomplete TTPos in position command"]

        # Accept both compact `<board>/<elems>` and spaced `<board> / <elems>` (docs/07).
        if len(rest) >= 8 and rest[1] == "/":
            field0 = "{}/{}".format(rest[0], rest[2])
            next_idx = 3
        else:
            field0 = rest[0]
            next_idx = 1

        if len(rest) < next_idx + 5:
            return ["info string error: incomplete TTPos fields"]

        ttpos_str = "{} {} {} {} {} {}".format(
            field0,
            rest[next_idx],
            rest[next_idx + 1],
            rest[next_idx + 2],
            rest[next_idx + 3],
            rest[next_idx + 4],
        )

        try:
            pos = parse_ttpos(ttpos_str)
        except Exception as exc:
            return ["info string error: invalid ttpos: {}".format(exc)]

        # Parse optional trailing `pool <csv>` and `moves <s@c ...>` clauses.
        cursor = next_idx + 5
        moves = []
        pool_levels = None
        while cursor < len(rest):
            clause = rest[cursor]
            if clause == "pool":
                cursor += 1
                if cursor >= len(rest):
                    return ["info string error: 'pool' requires level list"]
                lvls = []
                for tok in rest[cursor].split(","):
                    try:
                        lv = int(tok)
                        if not (1 <= lv <= 10):
                            raise ValueError()
                        lvls.append(lv)
                    except ValueError:
                        return ["info string error: invalid pool level '{}'".format(tok)]
                pool_levels = lvls
                cursor += 1
            elif clause == "moves":
                cursor += 1
                while cursor < len(rest) and rest[cursor] != "pool":
                    try:
                        moves.append(parse_move_token(rest[cursor]))
                    except ValueError as exc:
                        return ["info string error: {}".format(exc)]
                    cursor += 1
            else:
                return ["info string error: unsupported position clause '{}'".format(clause)]

        # Apply optional replay moves sequentially.
        for slot, cell in moves:
            if pos["board"][cell] is not None:
                return ["info string error: illegal move {} (cell occupied)".format(format_move(slot, cell))]
            actor = pos["turn"]
            hand = pos["p_hand"] if actor == "B" else pos["o_hand"]
            if slot >= len(hand):
                return ["info string error: illegal move {} (slot out of range)".format(format_move(slot, cell))]
            entry = hand.pop(slot)
            if entry is None:
                return ["info string error: cannot replay move {} from unknown '?' hand".format(format_move(slot, cell))]
            apply_placement(
                pos["board"],
                pos["cell_elements"],
                pos["rules"],
                pos["profile"],
                actor,
                entry["initial_owner"],
                entry["card_id"],
                cell,
                self.catalog,
            )
            pos["turn"] = flip_owner(actor)

        # Build strictly isolated view for the acting side (never peeks at '?' opponent cards).
        acting = pos["turn"]
        own_raw = pos["p_hand"] if acting == "B" else pos["o_hand"]
        opp_raw = pos["o_hand"] if acting == "B" else pos["p_hand"]

        my_hand = []
        for entry in own_raw:
            if entry is None:
                return ["info string error: acting side hand contains unknown '?'"]
            my_hand.append(entry["card_id"])

        # For anti-cheat discipline, do NOT even expose opponent card IDs unless Open is active
        # or card was explicitly revealed (e.g., Sudden Death carryover). Our 1-ply heuristic never
        # reads opponent cards regardless.
        is_open = bool(pos["rules"] & RULE_OPEN)
        opp_known = []
        for entry in opp_raw:
            if entry is not None and (is_open or pos["sd_round"] > 0):
                opp_known.append(entry["card_id"])
            else:
                opp_known.append(None)

        self.view = {
            "turn": acting,
            "board": pos["board"],
            "cell_elements": pos["cell_elements"],
            "rules": pos["rules"],
            "profile": pos["profile"],
            "trade": pos["trade"],
            "sd_round": pos["sd_round"],
            "my_hand": my_hand,
            "opp_hand_count": len(opp_raw),
            "opp_known_cards": opp_known,
            "pool_levels": pool_levels,
        }
        return []

    def _cmd_legal(self):
        moves = self.legal_moves()
        if not moves:
            return ["legal none"]
        return ["legal " + " ".join(format_move(s, c) for s, c in moves)]

    def _cmd_go(self, args):
        if self.view is None:
            return ["bestmove none"]

        multipv = self.multipv
        i = 0
        while i < len(args):
            tok = args[i]
            if tok in ("movetime", "depth", "nodes"):
                if i + 1 >= len(args) or not args[i + 1].isdigit():
                    return ["info string error: invalid go {}".format(tok)]
                i += 2
            elif tok == "multipv":
                if i + 1 >= len(args) or not args[i + 1].isdigit():
                    return ["info string error: invalid go multipv"]
                multipv = max(1, min(10, int(args[i + 1])))
                i += 2
            elif tok == "solve":
                i += 1
            else:
                return ["info string error: unknown go parameter '{}'".format(tok)]

        moves = self.legal_moves()
        if not moves:
            return ["bestmove none"]

        t0 = time.monotonic()
        scored = []
        for slot, cell in moves:
            score, flips = self.evaluate_move(slot, cell)
            scored.append((score, flips, slot, cell))

        # Deterministic descending by score, then flips, then (slot, cell).
        scored.sort(key=lambda item: (-item[0], -item[1], item[2], item[3]))
        elapsed_ms = max(1, int((time.monotonic() - t0) * 1000))
        nodes = len(scored)
        nps = (nodes * 1000) // elapsed_ms

        lines = []
        top_k = min(multipv, len(scored))
        for rank_idx in range(top_k):
            score, flips, slot, cell = scored[rank_idx]
            if score > 0.5:
                wdl = (750, 150, 100)
            elif score < -0.5:
                wdl = (150, 200, 650)
            else:
                wdl = (350, 350, 300)
            lines.append(
                "info depth 1 seldepth 1 multipv {} score diff {:+.2f} wdl {} {} {} nodes {} nps {} hashfull 0 pv {}".format(
                    rank_idx + 1,
                    score,
                    wdl[0],
                    wdl[1],
                    wdl[2],
                    nodes,
                    nps,
                    format_move(slot, cell),
                )
            )

        best_slot, best_cell = scored[0][2], scored[0][3]
        lines.append("bestmove {}".format(format_move(best_slot, best_cell)))
        return lines

    def _cmd_eval(self):
        if self.view is None:
            return ["info string error: no position loaded"]
        actor = self.view["turn"]
        my_cards = len(self.view["my_hand"])
        opp_cards = self.view["opp_hand_count"]
        for cell in self.view["board"]:
            if cell is not None:
                if cell["owner"] == actor:
                    my_cards += 1
                else:
                    opp_cards += 1
        diff = float(my_cards - opp_cards)
        return ["info eval diff {:+.2f} sd_carryover +0.00 closed_worlds 0".format(diff)]

    def handle_line(self, raw_line):
        trimmed = raw_line.strip()
        if not trimmed or trimmed.startswith("#"):
            return ([], False)

        parts = trimmed.split()
        cmd = parts[0]
        rest = parts[1:]

        if cmd == "tti":
            return (self._cmd_tti(), False)
        if cmd == "isready":
            return (["readyok"], False)
        if cmd == "tti_newgame":
            self.view = None
            return ([], False)
        if cmd == "setoption":
            return (self._cmd_setoption(rest), False)
        if cmd == "position":
            return (self._cmd_position(rest), False)
        if cmd == "legal":
            return (self._cmd_legal(), False)
        if cmd == "go":
            return (self._cmd_go(rest), False)
        if cmd == "eval":
            return (self._cmd_eval(), False)
        if cmd == "stop":
            return ([], False)
        if cmd in ("quit", "exit"):
            return ([], True)
        return (["info string unknown command '{}'".format(cmd)], False)


def run_self_test():
    catalog = load_catalog()
    assert len(catalog) == 110, "Expected 110 cards in cards.v1.json, got {}".format(len(catalog))

    bot = SampleTtiBot(catalog)

    # 1. Handshake & options
    out, q = bot.handle_line("tti")
    assert not q
    assert "id name {}".format(BOT_NAME) in out, "Missing id name in {}".format(out)
    assert out[-1] == "ttiok", "Missing ttiok in {}".format(out)

    out, q = bot.handle_line("isready")
    assert not q and out == ["readyok"]

    out, q = bot.handle_line("setoption name MultiPV value 3")
    assert not q and out == []
    out, q = bot.handle_line("setoption name DefenseWeight value 35")
    assert not q and out == []
    out, q = bot.handle_line("setoption name UnknownOpt value 1")
    assert not q and any("warning: unknown option" in ln for ln in out)

    out, q = bot.handle_line("tti_newgame")
    assert not q and out == []

    # 2. Open TTPos (compact form) with Elemental active + capture opportunity
    # Cell 4 has Red Geezard (#0, U=1 R=4 D=1 L=5); Blue has Squall (#109, U=10 R=4 D=6 L=9) at slot 0.
    open_pos = ".,.,.,.,R000,.,.,.,./..F..I... B 81:ps1:one 0 109,0,1,2,3 4,5,6,7"
    out, q = bot.handle_line("position ttpos " + open_pos)
    assert not q and out == [], "Open position failed: {}".format(out)

    out, q = bot.handle_line("legal")
    assert not q and len(out) == 1 and out[0].startswith("legal ")
    legal_tokens = out[0].split()[1:]
    assert len(legal_tokens) == 5 * 8, "Expected 40 legal moves, got {}".format(len(legal_tokens))
    assert "0@4" not in legal_tokens, "Occupied cell 4 must not be legal"

    out, q = bot.handle_line("go movetime 100 multipv 3")
    assert not q
    info_lines = [ln for ln in out if ln.startswith("info ")]
    assert len(info_lines) == 3, "Expected 3 multipv lines, got {}".format(out)
    assert out[-1].startswith("bestmove "), "Missing bestmove in {}".format(out)
    best_tok = out[-1].split()[1]
    assert best_tok in legal_tokens, "Bestmove {} not in legal list".format(best_tok)
    # Squall (or another card) should capture R000 at cell 4 by placing adjacent (1, 3, 5, or 7)
    _, best_cell = parse_move_token(best_tok)
    assert best_cell in (1, 3, 5, 7), "Expected capture adjacent to cell 4, got {}".format(best_tok)

    # 3. Spaced `<board> / <elems>` + `pool` + `moves` replay
    spaced_pos = ".,.,.,.,.,.,.,.,. / ......... B 01:ps1:one 0 109,84,107,0,1 2,3,4,5,6 pool 1,2,3 moves 0@4"
    out, q = bot.handle_line("position ttpos " + spaced_pos)
    assert not q and out == [], "Spaced+moves position failed: {}".format(out)
    assert bot.view["turn"] == "R"
    assert bot.view["board"][4]["card_id"] == 109
    out, q = bot.handle_line("go movetime 50 multipv 1")
    assert not q and out[-1].startswith("bestmove ")

    # 4. Closed (`?`) TTPos for Red (P2, matching `ttt --engine-p2`) — zero cheating!
    closed_p2 = ".,.,.,.,B000,.,.,.,./......... R 00:ps1:one 0 ?,?,?,? 84,10,11,12,13"
    out, q = bot.handle_line("position ttpos " + closed_p2)
    assert not q and out == [], "Closed P2 position failed: {}".format(out)
    assert bot.view["opp_known_cards"] == [None, None, None, None]
    out, q = bot.handle_line("legal")
    legal_p2 = out[0].split()[1:]
    assert len(legal_p2) == 5 * 8
    out, q = bot.handle_line("go movetime 100 multipv 1")
    assert not q and out[-1].startswith("bestmove ")
    bm_p2 = out[-1].split()[1]
    assert bm_p2 in legal_p2, "Closed P2 bestmove {} not legal".format(bm_p2)

    # 5. Closed (`?`) TTPos for Blue (P1)
    closed_p1 = ".,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 0,1,3,5,6 ?,?,?,?,?"
    out, q = bot.handle_line("position ttpos " + closed_p1)
    assert not q and out == []
    out, q = bot.handle_line("go movetime 50 multipv 1")
    assert not q and out[-1].startswith("bestmove ")

    # 6. Full board (no legal moves)
    full_board = "B000,R001,B002,R003,B004,R005,B006,R007,B008/......... R 01:ps1:one 0 - 9"
    out, q = bot.handle_line("position ttpos " + full_board)
    assert not q and out == []
    out, q = bot.handle_line("legal")
    assert out == ["legal none"]
    out, q = bot.handle_line("go")
    assert out == ["bestmove none"]

    # 7. Eval, stop, quit
    out, q = bot.handle_line("eval")
    assert not q and len(out) == 1 and out[0].startswith("info eval diff ")
    out, q = bot.handle_line("stop")
    assert not q and out == []
    out, q = bot.handle_line("quit")
    assert q and out == []

    print(
        "sample_tti_bot self-test OK (110 cards loaded; tti/isready/setoption/tti_newgame/"
        "position[open+closed+spaced+pool+moves]/legal/go[multipv]/eval/stop/quit verified)"
    )
    return 0


def main():
    if "--self-test" in sys.argv[1:]:
        return run_self_test()

    catalog = load_catalog()
    bot = SampleTtiBot(catalog)
    for raw_line in sys.stdin:
        out, should_quit = bot.handle_line(raw_line)
        for line in out:
            sys.stdout.write(line + "\n")
        if out:
            sys.stdout.flush()
        if should_quit:
            break
    return 0


if __name__ == "__main__":
    sys.exit(main())
