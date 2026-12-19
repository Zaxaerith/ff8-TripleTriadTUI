// SPDX-License-Identifier: GPL-3.0-only
//! Deterministic 110-card meta statistics and deck-building analyzer.
//!
//! Two complementary, fully deterministic (no I/O) analyses are provided:
//!
//! 1. **Static evaluation** ([`static_analysis`]): geometric strength of every card — rank
//!    sum, best corner double-edge, best edge triple-edge, center anti-flip resilience,
//!    Ace count, matching-element upside and level efficiency.
//! 2. **Self-play simulation** ([`run_meta_stats`]): balanced seeded matches played by a
//!    lightweight deterministic 2-ply engine under a chosen rule preset, yielding per-card
//!    appearance win rate, average net card differential, average flips caused, per-level
//!    top-card rankings and a validated recommended five-card deck.
//!
//! Every report derives `serde::Serialize` so the `ttt-engine meta-stats --json` CLI and the
//! Wave 6 honor/codex panels can consume it directly.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use ttt_core::{
    CARDS_PER_LEVEL, CardCatalog, CardCategory, CardDef, CardId, CardRanks, Element, LEVEL_COUNT,
    MatchConfig, MatchOutcome, MatchPhase, MatchState, Mulberry32, Owner, RuleFlags, RuleProfile,
    TradeRule,
};

use crate::{AiDifficulty, GoalMode, SearchConfig, analyze_multipv};

/// Schema version for JSON meta-stat reports.
pub const META_STATS_SCHEMA_VERSION: u32 = 1;
/// Number of cards included in the overall top-card list.
pub const META_TOP_OVERALL_LIMIT: usize = 10;
/// Number of cards recommended for a deck.
pub const META_RECOMMENDED_DECK_SIZE: usize = 5;
/// Default number of simulated games (10 full 11-game cycles over all 110 cards).
pub const META_DEFAULT_GAMES: u32 = 110;
/// Default per-level leaderboard length.
pub const META_DEFAULT_TOP_PER_LEVEL: usize = 3;

/// Rule environment preset for the meta simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MetaRulePreset {
    /// `Open` only: baseline perfect-information game.
    OpenBasic,
    /// `Open + Same + Plus`: tactical combo environment.
    OpenSamePlus,
    /// `Open + Elemental`: element cell environment.
    OpenElemental,
    /// `Open + Same + Plus + Elemental`: full tactical environment.
    OpenSamePlusElemental,
}

impl MetaRulePreset {
    /// All presets in canonical order.
    pub const ALL: [Self; 4] = [
        Self::OpenBasic,
        Self::OpenSamePlus,
        Self::OpenElemental,
        Self::OpenSamePlusElemental,
    ];

    /// Rule bits implied by the preset.
    pub const fn rules(self) -> RuleFlags {
        match self {
            Self::OpenBasic => RuleFlags::from_bits(RuleFlags::OPEN),
            Self::OpenSamePlus => {
                RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::PLUS)
            }
            Self::OpenElemental => RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::ELEMENTAL),
            Self::OpenSamePlusElemental => RuleFlags::from_bits(
                RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::PLUS | RuleFlags::ELEMENTAL,
            ),
        }
    }

    /// Lower-case kebab-case identifier used by serde and the CLI.
    pub const fn code(self) -> &'static str {
        match self {
            Self::OpenBasic => "open-basic",
            Self::OpenSamePlus => "open-same-plus",
            Self::OpenElemental => "open-elemental",
            Self::OpenSamePlusElemental => "open-same-plus-elemental",
        }
    }

    /// Human-readable label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenBasic => "Open basic",
            Self::OpenSamePlus => "Open + Same + Plus",
            Self::OpenElemental => "Open + Elemental",
            Self::OpenSamePlusElemental => "Open + Same + Plus + Elemental",
        }
    }

    /// Parse a preset code (case-insensitive; `_` is accepted in place of `-`).
    pub fn from_code(code: &str) -> Option<Self> {
        let normalized = code.trim().to_ascii_lowercase().replace('_', "-");
        match normalized.as_str() {
            "open-basic" | "open" | "basic" => Some(Self::OpenBasic),
            "open-same-plus" | "same-plus" | "tactical" => Some(Self::OpenSamePlus),
            "open-elemental" | "elemental" => Some(Self::OpenElemental),
            "open-same-plus-elemental" | "same-plus-elemental" | "tactical-elemental" => {
                Some(Self::OpenSamePlusElemental)
            }
            _ => None,
        }
    }
}

