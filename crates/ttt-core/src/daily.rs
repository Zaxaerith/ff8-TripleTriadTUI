// SPDX-License-Identifier: GPL-3.0-only
//! Offline, globally-shared daily challenge kernel (`v1.1.0`, Wave 5 Track A).
//!
//! Fully deterministic and network-free: every player in the world who opens the
//! game on the same calendar day receives the **identical** challenge, because
//! the challenge is derived purely from the integer calendar date
//! `date_yyyymmdd: u32` (e.g. `20261217`) hashed through [`Mulberry32`].
//!
//! - [`DailyChallenge`] — the day's themed rules, element board, both 5-card
//!   decklists, recommended AI tier, and the Bronze / Silver / Gold targets.
//! - [`DailyOutcome`] / [`DailyMedal`] — medal evaluation + point scoring
//!   against a finished [`MatchState`].
//! - [`DailyRecord`] / [`DailyHistory`] — `serde`-persistable completion state,
//!   best medal, best margin, and consecutive-day streak tracking.
//!
//! Zero file I/O, zero clocks, zero randomness beyond the date itself.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::cards::{CARD_COUNT, CardCatalog};
use crate::i18n::Locale;
use crate::puzzles::LocalizedText;
use crate::rng::Mulberry32;
use crate::rules::generate_elements;
use crate::state::{MatchOutcome, MatchState};
use crate::types::{CardId, Element, Owner, RuleFlags, RuleProfile, TradeRule};
use crate::world::{AiTier, RegionId};

/// Current schema version of [`DailyHistory`] / [`DailyRecord`].
pub const DAILY_SCHEMA_VERSION: u32 = 1;

/// Cards dealt to each side for a daily challenge (FFVIII canonical `5`).
pub const DAILY_CARDS_PER_SIDE: usize = 5;

/// Number of rotating daily themes in the curated cycle.
pub const DAILY_THEME_COUNT: usize = 14;

// ============================================================================
// Calendar helpers (pure integer arithmetic — no clocks, no `chrono`)
// ============================================================================

