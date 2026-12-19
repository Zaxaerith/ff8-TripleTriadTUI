// SPDX-License-Identifier: GPL-3.0-only
//! FFVIII-flavoured achievements & hall-of-honour kernel (`v1.1.0`, Wave 5 Track A).
//!
//! Zero-I/O and purely deterministic: [`evaluate_achievements`] inspects an
//! aggregated [`PlayerStats`] snapshot plus the persisted [`AchievementProgress`]
//! and returns **only the achievements newly unlocked by this evaluation**, so
//! the TUI can pop a gold-bordered congratulations banner exactly once per
//! unlock.
//!
//! - [`AchievementId`] — 27 achievements across tactical, collection/career, and
//!   advanced-challenge families, each with an [`AchievementTier`] and
//!   four-language name + unlock-condition text.
//! - [`PlayerStats`] — the aggregated counters the evaluator reads.
//! - [`AchievementProgress`] — `serde`-persistable unlock ledger with tier
//!   counts, points, and completion ratio.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::cards::{CARD_COUNT, CardCatalog, FIRST_RARE_CARD_ID, PUPU_CARD_ID};
use crate::i18n::Locale;
use crate::puzzles::LocalizedText;

/// Schema version of [`AchievementProgress`] (bumped only on breaking changes).
pub const ACHIEVEMENT_SCHEMA_VERSION: u32 = 1;

/// Total number of achievements defined by this module.
pub const ACHIEVEMENT_COUNT: usize = 27;

/// Number of cards that make up the full 110-card collection target.
pub const FULL_COLLECTION_TARGET: u32 = CARD_COUNT as u32;

/// Number of Lv8–10 rare singletons in the canonical 110-card set (`77..=109`).
pub const RARE_CARD_TARGET: u32 = (CARD_COUNT as u32) - (FIRST_RARE_CARD_ID as u32);

// ============================================================================
// Tiers
// ============================================================================

/// Achievement prestige tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AchievementTier {
    Bronze,
    Silver,
    Gold,
    Platinum,
}

impl AchievementTier {
    /// All four tiers, easiest first.
    pub const ALL: [Self; 4] = [Self::Bronze, Self::Silver, Self::Gold, Self::Platinum];

    /// Stable identifier (`"bronze"` / `"silver"` / `"gold"` / `"platinum"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bronze => "bronze",
            Self::Silver => "silver",
            Self::Gold => "gold",
            Self::Platinum => "platinum",
        }
    }

    /// Parse [`Self::as_str`] output.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bronze" => Some(Self::Bronze),
            "silver" => Some(Self::Silver),
            "gold" => Some(Self::Gold),
            "platinum" => Some(Self::Platinum),
            _ => None,
        }
    }

    /// Hall-of-honour points awarded for this tier.
    #[must_use]
    pub const fn points(self) -> u32 {
        match self {
            Self::Bronze => 10,
            Self::Silver => 25,
            Self::Gold => 50,
            Self::Platinum => 100,
        }
    }

    /// Four-language tier name.
    #[must_use]
    pub fn name(self, locale: Locale) -> &'static str {
        match self {
            Self::Bronze => match locale {
                Locale::ZhHans => "青铜",
                Locale::ZhHant => "青銅",
                Locale::En => "Bronze",
                Locale::Ja => "ブロンズ",
            },
            Self::Silver => match locale {
                Locale::ZhHans => "白银",
                Locale::ZhHant => "白銀",
                Locale::En => "Silver",
                Locale::Ja => "シルバー",
            },
            Self::Gold => match locale {
                Locale::ZhHans => "黄金",
                Locale::ZhHant => "黃金",
                Locale::En => "Gold",
                Locale::Ja => "ゴールド",
            },
            Self::Platinum => match locale {
                Locale::ZhHans => "白金",
                Locale::ZhHant => "白金",
                Locale::En => "Platinum",
                Locale::Ja => "プラチナ",
            },
        }
    }
}

// ============================================================================
// Achievement identifiers
// ============================================================================

