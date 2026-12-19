// SPDX-License-Identifier: GPL-3.0-only
//! Single-source-of-truth canonical data facade (`data.rs`) powered directly by
//! `ttt_core::{CardCatalog::canonical(), WorldCatalog::canonical(), I18nTable::canonical()}`.
//!
//! Eliminates all duplicate JSON parsing inside `ttt-tui` while providing localized
//! labels for cards, regions, sublocations, NPCs, rules, trade rules, trials, and `RareHolder`s.

use ttt_ai::AiDifficulty;
use ttt_core::{
    AiTier, CARD_COUNT, CardCatalog, CardCategory, CardDef, CardId, I18nTable, Locale, Mulberry32,
    NPC_DOLLET_ARTIST_SON, NPC_QUEEN_OF_CARDS, RareHolder, RegionId, RuleFlags, RuleProfile,
    TradeRule, WorldCatalog, pick4,
};

/// Canonical FFVIII regional rule preset for Quick Match setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionPreset {
    pub id: RegionId,
    pub rules: RuleFlags,
    pub trade_rule: TradeRule,
}

pub const REGION_PRESETS: [RegionPreset; 8] = [
    RegionPreset {
        id: RegionId::Balamb,
        rules: RuleFlags(RuleFlags::OPEN),
        trade_rule: TradeRule::One,
    },
    RegionPreset {
        id: RegionId::Galbadia,
        rules: RuleFlags(RuleFlags::SAME),
        trade_rule: TradeRule::One,
    },
    RegionPreset {
        id: RegionId::Dollet,
        rules: RuleFlags(RuleFlags::RANDOM | RuleFlags::ELEMENTAL),
        trade_rule: TradeRule::One,
    },
    RegionPreset {
        id: RegionId::Fh,
        rules: RuleFlags(RuleFlags::SUDDEN_DEATH | RuleFlags::ELEMENTAL),
        trade_rule: TradeRule::One,
    },
    RegionPreset {
        id: RegionId::Trabia,
        rules: RuleFlags(RuleFlags::RANDOM | RuleFlags::PLUS),
        trade_rule: TradeRule::One,
    },
    RegionPreset {
        id: RegionId::Centra,
        rules: RuleFlags(RuleFlags::SAME | RuleFlags::PLUS | RuleFlags::RANDOM),
        trade_rule: TradeRule::One,
    },
    RegionPreset {
        id: RegionId::Esthar,
        rules: RuleFlags(RuleFlags::ELEMENTAL | RuleFlags::SAME_WALL),
        trade_rule: TradeRule::One,
    },
    RegionPreset {
        id: RegionId::Lunar,
        rules: RuleFlags(
            RuleFlags::OPEN
                | RuleFlags::SAME
                | RuleFlags::PLUS
                | RuleFlags::RANDOM
                | RuleFlags::SUDDEN_DEATH
                | RuleFlags::SAME_WALL
                | RuleFlags::ELEMENTAL,
        ),
        trade_rule: TradeRule::One,
    },
];

/// Zero-copy canonical facade referencing `ttt-core`'s validated static tables.
#[derive(Debug, Clone, Copy)]
pub struct GameData {
    pub catalog: &'static CardCatalog,
    pub world: &'static WorldCatalog,
    pub i18n: &'static I18nTable,
}

impl GameData {
    pub fn load_embedded() -> Self {
        Self {
            catalog: CardCatalog::canonical(),
            world: WorldCatalog::canonical(),
            i18n: I18nTable::canonical(),
        }
    }

