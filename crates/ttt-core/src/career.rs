// SPDX-License-Identifier: GPL-3.0-only
//! Standalone FFVIII Triple Triad career profile, rare-card singleton tracking,
//! Queen of Cards 5-step quest, CC Group 8-member chain + Ragnarok recovery,
//! General Caraway `Ifrit <-> Rinoa` event, GF/Boss trials, and NPC match setup.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::bot_view::OpponentPoolPrior;
use crate::cards::{CARD_COUNT, CardCatalog, FIRST_RARE_CARD_ID, PUPU_CARD_ID};
use crate::chronicle::{CardChronicle, RareCardEventKind};
use crate::exchange::ExchangeState;
use crate::rng::Mulberry32;
use crate::rules::{RuleError, TradeSettlement, deal_npc_hand, draw_random_owned_hand};
use crate::state::MatchOutcome;
use crate::types::{CardId, Owner, RuleFlags, TradeRule};
use crate::world::{
    AiTier, NpcRoleTag, RegionId, RuleMixOutcome, TradeEconomyEvent, WorldCatalog, WorldRulesState,
};

/// Current save schema version for [`CareerProfile`].
pub const CAREER_SCHEMA_VERSION: u32 = 1;
/// Number of standard repeatable cards (`0..=76`).
pub const COMMON_CARD_COUNT: usize = 77;
/// Maximum inventory copies per standard card (PS1 cap).
pub const MAX_COMMON_COPIES: u8 = 100;
/// Authentic PS1 2F elevator gift cards (`Geezard`, `Funguar`, `Red Bat`, `Gayla`,
/// `Gesper`, `Fastitocalon-F`, `Caterchipillar`).
pub const STARTER_HAND_CARD_IDS: [CardId; 7] = [0, 1, 3, 5, 6, 7, 9];
/// Balamb Garden wins required to unlock the CC Group challenge chain.
pub const CC_UNLOCK_BALAMB_GARDEN_WINS: u32 = 15;

pub const IFRIT_CARD_ID: CardId = 84;
pub const QUISTIS_CARD_ID: CardId = 103;
pub const RINOA_CARD_ID: CardId = 106;

pub const NPC_BALAMB_RULE_RESETTER: &str = "balamb_rule_resetter";
pub const NPC_QUEEN_OF_CARDS: &str = "queen_of_cards";
pub const NPC_QUEEN_CRASH_SITE: &str = "lunar_queen_crash_site";
pub const NPC_DOLLET_ARTIST_SON: &str = "dollet_artist_son";
pub const NPC_GENERAL_CARAWAY: &str = "deling_general_caraway";
pub const NPC_MASTER_MARTINE: &str = "fh_martine";
pub const NPC_RAGNAROK_CC_DIAMOND: &str = "ragnarok_cc_diamond";
pub const NPC_CC_KING: &str = "cc_king";

/// Unique worldwide owner of each Lv8–10 rare card (`77..=109`) and `#47 PuPu` (`docs/08` §4.1).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum RareHolder {
    Player,
    Npc(String),
    QueenOfCards,
    DolletArtistSon,
    TrialLocked(String),
    LostToNpc(String),
}

/// Errors produced by career state transitions and deck/match setup.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CareerError {
    #[error("unknown NPC id '{0}'")]
    UnknownNpc(String),
    #[error("unknown GF/Boss trial id '{0}'")]
    UnknownTrial(String),
    #[error("NPC '{0}' is currently locked")]
    NpcLocked(String),
    #[error("trial '{trial_id}' requires SeeD rank {required} (current rank {current})")]
    TrialLocked {
        trial_id: String,
        required: u8,
        current: u8,
    },
    #[error("card id {0} is out of valid range 0..110")]
    InvalidCardId(CardId),
    #[error("player does not own enough copies of card {card_id} for selected deck")]
    InsufficientCardCopies { card_id: CardId },
    #[error("rule engine error while building match setup: {0}")]
    Rule(#[from] RuleError),
}

/// Prepared match parameters and dealt hands for challenging a Career NPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpcMatchSetup {
    pub npc_id: String,
    pub region_id: RegionId,
    pub rules: RuleFlags,
    pub trade_rule: TradeRule,
    pub ai_tier: AiTier,
    pub player_hand: [CardId; 5],
    pub opponent_hand: [CardId; 5],
    /// Publicly observable opponent pool prior for non-cheat AI (`BotView`).
    pub opponent_pool_prior: OpponentPoolPrior,
    /// True if the NPC offered regional rule mixing for this challenge.
    pub offered_rule_mix: bool,
}