/// Every achievement defined by the hall of honour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AchievementId {
    // ----- Tactical (8) -----
    /// Win a first rated match.
    FirstWin,
    /// Trigger `Same` for the first time.
    FirstSame,
    /// Trigger `Plus` for the first time.
    FirstPlus,
    /// Trigger `Same Wall` for the first time.
    FirstSameWall,
    /// Chain three or more flips from a single placement.
    SingleHandCombo3,
    /// Win a round decided by `Sudden Death`.
    SuddenDeathClutch,
    /// Win a round 9–1 or better.
    PerfectNineOne,
    /// Win a round without losing a single card.
    FlawlessWin,

    // ----- Collection & career (12) -----
    /// Own 25 distinct cards.
    Collect25,
    /// Own 55 distinct cards.
    Collect55,
    /// Own all 110 cards.
    Collect110,
    /// Obtain any Lv10 character card.
    FirstLv10Character,
    /// Own all 33 Lv8–10 rare cards.
    All33Rare,
    /// Obtain the one-of-a-kind `#47 PuPu`.
    PuPu47,
    /// Complete the five-step Queen of Cards creation chain.
    QueenQuestChain5,
    /// Defeat CC Group King and unlock the Ragnarok.
    CcKingRagnarok,
    /// Clear every GF / Boss / Relic trial.
    AllGfTrials,
    /// Trigger and complete the Caraway `Ifrit ↔ Rinoa` event.
    IfritRinoaCaraway,
    /// Successfully abolish a regional rule.
    AbolishRegionRule,
    /// Reach the highest SeeD card rank.
    SeedRankMax,

    // ----- Advanced challenges (7) -----
    /// Graduate all five Balamb Garden tutorial lessons.
    TutorialGraduate,
    /// Solve ten endgame puzzles.
    PuzzleTen,
    /// Solve all 32 endgame puzzles.
    PuzzleAll32,
    /// Complete a first offline daily challenge.
    FirstDailyChallenge,
    /// Hold a seven-day daily-challenge streak.
    DailyStreak7,
    /// Defeat a Grandmaster-tier opponent.
    BeatGrandmaster,
    /// Defeat an external TTI protocol engine.
    BeatExternalTti,
}

/// Static metadata for one achievement.
#[derive(Debug, Clone, Copy)]
pub struct AchievementDef {
    /// Stable machine identifier.
    pub id: AchievementId,
    /// Prestige tier.
    pub tier: AchievementTier,
    /// Four-language display name.
    pub name: LocalizedText,
    /// Four-language unlock-condition description.
    pub condition: LocalizedText,
}

impl AchievementId {
    /// All 27 achievements in a stable, documented order.
    pub const ALL: [Self; ACHIEVEMENT_COUNT] = [
        Self::FirstWin,
        Self::FirstSame,
        Self::FirstPlus,
        Self::FirstSameWall,
        Self::SingleHandCombo3,
        Self::SuddenDeathClutch,
        Self::PerfectNineOne,
        Self::FlawlessWin,
        Self::Collect25,
        Self::Collect55,
        Self::Collect110,
        Self::FirstLv10Character,
        Self::All33Rare,
        Self::PuPu47,
        Self::QueenQuestChain5,
        Self::CcKingRagnarok,
        Self::AllGfTrials,
        Self::IfritRinoaCaraway,
        Self::AbolishRegionRule,
        Self::SeedRankMax,
        Self::TutorialGraduate,
        Self::PuzzleTen,
        Self::PuzzleAll32,
        Self::FirstDailyChallenge,
        Self::DailyStreak7,
        Self::BeatGrandmaster,
        Self::BeatExternalTti,
    ];

    /// Static definition (tier + four-language texts) for this achievement.
    #[must_use]
    pub fn def(self) -> &'static AchievementDef {
        ACHIEVEMENTS
            .iter()
            .find(|def| def.id == self)
            .unwrap_or(&ACHIEVEMENTS[0])
    }

    /// Prestige tier.
    #[must_use]
    pub fn tier(self) -> AchievementTier {
        self.def().tier
    }

    /// Stable string identifier suitable for save files and TUI keys.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FirstWin => "first_win",
            Self::FirstSame => "first_same",
            Self::FirstPlus => "first_plus",
            Self::FirstSameWall => "first_same_wall",
            Self::SingleHandCombo3 => "single_hand_combo_3",
            Self::SuddenDeathClutch => "sudden_death_clutch",
            Self::PerfectNineOne => "perfect_nine_one",
            Self::FlawlessWin => "flawless_win",
            Self::Collect25 => "collect_25",
            Self::Collect55 => "collect_55",
            Self::Collect110 => "collect_110",
            Self::FirstLv10Character => "first_lv10_character",
            Self::All33Rare => "all_33_rare",
            Self::PuPu47 => "pupu_47",
            Self::QueenQuestChain5 => "queen_quest_chain_5",
            Self::CcKingRagnarok => "cc_king_ragnarok",
            Self::AllGfTrials => "all_gf_trials",
            Self::IfritRinoaCaraway => "ifrit_rinoa_caraway",
            Self::AbolishRegionRule => "abolish_region_rule",
            Self::SeedRankMax => "seed_rank_max",
            Self::TutorialGraduate => "tutorial_graduate",
            Self::PuzzleTen => "puzzle_ten",
            Self::PuzzleAll32 => "puzzle_all_32",
            Self::FirstDailyChallenge => "first_daily_challenge",
            Self::DailyStreak7 => "daily_streak_7",
            Self::BeatGrandmaster => "beat_grandmaster",
            Self::BeatExternalTti => "beat_external_tti",
        }
    }

    /// Parse [`Self::as_str`] output.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.as_str() == s)
    }

    /// Four-language display name.
    #[must_use]
    pub fn name(self, locale: Locale) -> &'static str {
        self.def().name.get(locale)
    }

    /// Four-language unlock-condition description.
    #[must_use]
    pub fn condition(self, locale: Locale) -> &'static str {
        self.def().condition.get(locale)
    }

    /// Every achievement of `tier`, in [`Self::ALL`] order.
    #[must_use]
    pub fn by_tier(tier: AchievementTier) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|id| id.tier() == tier)
            .collect()
    }
}

