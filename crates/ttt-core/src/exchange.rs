// SPDX-License-Identifier: GPL-3.0-only
//! Balamb Garden's purely card-oriented surplus exchange and information rewards.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::career::{COMMON_CARD_COUNT, CareerProfile};
use crate::types::{CardId, RuleFlags, TradeRule};
use crate::world::{REGION_COUNT, RegionId, WorldRulesState, rule_from_field_byte};

pub const DEFAULT_CARD_BACK_ID: &str = "default";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeItem {
    CardBackSeed,
    CardBackGriever,
    CardBackRagnarok,
    CardBackChocobo,
    QueenRadar,
    RuleSurveyTicket,
}

pub const EXCHANGE_CATALOG: [ExchangeItem; 6] = [
    ExchangeItem::CardBackSeed,
    ExchangeItem::CardBackGriever,
    ExchangeItem::CardBackRagnarok,
    ExchangeItem::CardBackChocobo,
    ExchangeItem::QueenRadar,
    ExchangeItem::RuleSurveyTicket,
];

impl ExchangeItem {
    pub const fn id(self) -> &'static str {
        match self {
            Self::CardBackSeed => "card_back_seed",
            Self::CardBackGriever => "card_back_griever",
            Self::CardBackRagnarok => "card_back_ragnarok",
            Self::CardBackChocobo => "card_back_chocobo",
            Self::QueenRadar => "queen_radar",
            Self::RuleSurveyTicket => "rule_survey_ticket",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        EXCHANGE_CATALOG.into_iter().find(|item| item.id() == id)
    }

    pub const fn cost(self) -> u16 {
        match self {
            Self::CardBackSeed => 10,
            Self::CardBackGriever => 20,
            Self::CardBackRagnarok => 30,
            Self::CardBackChocobo => 15,
            Self::QueenRadar => 25,
            Self::RuleSurveyTicket => 5,
        }
    }

    pub const fn is_card_back(self) -> bool {
        matches!(
            self,
            Self::CardBackSeed
                | Self::CardBackGriever
                | Self::CardBackRagnarok
                | Self::CardBackChocobo
        )
    }

    pub const fn is_repeatable(self) -> bool {
        matches!(self, Self::RuleSurveyTicket)
    }
}

/// Permanent card backs, equipment and information entitlements in one career save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExchangeState {
    pub unlocked_card_backs: BTreeSet<String>,
    pub equipped_card_back: String,
    pub queen_radar_unlocked: bool,
    pub rule_survey_tickets: u16,
}

impl Default for ExchangeState {
    fn default() -> Self {
        Self {
            unlocked_card_backs: BTreeSet::new(),
            equipped_card_back: DEFAULT_CARD_BACK_ID.to_owned(),
            queen_radar_unlocked: false,
            rule_survey_tickets: 0,
        }
    }
}