    #[inline]
    pub fn card(&self, id: CardId) -> &'static CardDef {
        self.catalog.card(id)
    }

    #[inline]
    pub fn card_name(&self, id: CardId, locale: Locale) -> &'static str {
        self.i18n.card_name(id, locale)
    }

    #[inline]
    pub fn region_name(&self, region: RegionId, locale: Locale) -> &'static str {
        self.i18n.region_name(region.as_str(), locale)
    }

    #[inline]
    pub fn sublocation_name<'a>(&self, subloc_id: &'a str, locale: Locale) -> &'a str {
        self.i18n.sublocation_name(subloc_id, locale)
    }

    #[inline]
    pub fn npc_name<'a>(&self, npc_id: &'a str, locale: Locale) -> &'a str {
        self.i18n.npc_name(npc_id, locale)
    }

    /// Human-readable 4-language status label for any rare/singleton card's current worldwide holder.
    pub fn format_rare_holder(&self, holder: &RareHolder, locale: Locale) -> String {
        match holder {
            RareHolder::Player => pick4(
                locale,
                "持有 (玩家)",
                "持有 (玩家)",
                "Owned (Player)",
                "所持中 (プレイヤー)",
            )
            .to_string(),
            RareHolder::Npc(npc_id) => {
                let npc = self.npc_name(npc_id, locale);
                if let Some(def) = self.world.npc(npc_id) {
                    let reg = self.region_name(def.region_id, locale);
                    format!("[{reg} · {npc}]")
                } else {
                    format!("[{npc}]")
                }
            }
            RareHolder::QueenOfCards => {
                let q = self.npc_name(NPC_QUEEN_OF_CARDS, locale);
                format!("[♛ {q}]")
            }
            RareHolder::DolletArtistSon => {
                let reg = self.region_name(RegionId::Dollet, locale);
                let son = self.npc_name(NPC_DOLLET_ARTIST_SON, locale);
                format!("[{reg} · {son}]")
            }
            RareHolder::TrialLocked(trial_id) => {
                let name = trial_display_name(trial_id, locale);
                let tag = pick4(locale, "试炼", "試煉", "Trial", "試練");
                format!("[{tag}: {name}]")
            }
            RareHolder::LostToNpc(npc_id) => {
                let npc = self.npc_name(npc_id, locale);
                let tag = pick4(locale, "遗失于", "遺失於", "Lost to", "奪われた:");
                format!("[{tag} {npc}]")
            }
        }
    }

    /// Generate a balanced 5-card hand from `min_level..=max_level` (unique IDs).
    pub fn draw_tier_hand(&self, min_level: u8, max_level: u8, seed: u32) -> [CardId; 5] {
        let mut rng = Mulberry32::new(seed.max(1));
        let mut pool: Vec<CardId> = self
            .catalog
            .cards()
            .iter()
            .filter(|c| c.level >= min_level && c.level <= max_level)
            .map(|c| c.id)
            .collect();
        if pool.len() < 5 {
            pool = (0..CARD_COUNT as u8).collect();
        }
        let mut hand = [0u8; 5];
        for slot in &mut hand {
            let idx = rng.gen_range_usize(pool.len());
            *slot = pool.swap_remove(idx);
        }
        hand
    }

    /// Generate a fair opponent 5-card hand matching the average level of `player_hand`.
    pub fn draw_matched_opponent_hand(&self, player_hand: [CardId; 5], seed: u32) -> [CardId; 5] {
        let sum_lvl: u16 = player_hand
            .iter()
            .map(|&id| u16::from(self.card(id).level))
            .sum();
        let avg = ((sum_lvl + 2) / 5).clamp(1, 10) as u8;
        let min_lvl = avg.saturating_sub(1).max(1);
        let max_lvl = (avg + 1).min(10);

        let mut rng = Mulberry32::new(seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
        let mut pool: Vec<CardId> = self
            .catalog
            .cards()
            .iter()
            .filter(|c| {
                c.level >= min_lvl
                    && c.level <= max_lvl
                    && !(c.is_rare_singleton && player_hand.contains(&c.id))
            })
            .map(|c| c.id)
            .collect();
        if pool.len() < 5 {
            pool = self
                .catalog
                .cards()
                .iter()
                .filter(|c| !(c.is_rare_singleton && player_hand.contains(&c.id)))
                .map(|c| c.id)
                .collect();
        }
        let mut hand = [0u8; 5];
        for slot in &mut hand {
            let idx = rng.gen_range_usize(pool.len());
            *slot = pool.swap_remove(idx);
        }
        hand
    }

    pub fn default_player_hand() -> [CardId; 5] {
        [109, 103, 84, 36, 0]
    }

    pub fn default_opponent_hand() -> [CardId; 5] {
        [107, 108, 90, 52, 10]
    }
}