// ============================================================================
// Static achievement table
// ============================================================================

static ACHIEVEMENTS: [AchievementDef; ACHIEVEMENT_COUNT] = [
    AchievementDef {
        id: AchievementId::FirstWin,
        tier: AchievementTier::Bronze,
        name: LocalizedText::new("初次胜利", "初次勝利", "First Victory", "初勝利"),
        condition: LocalizedText::new(
            "赢下第一场三重幻卡对局。",
            "贏下第一場三重幻卡對局。",
            "Win your first Triple Triad match.",
            "初めてトリプルトライアドの試合に勝利する。",
        ),
    },
    AchievementDef {
        id: AchievementId::FirstSame,
        tier: AchievementTier::Bronze,
        name: LocalizedText::new("相同初鸣", "相同初鳴", "Same Unlocked", "セイム初発動"),
        condition: LocalizedText::new(
            "首次通过相同的边点数触发特殊翻牌。",
            "首次透過相同的邊點數觸發特殊翻牌。",
            "Trigger the Same rule for the first time.",
            "セイムの効果を初めて発動させる。",
        ),
    },
    AchievementDef {
        id: AchievementId::FirstPlus,
        tier: AchievementTier::Silver,
        name: LocalizedText::new("加算初舞", "加算初舞", "Plus Unlocked", "プラス初発動"),
        condition: LocalizedText::new(
            "首次触发 Plus（加算）规则。",
            "首次觸發 Plus（加算）規則。",
            "Trigger the Plus rule for the first time.",
            "プラスの効果を初めて発動させる。",
        ),
    },
    AchievementDef {
        id: AchievementId::FirstSameWall,
        tier: AchievementTier::Silver,
        name: LocalizedText::new("边墙共鸣", "邊牆共鳴", "Wall Resonance", "ウォール共鳴"),
        condition: LocalizedText::new(
            "首次借助棋盘边墙的 A 点数触发特殊翻牌。",
            "首次借助棋盤邊牆的 A 點數觸發特殊翻牌。",
            "Trigger the Same Wall rule for the first time.",
            "セイムウォールの効果を初めて発動させる。",
        ),
    },
    AchievementDef {
        id: AchievementId::SingleHandCombo3,
        tier: AchievementTier::Gold,
        name: LocalizedText::new("三连锁", "三連鎖", "Triple Chain", "三段連鎖"),
        condition: LocalizedText::new(
            "单手一次落子连锁翻转 3 张或以上卡牌。",
            "單手一次落子連鎖翻轉 3 張或以上卡牌。",
            "Flip 3 or more cards in a single placement combo.",
            "一手で3枚以上のカードを連鎖で返す。",
        ),
    },
    AchievementDef {
        id: AchievementId::SuddenDeathClutch,
        tier: AchievementTier::Gold,
        name: LocalizedText::new(
            "绝杀时刻",
            "絕殺時刻",
            "Sudden Death Clutch",
            "サドンデス絶殺",
        ),
        condition: LocalizedText::new(
            "在 Sudden Death 加赛回合中决出胜负并获胜。",
            "在 Sudden Death 加賽回合中決出勝負並獲勝。",
            "Win a round that went to Sudden Death.",
            "サドンデスに突入した試合で勝利する。",
        ),
    },
    AchievementDef {
        id: AchievementId::PerfectNineOne,
        tier: AchievementTier::Gold,
        name: LocalizedText::new("9-1 完胜", "9-1 完勝", "9-1 Domination", "9-1 完全試合"),
        condition: LocalizedText::new(
            "以 9-1 或更好比分结束一局对局。",
            "以 9-1 或更好比分結束一局對局。",
            "Finish a round with a 9-1 score or better.",
            "9-1 以上のスコアで試合を終える。",
        ),
    },
    AchievementDef {
        id: AchievementId::FlawlessWin,
        tier: AchievementTier::Silver,
        name: LocalizedText::new("无失卡完胜", "無失卡完勝", "Flawless Victory", "無失点勝利"),
        condition: LocalizedText::new(
            "在一局对局中一张卡都没有被对手翻转。",
            "在一局對局中一張卡都沒有被對手翻轉。",
            "Win a round without losing a single card to the opponent.",
            "1枚も相手に返されずに試合に勝利する。",
        ),
    },
    AchievementDef {
        id: AchievementId::Collect25,
        tier: AchievementTier::Bronze,
        name: LocalizedText::new("收藏起步", "收藏起步", "Collector's Start", "収集の第一歩"),
        condition: LocalizedText::new(
            "集齐 25 种不同的卡牌。",
            "集齊 25 種不同的卡牌。",
            "Own 25 distinct cards.",
            "25種類のカードを所持する。",
        ),
    },
    AchievementDef {
        id: AchievementId::Collect55,
        tier: AchievementTier::Silver,
        name: LocalizedText::new(
            "半数收藏",
            "半數收藏",
            "Halfway Collector",
            "半分コレクター",
        ),
        condition: LocalizedText::new(
            "集齐 55 种不同的卡牌。",
            "集齊 55 種不同的卡牌。",
            "Own 55 distinct cards.",
            "55種類のカードを所持する。",
        ),
    },
    AchievementDef {
        id: AchievementId::Collect110,
        tier: AchievementTier::Platinum,
        name: LocalizedText::new(
            "全集大成",
            "全集大成",
            "Complete Collection",
            "コンプリート",
        ),
        condition: LocalizedText::new(
            "集齐全部 110 种卡牌。",
            "集齊全部 110 種卡牌。",
            "Own all 110 distinct cards.",
            "110種類すべてのカードを所持する。",
        ),
    },
    AchievementDef {
        id: AchievementId::FirstLv10Character,
        tier: AchievementTier::Gold,
        name: LocalizedText::new(
            "传说角色",
            "傳說角色",
            "Legendary Character",
            "伝説のキャラ",
        ),
        condition: LocalizedText::new(
            "获得任意一张 Lv10 角色卡。",
            "獲得任意一張 Lv10 角色卡。",
            "Obtain any Lv10 character card.",
            "Lv10のキャラクターカードをいずれか1枚入手する。",
        ),
    },
    AchievementDef {
        id: AchievementId::All33Rare,
        tier: AchievementTier::Platinum,
        name: LocalizedText::new("稀有全收", "稀有全收", "All Rare Cards", "レアコンプ"),
        condition: LocalizedText::new(
            "集齐全部 33 张 Lv8–10 稀有卡。",
            "集齊全部 33 張 Lv8–10 稀有卡。",
            "Own all 33 Lv8–10 rare cards.",
            "Lv8〜10のレアカード33枚をすべて所持する。",
        ),
    },
    AchievementDef {
        id: AchievementId::PuPu47,
        tier: AchievementTier::Platinum,
        name: LocalizedText::new(
            "宇宙来客 PuPu",
            "宇宙來客 PuPu",
            "PuPu from the Stars",
            "宇宙人ププ",
        ),
        condition: LocalizedText::new(
            "获得全世界唯一的 #47 PuPu 卡。",
            "獲得全世界唯一的 #47 PuPu 卡。",
            "Obtain the one-of-a-kind #47 PuPu card.",
            "世界で1枚だけの #47 ププを入手する。",
        ),
    },
    AchievementDef {
        id: AchievementId::QueenQuestChain5,
        tier: AchievementTier::Gold,
        name: LocalizedText::new(
            "卡牌女王的手笔",
            "卡牌女王的手筆",
            "Queen of Cards Artisan",
            "カードクイーンの作品",
        ),
        condition: LocalizedText::new(
            "完成卡牌女王的 5 张卡创作链。",
            "完成卡牌女王的 5 張卡創作鏈。",
            "Complete the full five-card Queen of Cards creation chain.",
            "カードクイーンの5枚創作チェーンを完了する。",
        ),
    },
    AchievementDef {
        id: AchievementId::CcKingRagnarok,
        tier: AchievementTier::Platinum,
        name: LocalizedText::new(
            "诸神黄昏启航",
            "諸神黃昏啟航",
            "Ragnarok Unleashed",
            "ラグナロク発進",
        ),
        condition: LocalizedText::new(
            "击败 CC Group 之王并解锁诸神黄昏号。",
            "擊敗 CC Group 之王並解鎖諸神黃昏號。",
            "Defeat the CC Group King and unlock the Ragnarok.",
            "CCグループのキングを倒しラグナロクを解禁する。",
        ),
    },
    AchievementDef {
        id: AchievementId::AllGfTrials,
        tier: AchievementTier::Gold,
        name: LocalizedText::new(
            "召唤兽试炼全通",
            "召喚獸試煉全通",
            "All Trials Cleared",
            "全GF試練踏破",
        ),
        condition: LocalizedText::new(
            "通过全部 GF / Boss / 遗物试炼。",
            "通過全部 GF / Boss / 遺物試煉。",
            "Clear every GF / Boss / relic trial.",
            "GF・ボス・遺物の試練をすべて突破する。",
        ),
    },
    AchievementDef {
        id: AchievementId::IfritRinoaCaraway,
        tier: AchievementTier::Silver,
        name: LocalizedText::new(
            "伊夫利特换莉诺雅",
            "伊夫利特換莉諾雅",
            "Ifrit for Rinoa",
            "イフリートとリノア",
        ),
        condition: LocalizedText::new(
            "触发并完成卡威将军的 Ifrit ↔ Rinoa 交换事件。",
            "觸發並完成卡威將軍的 Ifrit ↔ Rinoa 交換事件。",
            "Trigger and complete General Caraway's Ifrit ↔ Rinoa event.",
            "カーダウェイ将軍のイフリート↔リノア交換イベントを完了する。",
        ),
    },
    AchievementDef {
        id: AchievementId::AbolishRegionRule,
        tier: AchievementTier::Silver,
        name: LocalizedText::new("规则破坏者", "規則破壞者", "Rule Breaker", "ルール破壊者"),
        condition: LocalizedText::new(
            "成功废除任意一项地区特殊规则。",
            "成功廢除任意一項地區特殊規則。",
            "Successfully abolish any regional special rule.",
            "いずれかの地域の特殊ルールを廃止する。",
        ),
    },
    AchievementDef {
        id: AchievementId::SeedRankMax,
        tier: AchievementTier::Platinum,
        name: LocalizedText::new(
            "SeeD 最高段位",
            "SeeD 最高段位",
            "SeeD Rank A",
            "SeeD最高ランク",
        ),
        condition: LocalizedText::new(
            "达到 SeeD 卡牌段位最高级（等级 10 / A）。",
            "達到 SeeD 卡牌段位最高級（等級 10 / A）。",
            "Reach the highest SeeD card rank (rank 10 / A).",
            "SeeDカードランクの最高位（10 / A）に到達する。",
        ),
    },
    AchievementDef {
        id: AchievementId::TutorialGraduate,
        tier: AchievementTier::Bronze,
        name: LocalizedText::new(
            "巴拉姆毕业生",
            "巴拉姆畢業生",
            "Balamb Graduate",
            "バラム卒業生",
        ),
        condition: LocalizedText::new(
            "完成巴拉姆学院全部 5 课规则教学。",
            "完成巴拉姆學院全部 5 課規則教學。",
            "Complete all five Balamb Garden tutorial lessons.",
            "バラム学園の全5レッスンを完了する。",
        ),
    },
    AchievementDef {
        id: AchievementId::PuzzleTen,
        tier: AchievementTier::Silver,
        name: LocalizedText::new("残局十解", "殘局十解", "Ten Puzzles Solved", "残局10問"),
        condition: LocalizedText::new(
            "通关 10 关残局谜题。",
            "通關 10 關殘局謎題。",
            "Solve 10 endgame puzzles.",
            "残局パズルを10問クリアする。",
        ),
    },
    AchievementDef {
        id: AchievementId::PuzzleAll32,
        tier: AchievementTier::Platinum,
        name: LocalizedText::new("残局全通", "殘局全通", "Puzzle Grandmaster", "残局全制覇"),
        condition: LocalizedText::new(
            "通关全部 32 关残局谜题。",
            "通關全部 32 關殘局謎題。",
            "Solve all 32 endgame puzzles.",
            "残局パズル32問をすべてクリアする。",
        ),
    },
    AchievementDef {
        id: AchievementId::FirstDailyChallenge,
        tier: AchievementTier::Bronze,
        name: LocalizedText::new("每日首战", "每日首戰", "Daily Debut", "デイリー初挑戦"),
        condition: LocalizedText::new(
            "完成第一个每日挑战并至少获得铜牌。",
            "完成第一個每日挑戰並至少獲得銅牌。",
            "Complete your first daily challenge with at least a Bronze medal.",
            "初めてのデイリーチャレンジをブロンズ以上で完了する。",
        ),
    },
    AchievementDef {
        id: AchievementId::DailyStreak7,
        tier: AchievementTier::Silver,
        name: LocalizedText::new("七日连战", "七日連戰", "Seven-Day Streak", "7日連続"),
        condition: LocalizedText::new(
            "连续 7 天完成每日挑战。",
            "連續 7 天完成每日挑戰。",
            "Complete the daily challenge seven days in a row.",
            "デイリーチャレンジを7日連続で完了する。",
        ),
    },
    AchievementDef {
        id: AchievementId::BeatGrandmaster,
        tier: AchievementTier::Gold,
        name: LocalizedText::new(
            "宗师克星",
            "宗師剋星",
            "Grandmaster Slayer",
            "グランドマスター撃破",
        ),
        condition: LocalizedText::new(
            "击败 Grandmaster 难度 AI 对手。",
            "擊敗 Grandmaster 難度 AI 對手。",
            "Defeat a Grandmaster-difficulty AI opponent.",
            "グランドマスター難易度のAIに勝利する。",
        ),
    },
    AchievementDef {
        id: AchievementId::BeatExternalTti,
        tier: AchievementTier::Gold,
        name: LocalizedText::new(
            "跨界之战",
            "跨界之戰",
            "Cross-Engine Victory",
            "外部エンジン撃破",
        ),
        condition: LocalizedText::new(
            "在 TTI v1 协议对战中击败外部引擎。",
            "在 TTI v1 協議對戰中擊敗外部引擎。",
            "Defeat an external engine over the TTI v1 protocol.",
            "TTI v1プロトコル対戦で外部エンジンに勝利する。",
        ),
    },
];