/// Configuration for [`run_meta_stats`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaStatsConfig {
    /// Rule preset applied to all simulated matches.
    pub preset: MetaRulePreset,
    /// Number of self-play matches (`0` yields a static-only report).
    pub games: u32,
    /// Base deterministic seed.
    pub seed: u32,
    /// Rule profile applied to simulated matches.
    pub profile: RuleProfile,
    /// Trade rule applied to simulated matches.
    pub trade_rule: TradeRule,
    /// Number of cards listed per level in the leaderboard (clamped to `1..=11`).
    pub top_per_level: usize,
}

impl Default for MetaStatsConfig {
    fn default() -> Self {
        Self {
            preset: MetaRulePreset::OpenBasic,
            games: META_DEFAULT_GAMES,
            seed: 0x5454_0001,
            profile: RuleProfile::Ps1Canonical,
            trade_rule: TradeRule::One,
            top_per_level: META_DEFAULT_TOP_PER_LEVEL,
        }
    }
}

impl MetaStatsConfig {
    /// Convenience constructor for a preset with default games/seed/settings.
    pub fn for_preset(preset: MetaRulePreset) -> Self {
        Self {
            preset,
            ..Self::default()
        }
    }
}

/// Static geometric profile of one card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardStaticProfile {
    pub card_id: CardId,
    pub slug: String,
    pub name_en: String,
    pub level: u8,
    pub element: Element,
    pub category: CardCategory,
    pub ranks: CardRanks,
    /// Sum of all four ranks (`4..=40`).
    pub rank_sum: u8,
    /// NW corner strength (right + down).
    pub corner_nw: u8,
    /// NE corner strength (left + down).
    pub corner_ne: u8,
    /// SW corner strength (right + up).
    pub corner_sw: u8,
    /// SE corner strength (left + up).
    pub corner_se: u8,
    /// Best corner double-edge strength.
    pub corner_best: u8,
    /// North edge-middle strength (left + right + down).
    pub edge_north: u8,
    /// West edge-middle strength (up + down + right).
    pub edge_west: u8,
    /// East edge-middle strength (up + down + left).
    pub edge_east: u8,
    /// South edge-middle strength (up + right + left).
    pub edge_south: u8,
    /// Best edge triple-edge strength.
    pub edge_best: u8,
    /// Center resilience: the weakest of the four ranks (min rank).
    pub center_anti_flip: u8,
    /// Number of sides equal to `10` (Ace).
    pub a_count: u8,
    /// Number of sides equal to `9` on an elemental card (become A under matching element +1).
    pub elemental_bonus: u8,
    /// Weighted composite static score.
    pub static_score: f32,
    /// `static_score / level`, rounded to two decimals.
    pub level_efficiency: f32,
}

/// Simulated per-card statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardSimStat {
    pub card_id: CardId,
    pub slug: String,
    pub name_en: String,
    pub level: u8,
    pub element: Element,
    pub appearances: u32,
    pub wins: u32,
    pub draws: u32,
    pub losses: u32,
    /// `(wins + 0.5 * draws) / appearances` in `0.0..=1.0` (0 if unseen).
    pub win_rate: f32,
    /// Mean final team card differential in games where this card appeared.
    pub avg_net_card_diff: f32,
    /// Mean number of cards flipped by resolving this card's placement (direct + combo).
    pub avg_flips_caused: f32,
    pub static_score: f32,
    /// `win_rate * 100 + avg_net_card_diff * 4 + static_score * 0.25` (static-only fallback
    /// `static_score * 0.25` when the card never appeared).
    pub composite_score: f32,
}

/// One entry in a per-level leaderboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelTopCard {
    pub rank: usize,
    pub card_id: CardId,
    pub name_en: String,
    pub win_rate: f32,
    pub avg_net_card_diff: f32,
    pub static_score: f32,
    pub composite_score: f32,
}

/// Per-level top-card leaderboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelRanking {
    pub level: u8,
    pub top_cards: Vec<LevelTopCard>,
}