pub const fn ai_tier_to_difficulty(tier: AiTier) -> AiDifficulty {
    match tier {
        AiTier::Novice => AiDifficulty::Novice,
        AiTier::Tactician => AiDifficulty::Tactician,
        AiTier::Seed => AiDifficulty::SeeD,
        AiTier::CcMaster => AiDifficulty::CcMaster,
        AiTier::Grandmaster => AiDifficulty::Grandmaster,
    }
}

pub const fn format_seed_rank(rank: u8) -> &'static str {
    match rank {
        1 => "1",
        2 => "2",
        3 => "3",
        4 => "4",
        5 => "5",
        6 => "6",
        7 => "7",
        8 => "8",
        9 => "9",
        _ => "A",
    }
}

pub fn trial_display_name(trial_id: &str, locale: Locale) -> &'static str {
    match trial_id {
        "trial_fire_cavern" => pick4(
            locale,
            "炎之洞窟试炼 (Ifrit)",
            "炎之洞窟試煉 (Ifrit)",
            "Fire Cavern Trial (Ifrit)",
            "炎の洞窟試練 (イフリート)",
        ),
        "trial_magical_lamp" => pick4(
            locale,
            "魔法灯试炼 (Diablos)",
            "魔法燈試煉 (Diablos)",
            "Magical Lamp Trial (Diablos)",
            "魔法のランプ試練 (ディアボロス)",
        ),
        "trial_tomb_unknown_king" => pick4(
            locale,
            "无名王之墓试炼 (Sacred & Minotaur)",
            "無名王之墓試煉 (Sacred & Minotaur)",
            "Tomb of the Unknown King (Brothers)",
            "名もなき王の墓試練 (ブラザーズ)",
        ),
        "trial_galbadia_cerberus" => pick4(
            locale,
            "加尔巴迪亚学园试炼 (Cerberus)",
            "加爾巴迪亞學園試煉 (Cerberus)",
            "Galbadia Garden Trial (Cerberus)",
            "ガルバディア試練 (ケルベロス)",
        ),
        "trial_white_seed_shiva" => pick4(
            locale,
            "白 SeeD 船试炼 (Shiva)",
            "白 SeeD 船試煉 (Shiva)",
            "White SeeD Ship Trial (Shiva)",
            "白いSeeDの船試練 (シヴァ)",
        ),
        "trial_balamb_hotel_pandemona" => pick4(
            locale,
            "巴拉姆旅馆试炼 (Pandemona)",
            "巴拉姆旅館試煉 (Pandemona)",
            "Balamb Hotel Trial (Pandemona)",
            "バラムホテル試練 (パンデモニウム)",
        ),
        "trial_centra_ruins" => pick4(
            locale,
            "森特拉遗迹试炼 (Odin)",
            "森特拉遺跡試煉 (Odin)",
            "Centra Ruins Trial (Odin)",
            "セントラ遺跡試練 (オーディン)",
        ),
        "trial_chocobo_sanctuary" => pick4(
            locale,
            "陆行鸟圣域试炼 (Chicobo)",
            "陸行鳥聖域試煉 (Chicobo)",
            "Chocobo Sanctuary Trial (Chicobo)",
            "チョコボの聖域試練 (コチョコボ)",
        ),
        "trial_deep_sea_bahamut" => pick4(
            locale,
            "深海研究中心试炼 (Bahamut)",
            "深海研究中心試煉 (Bahamut)",
            "Deep Sea Research Trial (Bahamut)",
            "海洋探査人工島試練 (バハムート)",
        ),
        "trial_deep_sea_ultima" => pick4(
            locale,
            "深海最深处试炼 (Eden)",
            "深海最深處試煉 (Eden)",
            "Deep Sea Ultima Trial (Eden)",
            "深海最深部試練 (エデン)",
        ),
        "trial_ufo_pupu" => pick4(
            locale,
            "UFO 奇遇试炼 (PuPu)",
            "UFO 奇遇試煉 (PuPu)",
            "UFO Encounter Trial (PuPu)",
            "UFO遭遇試練 (コヨコヨ)",
        ),
        _ => pick4(locale, "遗迹试炼", "遺跡試煉", "Relic Trial", "遺跡試練"),
    }
}