// ============================================================================
// PlayerStats
// ============================================================================

/// Aggregated lifetime counters the achievement evaluator reads.
///
/// The TUI (or Wave 6 `storage.rs`) derives this from the [`crate::career::CareerProfile`]
/// plus recorded match metadata; it is deliberately a flat, `serde`-friendly
/// snapshot so save migrations stay trivial.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlayerStats {
    /// Rated matches played (`wins + losses + draws`).
    pub matches_played: u32,
    pub wins: u32,
    pub losses: u32,
    pub draws: u32,
    /// Total `Same` triggers across all matches.
    pub same_triggered: u32,
    /// Total `Plus` triggers across all matches.
    pub plus_triggered: u32,
    /// Total `Same Wall` triggers across all matches.
    pub same_wall_triggered: u32,
    /// Best single-placement flip chain ever achieved.
    pub max_single_hand_combo: u8,
    /// Rounds won after entering Sudden Death.
    pub sudden_death_wins: u32,
    /// Rounds finished 9–1 or better.
    pub perfect_nine_one_wins: u32,
    /// Rounds won without losing a single card.
    pub flawless_wins: u32,
    /// Distinct owned card species (`0..=110`).
    pub unique_owned_cards: u32,
    /// True once any Lv10 character card is owned.
    pub lv10_character_owned: bool,
    /// Distinct Lv8–10 rare cards owned (`0..=33`).
    pub rare_cards_owned: u32,
    /// True once `#47 PuPu` is owned.
    pub pupu_owned: bool,
    /// Completed Queen of Cards creation steps (`0..=5`).
    pub queen_quest_steps: u8,
    /// True once CC Group King has been defeated.
    pub cc_king_defeated: bool,
    /// True once the Ragnarok has been unlocked.
    pub ragnarok_unlocked: bool,
    /// Completed GF / Boss / relic trials.
    pub trials_completed: u32,
    /// Total trials defined by the world catalog (0 = unknown, skip check).
    pub trials_total: u32,
    /// True once the Caraway `Ifrit ↔ Rinoa` event has completed.
    pub ifrit_rinoa_event_completed: bool,
    /// Regional special rules successfully abolished.
    pub region_rules_abolished: u32,
    /// Current SeeD card rank (`1..=10`).
    pub seed_rank: u8,
    /// Completed tutorial lessons (`0..=5`).
    pub tutorials_completed: u32,
    /// Solved endgame puzzles (`0..=32`).
    pub puzzles_solved: u32,
    /// Completed daily challenges.
    pub daily_challenges_completed: u32,
    /// Best consecutive daily-challenge streak.
    pub best_daily_streak: u32,
    /// Matches won against Grandmaster-tier opponents.
    pub grandmaster_wins: u32,
    /// Matches won against external TTI engines.
    pub external_tti_wins: u32,
}