/// Days since `1970-01-01` for a valid `yyyymmdd` (proleptic Gregorian serial).
///
/// Used to advance the curated theme rotation exactly one step per real day,
/// including across month and year boundaries.
#[must_use]
pub fn day_serial(date_yyyymmdd: u32) -> Option<i64> {
    if !is_valid_date(date_yyyymmdd) {
        return None;
    }
    let (year, month, day) = date_parts(date_yyyymmdd);
    // Howard Hinnant's `days_from_civil`, valid for the proleptic Gregorian calendar.
    let y = if month <= 2 {
        i64::from(year) - 1
    } else {
        i64::from(year)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 {
        i64::from(month) - 3
    } else {
        i64::from(month) + 9
    };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_from_epoch_0000 = era * 146_097 + doe;
    // `719_468` is the serial of `1970-01-01` in that epoch.
    Some(days_from_epoch_0000 - 719_468)
}

/// True when `year` is a Gregorian leap year.
#[must_use]
pub const fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

/// Days in `month` (`1..=12`) of `year`; `0` for an invalid month.
#[must_use]
pub const fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Split a `yyyymmdd` integer into `(year, month, day)`.
#[must_use]
pub const fn date_parts(date_yyyymmdd: u32) -> (u32, u32, u32) {
    (
        date_yyyymmdd / 10_000,
        (date_yyyymmdd / 100) % 100,
        date_yyyymmdd % 100,
    )
}

/// Compose a `yyyymmdd` integer from `(year, month, day)`.
#[must_use]
pub const fn compose_date(year: u32, month: u32, day: u32) -> u32 {
    year * 10_000 + month * 100 + day
}

/// True when `date_yyyymmdd` names a real Gregorian calendar day.
#[must_use]
pub const fn is_valid_date(date_yyyymmdd: u32) -> bool {
    let (year, month, day) = date_parts(date_yyyymmdd);
    if year < 1970 || year > 9999 || month < 1 || month > 12 || day < 1 {
        return false;
    }
    day <= days_in_month(year, month)
}

/// Previous calendar day (`date - 1 day`), or `None` before `1970-01-01`.
#[must_use]
pub fn previous_date(date_yyyymmdd: u32) -> Option<u32> {
    if !is_valid_date(date_yyyymmdd) {
        return None;
    }
    let (mut year, mut month, day) = date_parts(date_yyyymmdd);
    if day > 1 {
        return Some(compose_date(year, month, day - 1));
    }
    if month > 1 {
        month -= 1;
        return Some(compose_date(year, month, days_in_month(year, month)));
    }
    if year <= 1970 {
        return None;
    }
    year -= 1;
    Some(compose_date(year, 12, 31))
}

/// Next calendar day (`date + 1 day`).
#[must_use]
pub fn next_date(date_yyyymmdd: u32) -> Option<u32> {
    if !is_valid_date(date_yyyymmdd) {
        return None;
    }
    let (mut year, month, day) = date_parts(date_yyyymmdd);
    if day < days_in_month(year, month) {
        return Some(compose_date(year, month, day + 1));
    }
    if month < 12 {
        return Some(compose_date(year, month + 1, 1));
    }
    if year >= 9999 {
        return None;
    }
    year += 1;
    Some(compose_date(year, 1, 1))
}

/// Deterministic challenge seed for `date_yyyymmdd` (stable across platforms).
#[must_use]
pub const fn daily_seed(date_yyyymmdd: u32) -> u32 {
    // Mix the date through a Murmur-style finalizer so consecutive days produce
    // wildly different decks instead of near-identical rotations.
    let mut x = date_yyyymmdd.wrapping_mul(0x9E37_79B9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x = x.wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    x
}

// ============================================================================
// Medals & goals
// ============================================================================

/// Daily challenge medal tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DailyMedal {
    Bronze,
    Silver,
    Gold,
}

impl DailyMedal {
    /// All three tiers, easiest first.
    pub const ALL: [Self; 3] = [Self::Bronze, Self::Silver, Self::Gold];

    /// Compact stable identifier (`"bronze"` / `"silver"` / `"gold"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bronze => "bronze",
            Self::Silver => "silver",
            Self::Gold => "gold",
        }
    }

    /// Parse [`Self::as_str`] output.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bronze" => Some(Self::Bronze),
            "silver" => Some(Self::Silver),
            "gold" => Some(Self::Gold),
            _ => None,
        }
    }

    /// Globally-comparable daily points for this medal.
    #[must_use]
    pub const fn points(self) -> u32 {
        match self {
            Self::Bronze => 10,
            Self::Silver => 25,
            Self::Gold => 50,
        }
    }

    /// Four-language display name.
    #[must_use]
    pub fn name(self, locale: Locale) -> &'static str {
        match self {
            Self::Bronze => match locale {
                Locale::ZhHans => "铜牌",
                Locale::ZhHant => "銅牌",
                Locale::En => "Bronze",
                Locale::Ja => "ブロンズ",
            },
            Self::Silver => match locale {
                Locale::ZhHans => "银牌",
                Locale::ZhHant => "銀牌",
                Locale::En => "Silver",
                Locale::Ja => "シルバー",
            },
            Self::Gold => match locale {
                Locale::ZhHans => "金牌",
                Locale::ZhHant => "金牌",
                Locale::En => "Gold",
                Locale::Ja => "ゴールド",
            },
        }
    }
}

/// One medal's objective, evaluated against a finished match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum DailyGoal {
    /// Win the round outright (draw is not enough).
    Win,
    /// Win with a margin of at least `n` points (`7-3` => margin `4`).
    WinByAtLeast(u8),
    /// Draw or win the round.
    DrawOrWin,
    /// Win the round with a margin of at least `n` **and** finish with all
    /// five original cards still under Player control (no losses).
    FlawlessWinByAtLeast(u8),
}

impl DailyGoal {
    /// Evaluate this goal against a finished [`MatchState`].
    #[must_use]
    pub fn is_satisfied(self, state: &MatchState) -> bool {
        let player = state.score(Owner::Player);
        let opponent = state.score(Owner::Opponent);
        let margin = i16::from(player) - i16::from(opponent);
        match self {
            Self::Win => margin > 0,
            Self::WinByAtLeast(n) => margin >= i16::from(n),
            Self::DrawOrWin => margin >= 0,
            Self::FlawlessWinByAtLeast(n) => {
                margin >= i16::from(n) && state.score(Owner::Opponent) == 0
            }
        }
    }
}

/// The three medal objectives for one daily challenge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyMedalTargets {
    pub bronze: DailyGoal,
    pub silver: DailyGoal,
    pub gold: DailyGoal,
}

impl DailyMedalTargets {
    /// Objective for `medal`.
    #[must_use]
    pub const fn goal(self, medal: DailyMedal) -> DailyGoal {
        match medal {
            DailyMedal::Bronze => self.bronze,
            DailyMedal::Silver => self.silver,
            DailyMedal::Gold => self.gold,
        }
    }

    /// All three `(medal, goal)` pairs, easiest first.
    pub fn iter(self) -> impl Iterator<Item = (DailyMedal, DailyGoal)> {
        DailyMedal::ALL
            .into_iter()
            .map(move |medal| (medal, self.goal(medal)))
    }
}

