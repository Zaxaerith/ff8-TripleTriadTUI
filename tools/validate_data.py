# SPDX-License-Identifier: GPL-3.0-only
"""
Automated schema and referential-integrity validator for Triple Triad TUI (TTT)
authoritative datasets:
  - assets/data/cards.v1.json
  - assets/data/world.v1.json
  - assets/i18n/i18n.v1.json

Pure Python standard library (compatible with Python 3.5+).
Returns exit code 0 when all checks pass, non-zero otherwise.
"""

import json
import os
import re
import sys
import unicodedata

VALID_ELEMENTS = {
    "none",
    "fire",
    "ice",
    "thunder",
    "earth",
    "poison",
    "wind",
    "water",
    "holy",
}
EXPECTED_ELEMENT_BIT_ORDER = [
    "fire",
    "ice",
    "thunder",
    "earth",
    "poison",
    "wind",
    "water",
    "holy",
]
VALID_CATEGORIES = {"monster", "boss", "gf", "character"}
VALID_RULES = {
    "open",
    "same",
    "plus",
    "random",
    "sudden_death",
    "same_wall",
    "elemental",
}
VALID_TRADE_RULES = {"none", "one", "diff", "direct", "all"}
VALID_AI_TIERS = {"novice", "tactician", "seed", "cc_master", "grandmaster"}
VALID_ROLE_TAGS = {
    "standard",
    "rare_holder",
    "cc_group",
    "queen",
    "rule_resetter",
    "trial_boss",
}
REQUIRED_LOCALES = ["zh-Hans", "zh-Hant", "en", "ja"]
PLACEHOLDER_PATTERNS = [
    re.compile(r"\bTODO\b", re.IGNORECASE),
    re.compile(r"\bTBD\b", re.IGNORECASE),
    re.compile(r"\bFIXME\b", re.IGNORECASE),
    re.compile(r"^\?\?\?+$"),
]
SLUG_RE = re.compile(r"^\d{3}_[a-z0-9_]+$")

# --- i18n structural style rules -------------------------------------------

#: `ui` keys are always `<namespace>.<snake_case_key>`.
I18N_UI_KEY_RE = re.compile(r"^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$")

#: Every contractual UI namespace must be present.
REQUIRED_UI_NAMESPACES = {
    "app",
    "menu",
    "match",
    "action",
    "ai_tier",
    "category",
    "element",
    "role",
    "world",
    "trial",
    "gallery",
    "workshop",
    "daily",
    "achievement",
    "arena",
    "meta",
    "draft",
    "exchange",
    "coach",
    "settings",
    "portrait",
    "practice",
    "tournament",
    "chronicle",
}

#: `WorkshopValidationIssue::code()` values in crates/ttt-core/src/workshop.rs.
#: Every code needs a human label so the workshop can render its issue list.
REQUIRED_WORKSHOP_ISSUE_KEYS = {
    "workshop.issue_card_out_of_range",
    "workshop.issue_hand_too_large",
    "workshop.issue_duplicate_card",
    "workshop.issue_card_count_mismatch",
    "workshop.issue_turn_parity_mismatch",
    "workshop.issue_active_side_has_no_cards",
    "workshop.issue_draft_already_finished",
    "workshop.issue_empty_title",
}

#: `MetaRulePreset::code()` values in crates/ttt-ai/src/meta_stats.rs.
REQUIRED_META_PRESET_KEYS = {
    "meta.preset_open_basic",
    "meta.preset_open_same_plus",
    "meta.preset_open_elemental",
    "meta.preset_open_same_plus_elemental",
}

#: Contractual v1.1.0 top-level menu labels for the six new feature areas.
REQUIRED_V11_MENU_KEYS = {
    "menu.gallery",
    "menu.workshop",
    "menu.daily",
    "menu.achievements",
    "menu.arena",
    "menu.meta",
}

#: Frozen v1.2.0 UI keys, including exchange item IDs and coach grade codes.
REQUIRED_V12_UI_KEYS = {
    "menu.draft",
    "menu.exchange",
    "draft.title",
    "draft.subtitle",
    "draft.round",
    "draft.pick_prompt",
    "draft.region_progress",
    "draft.current_deck",
    "draft.points",
    "draft.reward_title",
    "draft.reward_capture",
    "draft.reward_abolish",
    "draft.replace_prompt",
    "draft.abolish_prompt",
    "draft.victory",
    "draft.defeated",
    "draft.best_streak",
    "draft.completions",
    "draft.start",
    "draft.resume",
    "draft.abandon",
    "draft.abandon_prompt",
    "exchange.title",
    "exchange.surplus_total",
    "exchange.protection_note",
    "exchange.default",
    "exchange.default_description",
    "exchange.card_back_seed",
    "exchange.card_back_seed_description",
    "exchange.card_back_griever",
    "exchange.card_back_griever_description",
    "exchange.card_back_ragnarok",
    "exchange.card_back_ragnarok_description",
    "exchange.card_back_chocobo",
    "exchange.card_back_chocobo_description",
    "exchange.queen_radar",
    "exchange.queen_radar_description",
    "exchange.rule_survey_ticket",
    "exchange.rule_survey_ticket_description",
    "exchange.unlocked",
    "exchange.equipped",
    "exchange.redeemable",
    "exchange.insufficient",
    "exchange.next_move_probability",
    "exchange.trade_decay_heat",
    "exchange.trade_decay_tip",
    "exchange.cost",
    "exchange.redeem",
    "exchange.equip",
    "coach.title",
    "coach.start",
    "coach.analyzing",
    "coach.accuracy",
    "coach.score_chart",
    "coach.turning_point_tip",
    "coach.played_move",
    "coach.best_move",
    "coach.score_loss",
    "coach.previous_turning_point",
    "coach.next_turning_point",
    "coach.grade_brilliant",
    "coach.grade_best",
    "coach.grade_good",
    "coach.grade_inaccuracy",
    "coach.grade_mistake",
    "coach.grade_blunder",
    "coach.analysis_complete",
    "workshop.verify_button",
    "workshop.verify_running",
    "workshop.verify_win",
    "workshop.verify_draw",
    "workshop.verify_loss",
    "workshop.verify_unknown",
    "workshop.verify_unique",
    "workshop.verify_multiple",
    "workshop.verify_stars",
    "workshop.verify_best_move",
}

#: Wave 8 reconciliation and frozen v1.3.0 settings and gallery labels.
REQUIRED_V13_UI_KEYS = {
    "draft.mode_standard",
    "draft.mode_hardcore",
    "draft.reward_honor",
    "settings.ai_threads",
    "settings.audio_enabled",
    "settings.audio_volume",
    "settings.audio_off",
    "settings.audio_on",
    "settings.audio_test",
    "settings.art_mode",
    "settings.art_mode_standard",
    "settings.art_mode_original",
    "portrait.badge_core_npc",
    "gallery.portraits_tab",
    "gallery.fallback_tab",
}

#: Frozen v1.4.0 tactical preview, tournament and chronicle UI keys.
REQUIRED_V14_UI_KEYS = {
    "menu.tournament",
    "menu.chronicle",
    "practice.overlay_toggle",
    "practice.overlay_on",
    "practice.overlay_off",
    "practice.eval_toggle",
    "practice.preview_basic",
    "practice.preview_same",
    "practice.preview_plus",
    "practice.preview_combo",
    "practice.preview_flips",
    "practice.preview_score",
    "practice.eval_bar",
    "practice.eval_thinking",
    "practice.disabled_in_ranked",
    "tournament.title",
    "tournament.subtitle",
    "tournament.start",
    "tournament.resume",
    "tournament.abandon",
    "tournament.round_16",
    "tournament.quarterfinal",
    "tournament.semifinal",
    "tournament.final",
    "tournament.champion",
    "tournament.eliminated",
    "tournament.next_match",
    "tournament.scout_title",
    "tournament.bracket_title",
    "tournament.history_titles",
    "tournament.history_runs",
    "tournament.history_best",
    "tournament.seed_label",
    "tournament.sim_result",
    "tournament.player_label",
    "chronicle.title",
    "chronicle.tab_cards",
    "chronicle.tab_timeline",
    "chronicle.sort_played",
    "chronicle.sort_winrate",
    "chronicle.sort_captures",
    "chronicle.sort_id",
    "chronicle.col_card",
    "chronicle.col_played",
    "chronicle.col_winrate",
    "chronicle.col_captured",
    "chronicle.col_flipped",
    "chronicle.col_specials",
    "chronicle.empty_cards",
    "chronicle.empty_timeline",
    "chronicle.event_acquired",
    "chronicle.event_lost",
    "chronicle.event_queen",
    "chronicle.event_recovered",
    "chronicle.total_matches",
}