impl PlayerStats {
    /// Empty stats (nothing unlocked yet).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one finished match result into the aggregate counters.
    pub fn record_match(&mut self, wins: u32, losses: u32, draws: u32) {
        self.wins = self.wins.saturating_add(wins);
        self.losses = self.losses.saturating_add(losses);
        self.draws = self.draws.saturating_add(draws);
        self.matches_played = self
            .wins
            .saturating_add(self.losses)
            .saturating_add(self.draws);
    }

    /// Record the special-rule activity observed during one move resolution.
    pub fn record_special_move(&mut self, same: bool, plus: bool, same_wall: bool, combo_len: u8) {
        if same {
            self.same_triggered = self.same_triggered.saturating_add(1);
        }
        if plus {
            self.plus_triggered = self.plus_triggered.saturating_add(1);
        }
        if same_wall {
            self.same_wall_triggered = self.same_wall_triggered.saturating_add(1);
        }
        self.max_single_hand_combo = self.max_single_hand_combo.max(combo_len);
    }

    /// Refresh the collection counters from a live career profile.
    pub fn sync_collection(
        &mut self,
        profile: &crate::career::CareerProfile,
        catalog: &CardCatalog,
    ) {
        self.unique_owned_cards = u32::try_from(profile.unique_owned_cards()).unwrap_or(u32::MAX);
        let counts = profile.owned_counts_110();
        let mut rares = 0u32;
        let mut lv10 = false;
        for (index, &count) in counts.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let card_id = index as u8;
            if card_id >= FIRST_RARE_CARD_ID {
                rares = rares.saturating_add(1);
            }
            if let Some(card) = catalog.get(card_id)
                && card.level == 10
                && matches!(card.category, crate::cards::CardCategory::Character)
            {
                lv10 = true;
            }
        }
        self.rare_cards_owned = rares;
        self.lv10_character_owned = lv10;
        self.pupu_owned = profile.owned_count(PUPU_CARD_ID) > 0;
        self.queen_quest_steps = u8::try_from(
            profile
                .queen_quest_completed
                .iter()
                .filter(|&&done| done)
                .count(),
        )
        .unwrap_or(0);
        self.cc_king_defeated = profile.cc_defeated.contains(crate::career::NPC_CC_KING);
        self.ragnarok_unlocked = profile.is_ragnarok_cc_unlocked();
        self.trials_completed = u32::try_from(profile.completed_trials.len()).unwrap_or(u32::MAX);
        self.ifrit_rinoa_event_completed = profile.caraway_ifrit_event_triggered;
        self.seed_rank = profile.seed_rank;
        self.wins = profile.wins;
        self.losses = profile.losses;
        self.draws = profile.draws;
        self.matches_played = profile
            .wins
            .saturating_add(profile.losses)
            .saturating_add(profile.draws);
    }
}