pub const ALL_RULE_FLAGS: [u8; 7] = [
    RuleFlags::OPEN,
    RuleFlags::SAME,
    RuleFlags::PLUS,
    RuleFlags::SAME_WALL,
    RuleFlags::ELEMENTAL,
    RuleFlags::RANDOM,
    RuleFlags::SUDDEN_DEATH,
];

pub const ALL_TRADE_RULES: [TradeRule; 5] = [
    TradeRule::None,
    TradeRule::One,
    TradeRule::Diff,
    TradeRule::Direct,
    TradeRule::All,
];

/// Each portrait has a canonical gallery label (the first real NPC alias).
/// Squall is the player character and is listed in the card catalog, not the NPC table.
pub const CORE_PORTRAITS: [(&str, &[&str]); 18] = [
    (
        "portrait_queen",
        &["queen_of_cards", "lunar_queen_crash_site"],
    ),
    ("portrait_cc_jack", &["cc_jack", "ragnarok_cc_jack"]),
    ("portrait_cc_joker", &["cc_joker", "ragnarok_cc_joker"]),
    ("portrait_cc_club", &["cc_club", "ragnarok_cc_club"]),
    (
        "portrait_cc_diamond",
        &["cc_diamond", "ragnarok_cc_diamond"],
    ),
    ("portrait_cc_spade", &["cc_spade", "ragnarok_cc_spade"]),
    ("portrait_cc_heart", &["cc_heart", "ragnarok_cc_heart"]),
    ("portrait_kadowaki", &["bg_dr_kadowaki"]),
    ("portrait_cc_king", &["cc_king", "ragnarok_cc_king"]),
    ("portrait_cid", &["bg_headmaster_cid", "centra_cid_kramer"]),
    ("portrait_squall", &[]),
    ("portrait_laguna", &["esthar_president_laguna"]),
    ("portrait_caraway", &["deling_general_caraway"]),
    ("portrait_edea", &["centra_edea"]),
    ("portrait_ma_dincht", &["balamb_ma_dincht"]),
    ("portrait_ellone", &["lunar_ellone"]),
    ("portrait_odine", &["esthar_dr_odine"]),
    ("portrait_dobe", &["fh_mayor_dobe"]),
];

pub fn portrait_slug(npc_id: &str) -> Option<&'static str> {
    CORE_PORTRAITS
        .iter()
        .find(|(_, aliases)| aliases.contains(&npc_id))
        .map(|(slug, _)| *slug)
}

pub const fn element_ui_key(element: ttt_core::Element) -> &'static str {
    use ttt_core::Element;
    match element {
        Element::None => "element.none",
        Element::Fire => "element.fire",
        Element::Ice => "element.ice",
        Element::Thunder => "element.thunder",
        Element::Earth => "element.earth",
        Element::Poison => "element.poison",
        Element::Wind => "element.wind",
        Element::Water => "element.water",
        Element::Holy => "element.holy",
    }
}

pub fn card_back_ui_key(id: &str) -> &'static str {
    match id {
        "default" | "card_back" => "exchange.default",
        "card_back_seed" => "exchange.card_back_seed",
        "card_back_griever" => "exchange.card_back_griever",
        "card_back_ragnarok" => "exchange.card_back_ragnarok",
        "card_back_chocobo" => "exchange.card_back_chocobo",
        _ => "gallery.card_back",
    }
}

