// SPDX-License-Identifier: GPL-3.0-only
//! Deterministic standalone SeeD single-elimination tournament.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bot_view::OpponentPoolPrior;
use crate::cards::{CARD_COUNT, CardCatalog};
use crate::career::{CareerError, CareerProfile};
use crate::rng::Mulberry32;
use crate::rules::{RuleError, deal_npc_hand, draw_random_owned_hand};
use crate::state::{MatchConfig, MatchError, MatchOutcome, MatchState};
use crate::types::{CardId, Owner, RuleFlags, RuleProfile, TradeRule};
use crate::world::{AiTier, NpcDef, NpcRoleTag, RegionId, WorldCatalog};

pub const TOURNAMENT_ENTRANT_COUNT: usize = 16;
pub const TOURNAMENT_ROUND_COUNT: usize = 4;
pub const TOURNAMENT_PLAYER_ID: &str = "player";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TournamentRound {
    RoundOf16,
    Quarterfinal,
    Semifinal,
    Final,
}

impl TournamentRound {
    pub const ALL: [Self; TOURNAMENT_ROUND_COUNT] = [
        Self::RoundOf16,
        Self::Quarterfinal,
        Self::Semifinal,
        Self::Final,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn next(self) -> Option<Self> {
        match self {
            Self::RoundOf16 => Some(Self::Quarterfinal),
            Self::Quarterfinal => Some(Self::Semifinal),
            Self::Semifinal => Some(Self::Final),
            Self::Final => None,
        }
    }

    pub const fn region(self) -> RegionId {
        match self {
            Self::RoundOf16 => RegionId::Balamb,
            Self::Quarterfinal => RegionId::Galbadia,
            Self::Semifinal => RegionId::Trabia,
            Self::Final => RegionId::Lunar,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TournamentStatus {
    InProgress,
    Champion,
    Eliminated,
}

impl TournamentStatus {
    pub const fn is_finished(self) -> bool {
        !matches!(self, Self::InProgress)
    }
}

/// Snapshot of a canonical NPC's public tournament pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TournamentNpc {
    pub npc_id: String,
    pub region_id: RegionId,
    pub ai_tier: AiTier,
    pub card_levels: Vec<u8>,
    pub rare_card_ids: Vec<CardId>,
    level_mask: u8,
}

impl From<&NpcDef> for TournamentNpc {
    fn from(npc: &NpcDef) -> Self {
        Self {
            npc_id: npc.id.clone(),
            region_id: npc.region_id,
            ai_tier: npc.ai_tier,
            card_levels: npc.card_levels.clone(),
            rare_card_ids: npc.rare_card_ids.clone(),
            level_mask: npc.level_mask(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TournamentEntrant {
    Player,
    Npc(TournamentNpc),
}

impl TournamentEntrant {
    pub fn name_key_or_id(&self) -> &str {
        match self {
            Self::Player => TOURNAMENT_PLAYER_ID,
            Self::Npc(npc) => &npc.npc_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TournamentBracketMatch {
    /// Indices into the fixed 16-entrant roster; later rounds are populated by winners.
    pub slots: [Option<u8>; 2],
    #[serde(default)]
    pub winner_slot: Option<u8>,
    /// Left/right score for simulated NPC matches. Player results use their actual outcome.
    #[serde(default)]
    pub scores: Option<[u8; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TournamentBracketRound {
    pub round: TournamentRound,
    pub region_id: RegionId,
    pub rules: RuleFlags,
    pub matches: Vec<TournamentBracketMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulatedBracketMatch {
    pub round: TournamentRound,
    pub winner_name_key_or_id: String,
    pub loser_name_key_or_id: String,
    pub winner_score: u8,
    pub loser_score: u8,
}

/// Public information before a player match; the actual dealt hand stays in MatchState.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TournamentOpponentScout {
    pub npc_id: String,
    pub region_id: RegionId,
    pub round: TournamentRound,
    pub match_region_id: RegionId,
    pub rules: RuleFlags,
    pub ai_tier: AiTier,
    pub card_levels: Vec<u8>,
    pub level_range: (u8, u8),
    pub possible_rare_cards: Vec<CardId>,
}

#[derive(Debug, Error)]
pub enum TournamentError {
    #[error("tournament has already ended")]
    NotInProgress,
    #[error("the current player match is already started")]
    MatchAlreadyStarted,
    #[error("start the current player match before recording its outcome")]
    MatchNotStarted,
    #[error("tournament is not finished")]
    NotFinished,
    #[error("tournament result has already been recorded")]
    AlreadyRecorded,
    #[error(transparent)]
    Match(#[from] MatchError),
    #[error(transparent)]
    Rule(#[from] RuleError),
    #[error(transparent)]
    Career(#[from] CareerError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TournamentRunState {
    seed: u64,
    rng: Mulberry32,
    player_deck: [CardId; 5],
    entrants: [TournamentEntrant; TOURNAMENT_ENTRANT_COUNT],
    bracket: [TournamentBracketRound; TOURNAMENT_ROUND_COUNT],
    round: TournamentRound,
    status: TournamentStatus,
    match_seed: u32,
    #[serde(default)]
    match_started: bool,
    #[serde(default)]
    player_wins: u8,
    #[serde(default)]
    simulated_matches: Vec<SimulatedBracketMatch>,
    #[serde(default)]
    history_started: bool,
    #[serde(default)]
    history_recorded: bool,
}

impl TournamentRunState {
    /// Start a standalone exhibition cup with a caller-selected five-card roster.
    pub fn new(seed: u64, player_deck: [CardId; 5]) -> Result<Self, TournamentError> {
        for id in player_deck {
            if usize::from(id) >= CARD_COUNT {
                return Err(MatchError::InvalidCardId(id).into());
            }
        }

        let mut mixer = Mulberry32::new((seed >> 32) as u32);
        let mut rng = Mulberry32::new(seed as u32 ^ mixer.next_u32());
        let world = WorldCatalog::canonical();
        let mut available: Vec<_> = world.npcs.iter().collect();
        let entrants = std::array::from_fn(|slot| {
            if slot == 0 {
                TournamentEntrant::Player
            } else {
                TournamentEntrant::Npc(draw_entrant(&mut available, slot, &mut rng).into())
            }
        });
        let bracket = TournamentRound::ALL.map(|round| {
            let region_id = round.region();
            let matches = (0..(TOURNAMENT_ENTRANT_COUNT >> (round.index() + 1)))
                .map(|index| TournamentBracketMatch {
                    slots: if round == TournamentRound::RoundOf16 {
                        [Some((index * 2) as u8), Some((index * 2 + 1) as u8)]
                    } else {
                        [None, None]
                    },
                    winner_slot: None,
                    scores: None,
                })
                .collect();
            TournamentBracketRound {
                round,
                region_id,
                rules: world
                    .region(region_id)
                    .expect("canonical region")
                    .initial_rule_flags(),
                matches,
            }
        });

        Ok(Self {
            seed,
            player_deck,
            entrants,
            bracket,
            round: TournamentRound::RoundOf16,
            status: TournamentStatus::InProgress,
            match_seed: rng.next_u32(),
            rng,
            match_started: false,
            player_wins: 0,
            simulated_matches: Vec::with_capacity(11),
            history_started: false,
            history_recorded: false,
        })
    }

    /// Select a legal owned deck (or the career's active deck) without modifying the save.
    pub fn from_career(
        seed: u64,
        career: &CareerProfile,
        deck: Option<[CardId; 5]>,
    ) -> Result<Self, TournamentError> {
        let deck = deck.unwrap_or(career.active_deck);
        career.validate_owned_deck(deck)?;
        Self::new(seed, deck)
    }

    pub const fn seed(&self) -> u64 {
        self.seed
    }
    pub const fn current_round(&self) -> TournamentRound {
        self.round
    }
    pub const fn status(&self) -> TournamentStatus {
        self.status
    }
    pub const fn player_wins(&self) -> u8 {
        self.player_wins
    }
    pub const fn match_started(&self) -> bool {
        self.match_started
    }
    pub const fn player_deck(&self) -> &[CardId; 5] {
        &self.player_deck
    }
    pub const fn entrants(&self) -> &[TournamentEntrant; TOURNAMENT_ENTRANT_COUNT] {
        &self.entrants
    }
    pub const fn bracket(&self) -> &[TournamentBracketRound; TOURNAMENT_ROUND_COUNT] {
        &self.bracket
    }
    pub fn simulated_matches(&self) -> &[SimulatedBracketMatch] {
        &self.simulated_matches
    }

    pub fn current_opponent_scout(&self) -> Option<TournamentOpponentScout> {
        if self.status.is_finished() {
            return None;
        }
        let bracket = &self.bracket[self.round.index()];
        let npc = self.npc(bracket.matches[0].slots[1].expect("player opponent assigned"));
        let possible_rare_cards = npc
            .rare_card_ids
            .iter()
            .copied()
            .filter(|id| !self.player_deck.contains(id))
            .collect::<Vec<_>>();
        let min_level = *npc.card_levels.iter().min().expect("canonical NPC pool");
        let max_level = *npc.card_levels.iter().max().expect("canonical NPC pool");
        let max_level = possible_rare_cards.iter().fold(max_level, |max, &id| {
            max.max(CardCatalog::canonical().card(id).level)
        });
        Some(TournamentOpponentScout {
            npc_id: npc.npc_id.clone(),
            region_id: npc.region_id,
            round: self.round,
            match_region_id: bracket.region_id,
            rules: bracket.rules,
            ai_tier: npc.ai_tier,
            card_levels: npc.card_levels.clone(),
            level_range: (min_level, max_level),
            possible_rare_cards,
        })
    }

    /// Deterministically reconstruct the current attempt's initial match state.
    pub fn match_state(&self, catalog: &CardCatalog) -> Result<MatchState, TournamentError> {
        let scout = self
            .current_opponent_scout()
            .ok_or(TournamentError::NotInProgress)?;
        let bracket = &self.bracket[self.round.index()];
        let npc = self.npc(bracket.matches[0].slots[1].expect("player opponent assigned"));
        let mut rng = Mulberry32::new(self.match_seed);
        let opponent_hand = deal_npc_hand(
            catalog,
            &scout.possible_rare_cards,
            npc.level_mask,
            50,
            &mut rng,
        )?;
        let player_hand = if scout.rules.has(RuleFlags::RANDOM) {
            // The selected five-card roster is the entire tournament inventory.
            let mut counts = [0; CARD_COUNT];
            for id in self.player_deck {
                counts[usize::from(id)] += 1;
            }
            draw_random_owned_hand(&counts, &mut rng)?
        } else {
            self.player_deck
        };
        Ok(MatchState::new(
            MatchConfig {
                seed: rng.next_u32(),
                rules: scout.rules,
                profile: RuleProfile::Ps1Canonical,
                trade_rule: TradeRule::None,
                no_claim: true,
                opponent_pool_prior: Some(OpponentPoolPrior {
                    allowed_levels: scout.card_levels,
                    possible_rare_cards: scout.possible_rare_cards,
                }),
                ..MatchConfig::default()
            },
            player_hand,
            opponent_hand,
        )?)
    }

    pub fn start_match(&mut self, catalog: &CardCatalog) -> Result<MatchState, TournamentError> {
        if self.match_started {
            return Err(TournamentError::MatchAlreadyStarted);
        }
        let state = self.match_state(catalog)?;
        self.match_started = true;
        Ok(state)
    }

    /// A draw retries the current match for free. A decisive outcome resolves the
    /// other matches in this bracket round and advances their winners. A player
    /// loss ends the run in that round; a final win crowns the player champion.
    pub fn record_player_match_result(
        &mut self,
        outcome: MatchOutcome,
    ) -> Result<TournamentStatus, TournamentError> {
        if self.status.is_finished() {
            return Err(TournamentError::NotInProgress);
        }
        if !self.match_started {
            return Err(TournamentError::MatchNotStarted);
        }
        self.match_started = false;
        let MatchOutcome::Win(winner) = outcome else {
            self.match_seed = self.rng.next_u32();
            return Ok(self.status);
        };

        let round_index = self.round.index();
        let opponent_slot =
            self.bracket[round_index].matches[0].slots[1].expect("player opponent assigned");
        let player_won = winner == Owner::Player;
        self.bracket[round_index].matches[0].winner_slot =
            Some(if player_won { 0 } else { opponent_slot });
        if player_won {
            self.player_wins += 1;
        }

        for index in 1..self.bracket[round_index].matches.len() {
            let [Some(left), Some(right)] = self.bracket[round_index].matches[index].slots else {
                unreachable!("round entrants assigned")
            };
            let left_strength = npc_strength(self.npc(left));
            let right_strength = npc_strength(self.npc(right));
            let left_chance = (50 + (left_strength - right_strength) / 2).clamp(15, 85) as u32;
            let left_won = self.rng.gen_range_u32(100) < left_chance;
            let (winner, loser) = if left_won {
                (left, right)
            } else {
                (right, left)
            };
            let winner_score = match self.rng.gen_range_u32(100) {
                0..=49 => 6,
                50..=79 => 7,
                80..=94 => 8,
                _ => 9,
            };
            let loser_score = 10 - winner_score;
            let scores = if left_won {
                [winner_score, loser_score]
            } else {
                [loser_score, winner_score]
            };
            let game = &mut self.bracket[round_index].matches[index];
            game.winner_slot = Some(winner);
            game.scores = Some(scores);
            self.simulated_matches.push(SimulatedBracketMatch {
                round: self.round,
                winner_name_key_or_id: self.entrants[usize::from(winner)]
                    .name_key_or_id()
                    .to_owned(),
                loser_name_key_or_id: self.entrants[usize::from(loser)]
                    .name_key_or_id()
                    .to_owned(),
                winner_score,
                loser_score,
            });
        }

        if let Some(next_round) = self.round.next() {
            let [current, next] = &mut self.bracket[round_index..=round_index + 1] else {
                unreachable!("adjacent rounds")
            };
            for (index, game) in current.matches.iter().enumerate() {
                next.matches[index / 2].slots[index % 2] = game.winner_slot;
            }
            if player_won {
                self.round = next_round;
                self.match_seed = self.rng.next_u32();
            }
        } else if player_won {
            self.status = TournamentStatus::Champion;
        }
        if !player_won {
            self.status = TournamentStatus::Eliminated;
        }
        Ok(self.status)
    }

    fn npc(&self, slot: u8) -> &TournamentNpc {
        match &self.entrants[usize::from(slot)] {
            TournamentEntrant::Npc(npc) => npc,
            TournamentEntrant::Player => unreachable!("NPC slot"),
        }
    }
}

fn tier_rank(tier: AiTier) -> i32 {
    match tier {
        AiTier::Novice => 0,
        AiTier::Tactician => 1,
        AiTier::Seed => 2,
        AiTier::CcMaster => 3,
        AiTier::Grandmaster => 4,
    }
}

fn draw_entrant<'a>(
    available: &mut Vec<&'a NpcDef>,
    slot: usize,
    rng: &mut Mulberry32,
) -> &'a NpcDef {
    // Adjacent brackets are the player's increasingly distant potential opponents.
    // The first rival is a novice/tactician; the far side strongly favors elites.
    let tier_weights = match slot {
        1 => [8, 12, 0, 0, 0],
        2..=3 => [2, 9, 12, 2, 1],
        4..=7 => [1, 3, 10, 18, 24],
        _ => [1, 2, 7, 24, 36],
    };
    let weight = |npc: &NpcDef| {
        let base = tier_weights[tier_rank(npc.ai_tier) as usize];
        let special = !npc.rare_card_ids.is_empty()
            || matches!(
                npc.role_tag,
                NpcRoleTag::RareHolder | NpcRoleTag::CcGroup | NpcRoleTag::Queen
            );
        if slot >= 4 && special { base * 3 } else { base }
    };
    let total = available.iter().map(|npc| weight(npc)).sum();
    let mut roll = rng.gen_range_u32(total);
    let index = available
        .iter()
        .position(|npc| {
            let w = weight(npc);
            if roll < w {
                true
            } else {
                roll -= w;
                false
            }
        })
        .expect("weighted entrant pool");
    available.swap_remove(index)
}

fn npc_strength(npc: &TournamentNpc) -> i32 {
    let catalog = CardCatalog::canonical();
    let levels = npc
        .card_levels
        .iter()
        .copied()
        .chain(npc.rare_card_ids.iter().map(|&id| catalog.card(id).level));
    let sum: i32 = levels.map(i32::from).sum();
    let count = (npc.card_levels.len() + npc.rare_card_ids.len()) as i32;
    14 * tier_rank(npc.ai_tier) + 7 * sum / count
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TournamentHistory {
    pub total_runs: u32,
    pub championships: u32,
    pub best_round: Option<TournamentRound>,
    pub total_wins: u32,
    pub recent_seed: Option<u64>,
}

impl TournamentHistory {
    pub fn start_run(
        &mut self,
        seed: u64,
        deck: [CardId; 5],
    ) -> Result<TournamentRunState, TournamentError> {
        let mut run = TournamentRunState::new(seed, deck)?;
        self.record_start(&mut run);
        Ok(run)
    }

    pub fn start_from_career(
        &mut self,
        seed: u64,
        career: &CareerProfile,
        deck: Option<[CardId; 5]>,
    ) -> Result<TournamentRunState, TournamentError> {
        let mut run = TournamentRunState::from_career(seed, career, deck)?;
        self.record_start(&mut run);
        Ok(run)
    }

    pub fn record_finished(&mut self, run: &mut TournamentRunState) -> Result<(), TournamentError> {
        if !run.status.is_finished() {
            return Err(TournamentError::NotFinished);
        }
        if run.history_recorded {
            return Err(TournamentError::AlreadyRecorded);
        }
        self.record_start(run);
        if run.status == TournamentStatus::Champion {
            self.championships = self.championships.saturating_add(1);
        }
        self.best_round = self.best_round.max(Some(run.round));
        self.total_wins = self.total_wins.saturating_add(u32::from(run.player_wins));
        run.history_recorded = true;
        Ok(())
    }

    fn record_start(&mut self, run: &mut TournamentRunState) {
        if !run.history_started {
            self.total_runs = self.total_runs.saturating_add(1);
            self.recent_seed = Some(run.seed);
            run.history_started = true;
        }
    }
}