#: Named placeholders supplied by the TUI at render time.
UI_TEMPLATES = {
    "draft.round": ("{round}",),
    "draft.region_progress": ("{cleared}",),
    "practice.preview_combo": ("{waves}",),
    "practice.preview_flips": ("{count}",),
    "tournament.sim_result": ("{winner}", "{loser}"),
}

#: v1.2.0 uses flat snake-case keys for item descriptions and prompts.
V12_LONG_FORM_SUFFIXES = ("_description", "_prompt", "_note", "_tip")

#: Minimum key count per feature namespace; guards against a namespace
#: being silently emptied while the overall `ui` count still looks healthy.
MIN_FEATURE_NAMESPACE_KEYS = {
    "gallery": 17,
    "workshop": 30,  # v1.1.0 floor of 20 + 10 frozen verification keys
    "daily": 18,
    "achievement": 18,
    "arena": 19,
    "meta": 18,
    "draft": 21,
    "exchange": 18,
    "coach": 16,
    "settings": 9,
    "portrait": 1,
    "practice": 13,
    "tournament": 20,
    "chronicle": 20,
}

#: Preserve all 313 Wave 9 UI entries when adding the v1.4.0 keys.
MIN_UI_KEYS = 313 + len(REQUIRED_V14_UI_KEYS)

#: Long-form keys whose job is to explain something, so they may run longer.
LONG_FORM_KEY_SUFFIXES = (
    ".subtitle",
    ".note",
    ".offline_note",
    ".reward_note",
    ".cycle_entry",
    ".prompt",
    ".help",
    ".tip",
    ".description",
    ".window_too_small",
    ".handshake_failed",
)

#: Per-locale display-width ceilings for short `ui` labels (terminal cells).
UI_SHORT_WIDTH = {"zh-Hans": 44, "zh-Hant": 44, "en": 60, "ja": 56}

#: Per-locale display-width ceilings for long-form `ui` copy.
UI_LONG_WIDTH = {"zh-Hans": 72, "zh-Hant": 72, "en": 80, "ja": 80}

#: Display-width ceiling for data-name sections (cards / world / rules).
DATA_NAME_WIDTH = 48
NPC_NOTE_WIDTH = {"zh-Hans": 110, "zh-Hant": 110, "en": 130, "ja": 160}

#: Any ASCII punctuation here is a mistake inside a CJK string (must use the
#: fullwidth form instead); all-ASCII banner strings are exempt.
ASCII_PUNCT_IN_CJK = (",", ";", ":", "!", "?")

CJK_RANGES = (
    (0x3040, 0x30FF),  # Hiragana + Katakana
    (0x3400, 0x4DBF),  # CJK Extension A
    (0x4E00, 0x9FFF),  # CJK Unified Ideographs
    (0xF900, 0xFAFF),  # CJK Compatibility Ideographs
    (0xFF01, 0xFF60),  # Fullwidth forms
)


def display_width(text):
    """Terminal cell width of `text` (East Asian Wide/Fullwidth count as 2)."""
    width = 0
    for ch in text:
        width += 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1
    return width


def has_cjk(text):
    """True when `text` contains at least one CJK character."""
    for ch in text:
        cp = ord(ch)
        for lo, hi in CJK_RANGES:
            if lo <= cp <= hi:
                return True
    return False


def terminal_punctuation(text):
    """Classify a sentence-final punctuation family, or None for a bare label.

    Only *emphatic* terminals are compared across locales: `...`/`…`, `!`/`！`
    and `?`/`？`. A trailing `.` is treated as part of an abbreviation
    (`Student V.P.`) and `。` likewise never pairs with a Latin full stop, so
    both classify as None.
    """
    if text.endswith("...") or text.endswith(u"\u2026"):
        return "ellipsis"
    last = text[-1:]
    if last in ("!", u"\uff01"):
        return "bang"
    if last in ("?", u"\uff1f"):
        return "question"
    return None


class ValidationCollector(object):
    def __init__(self):
        self.errors = []
        #: Non-fatal facts gathered while validating, echoed in the pass report.
        self.stats = {}
        #: Parsed documents and derived indexes, filled in by `validate_tree`.
        self.cards_doc = None
        self.world_doc = None
        self.i18n_doc = None
        self.cards_by_id = {}
        self.regions_by_id = {}
        self.sublocations_by_id = {}
        self.npcs_by_id = {}

    def check(self, cond, msg):
        if not cond:
            self.errors.append(msg)

    def fail(self, msg):
        self.errors.append(msg)


def load_json(path, v):
    if not os.path.isfile(path):
        v.fail("Missing required file: {}".format(path))
        return None
    try:
        with open(path, "r", encoding="utf-8") as f:
            return json.load(f)
    except Exception as exc:
        v.fail("Failed to parse JSON {}: {}".format(path, exc))
        return None


