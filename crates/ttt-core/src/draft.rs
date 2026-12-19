// SPDX-License-Identifier: GPL-3.0-only
//! Deterministic, standalone SeeD draft expedition using canonical FFVIII matches.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::{CARD_COUNT, CardCatalog, FIRST_RARE_CARD_ID, PUPU_CARD_ID};
use crate::rng::Mulberry32;
use crate::rules::{RuleError, draw_random_owned_hand};
use crate::state::{MatchConfig, MatchError, MatchOutcome, MatchState};
use crate::types::{CardId, Owner, RuleFlags, RuleProfile, TradeRule};
use crate::world::{AiTier, RegionId, WorldCatalog};

pub const DRAFT_ROUND_COUNT: usize = 5;
pub const DRAFT_OFFER_SIZE: usize = 3;
pub const DRAFT_STAGE_COUNT: usize = 8;
pub const DRAFT_WIN_POINTS: u32 = 100;
pub const DRAFT_ABOLISH_COST: u32 = 50;
pub const DRAFT_HONOR_BONUS: u32 = 50;

pub const DRAFT_REGIONS: [RegionId; DRAFT_STAGE_COUNT] = [
    RegionId::Balamb,
    RegionId::Galbadia,
    RegionId::Dollet,
    RegionId::Fh,
    RegionId::Trabia,
    RegionId::Centra,
    RegionId::Esthar,
    RegionId::Lunar,
];