/// Recommended five-card deck with a deterministic validation batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecommendedDeck {
    pub card_ids: Vec<CardId>,
    pub names: Vec<String>,
    pub avg_composite_score: f32,
    pub total_static_score: f32,
    pub validation_games: u32,
    pub validation_wins: u32,
    pub validation_draws: u32,
    pub validation_losses: u32,
    /// `(wins + 0.5 * draws) / validation_games` for the recommended deck.
    pub validation_win_rate: f32,
}

/// Complete JSON-serializable meta report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaStatsReport {
    pub schema_version: u32,
    pub preset: MetaRulePreset,
    pub rules_hex: u8,
    pub profile: RuleProfile,
    pub trade_rule: TradeRule,
    pub games: u32,
    pub seed: u32,
    pub card_count: usize,
    pub static_profiles: Vec<CardStaticProfile>,
    pub sim_stats: Vec<CardSimStat>,
    pub top_overall: Vec<CardId>,
    pub level_rankings: Vec<LevelRanking>,
    pub recommended_deck: RecommendedDeck,
}

fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

fn round3(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

fn round4(value: f32) -> f32 {
    (value * 10_000.0).round() / 10_000.0
}

/// Compute the static geometric profile of a single card.
pub fn static_card_profile(card: &CardDef) -> CardStaticProfile {
    let ranks = card.ranks;
    let up = ranks.up;
    let right = ranks.right;
    let down = ranks.down;
    let left = ranks.left;

    let rank_sum = up + right + down + left;

    let corner_nw = right + down;
    let corner_ne = left + down;
    let corner_sw = right + up;
    let corner_se = left + up;
    let corner_best = corner_nw.max(corner_ne).max(corner_sw).max(corner_se);

    let edge_north = left + right + down;
    let edge_west = up + down + right;
    let edge_east = up + down + left;
    let edge_south = up + right + left;
    let edge_best = edge_north.max(edge_west).max(edge_east).max(edge_south);

    let center_anti_flip = up.min(right).min(down).min(left);
    let sides = [up, right, down, left];
    let a_count = sides.iter().filter(|&&rank| rank == 10).count() as u8;
    let elemental_bonus = if card.element == Element::None {
        0
    } else {
        sides.iter().filter(|&&rank| rank == 9).count() as u8
    };

    let static_score = round2(
        f32::from(rank_sum)
            + f32::from(corner_best) * 0.5
            + f32::from(edge_best) * 0.35
            + f32::from(center_anti_flip) * 0.5
            + f32::from(a_count) * 2.0
            + f32::from(elemental_bonus) * 0.5,
    );
    let level_efficiency = round2(static_score / f32::from(card.level.max(1)));

    CardStaticProfile {
        card_id: card.id,
        slug: card.slug.clone(),
        name_en: card.name_en.clone(),
        level: card.level,
        element: card.element,
        category: card.category,
        ranks,
        rank_sum,
        corner_nw,
        corner_ne,
        corner_sw,
        corner_se,
        corner_best,
        edge_north,
        edge_west,
        edge_east,
        edge_south,
        edge_best,
        center_anti_flip,
        a_count,
        elemental_bonus,
        static_score,
        level_efficiency,
    }
}

/// Static profiles for all cards of a catalog, in catalog order.
pub fn static_analysis(catalog: &CardCatalog) -> Vec<CardStaticProfile> {
    catalog.cards.iter().map(static_card_profile).collect()
}

#[derive(Debug, Clone, Default)]
struct SimAccum {
    appearances: u32,
    wins: u32,
    draws: u32,
    losses: u32,
    net_diff_sum: i64,
    flips_caused_sum: u64,
}

struct SimMatchResult {
    outcome: MatchOutcome,
    score_player: u8,
    score_opponent: u8,
    flips_by_card: Vec<u32>,
}

fn sim_search_config() -> SearchConfig {
    SearchConfig {
        difficulty: AiDifficulty::Tactician,
        goal: GoalMode::MaxDiff,
        seed: 1,
        movetime_ms: None,
        max_depth: Some(2),
        max_nodes: None,
        multipv: 1,
        determinizations: 8,
        risk_aversion: 0,
        hash_mb: 8,
        threads: 1,
        exact_solve: false,
    }
}

#[derive(Clone, Copy)]
struct SimRules {
    rules: RuleFlags,
    profile: RuleProfile,
    trade_rule: TradeRule,
}

fn simulate_match(
    catalog: &CardCatalog,
    env: SimRules,
    seed: u32,
    first_turn: Option<Owner>,
    player_hand: [CardId; 5],
    opponent_hand: [CardId; 5],
) -> Option<SimMatchResult> {
    let config = MatchConfig {
        seed,
        rules: env.rules,
        profile: env.profile,
        trade_rule: env.trade_rule,
        first_turn,
        max_sudden_death_rounds: Some(4),
        ..MatchConfig::default()
    };
    let mut state = MatchState::new(config, player_hand, opponent_hand).ok()?;
    let mut flips_by_card = vec![0u32; catalog.cards.len()];
    let search_cfg = sim_search_config();

    loop {
        match state.phase() {
            MatchPhase::InProgress => {
                let view = state.to_bot_view(state.turn());
                let result = analyze_multipv(&view, catalog, &search_cfg);
                let action = result.best_move?;
                let resolution = state.apply_move(action, catalog).ok()?;
                let idx = usize::from(resolution.card_id);
                if let Some(slot) = flips_by_card.get_mut(idx) {
                    *slot += resolution.total_flips() as u32;
                }
            }
            MatchPhase::SuddenDeathPending { .. } => {
                state.advance_sudden_death().ok()?;
            }
            MatchPhase::Finished(outcome) => {
                return Some(SimMatchResult {
                    outcome,
                    score_player: state.score(Owner::Player),
                    score_opponent: state.score(Owner::Opponent),
                    flips_by_card,
                });
            }
        }
    }
}

fn record_card(
    accum: &mut SimAccum,
    outcome: MatchOutcome,
    owner: Owner,
    score_player: u8,
    score_opponent: u8,
    flips: u32,
) {
    accum.appearances += 1;
    match outcome {
        MatchOutcome::Draw => accum.draws += 1,
        MatchOutcome::Win(winner) if winner == owner => accum.wins += 1,
        MatchOutcome::Win(_) => accum.losses += 1,
    }
    let net = if owner == Owner::Player {
        i32::from(score_player) - i32::from(score_opponent)
    } else {
        i32::from(score_opponent) - i32::from(score_player)
    };
    accum.net_diff_sum += i64::from(net);
    accum.flips_caused_sum += u64::from(flips);
}

fn composite_score(win_rate: f32, avg_net: f32, static_score: f32, appearances: u32) -> f32 {
    if appearances == 0 {
        round2(static_score * 0.25)
    } else {
        round2(win_rate * 100.0 + avg_net * 4.0 + static_score * 0.25)
    }
}

fn rank_order(a: &CardSimStat, b: &CardSimStat) -> Ordering {
    b.composite_score
        .total_cmp(&a.composite_score)
        .then_with(|| b.win_rate.total_cmp(&a.win_rate))
        .then_with(|| b.static_score.total_cmp(&a.static_score))
        .then_with(|| a.card_id.cmp(&b.card_id))
}

fn deal_validation_hand(
    catalog: &CardCatalog,
    excluded: &[CardId],
    rng: &mut Mulberry32,
) -> [CardId; 5] {
    let mut pool: Vec<CardId> = catalog
        .cards
        .iter()
        .filter(|card| !excluded.contains(&card.id))
        .map(|card| card.id)
        .collect();
    rng.shuffle(&mut pool);
    let mut hand = [0u8; 5];
    hand.copy_from_slice(&pool[0..5]);
    hand
}

/// Run the static + deterministic simulation meta analysis.
///
/// When `config.games == 0`, simulation is skipped: `sim_stats` still lists every card with
/// zero appearances and static-only composite scores, and the recommended deck is chosen from
/// static strength alone.
pub fn run_meta_stats(catalog: &CardCatalog, config: &MetaStatsConfig) -> MetaStatsReport {
    let static_profiles = static_analysis(catalog);
    let static_by_id: Vec<f32> = static_profiles
        .iter()
        .map(|profile| profile.static_score)
        .collect();
    let rules = config.preset.rules();
    let top_per_level = config.top_per_level.clamp(1, CARDS_PER_LEVEL);

    let mut accum = vec![SimAccum::default(); catalog.cards.len()];
    let mut total_games = 0u32;

    if config.games > 0 {
        let mut rng = Mulberry32::new(config.seed ^ 0x4D45_5441);
        let pool: Vec<CardId> = catalog.cards.iter().map(|card| card.id).collect();
        let mut deck = pool.clone();
        rng.shuffle(&mut deck);
        let mut cursor = 0usize;

        for game_index in 0..config.games {
            if cursor + 10 > deck.len() {
                deck.copy_from_slice(&pool);
                rng.shuffle(&mut deck);
                cursor = 0;
            }
            let mut player_hand = [0u8; 5];
            player_hand.copy_from_slice(&deck[cursor..cursor + 5]);
            let mut opponent_hand = [0u8; 5];
            opponent_hand.copy_from_slice(&deck[cursor + 5..cursor + 10]);
            cursor += 10;

            let match_seed = config
                .seed
                .wrapping_add(game_index.wrapping_mul(0x9E37_79B9))
                .wrapping_add(0x4D45_5441);
            let first_turn = Some(if game_index.is_multiple_of(2) {
                Owner::Player
            } else {
                Owner::Opponent
            });

            let Some(result) = simulate_match(
                catalog,
                SimRules {
                    rules,
                    profile: config.profile,
                    trade_rule: config.trade_rule,
                },
                match_seed,
                first_turn,
                player_hand,
                opponent_hand,
            ) else {
                continue;
            };
            total_games += 1;

            for &card_id in &player_hand {
                let flips = result
                    .flips_by_card
                    .get(usize::from(card_id))
                    .copied()
                    .unwrap_or(0);
                record_card(
                    &mut accum[usize::from(card_id)],
                    result.outcome,
                    Owner::Player,
                    result.score_player,
                    result.score_opponent,
                    flips,
                );
            }
            for &card_id in &opponent_hand {
                let flips = result
                    .flips_by_card
                    .get(usize::from(card_id))
                    .copied()
                    .unwrap_or(0);
                record_card(
                    &mut accum[usize::from(card_id)],
                    result.outcome,
                    Owner::Opponent,
                    result.score_player,
                    result.score_opponent,
                    flips,
                );
            }
        }
    }

    let mut sim_stats: Vec<CardSimStat> = catalog
        .cards
        .iter()
        .map(|card| {
            let acc = &accum[usize::from(card.id)];
            let static_score = static_by_id
                .get(usize::from(card.id))
                .copied()
                .unwrap_or(0.0);
            let win_rate = if acc.appearances == 0 {
                0.0
            } else {
                (acc.wins as f32 + 0.5 * acc.draws as f32) / acc.appearances as f32
            };
            let avg_net = if acc.appearances == 0 {
                0.0
            } else {
                acc.net_diff_sum as f32 / acc.appearances as f32
            };
            let avg_flips = if acc.appearances == 0 {
                0.0
            } else {
                acc.flips_caused_sum as f32 / acc.appearances as f32
            };
            let composite = composite_score(win_rate, avg_net, static_score, acc.appearances);
            CardSimStat {
                card_id: card.id,
                slug: card.slug.clone(),
                name_en: card.name_en.clone(),
                level: card.level,
                element: card.element,
                appearances: acc.appearances,
                wins: acc.wins,
                draws: acc.draws,
                losses: acc.losses,
                win_rate: round4(win_rate),
                avg_net_card_diff: round3(avg_net),
                avg_flips_caused: round3(avg_flips),
                static_score,
                composite_score: composite,
            }
        })
        .collect();

    let mut overall_order: Vec<usize> = (0..sim_stats.len()).collect();
    overall_order.sort_by(|&a, &b| rank_order(&sim_stats[a], &sim_stats[b]));
    let top_overall: Vec<CardId> = overall_order
        .iter()
        .take(META_TOP_OVERALL_LIMIT)
        .map(|&idx| sim_stats[idx].card_id)
        .collect();

    let mut level_rankings = Vec::with_capacity(LEVEL_COUNT);
    for level in 1..=10u8 {
        let mut indices: Vec<usize> = (0..sim_stats.len())
            .filter(|&idx| sim_stats[idx].level == level)
            .collect();
        indices.sort_by(|&a, &b| rank_order(&sim_stats[a], &sim_stats[b]));
        let top_cards = indices
            .into_iter()
            .take(top_per_level)
            .enumerate()
            .map(|(rank_idx, idx)| {
                let stat = &sim_stats[idx];
                LevelTopCard {
                    rank: rank_idx + 1,
                    card_id: stat.card_id,
                    name_en: stat.name_en.clone(),
                    win_rate: stat.win_rate,
                    avg_net_card_diff: stat.avg_net_card_diff,
                    static_score: stat.static_score,
                    composite_score: stat.composite_score,
                }
            })
            .collect();
        level_rankings.push(LevelRanking { level, top_cards });
    }

    let recommended_ids: Vec<CardId> = overall_order
        .iter()
        .take(META_RECOMMENDED_DECK_SIZE)
        .map(|&idx| sim_stats[idx].card_id)
        .collect();
    let recommended_names: Vec<String> = recommended_ids
        .iter()
        .map(|&card_id| catalog.card(card_id).name_en.clone())
        .collect();
    let avg_composite_score = round2(
        recommended_ids
            .iter()
            .map(|&card_id| sim_stats[usize::from(card_id)].composite_score)
            .sum::<f32>()
            / META_RECOMMENDED_DECK_SIZE as f32,
    );
    let total_static_score = round2(
        recommended_ids
            .iter()
            .map(|&card_id| static_by_id[usize::from(card_id)])
            .sum::<f32>(),
    );

    let validation_games =
        if config.games == 0 || recommended_ids.len() < META_RECOMMENDED_DECK_SIZE {
            0
        } else {
            (config.games / 5).clamp(4, 22)
        };
    let mut validation_wins = 0u32;
    let mut validation_draws = 0u32;
    let mut validation_losses = 0u32;
    if validation_games > 0 {
        let mut deck_hand = [0u8; 5];
        deck_hand.copy_from_slice(&recommended_ids);
        let mut rng = Mulberry32::new(config.seed ^ 0x5641_4C49);
        for game_index in 0..validation_games {
            let opponent_hand = deal_validation_hand(catalog, &recommended_ids, &mut rng);
            let deck_is_player = game_index.is_multiple_of(2);
            let (player_hand, opponent_hand) = if deck_is_player {
                (deck_hand, opponent_hand)
            } else {
                (opponent_hand, deck_hand)
            };
            let match_seed = config
                .seed
                .wrapping_add(game_index.wrapping_mul(0x9E37_79B9))
                .wrapping_add(0x5641_4C49);
            let first_turn = Some(if game_index.is_multiple_of(2) {
                Owner::Player
            } else {
                Owner::Opponent
            });
            let Some(result) = simulate_match(
                catalog,
                SimRules {
                    rules,
                    profile: config.profile,
                    trade_rule: config.trade_rule,
                },
                match_seed,
                first_turn,
                player_hand,
                opponent_hand,
            ) else {
                continue;
            };
            let deck_owner = if deck_is_player {
                Owner::Player
            } else {
                Owner::Opponent
            };
            match result.outcome {
                MatchOutcome::Draw => validation_draws += 1,
                MatchOutcome::Win(winner) if winner == deck_owner => validation_wins += 1,
                MatchOutcome::Win(_) => validation_losses += 1,
            }
        }
    }
    let validation_win_rate = if validation_games == 0 {
        0.0
    } else {
        (validation_wins as f32 + 0.5 * validation_draws as f32) / validation_games as f32
    };

    MetaStatsReport {
        schema_version: META_STATS_SCHEMA_VERSION,
        preset: config.preset,
        rules_hex: rules.0,
        profile: config.profile,
        trade_rule: config.trade_rule,
        games: total_games,
        seed: config.seed,
        card_count: catalog.cards.len(),
        static_profiles,
        sim_stats: std::mem::take(&mut sim_stats),
        top_overall,
        level_rankings,
        recommended_deck: RecommendedDeck {
            card_ids: recommended_ids,
            names: recommended_names,
            avg_composite_score,
            total_static_score,
            validation_games,
            validation_wins,
            validation_draws,
            validation_losses,
            validation_win_rate: round4(validation_win_rate),
        },
    }
}

/// Serialize an arena report to pretty JSON.
pub fn arena_report_json(report: &crate::arena::ArenaReport) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(report)
}