pub fn rule_flag_label(flag: u8, locale: Locale) -> &'static str {
    let key = match flag {
        RuleFlags::OPEN => "open",
        RuleFlags::SAME => "same",
        RuleFlags::PLUS => "plus",
        RuleFlags::SAME_WALL => "same_wall",
        RuleFlags::ELEMENTAL => "elemental",
        RuleFlags::RANDOM => "random",
        RuleFlags::SUDDEN_DEATH => "sudden_death",
        _ => "",
    };
    I18nTable::canonical().rule_name(key, locale)
}

pub fn format_rules_summary(rules: RuleFlags, locale: Locale) -> String {
    let mut parts = Vec::new();
    for flag in ALL_RULE_FLAGS {
        if rules.has(flag) {
            parts.push(rule_flag_label(flag, locale));
        }
    }
    if parts.is_empty() {
        pick4(locale, "基础 Basic", "基礎 Basic", "Basic", "基本").to_string()
    } else {
        parts.join("·")
    }
}

pub fn trade_rule_label(rule: TradeRule, locale: Locale) -> &'static str {
    let key = match rule {
        TradeRule::Direct => "direct",
        _ => rule.to_ttpos_str(),
    };
    I18nTable::canonical().rule_name(key, locale)
}

pub const fn profile_label(profile: RuleProfile, locale: Locale) -> &'static str {
    match profile {
        RuleProfile::Ps1Canonical => pick4(
            locale,
            "PS1 原版 (SLUS-008.92)",
            "PS1 原版 (SLUS-008.92)",
            "PS1 Canonical",
            "PS1 原作準拠",
        ),
        RuleProfile::ModernStrict => pick4(
            locale,
            "现代严谨 (ModernStrict)",
            "現代嚴謹 (ModernStrict)",
            "Modern Strict",
            "モダン厳密",
        ),
    }
}

pub const fn category_label(cat: CardCategory, locale: Locale) -> &'static str {
    match cat {
        CardCategory::Monster => pick4(locale, "怪物", "怪物", "Monster", "モンスター"),
        CardCategory::Boss => pick4(locale, "首领", "首領", "Boss", "ボス"),
        CardCategory::Gf => pick4(locale, "召唤兽 G.F.", "召喚獸 G.F.", "G.F.", "G.F."),
        CardCategory::Character => pick4(locale, "角色", "角色", "Character", "キャラクター"),
    }
}

pub const fn difficulty_label(diff: AiDifficulty, locale: Locale) -> &'static str {
    match diff {
        AiDifficulty::Novice => pick4(
            locale,
            "L1 新手 Novice",
            "L1 新手 Novice",
            "L1 Novice",
            "L1 初心者",
        ),
        AiDifficulty::Tactician => pick4(
            locale,
            "L2 战术家 Tactician",
            "L2 戰術家 Tactician",
            "L2 Tactician",
            "L2 戦術家",
        ),
        AiDifficulty::SeeD => pick4(locale, "L3 精英 SeeD", "L3 精英 SeeD", "L3 SeeD", "L3 SeeD"),
        AiDifficulty::CcMaster => pick4(
            locale,
            "L4 王牌 CC Master",
            "L4 王牌 CC Master",
            "L4 CC Master",
            "L4 CC団幹部",
        ),
        AiDifficulty::Grandmaster => pick4(
            locale,
            "L5 完全求解 Grandmaster",
            "L5 完全求解 Grandmaster",
            "L5 Grandmaster",
            "L5 完全解析",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_game_data_exposes_all_110_cards_8_regions_and_70_plus_npcs() {
        let data = GameData::load_embedded();
        assert_eq!(data.catalog.cards().len(), 110);
        assert_eq!(data.world.regions.len(), 8);
        assert!(data.world.npcs.len() >= 70);
        assert_eq!(data.card(0).slug, "000_geezard");
        assert_eq!(data.card(109).slug, "109_squall");
        for locale in Locale::ALL {
            assert!(!data.card_name(0, locale).is_empty());
            assert!(!data.card_name(109, locale).is_empty());
            for reg in RegionId::ALL {
                assert!(!data.region_name(reg, locale).is_empty());
            }
        }
    }
}