/// Structured summary of all career events triggered by a completed match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CareerMatchReport {
    pub npc_id: String,
    pub outcome: MatchOutcome,
    pub cards_gained: Vec<CardId>,
    pub cards_lost: Vec<CardId>,
    pub rule_mix_outcome: RuleMixOutcome,
    pub balamb_rules_reset: bool,
    pub trade_economy_event: TradeEconomyEvent,
    pub queen_moved_to: Option<RegionId>,
    /// `(step_number, created_card_id, target_npc_id)` for any newly created Queen Quest cards.
    pub queen_quest_created: Vec<(u8, CardId, String)>,
    pub caraway_ifrit_triggered: bool,
    pub cc_defeated_now: Option<String>,
    pub ragnarok_unlocked: bool,
    pub seed_rank_before: u8,
    pub seed_rank_after: u8,
}

/// Persistent standalone Triple Triad career save state (fully `serde`-serializable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CareerProfile {
    pub schema_version: u32,
    pub player_name: String,
    /// SeeD Card Rank (`1..=10`, where `10` represents Rank A).
    pub seed_rank: u8,
    pub wins: u32,
    pub losses: u32,
    pub draws: u32,
    /// Wins inside `balamb_garden` (15 unlocks CC Group).
    pub balamb_garden_wins: u32,
    /// Inventory counts (`0..=100`) for standard cards `0..=76` (length 77).
    pub common_counts: Vec<u8>,
    /// Collection discovery flags for all 110 cards `0..=109` (length 110).
    pub seen_cards: Vec<bool>,
    /// Worldwide unique ownership for all 33 Lv8–10 rare cards (`77..=109`) + `#47 PuPu`.
    pub rare_holders: BTreeMap<CardId, RareHolder>,
    /// Player's default 5-card active hand (used when `Random` is off).
    pub active_deck: [CardId; 5],
    /// Completion flags for the 5 Queen of Cards creation steps (`index = step - 1`).
    pub queen_quest_completed: [bool; 5],
    /// True once player has lost `Ifrit (#84)` to General Caraway (unlocking `Rinoa #106`).
    pub caraway_ifrit_event_triggered: bool,
    /// Defeated CC Group member NPC IDs (`cc_jack` .. `cc_king`).
    pub cc_defeated: BTreeSet<String>,
    /// Completed GF / Relic / UFO trial IDs.
    pub completed_trials: BTreeSet<String>,
    /// Dynamic 8-region rules, trade economy, and Queen of Cards location.
    pub world_rules: WorldRulesState,
    /// Permanent Garden card-exchange rewards (absent in earlier schema-v1 saves).
    #[serde(default)]
    pub exchange: ExchangeState,
    #[serde(default)]
    pub chronicle: CardChronicle,
}

impl Default for CareerProfile {
    fn default() -> Self {
        Self::new("Squall", WorldCatalog::canonical())
    }
}

impl CareerProfile {
    /// Create a fresh career save using the canonical starter gift `[0, 1, 3, 5, 6, 7, 9]`
    /// and initializing worldwide unique ownership for all 33 rare cards + PuPu.
    pub fn new(player_name: impl Into<String>, world: &WorldCatalog) -> Self {
        let mut common_counts = vec![0u8; COMMON_CARD_COUNT];
        let mut seen_cards = vec![false; CARD_COUNT];

        let starter_ids: &[CardId] = if world.starter_hand_card_ids.len() >= 5 {
            &world.starter_hand_card_ids
        } else {
            &STARTER_HAND_CARD_IDS
        };
        for &cid in starter_ids {
            let idx = usize::from(cid);
            if idx < COMMON_CARD_COUNT {
                common_counts[idx] = common_counts[idx].saturating_add(1).min(MAX_COMMON_COPIES);
            }
            if idx < CARD_COUNT {
                seen_cards[idx] = true;
            }
        }

        let active_deck = [
            starter_ids[0],
            starter_ids[1],
            starter_ids[2],
            starter_ids[3],
            starter_ids[4],
        ];

        let mut rare_holders: BTreeMap<CardId, RareHolder> = BTreeMap::new();
        for npc in &world.npcs {
            for &cid in &npc.rare_card_ids {
                rare_holders
                    .entry(cid)
                    .or_insert_with(|| RareHolder::Npc(npc.id.clone()));
            }
        }
        for member in &world.cc_group {
            if let Some(cid) = member.rare_card_id {
                rare_holders
                    .entry(cid)
                    .or_insert_with(|| RareHolder::Npc(member.npc_id.clone()));
            }
        }
        for step in &world.queen_quest {
            rare_holders.insert(step.created_card_id, RareHolder::QueenOfCards);
        }
        for trial in &world.gf_trials {
            for &cid in &trial.reward_card_ids {
                rare_holders.insert(cid, RareHolder::TrialLocked(trial.id.clone()));
            }
        }

        Self {
            schema_version: CAREER_SCHEMA_VERSION,
            player_name: player_name.into(),
            seed_rank: 1,
            wins: 0,
            losses: 0,
            draws: 0,
            balamb_garden_wins: 0,
            common_counts,
            seen_cards,
            rare_holders,
            active_deck,
            queen_quest_completed: [false; 5],
            caraway_ifrit_event_triggered: false,
            cc_defeated: BTreeSet::new(),
            completed_trials: BTreeSet::new(),
            world_rules: WorldRulesState::from_catalog(world),
            exchange: ExchangeState::default(),
            chronicle: CardChronicle::default(),
        }
    }