impl ExchangeState {
    pub fn is_unlocked(&self, item: ExchangeItem) -> bool {
        match item {
            ExchangeItem::QueenRadar => self.queen_radar_unlocked,
            ExchangeItem::RuleSurveyTicket => self.rule_survey_tickets > 0,
            _ => self.unlocked_card_backs.contains(item.id()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangeReceipt {
    pub item: ExchangeItem,
    /// Consumed copies per card ID in ascending ID order.
    pub consumed: Vec<(CardId, u8)>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExchangeError {
    #[error("unknown exchange item '{0}'")]
    UnknownItem(String),
    #[error("exchange item '{0}' is already unlocked")]
    AlreadyUnlocked(String),
    #[error("exchange requires {required} surplus copies; only {available} are available")]
    InsufficientSurplus { required: u16, available: u32 },
    #[error("rule survey ticket inventory is full")]
    TicketLimit,
    #[error("unknown card back '{0}'")]
    UnknownCardBack(String),
    #[error("card back '{0}' is still locked")]
    CardBackLocked(String),
    #[error("no rule survey tickets are available")]
    NoSurveyTicket,
    #[error("no rule-mixing or overflow check applies in {0:?}")]
    NoRuleSurvey(RegionId),
}

/// Live radar information from the existing WorldRulesState, gated by its unlock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueenRadar {
    pub location: RegionId,
    pub locked_at_crash_site: bool,
    pub jump_weights: [(RegionId, u8); REGION_COUNT],
    pub jump_weight_total: u8,
    pub personal_trade_rule: TradeRule,
    pub dominant_region: RegionId,
    pub trade_rating: u8,
    pub degeneration: u8,
    pub high_degeneration: bool,
}

/// Rule-mix risk preview. Probabilities are in basis points (10,000 = 100%).
/// The candidate masks identify which specific local/carried rules can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleSurvey {
    pub region: RegionId,
    pub local_rules: RuleFlags,
    pub carried_rules: RuleFlags,
    pub mixed_rules: RuleFlags,
    pub spreadable_rules: RuleFlags,
    pub abolishable_rules: RuleFlags,
    pub spread_chance_bps: u16,
    pub abolish_chance_bps: u16,
    pub no_change_chance_bps: u16,
}

impl CareerProfile {
    /// Every spare ordinary copy is worth one exchange unit. Singleton cards are excluded.
    pub fn surplus_card_count(&self) -> u32 {
        self.exchangeable_counts()
            .map(|(_, count)| u32::from(count - 1))
            .sum()
    }

    pub fn can_exchange(&self, item_id: &str) -> bool {
        ExchangeItem::from_id(item_id).is_some_and(|item| self.check_exchange(item).is_ok())
    }

    /// Buy an entitlement atomically; prefer the largest remaining stack, then the
    /// lowest-level/lowest-ID card in a tie. Every spent card leaves at least one copy.
    pub fn redeem_exchange(&mut self, item_id: &str) -> Result<ExchangeReceipt, ExchangeError> {
        let item = ExchangeItem::from_id(item_id)
            .ok_or_else(|| ExchangeError::UnknownItem(item_id.to_owned()))?;
        self.check_exchange(item)?;

        let mut consumed = BTreeMap::new();
        for _ in 0..item.cost() {
            let (id, _) = self
                .exchangeable_counts()
                .max_by_key(|&(id, count)| (count, Reverse(id)))
                .expect("validated surplus covers the cost");
            self.common_counts[usize::from(id)] -= 1;
            *consumed.entry(id).or_insert(0u8) += 1;
        }

        match item {
            ExchangeItem::QueenRadar => self.exchange.queen_radar_unlocked = true,
            ExchangeItem::RuleSurveyTicket => self.exchange.rule_survey_tickets += 1,
            _ => {
                self.exchange
                    .unlocked_card_backs
                    .insert(item.id().to_owned());
            }
        }
        self.repair_active_deck();
        Ok(ExchangeReceipt {
            item,
            consumed: consumed.into_iter().collect(),
        })
    }

    pub fn equip_card_back(&mut self, id: &str) -> Result<(), ExchangeError> {
        if id != DEFAULT_CARD_BACK_ID {
            let item = ExchangeItem::from_id(id)
                .filter(|item| item.is_card_back())
                .ok_or_else(|| ExchangeError::UnknownCardBack(id.to_owned()))?;
            if !self.exchange.is_unlocked(item) {
                return Err(ExchangeError::CardBackLocked(id.to_owned()));
            }
        }
        self.exchange.equipped_card_back = id.to_owned();
        Ok(())
    }

    pub fn queen_radar(&self) -> Option<QueenRadar> {
        if !self.exchange.queen_radar_unlocked {
            return None;
        }
        let world = &self.world_rules;
        let jump_weights = if world.queen_locked_at_crash_site {
            RegionId::ALL.map(|region| (region, u8::from(region == RegionId::Lunar)))
        } else {
            WorldRulesState::queen_jump_weights(world.queen_location)
        };
        Some(QueenRadar {
            location: world.queen_location,
            locked_at_crash_site: world.queen_locked_at_crash_site,
            jump_weight_total: jump_weights.iter().map(|(_, weight)| weight).sum(),
            jump_weights,
            personal_trade_rule: world.queen_personal_trade_rule,
            dominant_region: world.dominant_region,
            trade_rating: world.trade_rating,
            degeneration: world.degeneration,
            high_degeneration: world.is_high_degeneration(),
        })
    }

    /// Spend one ticket to preview the current target's field-rule risks, without
    /// changing world rules, consuming match RNG, or committing to a mix.
    pub fn use_rule_survey_ticket(
        &mut self,
        region: RegionId,
    ) -> Result<RuleSurvey, ExchangeError> {
        if self.exchange.rule_survey_tickets == 0 {
            return Err(ExchangeError::NoSurveyTicket);
        }
        let survey = survey_rules(&self.world_rules, region)?;
        self.exchange.rule_survey_tickets -= 1;
        Ok(survey)
    }

    fn exchangeable_counts(&self) -> impl Iterator<Item = (CardId, u8)> + '_ {
        self.common_counts
            .iter()
            .copied()
            .take(COMMON_CARD_COUNT)
            .enumerate()
            .map(|(id, count)| (id as CardId, count))
            .filter(|&(id, count)| !Self::is_singleton_card(id) && count > 1)
    }

    fn check_exchange(&self, item: ExchangeItem) -> Result<(), ExchangeError> {
        if !item.is_repeatable() && self.exchange.is_unlocked(item) {
            return Err(ExchangeError::AlreadyUnlocked(item.id().to_owned()));
        }
        if item == ExchangeItem::RuleSurveyTicket && self.exchange.rule_survey_tickets == u16::MAX {
            return Err(ExchangeError::TicketLimit);
        }
        let available = self.surplus_card_count();
        if available < u32::from(item.cost()) {
            return Err(ExchangeError::InsufficientSurplus {
                required: item.cost(),
                available,
            });
        }
        Ok(())
    }
}

fn survey_rules(world: &WorldRulesState, region: RegionId) -> Result<RuleSurvey, ExchangeError> {
    let local = world.rules_for(region);
    let spreadable = RuleFlags::from_bits(world.carried_rules.0 & !local.0);
    if spreadable.0 == 0 && local.0 != RuleFlags::VALID_MASK {
        return Err(ExchangeError::NoRuleSurvey(region));
    }

    // Count the existing field-byte mapping, including Open's double weight.
    let spread_weight = (0..=u8::MAX)
        .filter(|&byte| spreadable.has(rule_from_field_byte(byte)))
        .count() as u64;
    let abolish_weight = (0..=u8::MAX)
        .filter(|&byte| local.has(rule_from_field_byte(byte)))
        .count() as u64;
    // Fixed-point arithmetic provides stable basis-point probabilities even for
    // multiple configured spread attempts. Abolition is conditional on all misses.
    const SCALE: u64 = 1_000_000_000;
    let mut no_spread = SCALE;
    for _ in 0..world.config.max_spread_attempts.max(1) {
        no_spread = no_spread * (256 - spread_weight) / 256;
    }
    let abolish = no_spread * abolish_weight * (256 - u64::from(world.config.abolish_threshold))
        / (256 * 256);
    let spread_chance_bps = ((SCALE - no_spread) * 10_000 / SCALE) as u16;
    let abolish_chance_bps = (abolish * 10_000 / SCALE) as u16;
    Ok(RuleSurvey {
        region,
        local_rules: local,
        carried_rules: world.carried_rules,
        mixed_rules: world.mixed_rules_for_match(region),
        spreadable_rules: spreadable,
        abolishable_rules: local,
        spread_chance_bps,
        abolish_chance_bps,
        no_change_chance_bps: 10_000 - spread_chance_bps - abolish_chance_bps,
    })
}