// ============================================================================
// Curated themes
// ============================================================================

/// One curated FFVIII-flavoured daily theme (region rules + tactical identity).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyTheme {
    /// Stable slug (`"balamb_open"`, `"galbadia_plus"`, ...).
    pub id: &'static str,
    /// Region whose canonical rule set this theme evokes.
    pub region: RegionId,
    /// Rule bitmask applied to the challenge.
    pub rules: RuleFlags,
    /// Trade rule applied after the match.
    pub trade_rule: TradeRule,
    /// Recommended AI difficulty tier for the opponent.
    pub ai_tier: AiTier,
    /// Short tactical tip shown beside the board.
    pub tip: LocalizedText,
    /// Four-language theme name.
    pub title: LocalizedText,
}

impl DailyTheme {
    /// Four-language theme name resolved for `locale`.
    #[must_use]
    pub fn title_for(self, locale: Locale) -> &'static str {
        self.title.get(locale)
    }
}

/// The curated 14-theme daily rotation.
///
/// Every theme carries at least one special rule so a daily run is never a
/// plain vanilla board; the cycle deliberately alternates between
/// capture-shaping rules (`Same` / `Plus` / `Same Wall`), information rules
/// (`Open`), and chaos rules (`Random` / `Sudden Death` / `Elemental`).
pub static DAILY_THEMES: [DailyTheme; DAILY_THEME_COUNT] = [
    DailyTheme {
        id: "balamb_open",
        region: RegionId::Balamb,
        rules: RuleFlags::from_bits(RuleFlags::OPEN),
        trade_rule: TradeRule::One,
        ai_tier: AiTier::Novice,
        tip: LocalizedText::new(
            "巴拉姆风格：明牌开局，把点数压到对手必输的边上。",
            "巴拉姆風格：明牌開局，把點數壓到對手必輸的邊上。",
            "Balamb style: Open cards. Squeeze the edge your opponent cannot answer.",
            "バラム流：オープン。相手が返せない辺へ圧をかける。",
        ),
        title: LocalizedText::new(
            "巴拉姆明牌日",
            "巴拉姆明牌日",
            "Balamb Open Day",
            "バラム・オープンの日",
        ),
    },
    DailyTheme {
        id: "galbadia_same",
        region: RegionId::Galbadia,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::SAME),
        trade_rule: TradeRule::Diff,
        ai_tier: AiTier::Tactician,
        tip: LocalizedText::new(
            "加尔巴迪亚风格：Same 连携，两次同数能掀翻整条边。",
            "加爾巴迪亞風格：Same 連攜，兩次同數能掀翻整條邊。",
            "Galbadian style: chain Same flips to overturn a whole flank.",
            "ガルバディア流：セイム連鎖で一辺を丸ごとひっくり返す。",
        ),
        title: LocalizedText::new(
            "加尔巴迪亚同数日",
            "加爾巴迪亞同數日",
            "Galbadia Same Day",
            "ガルバディア・セイムの日",
        ),
    },
    DailyTheme {
        id: "trabia_plus",
        region: RegionId::Trabia,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::PLUS),
        trade_rule: TradeRule::One,
        ai_tier: AiTier::Tactician,
        tip: LocalizedText::new(
            "托拉比亚风格：Plus 讲究求和，两边点数和相等即翻。",
            "托拉比亞風格：Plus 講究求和，兩邊點數和相等即翻。",
            "Trabian style: Plus sums. Equal edge totals cascade the board.",
            "トラビア流：プラスは合計値。同値の合計で連鎖する。",
        ),
        title: LocalizedText::new(
            "托拉比亚加算日",
            "托拉比亞加算日",
            "Trabia Plus Day",
            "トラビア・プラスの日",
        ),
    },
    DailyTheme {
        id: "centra_wall",
        region: RegionId::Centra,
        rules: RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::SAME_WALL),
        trade_rule: TradeRule::Direct,
        ai_tier: AiTier::Seed,
        tip: LocalizedText::new(
            "森特拉遗迹风格：Same Wall 让棋盘边缘也算同数。",
            "森特拉遺跡風格：Same Wall 讓棋盤邊緣也算同數。",
            "Centra ruins: Same Wall counts the board frame as a matching edge.",
            "セントラ遺跡：セイムウォールは盤の外枠も同値扱い。",
        ),
        title: LocalizedText::new(
            "森特拉同数墙日",
            "森特拉同數牆日",
            "Centra Same Wall Day",
            "セントラ・セイムウォールの日",
        ),
    },
    DailyTheme {
        id: "dollet_elemental",
        region: RegionId::Dollet,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::ELEMENTAL),
        trade_rule: TradeRule::One,
        ai_tier: AiTier::Seed,
        tip: LocalizedText::new(
            "多尔风格：元素格加一减一，属性能白送一分。",
            "多爾風格：元素格加一減一，屬性能白送一分。",
            "Dollet style: elemental tiles swing a rank by ±1 — match your element.",
            "ドール流：属性マスは±1。属性を合わせれば容易に勝てる。",
        ),
        title: LocalizedText::new(
            "多尔元素日",
            "多爾元素日",
            "Dollet Elemental Day",
            "ドール・エレメンタルの日",
        ),
    },
    DailyTheme {
        id: "fh_random",
        region: RegionId::Fh,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::RANDOM | RuleFlags::SAME),
        trade_rule: TradeRule::Diff,
        ai_tier: AiTier::Seed,
        tip: LocalizedText::new(
            "渔人地平线风格：随机手牌 + Same，靠临场读牌取胜。",
            "漁人地平線風格：隨機手牌 + Same，靠臨場讀牌取勝。",
            "Fisherman's Horizon: Random hands plus Same rewards improvisation.",
            "フィッシャーマンズ・ホライズン：ランダム＋セイムで即興力勝負。",
        ),
        title: LocalizedText::new(
            "渔人地平线随机日",
            "漁人地平線隨機日",
            "FH Random Day",
            "FHランダムの日",
        ),
    },
    DailyTheme {
        id: "lunar_sudden",
        region: RegionId::Lunar,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::SUDDEN_DEATH),
        trade_rule: TradeRule::All,
        ai_tier: AiTier::CcMaster,
        tip: LocalizedText::new(
            "月之箱风格：Sudden Death 让平局变成加赛，绝不留 5-5。",
            "月之箱風格：Sudden Death 讓平局變成加賽，絕不留 5-5。",
            "Lunar Cry: Sudden Death turns every 5-5 into a rematch.",
            "ルナ・クライ：サドンデスで5-5は再戦になる。",
        ),
        title: LocalizedText::new(
            "月之箱绝杀日",
            "月之箱絕殺日",
            "Lunar Sudden Death Day",
            "ルナ・サドンデスの日",
        ),
    },
    DailyTheme {
        id: "esthar_plus_wall",
        region: RegionId::Esthar,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::PLUS | RuleFlags::SAME_WALL),
        trade_rule: TradeRule::Direct,
        ai_tier: AiTier::CcMaster,
        tip: LocalizedText::new(
            "埃斯塔风格：Plus 与 Same Wall 同时生效，边角全是陷阱。",
            "埃斯塔風格：Plus 與 Same Wall 同時生效，邊角全是陷阱。",
            "Esthar tech: Plus and Same Wall together make every corner a trap.",
            "エスタ技術：プラスとセイムウォールの併用で角は全て罠。",
        ),
        title: LocalizedText::new(
            "埃斯塔双阱日",
            "埃斯塔雙阱日",
            "Esthar Twin Trap Day",
            "エスタ・ダブルトラップの日",
        ),
    },
    DailyTheme {
        id: "balamb_garden_exam",
        region: RegionId::Balamb,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::ELEMENTAL | RuleFlags::PLUS),
        trade_rule: TradeRule::One,
        ai_tier: AiTier::Seed,
        tip: LocalizedText::new(
            "巴拉姆学院考试：元素 + Plus，考的是算牌而非运气。",
            "巴拉姆學院考試：元素 + Plus，考的是算牌而非運氣。",
            "Balamb Garden exam: Elemental plus Plus — arithmetic, not luck.",
            "バラム学園試験：属性＋プラス。運ではなく計算力。",
        ),
        title: LocalizedText::new(
            "巴拉姆学院考试日",
            "巴拉姆學院考試日",
            "Balamb Garden Exam Day",
            "バラム学園試験の日",
        ),
    },
    DailyTheme {
        id: "galbadia_prison_break",
        region: RegionId::Galbadia,
        rules: RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::PLUS | RuleFlags::SUDDEN_DEATH),
        trade_rule: TradeRule::All,
        ai_tier: AiTier::Grandmaster,
        tip: LocalizedText::new(
            "沙漠监狱风格：Same + Plus + 加赛，任何一步都可能全盘翻转。",
            "沙漠監獄風格：Same + Plus + 加賽，任何一步都可能全盤翻轉。",
            "D-District Prison: Same, Plus and Sudden Death — one move flips everything.",
            "ディストリクトプリズン：セイム＋プラス＋サドンデス。一手で全反転。",
        ),
        title: LocalizedText::new(
            "沙漠监狱越狱日",
            "沙漠監獄越獄日",
            "Prison Break Day",
            "プリズン・ブレイクの日",
        ),
    },
    DailyTheme {
        id: "trabia_orphanage",
        region: RegionId::Trabia,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::ELEMENTAL),
        trade_rule: TradeRule::Diff,
        ai_tier: AiTier::Tactician,
        tip: LocalizedText::new(
            "托拉比亚孤儿院：暖场规则，先把 Same 连携练熟。",
            "托拉比亞孤兒院：暖場規則，先把 Same 連攜練熟。",
            "Trabia orphanage: a warm-up board — drill your Same chains first.",
            "トラビア孤児院：ウォームアップ。まずセイム連鎖を練習。",
        ),
        title: LocalizedText::new(
            "托拉比亚孤儿院日",
            "托拉比亞孤兒院日",
            "Trabia Orphanage Day",
            "トラビア孤児院の日",
        ),
    },
    DailyTheme {
        id: "centra_excavation",
        region: RegionId::Centra,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::PLUS | RuleFlags::RANDOM),
        trade_rule: TradeRule::Direct,
        ai_tier: AiTier::CcMaster,
        tip: LocalizedText::new(
            "森特拉发掘：随机手牌 + Plus，听天由命之前先把和算清。",
            "森特拉發掘：隨機手牌 + Plus，聽天由命之前先把和算清。",
            "Centra excavation: Random plus Plus — compute the sums before you pray.",
            "セントラ発掘：ランダム＋プラス。祈る前に合計を計算せよ。",
        ),
        title: LocalizedText::new(
            "森特拉发掘日",
            "森特拉發掘日",
            "Centra Excavation Day",
            "セントラ発掘の日",
        ),
    },
    DailyTheme {
        id: "dollet_artist",
        region: RegionId::Dollet,
        rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::ELEMENTAL | RuleFlags::SAME),
        trade_rule: TradeRule::One,
        ai_tier: AiTier::Novice,
        tip: LocalizedText::new(
            "多尔画家之子：轻松一日，练熟元素格与 Same 的配合。",
            "多爾畫家之子：輕鬆一日，練熟元素格與 Same 的配合。",
            "Dollet artist's son: an easy day — elemental tiles plus gentle Same practice.",
            "ドールの画家の息子：軽めの一日。属性マスとセイムの合わせを練習。",
        ),
        title: LocalizedText::new(
            "多尔画家之子日",
            "多爾畫家之子日",
            "Dollet Artist Day",
            "ドール画家の息子の日",
        ),
    },
    DailyTheme {
        id: "esthar_grandmaster",
        region: RegionId::Esthar,
        rules: RuleFlags::from_bits(
            RuleFlags::OPEN
                | RuleFlags::SAME
                | RuleFlags::PLUS
                | RuleFlags::SAME_WALL
                | RuleFlags::ELEMENTAL,
        ),
        trade_rule: TradeRule::All,
        ai_tier: AiTier::Grandmaster,
        tip: LocalizedText::new(
            "埃斯塔终局：全规则齐上，这是给王牌卡手的最高考卷。",
            "埃斯塔終局：全規則齊上，這是給王牌卡手的最高考卷。",
            "Esthar finale: every rule at once — the true ace's examination.",
            "エスタ終局：全ルール同時。真のエースへの最終試験。",
        ),
        title: LocalizedText::new(
            "埃斯塔终局日",
            "埃斯塔終局日",
            "Esthar Grandmaster Day",
            "エスタ・グランドマスターの日",
        ),
    },
];