const DRAFT_LEVELS: [(u8, u8); DRAFT_ROUND_COUNT] = [(1, 3), (1, 3), (3, 5), (3, 5), (5, 7)];
const STAGE_LEVELS: [(u8, u8); DRAFT_STAGE_COUNT] = [
    (1, 2),
    (1, 3),
    (2, 4),
    (3, 5),
    (4, 6),
    (5, 7),
    (6, 9),
    (7, 10),
];
const STAGE_AI: [AiTier; DRAFT_STAGE_COUNT] = [
    AiTier::Novice,
    AiTier::Tactician,
    AiTier::Tactician,
    AiTier::Seed,
    AiTier::Seed,
    AiTier::CcMaster,
    AiTier::CcMaster,
    AiTier::Grandmaster,
];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftMode {
    #[default]
    Standard,
    Hardcore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftPhase {
    Drafting,
    Ready,
    InBattle,
    Reward,
    Completed,
    Failed,
}

impl DraftPhase {
    pub const fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

/// A fixed expedition encounter. Hand IDs are authoritative game data; AI uses BotView.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftStage {
    pub region: RegionId,
    pub rules: RuleFlags,
    pub ai_tier: AiTier,
    pub level_range: (u8, u8),
    pub opponent_hand: [CardId; 5],
    pub match_seed: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftReward {
    TakeCard {
        opponent_slot: usize,
        deck_slot: usize,
    },
    AbolishRule {
        rule_bit: u8,
    },
    Honor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftRewardOptions {
    pub opponent_hand: [CardId; 5],
    pub abolishable_rules: RuleFlags,
    pub honor_available: bool,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DraftError {
    #[error("expected expedition phase {expected:?}, found {actual:?}")]
    WrongPhase {
        expected: DraftPhase,
        actual: DraftPhase,
    },
    #[error("draft offer slot {0} is outside 0..3")]
    InvalidPickSlot(usize),
    #[error("reward card slot {0} is outside 0..5")]
    InvalidRewardSlot(usize),
    #[error("rule bit {0:#04x} cannot be abolished in the next stage")]
    InvalidAbolition(u8),
    #[error("not enough expedition points to abolish a rule")]
    InsufficientPoints,
    #[error("honor bonus is available only when there is no next special rule to abolish")]
    HonorUnavailable,
    #[error("expedition result has already been recorded")]
    AlreadyRecorded,
    #[error("expedition is not finished")]
    NotFinished,
    #[error(transparent)]
    Match(#[from] MatchError),
    #[error(transparent)]
    Rule(#[from] RuleError),
}

/// A complete, serializable expedition. Its cards and rules are local to this run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftRunState {
    seed: u64,
    mode: DraftMode,
    phase: DraftPhase,
    offers: [[CardId; DRAFT_OFFER_SIZE]; DRAFT_ROUND_COUNT],
    deck: Vec<CardId>,
    stages: [DraftStage; DRAFT_STAGE_COUNT],
    cleared_stages: u8,
    points: u32,
    retries_remaining: u8,
    attempt: u32,
    win_streak: u8,
    best_win_streak: u8,
    #[serde(default)]
    history_started: bool,
    #[serde(default)]
    history_recorded: bool,
}

impl DraftRunState {
    pub fn new(seed: u64) -> Self {
        Self::with_mode(seed, DraftMode::Standard)
    }

    pub fn with_mode(seed: u64, mode: DraftMode) -> Self {
        // Mix both halves of the caller's seed into the existing 32-bit PRNG.
        let mut mixer = Mulberry32::new((seed >> 32) as u32);
        let mut rng = Mulberry32::new(seed as u32 ^ mixer.next_u32());
        let offers = std::array::from_fn(|i| sample_cards(DRAFT_LEVELS[i], &[], &mut rng));
        let world = WorldCatalog::canonical();
        let mut used_rares = Vec::new();
        let stages = std::array::from_fn(|i| {
            let region = DRAFT_REGIONS[i];
            let opponent_hand = sample_cards(STAGE_LEVELS[i], &used_rares, &mut rng);
            used_rares.extend(
                opponent_hand
                    .iter()
                    .copied()
                    .filter(|&id| id >= FIRST_RARE_CARD_ID),
            );
            DraftStage {
                region,
                rules: world
                    .region(region)
                    .expect("canonical region")
                    .initial_rule_flags(),
                ai_tier: STAGE_AI[i],
                level_range: STAGE_LEVELS[i],
                opponent_hand,
                match_seed: rng.next_u32(),
            }
        });

        Self {
            seed,
            mode,
            phase: DraftPhase::Drafting,
            offers,
            deck: Vec::with_capacity(5),
            stages,
            cleared_stages: 0,
            points: 0,
            retries_remaining: u8::from(mode == DraftMode::Standard),
            attempt: 0,
            win_streak: 0,
            best_win_streak: 0,
            history_started: false,
            history_recorded: false,
        }
    }

    pub const fn seed(&self) -> u64 {
        self.seed
    }
    pub const fn mode(&self) -> DraftMode {
        self.mode
    }
    pub const fn phase(&self) -> DraftPhase {
        self.phase
    }
    pub const fn cleared_stages(&self) -> u8 {
        self.cleared_stages
    }
    pub const fn points(&self) -> u32 {
        self.points
    }
    pub const fn retries_remaining(&self) -> u8 {
        self.retries_remaining
    }
    pub const fn win_streak(&self) -> u8 {
        self.win_streak
    }
    pub const fn best_win_streak(&self) -> u8 {
        self.best_win_streak
    }

    pub fn deck(&self) -> &[CardId] {
        &self.deck
    }

    /// Zero-based pick index, or `None` once the five-card draft is complete.
    pub fn draft_round(&self) -> Option<usize> {
        (self.phase == DraftPhase::Drafting).then_some(self.deck.len())
    }

    pub fn current_offer(&self) -> Option<[CardId; DRAFT_OFFER_SIZE]> {
        self.draft_round().map(|round| self.offers[round])
    }

    pub fn pick_card(&mut self, slot: usize) -> Result<CardId, DraftError> {
        self.require_phase(DraftPhase::Drafting)?;
        let card = *self.offers[self.deck.len()]
            .get(slot)
            .ok_or(DraftError::InvalidPickSlot(slot))?;
        self.deck.push(card);
        if self.deck.len() == DRAFT_ROUND_COUNT {
            self.phase = DraftPhase::Ready;
        }
        Ok(card)
    }

    /// Encounter being played, or the defeated encounter while choosing its reward.
    pub fn current_stage(&self) -> Option<&DraftStage> {
        match self.phase {
            DraftPhase::Ready | DraftPhase::InBattle => {
                self.stages.get(usize::from(self.cleared_stages))
            }
            DraftPhase::Reward => self.stages.get(usize::from(self.cleared_stages - 1)),
            _ => None,
        }
    }

    /// Preview the following encounter during the reward phase.
    pub fn next_stage(&self) -> Option<&DraftStage> {
        if self.phase == DraftPhase::Reward {
            self.stages.get(usize::from(self.cleared_stages))
        } else {
            None
        }
    }

    /// Build this attempt's starting position without advancing the expedition phase.
    /// A persisted active match can use this to reconstruct its original position.
    pub fn match_state(&self) -> Result<MatchState, DraftError> {
        if self.phase != DraftPhase::Ready && self.phase != DraftPhase::InBattle {
            return Err(DraftError::WrongPhase {
                expected: DraftPhase::Ready,
                actual: self.phase,
            });
        }
        let stage = &self.stages[usize::from(self.cleared_stages)];
        let seed = stage.match_seed.wrapping_add(self.attempt);
        let player_hand = if stage.rules.has(RuleFlags::RANDOM) {
            // The expedition's entire five-card roster is its Random inventory.
            let mut counts = [0; CARD_COUNT];
            for &id in &self.deck {
                counts[usize::from(id)] += 1;
            }
            draw_random_owned_hand(&counts, &mut Mulberry32::new(seed))?
        } else {
            self.deck.as_slice().try_into().expect("five drafted cards")
        };
        Ok(MatchState::new(
            MatchConfig {
                seed,
                rules: stage.rules,
                profile: RuleProfile::Ps1Canonical,
                trade_rule: TradeRule::None,
                no_claim: true,
                ..MatchConfig::default()
            },
            player_hand,
            stage.opponent_hand,
        )?)
    }

    pub fn start_match(&mut self) -> Result<MatchState, DraftError> {
        self.require_phase(DraftPhase::Ready)?;
        let state = self.match_state()?;
        self.phase = DraftPhase::InBattle;
        Ok(state)
    }

    /// Submit one completed match outcome. Draws rematch the same stage for free;
    /// Standard spends its single regroup on the first loss, Hardcore ends immediately.
    pub fn record_match_result(&mut self, outcome: MatchOutcome) -> Result<DraftPhase, DraftError> {
        self.require_phase(DraftPhase::InBattle)?;
        match outcome {
            MatchOutcome::Win(Owner::Player) => {
                self.points += DRAFT_WIN_POINTS;
                self.cleared_stages += 1;
                self.win_streak += 1;
                self.best_win_streak = self.best_win_streak.max(self.win_streak);
                self.phase = DraftPhase::Reward;
            }
            MatchOutcome::Win(Owner::Opponent) if self.retries_remaining == 0 => {
                self.win_streak = 0;
                self.phase = DraftPhase::Failed;
            }
            MatchOutcome::Win(Owner::Opponent) | MatchOutcome::Draw => {
                if outcome == MatchOutcome::Win(Owner::Opponent) {
                    self.retries_remaining -= 1;
                }
                self.win_streak = 0;
                self.attempt = self.attempt.wrapping_add(1);
                self.phase = DraftPhase::Ready;
            }
        }
        Ok(self.phase)
    }

    pub fn reward_options(&self) -> Option<DraftRewardOptions> {
        if self.phase != DraftPhase::Reward {
            return None;
        }
        let abolishable_rules = self.next_stage().map_or(RuleFlags::empty(), |stage| {
            stage.rules.without(RuleFlags::OPEN)
        });
        Some(DraftRewardOptions {
            opponent_hand: self.stages[usize::from(self.cleared_stages - 1)].opponent_hand,
            abolishable_rules,
            honor_available: abolishable_rules.0 == 0,
        })
    }

    /// Redeem exactly one reward and advance, including the final-stage honor bonus.
    pub fn choose_reward(&mut self, reward: DraftReward) -> Result<DraftPhase, DraftError> {
        self.require_phase(DraftPhase::Reward)?;
        let options = self.reward_options().expect("reward phase");
        match reward {
            DraftReward::TakeCard {
                opponent_slot,
                deck_slot,
            } => {
                let card = *options
                    .opponent_hand
                    .get(opponent_slot)
                    .ok_or(DraftError::InvalidRewardSlot(opponent_slot))?;
                let slot = self
                    .deck
                    .get_mut(deck_slot)
                    .ok_or(DraftError::InvalidRewardSlot(deck_slot))?;
                *slot = card;
            }
            DraftReward::AbolishRule { rule_bit } => {
                if !rule_bit.is_power_of_two() || !options.abolishable_rules.has(rule_bit) {
                    return Err(DraftError::InvalidAbolition(rule_bit));
                }
                if self.points < DRAFT_ABOLISH_COST {
                    return Err(DraftError::InsufficientPoints);
                }
                self.points -= DRAFT_ABOLISH_COST;
                let next = &mut self.stages[usize::from(self.cleared_stages)];
                next.rules = next.rules.without(rule_bit);
            }
            DraftReward::Honor => {
                if !options.honor_available {
                    return Err(DraftError::HonorUnavailable);
                }
                self.points += DRAFT_HONOR_BONUS;
            }
        }
        self.attempt = 0;
        self.phase = if usize::from(self.cleared_stages) == DRAFT_STAGE_COUNT {
            DraftPhase::Completed
        } else {
            DraftPhase::Ready
        };
        Ok(self.phase)
    }

    fn require_phase(&self, expected: DraftPhase) -> Result<(), DraftError> {
        if self.phase == expected {
            Ok(())
        } else {
            Err(DraftError::WrongPhase {
                expected,
                actual: self.phase,
            })
        }
    }
}

fn sample_cards<const N: usize>(
    levels: (u8, u8),
    excluded: &[CardId],
    rng: &mut Mulberry32,
) -> [CardId; N] {
    let mut pool: Vec<CardId> = CardCatalog::canonical()
        .cards()
        .iter()
        .filter(|card| {
            (levels.0..=levels.1).contains(&card.level)
                && card.id != PUPU_CARD_ID
                && !excluded.contains(&card.id)
        })
        .map(|card| card.id)
        .collect();
    std::array::from_fn(|_| {
        let index = rng.gen_range_usize(pool.len());
        pool.swap_remove(index)
    })
}

/// Persistent statistics. Use `start_run` to count a start and `record_finished` once
/// after the run reaches Completed or Failed. The run carries its recording flags.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftHistory {
    pub total_runs: u32,
    pub completed_runs: u32,
    pub highest_win_streak: u8,
    pub best_points: u32,
    pub recent_seed: Option<u64>,
}

impl DraftHistory {
    pub fn start_run(&mut self, seed: u64, mode: DraftMode) -> DraftRunState {
        let mut run = DraftRunState::with_mode(seed, mode);
        self.record_start(&mut run);
        run
    }

    /// Fold a terminal run into the history, once. Also supports standalone runs
    /// constructed with `DraftRunState::new` by counting their start here.
    pub fn record_finished(&mut self, run: &mut DraftRunState) -> Result<(), DraftError> {
        if !run.phase.is_finished() {
            return Err(DraftError::NotFinished);
        }
        if run.history_recorded {
            return Err(DraftError::AlreadyRecorded);
        }
        self.record_start(run);
        if run.phase == DraftPhase::Completed {
            self.completed_runs = self.completed_runs.saturating_add(1);
        }
        self.highest_win_streak = self.highest_win_streak.max(run.best_win_streak);
        self.best_points = self.best_points.max(run.points);
        run.history_recorded = true;
        Ok(())
    }

    fn record_start(&mut self, run: &mut DraftRunState) {
        if !run.history_started {
            self.total_runs = self.total_runs.saturating_add(1);
            self.recent_seed = Some(run.seed);
            run.history_started = true;
        }
    }
}