def validate_cards(cards_doc, v):
    v.check(isinstance(cards_doc, dict), "cards.v1.json root must be an object")
    if not isinstance(cards_doc, dict):
        return {}

    v.check(cards_doc.get("schema_version") == 1, "cards.v1.json schema_version must be 1")
    v.check(cards_doc.get("baseline") == "PS1_SLUS_00892", "cards.v1.json baseline must be PS1_SLUS_00892")
    v.check(
        cards_doc.get("element_bit_order") == EXPECTED_ELEMENT_BIT_ORDER,
        "cards.v1.json element_bit_order must match PS1 bit order {}".format(EXPECTED_ELEMENT_BIT_ORDER),
    )

    cards = cards_doc.get("cards")
    v.check(isinstance(cards, list) and len(cards) == 110, "cards.v1.json must contain strictly 110 cards")
    if not isinstance(cards, list):
        return {}

    level_counts = {}
    seen_slugs = set()
    cards_by_id = {}

    for idx, card in enumerate(cards):
        prefix = "cards[{}]".format(idx)
        v.check(isinstance(card, dict), "{} must be an object".format(prefix))
        if not isinstance(card, dict):
            continue

        cid = card.get("id")
        v.check(type(cid) is int and cid == idx, "{}.id must be strictly ascending 0..=109 (got {})".format(prefix, cid))

        slug = card.get("slug")
        v.check(isinstance(slug, str) and bool(SLUG_RE.match(slug)), "{}.slug invalid: {!r}".format(prefix, slug))
        if isinstance(slug, str):
            v.check(slug.startswith("{:03d}_".format(idx)), "{}.slug prefix must match {:03d}_".format(prefix, idx))
            v.check(slug not in seen_slugs, "Duplicate card slug: {}".format(slug))
            seen_slugs.add(slug)

        name_en = card.get("name_en")
        v.check(isinstance(name_en, str) and len(name_en.strip()) > 0, "{}.name_en must be non-empty".format(prefix))

        level = card.get("level")
        expected_level = (idx // 11) + 1
        v.check(
            type(level) is int and 1 <= level <= 10 and level == expected_level,
            "{}.level must be {} (got {})".format(prefix, expected_level, level),
        )
        level_counts[level] = level_counts.get(level, 0) + 1

        cat = card.get("category")
        if expected_level <= 5:
            expected_cat = "monster"
        elif expected_level <= 7:
            expected_cat = "boss"
        elif expected_level <= 9:
            expected_cat = "gf"
        else:
            expected_cat = "character"
        v.check(cat in VALID_CATEGORIES and cat == expected_cat, "{}.category must be {} (got {})".format(prefix, expected_cat, cat))

        ranks = card.get("ranks")
        v.check(isinstance(ranks, dict), "{}.ranks must be an object".format(prefix))
        if isinstance(ranks, dict):
            v.check(set(ranks.keys()) == {"up", "right", "down", "left"}, "{}.ranks keys must be up/right/down/left".format(prefix))
            for side in ("up", "right", "down", "left"):
                val = ranks.get(side)
                v.check(type(val) is int and 1 <= val <= 10, "{}.ranks.{} must be int in 1..=10 (got {!r})".format(prefix, side, val))

        elem = card.get("element")
        v.check(elem in VALID_ELEMENTS, "{}.element invalid: {!r}".format(prefix, elem))

        rare = card.get("is_rare_singleton")
        v.check(rare is (idx >= 77), "{}.is_rare_singleton must be {} (got {!r})".format(prefix, idx >= 77, rare))

        excl = card.get("excluded_from_npc_tier")
        v.check(excl is (idx == 47), "{}.excluded_from_npc_tier must be {} (got {!r})".format(prefix, idx == 47, excl))

        cards_by_id[idx] = card

    for lv in range(1, 11):
        v.check(level_counts.get(lv, 0) == 11, "Level {} must have strictly 11 cards (got {})".format(lv, level_counts.get(lv, 0)))

    return cards_by_id


def validate_world(world_doc, cards_by_id, v):
    v.check(isinstance(world_doc, dict), "world.v1.json root must be an object")
    if not isinstance(world_doc, dict):
        return {}, {}, {}

    v.check(world_doc.get("schema_version") == 1, "world.v1.json schema_version must be 1")

    starter = world_doc.get("starter_hand_card_ids")
    v.check(isinstance(starter, list) and len(starter) == 7, "starter_hand_card_ids must be a list of 7 card IDs")
    if isinstance(starter, list):
        v.check(len(set(starter)) == len(starter), "starter_hand_card_ids must contain distinct IDs")
        for cid in starter:
            v.check(type(cid) is int and cid in cards_by_id and cards_by_id[cid]["level"] == 1,
                    "starter_hand_card_ids contains invalid or non-Lv1 card ID: {!r}".format(cid))

    # Regions & Sublocations
    regions = world_doc.get("regions")
    v.check(isinstance(regions, list) and len(regions) == 8, "world.v1.json must contain strictly 8 regions")
    regions_by_id = {}
    sublocations_by_id = {}
    subloc_region = {}
    seen_ps1_indices = set()
    resetter_regions = []

    if isinstance(regions, list):
        for ridx, reg in enumerate(regions):
            prefix = "regions[{}]".format(ridx)
            v.check(isinstance(reg, dict), "{} must be an object".format(prefix))
            if not isinstance(reg, dict):
                continue
            rid = reg.get("id")
            v.check(isinstance(rid, str) and len(rid) > 0, "{}.id must be non-empty".format(prefix))
            v.check(rid not in regions_by_id, "Duplicate region id: {}".format(rid))
            regions_by_id[rid] = reg

            ps1_idx = reg.get("ps1_index")
            v.check(type(ps1_idx) is int and 0 <= ps1_idx <= 7, "{}.ps1_index must be int in 0..=7".format(prefix))
            v.check(ps1_idx not in seen_ps1_indices, "Duplicate region ps1_index: {}".format(ps1_idx))
            seen_ps1_indices.add(ps1_idx)

            init_rules = reg.get("initial_rules")
            v.check(isinstance(init_rules, list) and len(init_rules) == len(set(init_rules)),
                    "{}.initial_rules must be a list of unique rules".format(prefix))
            if isinstance(init_rules, list):
                for rname in init_rules:
                    v.check(rname in VALID_RULES, "{}.initial_rules contains invalid rule: {!r}".format(prefix, rname))

            trade = reg.get("initial_trade_rule")
            v.check(trade == "one", "{}.initial_trade_rule must be 'one' (got {!r})".format(prefix, trade))

            hrr = reg.get("has_rule_resetter")
            v.check(type(hrr) is bool, "{}.has_rule_resetter must be bool".format(prefix))
            if hrr:
                resetter_regions.append(rid)

            sublocs = reg.get("sublocations")
            v.check(isinstance(sublocs, list) and len(sublocs) >= 1, "{}.sublocations must be a non-empty list".format(prefix))
            if isinstance(sublocs, list):
                for sidx, sub in enumerate(sublocs):
                    sp = "{}.sublocations[{}]".format(prefix, sidx)
                    sid = sub.get("id") if isinstance(sub, dict) else None
                    sname = sub.get("name_en") if isinstance(sub, dict) else None
                    v.check(isinstance(sid, str) and len(sid) > 0, "{}.id must be non-empty".format(sp))
                    v.check(isinstance(sname, str) and len(sname.strip()) > 0, "{}.name_en must be non-empty".format(sp))
                    v.check(sid not in sublocations_by_id, "Duplicate sublocation id: {}".format(sid))
                    sublocations_by_id[sid] = sub
                    subloc_region[sid] = rid

    v.check(resetter_regions == ["balamb"], "Only 'balamb' may have has_rule_resetter=true (got {})".format(resetter_regions))

    # NPCs
    npcs = world_doc.get("npcs")
    v.check(isinstance(npcs, list) and len(npcs) == 176, "world.v1.json must contain exactly 176 canonical NPCs (ADR-013)")
    npcs_by_id = {}
    npc_rare_sources = {}  # card_id -> list of npc_ids

    if isinstance(npcs, list):
        for nidx, npc in enumerate(npcs):
            prefix = "npcs[{}]".format(nidx)
            v.check(isinstance(npc, dict), "{} must be an object".format(prefix))
            if not isinstance(npc, dict):
                continue
            nid = npc.get("id")
            v.check(isinstance(nid, str) and len(nid) > 0, "{}.id must be non-empty".format(prefix))
            v.check(nid not in npcs_by_id, "Duplicate NPC id: {}".format(nid))
            npcs_by_id[nid] = npc

            rid = npc.get("region_id")
            sid = npc.get("sublocation_id")
            v.check(rid in regions_by_id, "{}.region_id unknown: {!r}".format(prefix, rid))
            v.check(sid in sublocations_by_id, "{}.sublocation_id unknown: {!r}".format(prefix, sid))
            if sid in subloc_region:
                v.check(
                    subloc_region[sid] == rid,
                    "{} ({}): sublocation {!r} belongs to region {!r}, not {!r}".format(prefix, nid, sid, subloc_region[sid], rid),
                )

            name_en = npc.get("name_en")
            v.check(isinstance(name_en, str) and len(name_en.strip()) > 0, "{}.name_en must be non-empty".format(prefix))

            levels = npc.get("card_levels")
            v.check(isinstance(levels, list) and len(levels) >= 1 and len(levels) == len(set(levels)),
                    "{} ({}).card_levels must be a non-empty list of unique ints".format(prefix, nid))
            if isinstance(levels, list):
                for lv in levels:
                    v.check(type(lv) is int and 1 <= lv <= 7, "{} ({}).card_levels contains invalid level {!r}".format(prefix, nid, lv))

            rare_ids = npc.get("rare_card_ids")
            v.check(isinstance(rare_ids, list) and len(rare_ids) == len(set(rare_ids)),
                    "{} ({}).rare_card_ids must be a list of unique ints".format(prefix, nid))
            if isinstance(rare_ids, list):
                for cid in rare_ids:
                    v.check(type(cid) is int and 77 <= cid <= 109,
                            "{} ({}).rare_card_ids contains non-rare card id {!r}".format(prefix, nid, cid))
                    npc_rare_sources.setdefault(cid, []).append(nid)

            v.check(npc.get("ai_tier") in VALID_AI_TIERS, "{} ({}).ai_tier invalid: {!r}".format(prefix, nid, npc.get("ai_tier")))
            v.check(npc.get("role_tag") in VALID_ROLE_TAGS, "{} ({}).role_tag invalid: {!r}".format(prefix, nid, npc.get("role_tag")))
            uc = npc.get("unlock_condition")
            v.check(uc is None or (isinstance(uc, str) and len(uc.strip()) > 0),
                    "{} ({}).unlock_condition must be null or non-empty string".format(prefix, nid))
            notes = npc.get("notes")
            v.check(isinstance(notes, str) and len(notes.strip()) > 0, "{} ({}).notes must be non-empty string".format(prefix, nid))

    queen = npcs_by_id.get("queen_of_cards", {})
    v.check(queen.get("sublocation_id") == "balamb_town",
            "queen_of_cards.sublocation_id must be balamb_town")

    # Queen Quest
    queen_quest = world_doc.get("queen_quest")
    v.check(isinstance(queen_quest, list) and len(queen_quest) == 5, "queen_quest must contain strictly 5 steps")
    queen_sources = {}
    if isinstance(queen_quest, list):
        for qidx, q in enumerate(queen_quest):
            prefix = "queen_quest[{}]".format(qidx)
            v.check(q.get("step") == qidx + 1, "{}.step must be {}".format(prefix, qidx + 1))
            lose_id = q.get("lose_card_id")
            created_id = q.get("created_card_id")
            target_npc = q.get("target_npc_id")
            req_step = q.get("requires_step")
            v.check(type(lose_id) is int and 77 <= lose_id <= 109, "{}.lose_card_id must be rare card 77..=109".format(prefix))
            v.check(type(created_id) is int and 77 <= created_id <= 109, "{}.created_card_id must be rare card 77..=109".format(prefix))
            v.check(target_npc in npcs_by_id, "{}.target_npc_id unknown: {!r}".format(prefix, target_npc))
            v.check(req_step is None or (type(req_step) is int and 1 <= req_step < qidx + 1),
                    "{}.requires_step invalid: {!r}".format(prefix, req_step))
            queen_sources.setdefault(created_id, []).append("queen_quest:step{}".format(qidx + 1))

    # CC Group
    cc_group = world_doc.get("cc_group")
    v.check(isinstance(cc_group, list) and len(cc_group) == 8, "cc_group must contain strictly 8 entries")
    cc_sources = {}
    cc_npc_card_pairs = set()
    if isinstance(cc_group, list):
        for cidx, cc in enumerate(cc_group):
            prefix = "cc_group[{}]".format(cidx)
            v.check(cc.get("order") == cidx + 1, "{}.order must be {}".format(prefix, cidx + 1))
            v.check(isinstance(cc.get("rank"), str) and len(cc.get("rank")) > 0, "{}.rank must be non-empty".format(prefix))
            cnid = cc.get("npc_id")
            v.check(cnid in npcs_by_id, "{}.npc_id unknown: {!r}".format(prefix, cnid))
            v.check(type(cc.get("optional")) is bool, "{}.optional must be bool".format(prefix))
            rcid = cc.get("rare_card_id")
            if rcid is not None:
                v.check(type(rcid) is int and 77 <= rcid <= 109, "{}.rare_card_id must be rare 77..=109".format(prefix))
                cc_sources.setdefault(rcid, []).append("cc_group:{}".format(cnid))
                cc_npc_card_pairs.add((cnid, rcid))
                # Ensure linked NPC record agrees
                if cnid in npcs_by_id:
                    v.check(rcid in npcs_by_id[cnid]["rare_card_ids"],
                            "{}: linked NPC {!r} must include rare_card_id {}".format(prefix, cnid, rcid))

    # GF Trials
    gf_trials = world_doc.get("gf_trials")
    v.check(isinstance(gf_trials, list) and len(gf_trials) >= 1, "gf_trials must be a non-empty list")
    trial_sources = {}
    seen_trial_ids = set()
    if isinstance(gf_trials, list):
        for tidx, tr in enumerate(gf_trials):
            prefix = "gf_trials[{}]".format(tidx)
            tid = tr.get("id")
            v.check(isinstance(tid, str) and len(tid) > 0, "{}.id must be non-empty".format(prefix))
            v.check(tid not in seen_trial_ids, "Duplicate gf_trial id: {}".format(tid))
            seen_trial_ids.add(tid)
            v.check(tr.get("region_id") in regions_by_id, "{}.region_id unknown: {!r}".format(prefix, tr.get("region_id")))
            v.check(type(tr.get("min_seed_rank")) is int and tr.get("min_seed_rank") >= 1,
                    "{}.min_seed_rank must be int >= 1".format(prefix))
            v.check(tr.get("ai_tier") in VALID_AI_TIERS, "{}.ai_tier invalid: {!r}".format(prefix, tr.get("ai_tier")))
            rewards = tr.get("reward_card_ids")
            v.check(isinstance(rewards, list) and len(rewards) >= 1, "{}.reward_card_ids must be non-empty".format(prefix))
            if isinstance(rewards, list):
                for rcid in rewards:
                    v.check(type(rcid) is int and (rcid == 47 or 77 <= rcid <= 109),
                            "{}.reward_card_ids contains invalid special card id {!r}".format(prefix, rcid))
                    trial_sources.setdefault(rcid, []).append("gf_trial:{}".format(tid))

    # Provenance closure for all 33 rare cards (77..=109) + PuPu (47)
    special_ids = [47] + list(range(77, 110))
    for cid in special_ids:
        sources = []
        # NPC rare holders (excluding CC Group NPC already counted via cc_group)
        for nid in npc_rare_sources.get(cid, []):
            if (nid, cid) not in cc_npc_card_pairs:
                sources.append("npc:{}".format(nid))
        sources.extend(queen_sources.get(cid, []))
        sources.extend(cc_sources.get(cid, []))
        sources.extend(trial_sources.get(cid, []))

        v.check(
            len(sources) == 1,
            "Special card #{} ({}) must have exactly 1 canonical primary source, found {}: {}".format(
                cid, cards_by_id.get(cid, {}).get("name_en", "?"), len(sources), sources
            ),
        )

    return regions_by_id, sublocations_by_id, npcs_by_id


def check_locale_entry(section, key, entry, v, expected_en=None, short_form=None):
    prefix = "i18n.{}.{}".format(section, key)
    v.check(isinstance(entry, dict), "{} must be an object".format(prefix))
    if not isinstance(entry, dict):
        return
    v.check(set(entry.keys()) == set(REQUIRED_LOCALES), "{} must have exact locales {}".format(prefix, REQUIRED_LOCALES))
    requires_localization = section == "npc_notes" or (
        section == "ui" and (
            key in REQUIRED_V12_UI_KEYS or key in REQUIRED_V13_UI_KEYS or key in REQUIRED_V14_UI_KEYS
        )
    )
    template = UI_TEMPLATES.get(key) if section == "ui" else None
    for loc in REQUIRED_LOCALES:
        val = entry.get(loc)
        v.check(isinstance(val, str) and len(val.strip()) > 0, "{}.{} must be non-empty string".format(prefix, loc))
        if isinstance(val, str):
            v.check(val == val.strip(), "{}.{} has leading/trailing whitespace".format(prefix, loc))
            for pat in PLACEHOLDER_PATTERNS:
                v.check(not pat.search(val), "{}.{} contains placeholder text: {!r}".format(prefix, loc, val))
            # `en` is the ASCII reference column: no smart quotes, en dashes,
            # ellipsis or fullwidth punctuation may leak into it.
            if loc == "en":
                bad = [ch for ch in val if ord(ch) > 126]
                v.check(
                    not bad,
                    "{}.en must be pure ASCII, found non-ASCII {!r} (U+{})".format(
                        prefix, bad, ", U+".join("{:04X}".format(ord(c)) for c in bad)
                    ),
                )
            # CJK columns must use fullwidth punctuation, never ASCII `,;:!?`.
            # All-ASCII strings (banners such as `YOU WIN!`) are intentional.
            elif has_cjk(val) or requires_localization:
                bad = [ch for ch in ASCII_PUNCT_IN_CJK if ch in val]
                v.check(
                    not bad,
                    "{}.{} must use fullwidth CJK punctuation, found ASCII {}".format(prefix, loc, bad),
                )
            # A double space is always a typo in a translated label.
            v.check("  " not in val, "{}.{} contains a double space: {!r}".format(prefix, loc, val))
            if requires_localization:
                v.check(val.isprintable(), "{}.{} must contain only printable characters".format(prefix, loc))
                if loc != "en":
                    v.check(re.search(r"[\u3040-\u30ff\u3400-\u9fff]", val) is not None,
                            "{}.{} must contain localized CJK text".format(prefix, loc))
            if section == "npc_notes" and loc in ("zh-Hans", "zh-Hant"):
                v.check(len(val) <= 55, "{}.{} exceeds 55 characters".format(prefix, loc))
            if template is not None:
                v.check(sorted(re.findall(r"\{[^{}]*\}", val)) == sorted(template),
                        "{}.{} must contain exactly one {} placeholder".format(
                            prefix, loc, " and one ".join(template)))
            # Display-width ceiling keeps TUI panels from being blown out by a
            # single overlong translation.
            if section == "npc_notes":
                cap = NPC_NOTE_WIDTH[loc]
            elif short_form is None:
                cap = DATA_NAME_WIDTH
            else:
                cap = UI_SHORT_WIDTH[loc] if short_form else UI_LONG_WIDTH[loc]
            width = display_width(val)
            v.check(
                width <= cap,
                "{}.{} is {} cells wide (cap {}): {!r}".format(prefix, loc, width, cap, val),
            )
    # Every locale must agree on whether the sentence ends emphatically, so a
    # "You Win!" never becomes a flat "胜利" in one language.
    en = entry.get("en")
    en_mark = terminal_punctuation(en) if isinstance(en, str) else None
    for loc in REQUIRED_LOCALES:
        val = entry.get(loc)
        if loc == "en" or not isinstance(val, str):
            continue
        v.check(
            terminal_punctuation(val) == en_mark,
            "{}.{} terminal punctuation mismatch: en={!r} vs {!r}".format(
                prefix, loc, entry.get("en"), val
            ),
        )
    if expected_en is not None:
        v.check(
            entry.get("en") == expected_en,
            "{}.en mismatch: i18n={!r} vs data={!r}".format(prefix, entry.get("en"), expected_en),
        )


def validate_i18n(i18n_doc, cards_by_id, regions_by_id, sublocations_by_id, npcs_by_id, v):
    v.check(isinstance(i18n_doc, dict), "i18n.v1.json root must be an object")
    if not isinstance(i18n_doc, dict):
        return

    v.check(i18n_doc.get("schema_version") == 1, "i18n.v1.json schema_version must be 1")
    v.check(i18n_doc.get("locales") == REQUIRED_LOCALES, "i18n.v1.json locales must be {}".format(REQUIRED_LOCALES))

    # 1. Cards (all 110)
    cards_t = i18n_doc.get("cards")
    v.check(isinstance(cards_t, dict), "i18n.cards must be an object")
    if isinstance(cards_t, dict):
        expected_keys = {str(i) for i in range(110)}
        v.check(set(cards_t.keys()) == expected_keys,
                "i18n.cards key mismatch: missing={}, extra={}".format(
                    sorted(expected_keys - set(cards_t.keys())),
                    sorted(set(cards_t.keys()) - expected_keys),
                ))
        for cid in range(110):
            k = str(cid)
            if k in cards_t:
                exp_en = cards_by_id[cid]["name_en"] if cid in cards_by_id else None
                check_locale_entry("cards", k, cards_t[k], v, expected_en=exp_en)

    # 2. Regions (all 8)
    regions_t = i18n_doc.get("regions")
    v.check(isinstance(regions_t, dict), "i18n.regions must be an object")
    if isinstance(regions_t, dict):
        exp_reg = set(regions_by_id.keys())
        v.check(set(regions_t.keys()) == exp_reg,
                "i18n.regions mismatch: missing={}, extra={}".format(
                    sorted(exp_reg - set(regions_t.keys())),
                    sorted(set(regions_t.keys()) - exp_reg),
                ))
        for rid, entry in regions_t.items():
            check_locale_entry("regions", rid, entry, v)

    # 3. Sublocations (all)
    subs_t = i18n_doc.get("sublocations")
    v.check(isinstance(subs_t, dict), "i18n.sublocations must be an object")
    if isinstance(subs_t, dict):
        exp_sub = set(sublocations_by_id.keys())
        v.check(set(subs_t.keys()) == exp_sub,
                "i18n.sublocations mismatch: missing={}, extra={}".format(
                    sorted(exp_sub - set(subs_t.keys())),
                    sorted(set(subs_t.keys()) - exp_sub),
                ))
        for sid, entry in subs_t.items():
            exp_en = sublocations_by_id[sid]["name_en"] if sid in sublocations_by_id else None
            check_locale_entry("sublocations", sid, entry, v, expected_en=exp_en)

    # 4. NPCs (all)
    npcs_t = i18n_doc.get("npcs")
    v.check(isinstance(npcs_t, dict), "i18n.npcs must be an object")
    if isinstance(npcs_t, dict):
        exp_npcs = set(npcs_by_id.keys())
        v.check(set(npcs_t.keys()) == exp_npcs,
                "i18n.npcs mismatch: missing={}, extra={}".format(
                    sorted(exp_npcs - set(npcs_t.keys())),
                    sorted(set(npcs_t.keys()) - exp_npcs),
                ))
        for nid, entry in npcs_t.items():
            exp_en = npcs_by_id[nid]["name_en"] if nid in npcs_by_id else None
            check_locale_entry("npcs", nid, entry, v, expected_en=exp_en)

    notes_t = i18n_doc.get("npc_notes")
    v.check(isinstance(notes_t, dict), "i18n.npc_notes must be an object")
    if isinstance(notes_t, dict):
        exp_npcs = set(npcs_by_id)
        v.check(set(notes_t) == exp_npcs,
                "i18n.npc_notes mismatch: missing={}, extra={}".format(
                    sorted(exp_npcs - set(notes_t)), sorted(set(notes_t) - exp_npcs)))
        for nid, entry in notes_t.items():
            exp_en = npcs_by_id[nid]["notes"] if nid in npcs_by_id else None
            check_locale_entry("npc_notes", nid, entry, v, expected_en=exp_en)

    # 5. Rules (7 special rules + 4 trade rules + none)
    rules_t = i18n_doc.get("rules")
    v.check(isinstance(rules_t, dict), "i18n.rules must be an object")
    required_rules = VALID_RULES | VALID_TRADE_RULES
    if isinstance(rules_t, dict):
        missing_rules = required_rules - set(rules_t.keys())
        v.check(len(missing_rules) == 0, "i18n.rules missing required rule keys: {}".format(sorted(missing_rules)))
        for rk, entry in rules_t.items():
            check_locale_entry("rules", rk, entry, v)
        same = rules_t.get("same")
        if isinstance(same, dict):
            for loc in ("zh-Hans", "zh-Hant"):
                v.check(same.get(loc) == "\u76f8\u540c",
                        "i18n.rules.same.{} must be 相同".format(loc))

    # 6. Core UI strings
    misplaced_keys = REQUIRED_V14_UI_KEYS & set(i18n_doc)
    v.check(not misplaced_keys,
            "i18n.v1.json contains v1.4.0 keys outside ui: {}".format(sorted(misplaced_keys)))
    ui_t = i18n_doc.get("ui")
    v.check(
        isinstance(ui_t, dict) and len(ui_t) >= MIN_UI_KEYS,
        "i18n.ui must contain at least {} entries (found {})".format(
            MIN_UI_KEYS, len(ui_t) if isinstance(ui_t, dict) else 0
        ),
    )
    if isinstance(ui_t, dict):
        for uk, entry in ui_t.items():
            v.check(
                I18N_UI_KEY_RE.match(uk) is not None,
                "i18n.ui key {!r} must match '<namespace>.<snake_case_key>'".format(uk),
            )
            short = not any(uk.endswith(suffix) for suffix in LONG_FORM_KEY_SUFFIXES)
            if uk in REQUIRED_V12_UI_KEYS and uk.endswith(V12_LONG_FORM_SUFFIXES):
                short = False
            check_locale_entry("ui", uk, entry, v, short_form=short)

        # 6a. Contractual namespaces must all be present.
        present_ns = {uk.split(".", 1)[0] for uk in ui_t if "." in uk}
        missing_ns = REQUIRED_UI_NAMESPACES - present_ns
        v.check(
            not missing_ns,
            "i18n.ui missing required namespaces: {}".format(sorted(missing_ns)),
        )
        unknown_ns = present_ns - REQUIRED_UI_NAMESPACES
        v.check(
            not unknown_ns,
            "i18n.ui has undeclared namespaces (add them to REQUIRED_UI_NAMESPACES): {}".format(
                sorted(unknown_ns)
            ),
        )

        # 6b. Per-namespace volume guards.
        ns_counts = {}
        for uk in ui_t:
            ns = uk.split(".", 1)[0]
            ns_counts[ns] = ns_counts.get(ns, 0) + 1
        for ns, minimum in MIN_FEATURE_NAMESPACE_KEYS.items():
            v.check(
                ns_counts.get(ns, 0) >= minimum,
                "i18n.ui namespace '{}' needs >= {} keys, found {}".format(
                    ns, minimum, ns_counts.get(ns, 0)
                ),
            )

        # 6c. Engine-facing key sets must stay in sync with the Rust enums.
        for key in sorted(REQUIRED_WORKSHOP_ISSUE_KEYS):
            v.check(key in ui_t, "i18n.ui missing workshop issue label {!r}".format(key))
        for key in sorted(REQUIRED_META_PRESET_KEYS):
            v.check(key in ui_t, "i18n.ui missing meta preset label {!r}".format(key))
        for key in sorted(REQUIRED_V11_MENU_KEYS):
            v.check(key in ui_t, "i18n.ui missing v1.1.0 menu label {!r}".format(key))
        for key in sorted(REQUIRED_V12_UI_KEYS):
            v.check(key in ui_t, "i18n.ui missing v1.2.0 label {!r}".format(key))
        for key in sorted(REQUIRED_V13_UI_KEYS):
            v.check(key in ui_t, "i18n.ui missing v1.3.0 label {!r}".format(key))
        for key in sorted(REQUIRED_V14_UI_KEYS):
            v.check(key in ui_t, "i18n.ui missing v1.4.0 label {!r}".format(key))

        # 6d. Aggregate statistics for the pass report.
        v.stats["ui_namespaces"] = len(ns_counts)

    # 7. Cross-locale duplication inside one namespace is almost always a
    #    copy-paste slip, but shared short labels (Bronze/Silver/Gold medals vs
    #    tiers) are legitimate, so only flag long-form copy.
    for loc in REQUIRED_LOCALES:
        seen = {}
        for section in ("ui",):
            section_map = i18n_doc.get(section) or {}
            for uk, entry in section_map.items():
                if not isinstance(entry, dict):
                    continue
                text = entry.get(loc)
                if not isinstance(text, str) or len(text) < 24:
                    continue
                slot = (section, uk.split(".", 1)[0], text)
                if slot in seen:
                    v.check(
                        False,
                        "i18n.{} [{}] {!r} duplicates {!r}".format(
                            section, loc, text, seen[slot]
                        ),
                    )
                else:
                    seen[slot] = uk


def validate_tree(repo_root):
    """Validate the datasets under `repo_root`; returns the collector."""
    cards_path = os.path.join(repo_root, "assets", "data", "cards.v1.json")
    world_path = os.path.join(repo_root, "assets", "data", "world.v1.json")
    i18n_path = os.path.join(repo_root, "assets", "i18n", "i18n.v1.json")

    v = ValidationCollector()
    cards_doc = load_json(cards_path, v)
    world_doc = load_json(world_path, v)
    i18n_doc = load_json(i18n_path, v)

    cards_by_id = validate_cards(cards_doc, v) if cards_doc is not None else {}
    regions_by_id, sublocations_by_id, npcs_by_id = (
        validate_world(world_doc, cards_by_id, v) if world_doc is not None else ({}, {}, {})
    )
    if i18n_doc is not None:
        validate_i18n(i18n_doc, cards_by_id, regions_by_id, sublocations_by_id, npcs_by_id, v)
    v.cards_by_id = cards_by_id
    v.regions_by_id = regions_by_id
    v.sublocations_by_id = sublocations_by_id
    v.npcs_by_id = npcs_by_id
    v.i18n_doc = i18n_doc
    v.cards_doc = cards_doc
    v.world_doc = world_doc
    return v


SELF_TEST_MUTATIONS = (
    (
        "missing workshop issue label",
        lambda ui: ui.pop("workshop.issue_empty_title"),
        "workshop issue label",
    ),
    (
        "missing meta preset label",
        lambda ui: ui.pop("meta.preset_open_elemental"),
        "meta preset label",
    ),
    (
        "non-ascii in en column",
        lambda ui: ui["gallery.title"].__setitem__("en", u"Pixel Gallery\u2026"),
        "must be pure ASCII",
    ),
    (
        "ascii bang inside cjk",
        lambda ui: ui["daily.title"].__setitem__("zh-Hans", u"\u6bcf\u65e5! \u6311\u6218"),
        "must use fullwidth CJK punctuation",
    ),
    (
        "double space",
        lambda ui: ui["arena.title"].__setitem__("en", "Engine  Arena"),
        "double space",
    ),
    (
        "terminal punctuation mismatch",
        lambda ui: ui["match.you_win"].__setitem__("zh-Hans", u"\u80dc\u5229"),
        "terminal punctuation mismatch",
    ),
    (
        "overlong short label",
        lambda ui: ui["daily.title"].__setitem__("en", "D" * 200),
        "cells wide (cap",
    ),
    (
        "undersized feature namespace",
        lambda ui: [ui.pop(k) for k in (
            "arena.command", "arena.movetime", "arena.score_rate",
            "arena.elo_diff", "arena.running")],
        "namespace 'arena' needs",
    ),
    (
        "duplicate long-form copy",
        lambda ui: ui["arena.handshake_failed"].update(ui["arena.spawn_failed"]),
        "duplicates",
    ),
    (
        "missing v1.2.0 menu label",
        lambda ui: ui.pop("menu.exchange"),
        "missing v1.2.0 label 'menu.exchange'",
    ),
    (
        "missing expedition reward label",
        lambda ui: ui.pop("draft.reward_abolish"),
        "missing v1.2.0 label 'draft.reward_abolish'",
    ),
    (
        "missing default card back",
        lambda ui: ui.pop("exchange.default"),
        "missing v1.2.0 label 'exchange.default'",
    ),
    (
        "missing card-back description",
        lambda ui: ui.pop("exchange.card_back_griever_description"),
        "missing v1.2.0 label 'exchange.card_back_griever_description'",
    ),
    (
        "missing Queen Radar label",
        lambda ui: ui.pop("exchange.queen_radar"),
        "missing v1.2.0 label 'exchange.queen_radar'",
    ),
    (
        "missing Rule Survey Ticket label",
        lambda ui: ui.pop("exchange.rule_survey_ticket"),
        "missing v1.2.0 label 'exchange.rule_survey_ticket'",
    ),
    (
        "missing coach grade label",
        lambda ui: ui.pop("coach.grade_blunder"),
        "missing v1.2.0 label 'coach.grade_blunder'",
    ),
    (
        "missing workshop verification label",
        lambda ui: ui.pop("workshop.verify_best_move"),
        "missing v1.2.0 label 'workshop.verify_best_move'",
    ),
    (
        "missing draft round placeholder",
        lambda ui: ui["draft.round"].__setitem__("en", "Choose 1 of 3"),
        "draft.round.en must contain exactly one {round} placeholder",
    ),
    (
        "wrong draft region progress placeholder",
        lambda ui: ui["draft.region_progress"].__setitem__("en", "Regions Cleared {round}/8"),
        "draft.region_progress.en must contain exactly one {cleared} placeholder",
    ),
    (
        "missing v1.2.0 locale",
        lambda ui: ui["exchange.card_back_chocobo"].pop("ja"),
        "exchange.card_back_chocobo must have exact locales",
    ),
    (
        "empty v1.2.0 locale",
        lambda ui: ui["coach.grade_good"].__setitem__("zh-Hans", ""),
        "coach.grade_good.zh-Hans must be non-empty",
    ),
    (
        "non-ASCII English expedition label",
        lambda ui: ui["draft.title"].__setitem__("en", "Draft Expedition\u2026"),
        "draft.title.en must be pure ASCII",
    ),
    (
        "ASCII punctuation in exchange note",
        lambda ui: ui["exchange.protection_note"].__setitem__("zh-Hans", "\u4fdd\u7559\u5361\u724c,\u4fdd\u62a4\u7a00\u6709\u5361"),
        "exchange.protection_note.zh-Hans must use fullwidth CJK punctuation",
    ),
    (
        "untranslated coach grade",
        lambda ui: ui["coach.grade_good"].__setitem__("zh-Hant", "Good"),
        "coach.grade_good.zh-Hant must contain localized CJK text",
    ),
    (
        "non-printable v1.2.0 label",
        lambda ui: ui["coach.title"].__setitem__("en", "Replay\nCoach"),
        "coach.title.en must contain only printable characters",
    ),
    (
        "overlong coach label",
        lambda ui: ui["coach.title"].__setitem__("en", "C" * 61),
        "coach.title.en is 61 cells wide (cap 60)",
    ),
    (
        "overlong exchange description",
        lambda ui: ui["exchange.card_back_seed_description"].__setitem__("en", "C" * 81),
        "exchange.card_back_seed_description.en is 81 cells wide (cap 80)",
    ),
    (
        "missing v1.3.0 locale",
        lambda ui: ui["gallery.portraits_tab"].pop("ja"),
        "gallery.portraits_tab must have exact locales",
    ),
    (
        "empty v1.3.0 locale",
        lambda ui: ui["settings.audio_test"].__setitem__("ja", ""),
        "settings.audio_test.ja must be non-empty",
    ),
    (
        "non-ASCII English art mode",
        lambda ui: ui["settings.art_mode_original"].__setitem__("en", "Original\u2013Only"),
        "settings.art_mode_original.en must be pure ASCII",
    ),
    (
        "ASCII punctuation in draft mode",
        lambda ui: ui["draft.mode_standard"].__setitem__("zh-Hans", "\u6807\u51c6,\u53ef\u91cd\u6574"),
        "draft.mode_standard.zh-Hans must use fullwidth CJK punctuation",
    ),
    (
        "untranslated portrait badge",
        lambda ui: ui["portrait.badge_core_npc"].__setitem__("zh-Hant", "Core NPC Portrait"),
        "portrait.badge_core_npc.zh-Hant must contain localized CJK text",
    ),
    (
        "non-printable audio label",
        lambda ui: ui["settings.audio_enabled"].__setitem__("en", "Chip\nSound Effects"),
        "settings.audio_enabled.en must contain only printable characters",
    ),
    (
        "overlong audio setting",
        lambda ui: ui["settings.audio_volume"].__setitem__("en", "V" * 61),
        "settings.audio_volume.en is 61 cells wide (cap 60)",
    ),
    (
        "missing v1.4.0 locale",
        lambda ui: ui["chronicle.title"].pop("ja"),
        "chronicle.title must have exact locales",
    ),
    (
        "empty v1.4.0 locale",
        lambda ui: ui["tournament.start"].__setitem__("zh-Hans", ""),
        "tournament.start.zh-Hans must be non-empty",
    ),
    (
        "non-ASCII English tournament label",
        lambda ui: ui["tournament.title"].__setitem__("en", "SeeD Cup\u2026"),
        "tournament.title.en must be pure ASCII",
    ),
    (
        "ASCII punctuation in practice label",
        lambda ui: ui["practice.preview_score"].__setitem__("ja", "\u30b9\u30b3\u30a2:"),
        "practice.preview_score.ja must use fullwidth CJK punctuation",
    ),
    (
        "untranslated chronicle label",
        lambda ui: ui["chronicle.tab_timeline"].__setitem__("zh-Hant", "Rare Card Timeline"),
        "chronicle.tab_timeline.zh-Hant must contain localized CJK text",
    ),
    (
        "overlong chronicle label",
        lambda ui: ui["chronicle.col_card"].__setitem__("en", "C" * 61),
        "chronicle.col_card.en is 61 cells wide (cap 60)",
    ),
    (
        "duplicate simulated winner placeholder",
        lambda ui: ui["tournament.sim_result"].__setitem__("en", "{winner} defeated {loser} and {winner}"),
        "tournament.sim_result.en must contain exactly one {winner} and one {loser} placeholder",
    ),
) + tuple(
    (
        "missing frozen v1.3.0 label " + key,
        lambda ui, key=key: ui.pop(key),
        "missing v1.3.0 label {!r}".format(key),
    )
    for key in sorted(REQUIRED_V13_UI_KEYS)
) + tuple(
    (
        "missing frozen v1.4.0 label " + key,
        lambda ui, key=key: ui.pop(key),
        "missing v1.4.0 label {!r}".format(key),
    )
    for key in sorted(REQUIRED_V14_UI_KEYS)
) + tuple(
    (
        "missing {} in {}.{}".format(marker, key, loc),
        lambda ui, key=key, loc=loc, marker=marker: ui[key].__setitem__(
            loc, ui[key][loc].replace(marker, "0")
        ),
        "{}.{} must contain exactly one {} placeholder".format(
            key, loc, " and one ".join(UI_TEMPLATES[key])),
    )
    for key in sorted(REQUIRED_V14_UI_KEYS & set(UI_TEMPLATES))
    for loc in REQUIRED_LOCALES
    for marker in UI_TEMPLATES[key]
)

DOCUMENT_SELF_TEST_MUTATIONS = (
    (
        "v1.4.0 label misplaced at root",
        lambda doc: doc.__setitem__("menu.tournament", doc["ui"].pop("menu.tournament")),
        "contains v1.4.0 keys outside ui: ['menu.tournament']",
    ),
    (
        "duplicate v1.4.0 label at root",
        lambda doc: doc.__setitem__("menu.chronicle", doc["ui"]["menu.chronicle"]),
        "contains v1.4.0 keys outside ui: ['menu.chronicle']",
    ),
    (
        "missing npc_notes section",
        lambda doc: doc.pop("npc_notes"),
        "i18n.npc_notes must be an object",
    ),
    (
        "missing NPC note",
        lambda doc: doc["npc_notes"].pop("queen_of_cards"),
        "i18n.npc_notes mismatch: missing=",
    ),
    (
        "extra NPC note",
        lambda doc: doc["npc_notes"].__setitem__("unknown_npc", doc["npc_notes"]["queen_of_cards"]),
        "extra=['unknown_npc']",
    ),
    (
        "missing NPC note locale",
        lambda doc: doc["npc_notes"]["queen_of_cards"].pop("ja"),
        "i18n.npc_notes.queen_of_cards must have exact locales",
    ),
    (
        "empty NPC note",
        lambda doc: doc["npc_notes"]["queen_of_cards"].__setitem__("en", ""),
        "i18n.npc_notes.queen_of_cards.en must be non-empty",
    ),
    (
        "non-ascii English NPC note",
        lambda doc: doc["npc_notes"]["queen_of_cards"].__setitem__("en", "Balamb\u2026"),
        "i18n.npc_notes.queen_of_cards.en must be pure ASCII",
    ),
    (
        "ascii punctuation in localized NPC note",
        lambda doc: doc["npc_notes"]["queen_of_cards"].__setitem__("ja", "\u30d0\u30e9\u30e0:"),
        "i18n.npc_notes.queen_of_cards.ja must use fullwidth CJK punctuation",
    ),
    (
        "untranslated NPC note",
        lambda doc: doc["npc_notes"]["queen_of_cards"].__setitem__("zh-Hant", "Starts at Balamb Station."),
        "i18n.npc_notes.queen_of_cards.zh-Hant must contain localized CJK text",
    ),
    (
        "stale English NPC note",
        lambda doc: doc["npc_notes"]["queen_of_cards"].__setitem__("en", "Starts elsewhere."),
        "i18n.npc_notes.queen_of_cards.en mismatch",
    ),
    (
        "overlong NPC note",
        lambda doc: doc["npc_notes"]["queen_of_cards"].__setitem__("zh-Hans", "\u5361" * 56),
        "i18n.npc_notes.queen_of_cards.zh-Hans exceeds 55 characters",
    ),
    (
        "wrong Chinese Same term",
        lambda doc: doc["rules"]["same"].__setitem__("zh-Hant", "\u540c\u6578"),
        "i18n.rules.same.zh-Hant must be",
    ),
    (
        "missing no-trade rule",
        lambda doc: doc["rules"].pop("none"),
        "i18n.rules missing required rule keys",
    ),
)


def _run_self_test(repo_root):
    """Inject one defect per case into a temp tree; every case must be rejected."""
    import shutil
    import tempfile

    tree = tempfile.mkdtemp(prefix="ttt_validate_selftest_")
    failures = []
    try:
        for sub in ("assets/data", "assets/i18n"):
            os.makedirs(os.path.join(tree, *sub.split("/")))
        for rel in ("assets/data/cards.v1.json", "assets/data/world.v1.json"):
            shutil.copyfile(os.path.join(repo_root, rel), os.path.join(tree, rel))
        pristine = os.path.join(repo_root, "assets", "i18n", "i18n.v1.json")
        with open(pristine, "r", encoding="utf-8") as fh:
            base_text = fh.read()

        def load_json_ordered(text):
            import collections
            return json.loads(text, object_pairs_hook=collections.OrderedDict)

        def write_i18n(text):
            with open(os.path.join(tree, "assets", "i18n", "i18n.v1.json"),
                      "w", encoding="utf-8", newline="\n") as fh:
                fh.write(text)

        # Baseline: the pristine copy must pass, otherwise the harness lies.
        write_i18n(base_text)
        baseline = validate_tree(tree)
        if baseline.errors:
            failures.append("pristine tree should pass, got: {}".format(baseline.errors[:3]))

        def check_mutation(name, expect):
            v = validate_tree(tree)
            matched = any(expect in err for err in v.errors)
            if not matched:
                failures.append(
                    "{}: expected an error containing {!r}, got {}".format(
                        name, expect, v.errors[:3] if v.errors else "no errors"
                    )
                )
            print("  [{}] {}".format("ok" if matched else "FAIL", name))

        for name, mutate, expect in SELF_TEST_MUTATIONS:
            doc = load_json_ordered(base_text)
            mutate(doc["ui"])
            write_i18n(json.dumps(doc, indent=2, ensure_ascii=False) + "\n")
            check_mutation(name, expect)

        for name, mutate, expect in DOCUMENT_SELF_TEST_MUTATIONS:
            doc = load_json_ordered(base_text)
            mutate(doc)
            write_i18n(json.dumps(doc, indent=2, ensure_ascii=False) + "\n")
            check_mutation(name, expect)

        write_i18n(base_text)
        world_path = os.path.join(tree, "assets", "data", "world.v1.json")
        with open(world_path, "r", encoding="utf-8") as fh:
            world = json.load(fh)
        queen = next(npc for npc in world["npcs"] if npc["id"] == "queen_of_cards")
        queen["sublocation_id"] = "balamb_garden"
        with open(world_path, "w", encoding="utf-8", newline="\n") as fh:
            json.dump(world, fh, ensure_ascii=False, indent=2)
        check_mutation("wrong Queen of Cards initial sublocation",
                       "queen_of_cards.sublocation_id must be balamb_town")
    finally:
        shutil.rmtree(tree, ignore_errors=True)

    total = len(SELF_TEST_MUTATIONS) + len(DOCUMENT_SELF_TEST_MUTATIONS) + 2
    if failures:
        for f in failures:
            print("  [FAIL] {}".format(f))
        print("validate_data.py --self-test FAILED ({} problems)".format(len(failures)))
        return 1
    print("validate_data.py --self-test PASSED: {} cases".format(total))
    return 0


def main():
    script_dir = os.path.dirname(os.path.abspath(__file__))
    repo_root = os.path.abspath(os.path.join(script_dir, os.pardir))
    if "--self-test" in sys.argv[1:]:
        return _run_self_test(repo_root)

    v = validate_tree(repo_root)
    cards_doc = v.cards_doc
    world_doc = v.world_doc
    i18n_doc = v.i18n_doc
    cards_by_id = v.cards_by_id
    regions_by_id = v.regions_by_id
    sublocations_by_id = v.sublocations_by_id
    npcs_by_id = v.npcs_by_id
    if cards_doc is None or world_doc is None or i18n_doc is None:
        print("VALIDATION FAILED: could not load one or more datasets")
        for err in v.errors:
            print("  [FAIL] {}".format(err))
        return 1

    if v.errors:
        print("VALIDATION FAILED with {} error(s):".format(len(v.errors)))
        for err in v.errors:
            print("  [FAIL] {}".format(err))
        return 1

    total_i18n_keys = sum(
        len(i18n_doc[sec]) for sec in ("cards", "regions", "sublocations", "npcs", "npc_notes", "rules", "ui")
    )
    print("VALIDATION PASSED (exit 0)")
    print("  cards.v1.json : {} cards (Lv1-10 x 11), 33 rare singletons, PuPu (#47) flagged".format(len(cards_by_id)))
    print("  world.v1.json : {} regions, {} sublocations, {} NPCs, {} queen steps, {} CC entries, {} GF trials".format(
        len(regions_by_id),
        len(sublocations_by_id),
        len(npcs_by_id),
        len(world_doc["queen_quest"]),
        len(world_doc["cc_group"]),
        len(world_doc["gf_trials"]),
    ))
    print("  i18n.v1.json  : {} keys x 4 locales = {} strings (100% non-empty)".format(
        total_i18n_keys, total_i18n_keys * 4
    ))
    print("  i18n.ui       : {} keys across {} namespaces ({} v1.2.0 + {} v1.3.0 + {} v1.4.0 frozen keys)".format(
        len(i18n_doc["ui"]), v.stats.get("ui_namespaces", 0),
        len(REQUIRED_V12_UI_KEYS), len(REQUIRED_V13_UI_KEYS), len(REQUIRED_V14_UI_KEYS)
    ))
    return 0


if __name__ == "__main__":
    sys.exit(main())