/// Resolve the curated theme for `date_yyyymmdd` (stable 14-day rotation).
#[must_use]
pub fn theme_for_date(date_yyyymmdd: u32) -> &'static DailyTheme {
    // Count real days since the epoch so the rotation advances exactly one step
    // per calendar day, including across month and year boundaries.
    let serial = day_serial(date_yyyymmdd).unwrap_or(0);
    let index = serial.rem_euclid(DAILY_THEME_COUNT as i64) as usize;
    &DAILY_THEMES[index]
}

// ============================================================================
// DailyChallenge
// ============================================================================

/// One fully-specified, globally identical daily challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyChallenge {
    /// Schema version of this challenge document.
    pub schema_version: u32,
    /// Calendar day as `yyyymmdd` (e.g. `20261217`).
    pub date_yyyymmdd: u32,
    /// Curated theme slug (`"galbadia_same"`, ...).
    pub theme_id: String,
    /// Region whose identity the theme evokes.
    pub region: RegionId,
    /// Challenge rule bitmask (never empty).
    pub rules: RuleFlags,
    /// Rule fidelity profile.
    pub profile: RuleProfile,
    /// Trade rule applied after the match.
    pub trade_rule: TradeRule,
    /// Deterministic 9-cell element board.
    pub cell_elements: [Element; 9],
    /// Challenge deck dealt to the Player.
    pub player_hand: [CardId; DAILY_CARDS_PER_SIDE],
    /// Deterministic opponent deck.
    pub opponent_hand: [CardId; DAILY_CARDS_PER_SIDE],
    /// Recommended AI tier for the opponent.
    pub recommended_ai_tier: AiTier,
    /// Bronze / Silver / Gold objectives.
    pub medal_targets: DailyMedalTargets,
    /// Four-language challenge title.
    pub title: LocalizedText,
    /// Four-language tactical tip.
    pub tip: LocalizedText,
    /// Deterministic match seed.
    pub seed: u32,
}

