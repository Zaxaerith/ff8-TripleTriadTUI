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


class ValidationCollector(object):
    def __init__(self):
        self.errors = []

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
    v.check(isinstance(npcs, list) and len(npcs) >= 70, "world.v1.json must contain >= 70 canonical NPCs (ADR-013)")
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


def check_locale_entry(section, key, entry, v, expected_en=None):
    prefix = "i18n.{}.{}".format(section, key)
    v.check(isinstance(entry, dict), "{} must be an object".format(prefix))
    if not isinstance(entry, dict):
        return
    v.check(set(entry.keys()) == set(REQUIRED_LOCALES), "{} must have exact locales {}".format(prefix, REQUIRED_LOCALES))
    for loc in REQUIRED_LOCALES:
        val = entry.get(loc)
        v.check(isinstance(val, str) and len(val.strip()) > 0, "{}.{} must be non-empty string".format(prefix, loc))
        if isinstance(val, str):
            v.check(val == val.strip(), "{}.{} has leading/trailing whitespace".format(prefix, loc))
            for pat in PLACEHOLDER_PATTERNS:
                v.check(not pat.search(val), "{}.{} contains placeholder text: {!r}".format(prefix, loc, val))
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

    # 5. Rules (7 special rules + 4 trade rules + none)
    rules_t = i18n_doc.get("rules")
    v.check(isinstance(rules_t, dict), "i18n.rules must be an object")
    required_rules = VALID_RULES | {"one", "diff", "direct", "all"}
    if isinstance(rules_t, dict):
        missing_rules = required_rules - set(rules_t.keys())
        v.check(len(missing_rules) == 0, "i18n.rules missing required rule keys: {}".format(sorted(missing_rules)))
        for rk, entry in rules_t.items():
            check_locale_entry("rules", rk, entry, v)

    # 6. Core UI strings
    ui_t = i18n_doc.get("ui")
    v.check(isinstance(ui_t, dict) and len(ui_t) >= 20, "i18n.ui must contain at least 20 core UI entries")
    if isinstance(ui_t, dict):
        for uk, entry in ui_t.items():
            check_locale_entry("ui", uk, entry, v)


def main():
    script_dir = os.path.dirname(os.path.abspath(__file__))
    repo_root = os.path.abspath(os.path.join(script_dir, os.pardir))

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

    if v.errors:
        print("VALIDATION FAILED with {} error(s):".format(len(v.errors)))
        for err in v.errors:
            print("  [FAIL] {}".format(err))
        return 1

    total_i18n_keys = sum(
        len(i18n_doc[sec]) for sec in ("cards", "regions", "sublocations", "npcs", "rules", "ui")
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
    return 0


if __name__ == "__main__":
    sys.exit(main())