    /// Serialize this career profile to JSON (zero file I/O; persistence belongs to `ttt-tui`).
    pub fn to_json_string(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Deserialize a career profile from JSON.
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// True for any of the 34 singleton-tracked cards (`77..=109` or `#47 PuPu`).
    #[inline]
    pub const fn is_singleton_card(card_id: CardId) -> bool {
        card_id >= FIRST_RARE_CARD_ID || card_id == PUPU_CARD_ID
    }

    /// Current quantity of `card_id` owned by the player (`0..=100` for commons, `0..=1` for rares).
    pub fn owned_count(&self, card_id: CardId) -> u8 {
        if usize::from(card_id) >= CARD_COUNT {
            return 0;
        }
        if Self::is_singleton_card(card_id) {
            u8::from(self.rare_holders.get(&card_id) == Some(&RareHolder::Player))
        } else {
            self.common_counts
                .get(usize::from(card_id))
                .copied()
                .unwrap_or(0)
        }
    }

    /// Full 110-element inventory array directly compatible with [`draw_random_owned_hand`].
    pub fn owned_counts_110(&self) -> [u16; CARD_COUNT] {
        let mut out = [0u16; CARD_COUNT];
        for (id, slot) in out.iter_mut().enumerate() {
            *slot = u16::from(self.owned_count(id as CardId));
        }
        out
    }

    /// Count of distinct card species currently owned (`0..=110`).
    pub fn unique_owned_cards(&self) -> usize {
        (0..CARD_COUNT)
            .filter(|&id| self.owned_count(id as CardId) > 0)
            .count()
    }

    /// Inspect the unique worldwide [`RareHolder`] for a Lv8–10 card or `#47 PuPu`.
    pub fn rare_holder(&self, card_id: CardId) -> Option<&RareHolder> {
        self.rare_holders.get(&card_id)
    }

    /// Update the player's default 5-card active hand after verifying card ownership.
    pub fn set_active_deck(&mut self, deck: [CardId; 5]) -> Result<(), CareerError> {
        self.validate_owned_deck(deck)?;
        self.active_deck = deck;
        Ok(())
    }

    pub(crate) fn validate_owned_deck(&self, deck: [CardId; 5]) -> Result<(), CareerError> {
        let mut needed = [0u8; CARD_COUNT];
        for cid in deck {
            if usize::from(cid) >= CARD_COUNT {
                return Err(CareerError::InvalidCardId(cid));
            }
            let idx = usize::from(cid);
            needed[idx] = needed[idx].saturating_add(1);
            if needed[idx] > self.owned_count(cid) {
                return Err(CareerError::InsufficientCardCopies { card_id: cid });
            }
        }
        Ok(())
    }

    /// True once player has won at least 15 games inside Balamb Garden.
    #[inline]
    pub const fn is_cc_group_unlocked(&self) -> bool {
        self.balamb_garden_wins >= CC_UNLOCK_BALAMB_GARDEN_WINS
    }

    /// True once CC King has been defeated, unlocking the Ragnarok endgame CC recovery deck.
    pub fn is_ragnarok_cc_unlocked(&self) -> bool {
        self.cc_defeated.contains(NPC_CC_KING)
    }

    /// Check whether a specific CC Group member in Balamb Garden is currently challengeable.
    pub fn is_cc_member_unlocked(&self, npc_id: &str, world: &WorldCatalog) -> bool {
        let Some(member) = world.cc_member_by_npc(npc_id) else {
            return false;
        };
        if !self.is_cc_group_unlocked() {
            return false;
        }
        if member.order == 1 {
            return true;
        }
        if member.optional {
            // Optional CC Joker unlocks immediately after defeating CC Jack (order 1).
            return world
                .cc_group
                .iter()
                .find(|m| m.order == 1)
                .is_some_and(|jack| self.cc_defeated.contains(&jack.npc_id));
        }
        // Mandatory members require defeating the previous mandatory member.
        world
            .cc_group
            .iter()
            .filter(|m| !m.optional && m.order < member.order)
            .max_by_key(|m| m.order)
            .is_none_or(|prev| self.cc_defeated.contains(&prev.npc_id))
    }

    /// Check whether a GF / Relic / UFO trial is unlocked by current `seed_rank`.
    pub fn is_trial_unlocked(&self, trial_id: &str, world: &WorldCatalog) -> bool {
        world
            .trial(trial_id)
            .is_some_and(|t| self.seed_rank >= t.min_seed_rank)
    }

    /// Record completion of a GF / Relic / UFO trial and grant its reward card(s).
    pub fn complete_trial(
        &mut self,
        trial_id: &str,
        world: &WorldCatalog,
    ) -> Result<Vec<CardId>, CareerError> {
        let trial = world
            .trial(trial_id)
            .ok_or_else(|| CareerError::UnknownTrial(trial_id.to_owned()))?;
        if self.seed_rank < trial.min_seed_rank {
            return Err(CareerError::TrialLocked {
                trial_id: trial_id.to_owned(),
                required: trial.min_seed_rank,
                current: self.seed_rank,
            });
        }

        let mut granted = Vec::new();
        for &cid in &trial.reward_card_ids {
            if self.rare_holders.get(&cid) == Some(&RareHolder::TrialLocked(trial.id.clone())) {
                self.grant_card(cid, trial.region_id, None);
                granted.push(cid);
            }
        }
        self.completed_trials.insert(trial.id.clone());
        self.wins = self.wins.saturating_add(1);
        self.recompute_seed_rank();
        Ok(granted)
    }

    /// True if `card_id` is one of the 5 Queen Quest creation cards whose step is not yet done.
    pub fn is_uncreated_queen_card(&self, card_id: CardId, world: &WorldCatalog) -> bool {
        world.queen_step_for_created_card(card_id).is_some_and(|s| {
            let idx = usize::from(s.step.saturating_sub(1));
            idx < self.queen_quest_completed.len() && !self.queen_quest_completed[idx]
        })
    }

    /// Build a complete, non-cheating [`NpcMatchSetup`] for challenging `npc_id`,
    /// dealing the NPC's hand via PS1 `dealRarityHand` (excluding PuPu from tier draws,
    /// halving rare threshold on each hit) and returning a public [`OpponentPoolPrior`].
    pub fn build_npc_match_setup(
        &self,
        npc_id: &str,
        accept_rule_mix: bool,
        catalog: &CardCatalog,
        world: &WorldCatalog,
        rng: &mut Mulberry32,
    ) -> Result<NpcMatchSetup, CareerError> {
        let npc = world
            .npc(npc_id)
            .ok_or_else(|| CareerError::UnknownNpc(npc_id.to_owned()))?;

        // Enforce CC Group & Ragnarok unlock gating.
        if world.cc_member_by_npc(npc_id).is_some() && !self.is_cc_member_unlocked(npc_id, world) {
            return Err(CareerError::NpcLocked(npc_id.to_owned()));
        }
        if npc_id.starts_with("ragnarok_cc_") && !self.is_ragnarok_cc_unlocked() {
            return Err(CareerError::NpcLocked(npc_id.to_owned()));
        }

        // Determine active rule region, special rules, and trade rule.
        let (region_id, rules, trade_rule, offered_rule_mix) = match npc_id {
            NPC_BALAMB_RULE_RESETTER => (
                RegionId::Balamb,
                RuleFlags::empty(),
                self.world_rules.trade_rule_for(RegionId::Balamb),
                false,
            ),
            NPC_QUEEN_CRASH_SITE => (
                RegionId::Lunar,
                RuleFlags::from_bits(RuleFlags::VALID_MASK & !RuleFlags::OPEN),
                TradeRule::One,
                false,
            ),
            NPC_QUEEN_OF_CARDS => {
                let loc = self.world_rules.queen_location;
                let offered = self.world_rules.would_offer_rule_mix(loc);
                let active_rules = if offered && accept_rule_mix {
                    self.world_rules.mixed_rules_for_match(loc)
                } else {
                    self.world_rules.rules_for(loc)
                };
                (
                    loc,
                    active_rules,
                    self.world_rules.trade_rule_for(loc),
                    offered,
                )
            }
            _ => {
                let reg = npc.region_id;
                let offered = self.world_rules.would_offer_rule_mix(reg);
                let active_rules = if offered && accept_rule_mix {
                    self.world_rules.mixed_rules_for_match(reg)
                } else {
                    self.world_rules.rules_for(reg)
                };
                (
                    reg,
                    active_rules,
                    self.world_rules.trade_rule_for(reg),
                    offered,
                )
            }
        };

        // Player hand: Random draws uniformly by species; otherwise use active_deck.
        let player_hand = if rules.has(RuleFlags::RANDOM) {
            draw_random_owned_hand(&self.owned_counts_110(), rng)?
        } else {
            self.active_deck
        };

        // NPC level pool & candidate rare cards (strictly reflecting live RareHolder state).
        let (allowed_levels, candidate_rares, rare_threshold, lost_pupu) =
            self.collect_npc_pool(npc_id, world);

        let mut level_mask = 0u8;
        for &lvl in &allowed_levels {
            if (1..=7).contains(&lvl) {
                level_mask |= 1u8 << (lvl - 1);
            }
        }

        let mut opponent_hand =
            deal_npc_hand(catalog, &candidate_rares, level_mask, rare_threshold, rng)?;

        // If the player specifically lost #47 PuPu to this NPC, allow 80% recovery chance
        // while keeping PuPu strictly excluded from all common Lv5 tier pools & Ragnarok.
        if lost_pupu && rng.gen_range_u32(100) < 80 {
            opponent_hand[0] = PUPU_CARD_ID;
        }

        let mut prior_rares = candidate_rares;
        if lost_pupu {
            prior_rares.push(PUPU_CARD_ID);
        }

        Ok(NpcMatchSetup {
            npc_id: npc.id.clone(),
            region_id,
            rules,
            trade_rule,
            ai_tier: npc.ai_tier,
            player_hand,
            opponent_hand,
            opponent_pool_prior: OpponentPoolPrior {
                allowed_levels,
                possible_rare_cards: prior_rares,
            },
            offered_rule_mix,
        })
    }

    /// Apply post-match outcome, trade transfers, rule mixing/reset, trade economy,
    /// Queen Quest creation + movement, Caraway `Ifrit <-> Rinoa`, CC Group progression,
    /// and SeeD rank promotion.
    pub fn apply_match_result(
        &mut self,
        npc_id: &str,
        outcome: MatchOutcome,
        settlement: &TradeSettlement,
        mixed_rules_accepted: bool,
        world: &WorldCatalog,
        rng: &mut Mulberry32,
    ) -> Result<CareerMatchReport, CareerError> {
        let npc = world
            .npc(npc_id)
            .ok_or_else(|| CareerError::UnknownNpc(npc_id.to_owned()))?;

        let seed_rank_before = self.seed_rank;
        match outcome {
            MatchOutcome::Win(Owner::Player) => {
                self.wins = self.wins.saturating_add(1);
                if npc.sublocation_id == "balamb_garden" {
                    self.balamb_garden_wins = self.balamb_garden_wins.saturating_add(1);
                }
            }
            MatchOutcome::Win(Owner::Opponent) => {
                self.losses = self.losses.saturating_add(1);
            }
            MatchOutcome::Draw => {
                self.draws = self.draws.saturating_add(1);
            }
        }

        // 1. Regional rules update (Balamb resetter or rule mix resolution).
        let active_region = if npc_id == NPC_QUEEN_OF_CARDS {
            self.world_rules.queen_location
        } else {
            npc.region_id
        };
        let mut balamb_rules_reset = false;
        let rule_mix_outcome = if npc_id == NPC_BALAMB_RULE_RESETTER {
            self.world_rules.reset_balamb_rules();
            balamb_rules_reset = true;
            RuleMixOutcome::NotApplicable
        } else if npc_id == NPC_QUEEN_CRASH_SITE {
            RuleMixOutcome::NotApplicable
        } else if mixed_rules_accepted
            || self.world_rules.rules_for(active_region).0 == RuleFlags::VALID_MASK
        {
            self.world_rules.resolve_rule_mix(active_region, rng)
        } else {
            self.world_rules.carried_region = active_region;
            self.world_rules.carried_rules = self.world_rules.rules_for(active_region);
            RuleMixOutcome::NotApplicable
        };

        // 2. Trade economy update (dominance spread + direct degeneration to One).
        let trade_economy_event = self.world_rules.on_match_accepted_trade_update(rng);

        // 3. Apply trade transfers & special rare-card events.
        let mut cards_gained = Vec::new();
        let mut cards_lost = Vec::new();
        let mut queen_rare_net_delta: i32 = 0;
        let mut queen_quest_created = Vec::new();
        let mut caraway_ifrit_triggered = false;

        for transfer in &settlement.transfers {
            if transfer.to == Owner::Player && transfer.from == Owner::Opponent {
                cards_gained.push(transfer.card_id);
                self.grant_card(transfer.card_id, active_region, Some(npc_id));
                if npc.role_tag == NpcRoleTag::Queen && transfer.card_id >= FIRST_RARE_CARD_ID {
                    queen_rare_net_delta -= 1;
                }
            } else if transfer.from == Owner::Player && transfer.to == Owner::Opponent {
                cards_lost.push(transfer.card_id);
                self.lose_card(
                    transfer.card_id,
                    npc_id,
                    npc.role_tag,
                    active_region,
                    world,
                    &mut queen_rare_net_delta,
                    &mut queen_quest_created,
                    &mut caraway_ifrit_triggered,
                );
            }
        }

        // Ensure active_deck stays valid if player lost a card in their current deck.
        self.repair_active_deck();

        // 4. Queen of Cards movement (T3: moves iff net change in Queen's rare cards != 0).
        let queen_moved_to = if npc_id == NPC_QUEEN_OF_CARDS && queen_rare_net_delta != 0 {
            Some(self.world_rules.move_queen(rng))
        } else {
            None
        };

        // 5. CC Group progression & Ragnarok unlock.
        let mut cc_defeated_now = None;
        let mut ragnarok_unlocked = false;
        if outcome == MatchOutcome::Win(Owner::Player)
            && world.cc_member_by_npc(npc_id).is_some()
            && self.is_cc_member_unlocked(npc_id, world)
            && self.cc_defeated.insert(npc_id.to_owned())
        {
            cc_defeated_now = Some(npc_id.to_owned());
            if npc_id == NPC_CC_KING {
                ragnarok_unlocked = true;
            }
        }

        // 6. Recompute SeeD Card Rank.
        self.recompute_seed_rank();

        Ok(CareerMatchReport {
            npc_id: npc.id.clone(),
            outcome,
            cards_gained,
            cards_lost,
            rule_mix_outcome,
            balamb_rules_reset,
            trade_economy_event,
            queen_moved_to,
            queen_quest_created,
            caraway_ifrit_triggered,
            cc_defeated_now,
            ragnarok_unlocked,
            seed_rank_before,
            seed_rank_after: self.seed_rank,
        })
    }

    /// Lock the Queen of Cards at Escape Pod Crash Site for Chapter IV endgame (T3).
    pub fn enter_endgame_crash_site(&mut self) {
        self.world_rules.queen_locked_at_crash_site = true;
        self.world_rules.queen_location = RegionId::Lunar;
    }

    fn collect_npc_pool(
        &self,
        npc_id: &str,
        world: &WorldCatalog,
    ) -> (Vec<u8>, Vec<CardId>, u8, bool) {
        let npc = world.npc(npc_id).expect("validated npc_id");

        // Any rare cards previously lost by the player to this specific NPC (high recovery chance).
        let mut lost_rares: Vec<CardId> = Vec::new();
        let mut lost_pupu = false;
        for (&cid, holder) in &self.rare_holders {
            if matches!(holder, RareHolder::LostToNpc(id) if id == npc_id) {
                if cid == PUPU_CARD_ID {
                    lost_pupu = true;
                } else {
                    lost_rares.push(cid);
                }
            }
        }

        match npc_id {
            NPC_GENERAL_CARAWAY => {
                if !self.caraway_ifrit_event_triggered {
                    return (vec![1], lost_rares, 80, lost_pupu);
                }
                let mut rares = lost_rares;
                if self.rare_holders.get(&RINOA_CARD_ID)
                    == Some(&RareHolder::Npc(NPC_GENERAL_CARAWAY.to_owned()))
                {
                    rares.push(RINOA_CARD_ID);
                }
                (npc.card_levels.clone(), rares, 60, lost_pupu)
            }
            NPC_DOLLET_ARTIST_SON => {
                let mut rares = lost_rares;
                for (&cid, holder) in &self.rare_holders {
                    if cid >= FIRST_RARE_CARD_ID && holder == &RareHolder::DolletArtistSon {
                        rares.push(cid);
                    }
                }
                (npc.card_levels.clone(), rares, 80, lost_pupu)
            }
            NPC_QUEEN_OF_CARDS => {
                let mut rares = lost_rares;
                for (&cid, holder) in &self.rare_holders {
                    if cid >= FIRST_RARE_CARD_ID
                        && holder == &RareHolder::QueenOfCards
                        && !self.is_uncreated_queen_card(cid, world)
                    {
                        rares.push(cid);
                    }
                }
                (
                    self.world_rules.queen_card_levels().to_vec(),
                    rares,
                    self.world_rules.queen_rare_return_chance(),
                    lost_pupu,
                )
            }
            NPC_QUEEN_CRASH_SITE => {
                let mut rares = lost_rares;
                for (&cid, holder) in &self.rare_holders {
                    if cid >= FIRST_RARE_CARD_ID && holder == &RareHolder::QueenOfCards {
                        rares.push(cid);
                    }
                }
                (npc.card_levels.clone(), rares, 100, lost_pupu)
            }
            NPC_RAGNAROK_CC_DIAMOND => {
                // Endgame Left Diamond recovers ANY unowned Lv8-10 rare card (STRICTLY excluding PuPu #47!).
                let mut rares = Vec::new();
                for cid in FIRST_RARE_CARD_ID..CARD_COUNT as u8 {
                    if self.rare_holders.get(&cid) != Some(&RareHolder::Player) {
                        rares.push(cid);
                    }
                }
                (npc.card_levels.clone(), rares, 60, false)
            }
            _ => {
                let has_lost = !lost_rares.is_empty();
                let mut rares = lost_rares;
                for (&cid, holder) in &self.rare_holders {
                    if cid >= FIRST_RARE_CARD_ID
                        && matches!(holder, RareHolder::Npc(id) if id == npc_id)
                        && !rares.contains(&cid)
                    {
                        rares.push(cid);
                    }
                }
                // Trepe Groupies #2 & #3 share Quistis (#103) with Trepe Groupie #1.
                if matches!(npc_id, "bg_trepe_groupie_2" | "bg_trepe_groupie_3")
                    && self.rare_holders.get(&QUISTIS_CARD_ID)
                        == Some(&RareHolder::Npc("bg_trepe_groupie_1".to_owned()))
                    && !rares.contains(&QUISTIS_CARD_ID)
                {
                    rares.push(QUISTIS_CARD_ID);
                }
                let threshold = if has_lost { 80 } else { 50 };
                (npc.card_levels.clone(), rares, threshold, lost_pupu)
            }
        }
    }

    fn grant_card(&mut self, card_id: CardId, region: RegionId, npc_id: Option<&str>) {
        let idx = usize::from(card_id);
        if idx >= CARD_COUNT {
            return;
        }
        let was_seen = self.seen_cards[idx];
        self.seen_cards[idx] = true;
        if Self::is_singleton_card(card_id) {
            let previous = self.rare_holders.insert(card_id, RareHolder::Player);
            if previous != Some(RareHolder::Player) {
                let recovered = was_seen
                    || matches!(
                        previous,
                        Some(RareHolder::LostToNpc(_) | RareHolder::DolletArtistSon)
                    )
                    || self.chronicle.rare_events_for(card_id).any(|event| {
                        matches!(
                            event.kind,
                            RareCardEventKind::LostToNpc | RareCardEventKind::GivenToQueen
                        )
                    });
                let kind = if recovered {
                    RareCardEventKind::Recovered
                } else {
                    RareCardEventKind::Acquired
                };
                self.chronicle
                    .record_rare_event(
                        card_id,
                        kind,
                        Some(region.as_str().to_owned()),
                        npc_id.map(str::to_owned),
                    )
                    .expect("singleton card event");
            }
            if card_id == PUPU_CARD_ID && idx < self.common_counts.len() {
                self.common_counts[idx] = 1;
            }
        } else if idx < self.common_counts.len() {
            self.common_counts[idx] = self.common_counts[idx]
                .saturating_add(1)
                .min(MAX_COMMON_COPIES);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lose_card(
        &mut self,
        card_id: CardId,
        npc_id: &str,
        role_tag: NpcRoleTag,
        region: RegionId,
        world: &WorldCatalog,
        queen_rare_net_delta: &mut i32,
        queen_quest_created: &mut Vec<(u8, CardId, String)>,
        caraway_ifrit_triggered: &mut bool,
    ) {
        let idx = usize::from(card_id);
        if idx >= CARD_COUNT {
            return;
        }
        if !Self::is_singleton_card(card_id) {
            if idx < self.common_counts.len() {
                self.common_counts[idx] = self.common_counts[idx].saturating_sub(1);
            }
            return;
        }

        if self.rare_holders.get(&card_id) == Some(&RareHolder::Player) {
            let kind = if role_tag == NpcRoleTag::Queen {
                RareCardEventKind::GivenToQueen
            } else {
                RareCardEventKind::LostToNpc
            };
            self.chronicle
                .record_rare_event(
                    card_id,
                    kind,
                    Some(region.as_str().to_owned()),
                    Some(npc_id.to_owned()),
                )
                .expect("singleton card event");
        }

        if card_id == PUPU_CARD_ID && idx < self.common_counts.len() {
            self.common_counts[idx] = 0;
        }

        // General Caraway Ifrit -> Rinoa event (T3): Ifrit transfers to Master Martine in FH.
        if npc_id == NPC_GENERAL_CARAWAY && card_id == IFRIT_CARD_ID {
            self.caraway_ifrit_event_triggered = true;
            *caraway_ifrit_triggered = true;
            self.rare_holders.insert(
                IFRIT_CARD_ID,
                RareHolder::Npc(NPC_MASTER_MARTINE.to_owned()),
            );
            return;
        }

        // Queen of Cards 5-step creation quest & Dollet Artist's Son recovery.
        if role_tag == NpcRoleTag::Queen && card_id >= FIRST_RARE_CARD_ID {
            *queen_rare_net_delta += 1;
            if let Some(step) = world.queen_step_for_lost_card(card_id) {
                let step_idx = usize::from(step.step.saturating_sub(1));
                let prereq_ok = step.requires_step.is_none_or(|req| {
                    let req_idx = usize::from(req.saturating_sub(1));
                    req_idx < self.queen_quest_completed.len()
                        && self.queen_quest_completed[req_idx]
                });
                if step_idx < self.queen_quest_completed.len()
                    && !self.queen_quest_completed[step_idx]
                    && prereq_ok
                {
                    self.queen_quest_completed[step_idx] = true;
                    self.rare_holders.insert(
                        step.created_card_id,
                        RareHolder::Npc(step.target_npc_id.clone()),
                    );
                    self.rare_holders
                        .insert(card_id, RareHolder::DolletArtistSon);
                    queen_quest_created.push((
                        step.step,
                        step.created_card_id,
                        step.target_npc_id.clone(),
                    ));
                    return;
                }
            }
            self.rare_holders.insert(card_id, RareHolder::QueenOfCards);
            return;
        }

        // Standard lost rare card: the winning NPC holds it for elevated-rate recovery.
        self.rare_holders
            .insert(card_id, RareHolder::LostToNpc(npc_id.to_owned()));
    }

    pub(crate) fn repair_active_deck(&mut self) {
        let mut available = self.owned_counts_110();
        let mut needs_fill = [false; 5];
        for (slot, &cid) in self.active_deck.iter().enumerate() {
            let idx = usize::from(cid);
            if idx < CARD_COUNT && available[idx] > 0 {
                available[idx] -= 1;
            } else {
                needs_fill[slot] = true;
            }
        }
        for (slot, missing) in needs_fill.into_iter().enumerate() {
            if !missing {
                continue;
            }
            if let Some(replacement) = (0..CARD_COUNT).rev().find(|&id| available[id] > 0) {
                available[replacement] -= 1;
                self.active_deck[slot] = replacement as CardId;
            }
        }
    }

    fn recompute_seed_rank(&mut self) {
        let unique = self.unique_owned_cards();
        let computed = if self.wins >= 50 || unique >= 90 {
            10
        } else if self.wins >= 40 || unique >= 75 {
            9
        } else if self.wins >= 33 || unique >= 60 {
            8
        } else if self.wins >= 26 || unique >= 48 {
            7
        } else if self.wins >= 20 || unique >= 38 {
            6
        } else if self.wins >= 15 || unique >= 28 {
            5
        } else if self.wins >= 10 || unique >= 20 {
            4
        } else if self.wins >= 6 || unique >= 14 {
            3
        } else if self.wins >= 3 || unique >= 10 {
            2
        } else {
            1
        };
        if computed > self.seed_rank {
            self.seed_rank = computed;
        }
    }
}