impl DailyChallenge {
    /// Build the challenge for `date_yyyymmdd`.
    ///
    /// Returns `None` only when `date_yyyymmdd` is not a real calendar day.
    #[must_use]
    pub fn for_date(date_yyyymmdd: u32) -> Option<Self> {
        if !is_valid_date(date_yyyymmdd) {
            return None;
        }
        let theme = theme_for_date(date_yyyymmdd);
        let seed = daily_seed(date_yyyymmdd);
        let mut rng = Mulberry32::new(seed);

        // Deal from the full 110-card pool so a daily deck is always legal.
        let mut pool: Vec<CardId> = (0..CARD_COUNT)
            .filter_map(|id| CardId::try_from(id).ok())
            .collect();
        rng.shuffle(&mut pool);
        let mut player_hand = [0u8; DAILY_CARDS_PER_SIDE];
        let mut opponent_hand = [0u8; DAILY_CARDS_PER_SIDE];
        player_hand.copy_from_slice(&pool[0..DAILY_CARDS_PER_SIDE]);
        opponent_hand.copy_from_slice(&pool[DAILY_CARDS_PER_SIDE..DAILY_CARDS_PER_SIDE * 2]);

        let cell_elements = if theme.rules.has(RuleFlags::ELEMENTAL) {
            generate_elements(theme.rules, &mut rng)
        } else {
            [Element::None; 9]
        };

        Some(Self {
            schema_version: DAILY_SCHEMA_VERSION,
            date_yyyymmdd,
            theme_id: theme.id.to_owned(),
            region: theme.region,
            rules: theme.rules,
            profile: RuleProfile::Ps1Canonical,
            trade_rule: theme.trade_rule,
            cell_elements,
            player_hand,
            opponent_hand,
            recommended_ai_tier: theme.ai_tier,
            medal_targets: DailyMedalTargets {
                bronze: DailyGoal::Win,
                silver: DailyGoal::WinByAtLeast(2),
                gold: DailyGoal::FlawlessWinByAtLeast(4),
            },
            title: theme.title,
            tip: theme.tip,
            seed,
        })
    }