// ============================================================================
// AchievementProgress
// ============================================================================

/// Persistent unlock ledger (`serde` cursor for Wave 6 `storage.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AchievementProgress {
    /// Save-schema version.
    pub schema_version: u32,
    /// Every unlocked achievement.
    pub unlocked: BTreeSet<AchievementId>,
    /// Monotonic counter used by the TUI to order hall-of-honour entries.
    pub unlock_sequence: u32,
}

impl AchievementProgress {
    /// Empty progress at the current schema version.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schema_version: ACHIEVEMENT_SCHEMA_VERSION,
            unlocked: BTreeSet::new(),
            unlock_sequence: 0,
        }
    }

    /// True when `id` is already unlocked.
    #[must_use]
    pub fn is_unlocked(&self, id: AchievementId) -> bool {
        self.unlocked.contains(&id)
    }

    /// Number of unlocked achievements.
    #[must_use]
    pub fn unlocked_count(&self) -> usize {
        self.unlocked.len()
    }

    /// Fraction of the catalogue unlocked (`0.0..=1.0`).
    #[must_use]
    pub fn completion_ratio(&self) -> f32 {
        self.unlocked.len() as f32 / ACHIEVEMENT_COUNT as f32
    }

    /// Total hall-of-honour points from unlocked achievements.
    #[must_use]
    pub fn total_points(&self) -> u32 {
        self.unlocked
            .iter()
            .map(|id| id.tier().points())
            .fold(0u32, u32::saturating_add)
    }

    /// Unlocked counts per tier, ordered `[bronze, silver, gold, platinum]`.
    #[must_use]
    pub fn counts_by_tier(&self) -> [usize; 4] {
        let mut counts = [0usize; 4];
        for id in &self.unlocked {
            let idx = match id.tier() {
                AchievementTier::Bronze => 0,
                AchievementTier::Silver => 1,
                AchievementTier::Gold => 2,
                AchievementTier::Platinum => 3,
            };
            counts[idx] += 1;
        }
        counts
    }

    /// Mark `id` unlocked; returns `true` when it was newly unlocked.
    pub fn unlock(&mut self, id: AchievementId) -> bool {
        if self.unlocked.insert(id) {
            self.unlock_sequence = self.unlock_sequence.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Achievements satisfied by `stats` regardless of unlock state.
    #[must_use]
    pub fn satisfied(&self, stats: &PlayerStats) -> Vec<AchievementId> {
        AchievementId::ALL
            .into_iter()
            .filter(|&id| is_satisfied(id, stats))
            .collect()
    }

    /// Achievements satisfied by `stats` but not yet unlocked (does not mutate).
    #[must_use]
    pub fn pending(&self, stats: &PlayerStats) -> Vec<AchievementId> {
        self.satisfied(stats)
            .into_iter()
            .filter(|&id| !self.is_unlocked(id))
            .collect()
    }
}

// ============================================================================
// Evaluation
// ============================================================================

/// Pure predicate: does `stats` satisfy `id`'s unlock condition?
#[must_use]
pub fn is_satisfied(id: AchievementId, stats: &PlayerStats) -> bool {
    match id {
        AchievementId::FirstWin => stats.wins >= 1,
        AchievementId::FirstSame => stats.same_triggered >= 1,
        AchievementId::FirstPlus => stats.plus_triggered >= 1,
        AchievementId::FirstSameWall => stats.same_wall_triggered >= 1,
        AchievementId::SingleHandCombo3 => stats.max_single_hand_combo >= 3,
        AchievementId::SuddenDeathClutch => stats.sudden_death_wins >= 1,
        AchievementId::PerfectNineOne => stats.perfect_nine_one_wins >= 1,
        AchievementId::FlawlessWin => stats.flawless_wins >= 1,
        AchievementId::Collect25 => stats.unique_owned_cards >= 25,
        AchievementId::Collect55 => stats.unique_owned_cards >= 55,
        AchievementId::Collect110 => stats.unique_owned_cards >= FULL_COLLECTION_TARGET,
        AchievementId::FirstLv10Character => stats.lv10_character_owned,
        AchievementId::All33Rare => stats.rare_cards_owned >= RARE_CARD_TARGET,
        AchievementId::PuPu47 => stats.pupu_owned,
        AchievementId::QueenQuestChain5 => stats.queen_quest_steps >= 5,
        AchievementId::CcKingRagnarok => stats.cc_king_defeated && stats.ragnarok_unlocked,
        AchievementId::AllGfTrials => {
            stats.trials_total > 0 && stats.trials_completed >= stats.trials_total
        }
        AchievementId::IfritRinoaCaraway => stats.ifrit_rinoa_event_completed,
        AchievementId::AbolishRegionRule => stats.region_rules_abolished >= 1,
        AchievementId::SeedRankMax => stats.seed_rank >= 10,
        AchievementId::TutorialGraduate => stats.tutorials_completed >= 5,
        AchievementId::PuzzleTen => stats.puzzles_solved >= 10,
        AchievementId::PuzzleAll32 => stats.puzzles_solved >= 32,
        AchievementId::FirstDailyChallenge => stats.daily_challenges_completed >= 1,
        AchievementId::DailyStreak7 => stats.best_daily_streak >= 7,
        AchievementId::BeatGrandmaster => stats.grandmaster_wins >= 1,
        AchievementId::BeatExternalTti => stats.external_tti_wins >= 1,
    }
}

/// Evaluate `stats` and return **only the achievements newly unlocked**,
/// committing them into `progress`.
///
/// Returned ids are ordered by [`AchievementId::ALL`] so the TUI can queue
/// banner animations deterministically. An empty vector means nothing new.
pub fn evaluate_achievements(
    stats: &PlayerStats,
    progress: &mut AchievementProgress,
) -> Vec<AchievementId> {
    let mut newly = Vec::new();
    for id in AchievementId::ALL {
        if progress.is_unlocked(id) {
            continue;
        }
        if is_satisfied(id, stats) && progress.unlock(id) {
            newly.push(id);
        }
    }
    newly
}

/// Convenience: evaluate without persisting, returning what *would* unlock.
#[must_use]
pub fn preview_achievements(
    stats: &PlayerStats,
    progress: &AchievementProgress,
) -> Vec<AchievementId> {
    progress.pending(stats)
}