/// Serialize a meta report to pretty JSON.
pub fn meta_stats_json(report: &MetaStatsReport) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canonical_catalog;
    use ttt_core::CARD_COUNT;

    #[test]
    fn presets_and_codes_roundtrip() {
        for preset in MetaRulePreset::ALL {
            assert_eq!(MetaRulePreset::from_code(preset.code()), Some(preset));
            assert!(preset.rules().has(RuleFlags::OPEN));
        }
        assert!(
            MetaRulePreset::OpenSamePlus
                .rules()
                .has(RuleFlags::SAME | RuleFlags::PLUS)
        );
        assert!(
            MetaRulePreset::OpenElemental
                .rules()
                .has(RuleFlags::ELEMENTAL)
        );
        assert_eq!(MetaRulePreset::from_code("nope"), None);
        let _ = CARD_COUNT;
    }

    #[test]
    fn static_profiles_cover_all_cards_consistently() {
        let catalog = canonical_catalog();
        let profiles = static_analysis(catalog);
        assert_eq!(profiles.len(), CARD_COUNT);
        let mut per_level = [0usize; LEVEL_COUNT];
        for profile in &profiles {
            let r = profile.ranks;
            assert_eq!(
                profile.rank_sum,
                r.up + r.right + r.down + r.left,
                "rank_sum mismatch for {}",
                profile.slug
            );
            assert_eq!(profile.corner_nw, r.right + r.down);
            assert_eq!(profile.corner_ne, r.left + r.down);
            assert_eq!(profile.corner_sw, r.right + r.up);
            assert_eq!(profile.corner_se, r.left + r.up);
            assert_eq!(
                profile.corner_best,
                profile
                    .corner_nw
                    .max(profile.corner_ne)
                    .max(profile.corner_sw)
                    .max(profile.corner_se)
            );
            assert_eq!(
                profile.edge_best,
                profile
                    .edge_north
                    .max(profile.edge_west)
                    .max(profile.edge_east)
                    .max(profile.edge_south)
            );
            assert_eq!(
                profile.center_anti_flip,
                r.up.min(r.right).min(r.down).min(r.left)
            );
            let a_count = [r.up, r.right, r.down, r.left]
                .iter()
                .filter(|&&v| v == 10)
                .count() as u8;
            assert_eq!(profile.a_count, a_count);
            assert!(profile.static_score > 0.0);
            assert!(
                (profile.level_efficiency
                    - round2(profile.static_score / f32::from(profile.level)))
                .abs()
                    < 1e-4
            );
            per_level[usize::from(profile.level - 1)] += 1;
        }
        assert_eq!(per_level, [CARDS_PER_LEVEL; LEVEL_COUNT]);
    }

    #[test]
    fn static_only_meta_report_has_full_schema() {
        let catalog = canonical_catalog();
        let config = MetaStatsConfig {
            preset: MetaRulePreset::OpenElemental,
            games: 0,
            seed: 7,
            ..MetaStatsConfig::default()
        };
        let report = run_meta_stats(catalog, &config);
        assert_eq!(report.schema_version, META_STATS_SCHEMA_VERSION);
        assert_eq!(report.card_count, CARD_COUNT);
        assert_eq!(report.static_profiles.len(), CARD_COUNT);
        assert_eq!(report.sim_stats.len(), CARD_COUNT);
        assert!(report.sim_stats.iter().all(|stat| stat.appearances == 0));
        assert_eq!(report.top_overall.len(), META_TOP_OVERALL_LIMIT);
        assert_eq!(report.level_rankings.len(), LEVEL_COUNT);
        assert!(
            report
                .level_rankings
                .iter()
                .all(|ranking| ranking.top_cards.len() == META_DEFAULT_TOP_PER_LEVEL)
        );
        assert_eq!(
            report.recommended_deck.card_ids.len(),
            META_RECOMMENDED_DECK_SIZE
        );
        let mut unique = report.recommended_deck.card_ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), META_RECOMMENDED_DECK_SIZE);
        assert_eq!(report.recommended_deck.validation_games, 0);
        let json = meta_stats_json(&report).expect("serialize meta report");
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(parsed["card_count"], 110);
        assert_eq!(parsed["schema_version"], 1);
    }
}