    /// Build the challenge for the 1-based `day` of `year`/`month`.
    #[must_use]
    pub fn for_calendar(year: u32, month: u32, day: u32) -> Option<Self> {
        Self::for_date(compose_date(year, month, day))
    }

    /// The challenge that follows this one (next calendar day).
    #[must_use]
    pub fn next(&self) -> Option<Self> {
        next_date(self.date_yyyymmdd).and_then(Self::for_date)
    }

    /// The challenge that preceded this one (previous calendar day).
    #[must_use]
    pub fn previous(&self) -> Option<Self> {
        previous_date(self.date_yyyymmdd).and_then(Self::for_date)
    }

    /// Resolved four-language title.
    #[must_use]
    pub fn title_for(&self, locale: Locale) -> &'static str {
        self.title.get(locale)
    }

    /// Resolved four-language tactical tip.
    #[must_use]
    pub fn tip_for(&self, locale: Locale) -> &'static str {
        self.tip.get(locale)
    }

    /// True when this challenge uses the optional custom practice deck mode
    /// (the Player brings their own five cards instead of the dealt set).
    #[must_use]
    pub fn supports_practice_deck(&self) -> bool {
        true
    }

    /// Effective Player deck: the dealt challenge deck, or `practice_deck` when
    /// practice mode is enabled.
    #[must_use]
    pub fn player_deck(
        &self,
        practice_deck: Option<[CardId; DAILY_CARDS_PER_SIDE]>,
    ) -> [CardId; DAILY_CARDS_PER_SIDE] {
        practice_deck.unwrap_or(self.player_hand)
    }

    /// Build a playable [`MatchState`] for this challenge.
    ///
    /// `practice_deck` replaces the dealt Player hand (practice mode); pass
    /// `None` to play the official daily deck.
    pub fn to_match_state(
        &self,
        practice_deck: Option<[CardId; DAILY_CARDS_PER_SIDE]>,
    ) -> Result<MatchState, crate::state::MatchError> {
        let config = crate::state::MatchConfig {
            seed: self.seed,
            rules: self.rules,
            profile: self.profile,
            trade_rule: self.trade_rule,
            custom_initial_elements: if self.rules.has(RuleFlags::ELEMENTAL) {
                Some(self.cell_elements)
            } else {
                None
            },
            ..crate::state::MatchConfig::default()
        };
        MatchState::new(config, self.player_deck(practice_deck), self.opponent_hand)
    }

    /// Evaluate `state` and return the highest medal earned (`None` = no medal).
    #[must_use]
    pub fn medal_for_state(&self, state: &MatchState) -> Option<DailyMedal> {
        DailyMedal::ALL
            .into_iter()
            .rev()
            .find(|&medal| self.medal_targets.goal(medal).is_satisfied(state))
    }

    /// Evaluate `state` into a [`DailyOutcome`].
    #[must_use]
    pub fn evaluate(&self, state: &MatchState) -> DailyOutcome {
        let player_score = state.score(Owner::Player);
        let opponent_score = state.score(Owner::Opponent);
        let outcome = state.match_outcome();
        let margin = i16::from(player_score) - i16::from(opponent_score);
        let medal = self.medal_for_state(state);
        DailyOutcome {
            date_yyyymmdd: self.date_yyyymmdd,
            theme_id: self.theme_id.clone(),
            outcome,
            player_score,
            opponent_score,
            margin,
            medal,
            points: medal.map_or(0, DailyMedal::points),
        }
    }
}

// ============================================================================
// DailyOutcome
// ============================================================================

/// Result of one daily challenge attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyOutcome {
    /// Calendar day (`yyyymmdd`).
    pub date_yyyymmdd: u32,
    /// Theme slug played.
    pub theme_id: String,
    /// Final match outcome.
    pub outcome: Option<MatchOutcome>,
    /// Player's final card count (`0..=10`).
    pub player_score: u8,
    /// Opponent's final card count (`0..=10`).
    pub opponent_score: u8,
    /// `player_score - opponent_score`.
    pub margin: i16,
    /// Highest medal earned, if any.
    pub medal: Option<DailyMedal>,
    /// Daily points awarded (`0` without a medal).
    pub points: u32,
}

impl DailyOutcome {
    /// True when the Player won the round outright.
    #[must_use]
    pub fn is_win(&self) -> bool {
        self.margin > 0
    }

    /// True when the attempt earned at least a Bronze medal.
    #[must_use]
    pub fn is_completed(&self) -> bool {
        self.medal.is_some()
    }
}

// ============================================================================
// DailyRecord / DailyHistory
// ============================================================================

/// Persistent per-day completion record (`serde` cursor for Wave 6 `storage.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyRecord {
    /// Calendar day (`yyyymmdd`).
    pub date_yyyymmdd: u32,
    /// Theme slug played.
    pub theme_id: String,
    /// Best medal earned across attempts (`None` when never completed).
    pub best_medal: Option<DailyMedal>,
    /// Best `player_score - opponent_score` across attempts.
    pub best_margin: i16,
    /// Best player card count across attempts.
    pub best_player_score: u8,
    /// Total attempts made that day.
    pub attempts: u16,
    /// Accumulated daily points awarded that day.
    pub points: u32,
}

impl DailyRecord {
    /// A fresh record for `challenge` with no attempts yet.
    #[must_use]
    pub fn new(challenge: &DailyChallenge) -> Self {
        Self {
            date_yyyymmdd: challenge.date_yyyymmdd,
            theme_id: challenge.theme_id.clone(),
            best_medal: None,
            best_margin: i16::MIN,
            best_player_score: 0,
            attempts: 0,
            points: 0,
        }
    }

    /// Fold one attempt into this record (keeps only improving values).
    pub fn absorb(&mut self, outcome: &DailyOutcome) {
        self.attempts = self.attempts.saturating_add(1);
        self.best_margin = self.best_margin.max(outcome.margin);
        self.best_player_score = self.best_player_score.max(outcome.player_score);
        if let Some(new) = outcome.medal
            && self.best_medal.is_none_or(|old| new > old)
        {
            self.points = self.points.saturating_add(outcome.points);
            self.best_medal = Some(new);
        }
    }

    /// True when at least one medal was earned that day.
    #[must_use]
    pub fn is_completed(&self) -> bool {
        self.best_medal.is_some()
    }

    /// Safe best margin (`i16::MIN` sentinel becomes `0`).
    #[must_use]
    pub fn displayed_margin(&self) -> i16 {
        if self.best_margin == i16::MIN {
            0
        } else {
            self.best_margin
        }
    }
}

/// Persistent daily challenge history with streak tracking.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DailyHistory {
    /// Schema version.
    pub schema_version: u32,
    /// Records keyed by `yyyymmdd`.
    pub records: BTreeMap<u32, DailyRecord>,
    /// Longest consecutive completed-day streak ever recorded.
    pub best_streak: u32,
}

impl DailyHistory {
    /// Empty history at the current schema version.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schema_version: DAILY_SCHEMA_VERSION,
            records: BTreeMap::new(),
            best_streak: 0,
        }
    }

    /// Record (or upgrade) the entry for `outcome.date_yyyymmdd`.
    ///
    /// Panic-free by construction: callers that need the folded record should
    /// follow up with [`Self::get`].
    pub fn record_outcome(&mut self, outcome: &DailyOutcome) {
        let date = outcome.date_yyyymmdd;
        let theme_id = outcome.theme_id.clone();
        self.records
            .entry(date)
            .or_insert_with(|| DailyRecord {
                date_yyyymmdd: date,
                theme_id,
                best_medal: None,
                best_margin: i16::MIN,
                best_player_score: 0,
                attempts: 0,
                points: 0,
            })
            .absorb(outcome);
        let streak = self.compute_streak_ending_at(date);
        self.best_streak = self.best_streak.max(streak);
    }

    /// Look up the record for `date_yyyymmdd`.
    #[must_use]
    pub fn get(&self, date_yyyymmdd: u32) -> Option<&DailyRecord> {
        self.records.get(&date_yyyymmdd)
    }

    /// True when `date_yyyymmdd` was completed (at least Bronze).
    #[must_use]
    pub fn is_completed(&self, date_yyyymmdd: u32) -> bool {
        self.records
            .get(&date_yyyymmdd)
            .is_some_and(DailyRecord::is_completed)
    }

    /// Total number of completed days.
    #[must_use]
    pub fn completed_days(&self) -> usize {
        self.records.values().filter(|r| r.is_completed()).count()
    }

    /// Total accumulated daily points.
    #[must_use]
    pub fn total_points(&self) -> u32 {
        self.records.values().map(|r| r.points).sum()
    }

    /// Count of days completed with each medal tier (`[bronze, silver, gold]`).
    #[must_use]
    pub fn medal_counts(&self) -> [usize; 3] {
        let mut counts = [0usize; 3];
        for record in self.records.values() {
            if let Some(medal) = record.best_medal {
                let idx = match medal {
                    DailyMedal::Bronze => 0,
                    DailyMedal::Silver => 1,
                    DailyMedal::Gold => 2,
                };
                counts[idx] += 1;
            }
        }
        counts
    }

    /// Consecutive completed days ending exactly at `date_yyyymmdd`
    /// (`0` when that day is not completed).
    #[must_use]
    pub fn compute_streak_ending_at(&self, date_yyyymmdd: u32) -> u32 {
        if !self.is_completed(date_yyyymmdd) {
            return 0;
        }
        let mut streak = 0u32;
        let mut cursor = Some(date_yyyymmdd);
        while let Some(date) = cursor {
            if !self.is_completed(date) {
                break;
            }
            streak = streak.saturating_add(1);
            cursor = previous_date(date);
        }
        streak
    }

    /// Current active streak: consecutive completed days counting back from
    /// `today` (a not-yet-completed today does not break yesterday's streak).
    #[must_use]
    pub fn current_streak(&self, today: u32) -> u32 {
        if self.is_completed(today) {
            return self.compute_streak_ending_at(today);
        }
        previous_date(today).map_or(0, |yesterday| self.compute_streak_ending_at(yesterday))
    }

    /// Most recently completed day, if any.
    #[must_use]
    pub fn latest_completed_date(&self) -> Option<u32> {
        self.records
            .values()
            .filter(|r| r.is_completed())
            .map(|r| r.date_yyyymmdd)
            .next_back()
    }

    /// Serialize to a JSON string (for Wave 6 `storage.rs`).
    pub fn to_json_string(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Deserialize from a JSON string produced by [`Self::to_json_string`].
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

/// Look up which catalog cards make up a daily deck (convenience for the TUI).
#[must_use]
pub fn deck_names<'a>(
    catalog: &'a CardCatalog,
    deck: &[CardId; DAILY_CARDS_PER_SIDE],
) -> [&'a str; DAILY_CARDS_PER_SIDE] {
    let mut names = [""; DAILY_CARDS_PER_SIDE];
    for (slot, &card_id) in deck.iter().enumerate() {
        if let Some(card) = catalog.get(card_id) {
            names[slot] = card.name_en.as_str();
        }
    }
    names
}
