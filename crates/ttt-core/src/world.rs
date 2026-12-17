// SPDX-License-Identifier: GPL-3.0-only
//! Canonical FFVIII world catalog (`world.v1.json`) and deterministic field rules,
//! trade-rule economy, and Queen of Cards movement state machine.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::CARD_COUNT;
use crate::rng::Mulberry32;
use crate::types::{CardId, RuleFlags, TradeRule};

const CANONICAL_WORLD_JSON: &str = include_str!("../../../assets/data/world.v1.json");
static CANONICAL_WORLD: OnceLock<WorldCatalog> = OnceLock::new();

/// Number of canonical Triple Triad rule regions in FFVIII.
pub const REGION_COUNT: usize = 8;

/// Eight FFVIII Triple Triad rule regions indexed in PS1 `tt_rules[0..7]` memory order (T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum RegionId {
    Balamb = 0,
    Galbadia = 1,
    Trabia = 2,
    Centra = 3,
    Dollet = 4,
    Fh = 5,
    Lunar = 6,
    Esthar = 7,
}

impl RegionId {
    /// All 8 regions in PS1 `tt_rules[0..7]` memory order.
    pub const ALL: [Self; REGION_COUNT] = [
        Self::Balamb,
        Self::Galbadia,
        Self::Trabia,
        Self::Centra,
        Self::Dollet,
        Self::Fh,
        Self::Lunar,
        Self::Esthar,
    ];

    #[inline]
    pub const fn ps1_index(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_ps1_index(idx: u8) -> Option<Self> {
        if (idx as usize) < REGION_COUNT {
            Some(Self::ALL[idx as usize])
        } else {
            None
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Balamb => "balamb",
            Self::Galbadia => "galbadia",
            Self::Trabia => "trabia",
            Self::Centra => "centra",
            Self::Dollet => "dollet",
            Self::Fh => "fh",
            Self::Lunar => "lunar",
            Self::Esthar => "esthar",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "balamb" => Some(Self::Balamb),
            "galbadia" => Some(Self::Galbadia),
            "trabia" => Some(Self::Trabia),
            "centra" => Some(Self::Centra),
            "dollet" => Some(Self::Dollet),
            "fh" => Some(Self::Fh),
            "lunar" => Some(Self::Lunar),
            "esthar" => Some(Self::Esthar),
            _ => None,
        }
    }
}

/// NPC AI strength tier matching `world.v1.json` (Contract 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiTier {
    Novice,
    Tactician,
    Seed,
    CcMaster,
    Grandmaster,
}

/// NPC functional role classification matching `world.v1.json` (Contract 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NpcRoleTag {
    Standard,
    RareHolder,
    CcGroup,
    Queen,
    RuleResetter,
    TrialBoss,
}

/// Sublocation node beneath a region (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SublocationDef {
    pub id: String,
    pub name_en: String,
}

/// Canonical region definition from `world.v1.json` (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionDef {
    pub id: RegionId,
    pub ps1_index: u8,
    pub initial_rules: Vec<String>,
    pub initial_trade_rule: TradeRule,
    pub has_rule_resetter: bool,
    pub sublocations: Vec<SublocationDef>,
}

impl RegionDef {
    /// Convert `initial_rules` string list into a [`RuleFlags`] bitmask.
    pub fn initial_rule_flags(&self) -> RuleFlags {
        let mut bits = 0u8;
        for name in &self.initial_rules {
            if let Some(bit) = rule_name_to_bit(name) {
                bits |= bit;
            }
        }
        RuleFlags::from_bits(bits)
    }
}

/// Canonical playable NPC definition from `world.v1.json` (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NpcDef {
    pub id: String,
    pub region_id: RegionId,
    pub sublocation_id: String,
    pub name_en: String,
    pub card_levels: Vec<u8>,
    pub rare_card_ids: Vec<CardId>,
    pub ai_tier: AiTier,
    pub role_tag: NpcRoleTag,
    pub unlock_condition: Option<String>,
    pub notes: String,
}

impl NpcDef {
    /// Build a 7-bit level mask (`bit (lvl - 1)` for `lvl in 1..=7`) for PS1 `dealRarityHand`.
    pub fn level_mask(&self) -> u8 {
        let mut mask = 0u8;
        for &lvl in &self.card_levels {
            if (1..=7).contains(&lvl) {
                mask |= 1u8 << (lvl - 1);
            }
        }
        mask
    }
}

/// Single step of the 5-card Queen of Cards creation quest (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueenQuestStep {
    pub step: u8,
    pub lose_card_id: CardId,
    pub created_card_id: CardId,
    pub target_npc_id: String,
    pub requires_step: Option<u8>,
}

/// Single member in the 8-step CC Group progression chain (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CcGroupMember {
    pub order: u8,
    pub rank: String,
    pub npc_id: String,
    pub optional: bool,
    pub rare_card_id: Option<CardId>,
}

/// GF / Relic / Encounter trial definition (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GfTrialDef {
    pub id: String,
    pub region_id: RegionId,
    pub reward_card_ids: Vec<CardId>,
    pub min_seed_rank: u8,
    pub ai_tier: AiTier,
}

/// Errors returned while parsing or validating `WorldCatalog`.
#[derive(Debug, Error)]
pub enum WorldCatalogError {
    #[error("failed to parse world JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported world schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
    #[error("starter_hand_card_ids must contain at least 5 valid card IDs")]
    InvalidStarterHand,
    #[error("expected {REGION_COUNT} distinct regions, found {0}")]
    InvalidRegionCount(usize),
    #[error("region {region:?} has mismatched ps1_index {actual} (expected {expected})")]
    MismatchedRegionPs1Index {
        region: RegionId,
        expected: u8,
        actual: u8,
    },
    #[error("unknown initial rule name '{rule}' in region {region:?}")]
    UnknownRuleName { region: RegionId, rule: String },
    #[error("duplicate NPC id '{0}'")]
    DuplicateNpcId(String),
    #[error("NPC '{npc_id}' references unknown sublocation '{sublocation_id}' in {region:?}")]
    UnknownSublocation {
        npc_id: String,
        region: RegionId,
        sublocation_id: String,
    },
    #[error("card id {0} is out of valid range 0..110")]
    InvalidCardId(CardId),
    #[error("card level {0} in NPC '{1}' is out of range 1..=7")]
    InvalidCardLevel(u8, String),
    #[error("quest/CC reference points to unknown NPC '{0}'")]
    UnknownNpcReference(String),
}

/// Canonical FFVIII world catalog parsed from `assets/data/world.v1.json` (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldCatalog {
    pub schema_version: u32,
    pub starter_hand_card_ids: Vec<CardId>,
    pub regions: Vec<RegionDef>,
    pub npcs: Vec<NpcDef>,
    pub queen_quest: Vec<QueenQuestStep>,
    pub cc_group: Vec<CcGroupMember>,
    pub gf_trials: Vec<GfTrialDef>,
}

impl WorldCatalog {
    /// Return the embedded canonical world catalog parsed and validated once
    /// from `assets/data/world.v1.json` (zero file I/O).
    pub fn canonical() -> &'static Self {
        CANONICAL_WORLD.get_or_init(|| {
            Self::from_json_str(CANONICAL_WORLD_JSON)
                .expect("embedded assets/data/world.v1.json must satisfy Contract 6")
        })
    }

    /// Parse and validate a `world.v1.json` document from a JSON string.
    pub fn from_json_str(json: &str) -> Result<Self, WorldCatalogError> {
        let catalog: Self = serde_json::from_str(json)?;
        catalog.validate()?;
        Ok(catalog)
    }

    /// Validate all Contract 6 referential and structural invariants.
    pub fn validate(&self) -> Result<(), WorldCatalogError> {
        if self.schema_version != 1 {
            return Err(WorldCatalogError::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }

        if self.starter_hand_card_ids.len() < 5 {
            return Err(WorldCatalogError::InvalidStarterHand);
        }
        for &cid in &self.starter_hand_card_ids {
            if usize::from(cid) >= CARD_COUNT {
                return Err(WorldCatalogError::InvalidCardId(cid));
            }
        }

        if self.regions.len() != REGION_COUNT {
            return Err(WorldCatalogError::InvalidRegionCount(self.regions.len()));
        }
        let mut region_sublocs: BTreeMap<RegionId, BTreeSet<&str>> = BTreeMap::new();
        for reg in &self.regions {
            if reg.ps1_index != reg.id.ps1_index() {
                return Err(WorldCatalogError::MismatchedRegionPs1Index {
                    region: reg.id,
                    expected: reg.id.ps1_index(),
                    actual: reg.ps1_index,
                });
            }
            for rule in &reg.initial_rules {
                if rule_name_to_bit(rule).is_none() {
                    return Err(WorldCatalogError::UnknownRuleName {
                        region: reg.id,
                        rule: rule.clone(),
                    });
                }
            }
            let sub_set: BTreeSet<&str> = reg.sublocations.iter().map(|s| s.id.as_str()).collect();
            if region_sublocs.insert(reg.id, sub_set).is_some() {
                return Err(WorldCatalogError::InvalidRegionCount(region_sublocs.len()));
            }
        }

        let mut npc_ids: BTreeSet<&str> = BTreeSet::new();
        for npc in &self.npcs {
            if !npc_ids.insert(npc.id.as_str()) {
                return Err(WorldCatalogError::DuplicateNpcId(npc.id.clone()));
            }
            let valid_sub = region_sublocs
                .get(&npc.region_id)
                .is_some_and(|set| set.contains(npc.sublocation_id.as_str()));
            if !valid_sub {
                return Err(WorldCatalogError::UnknownSublocation {
                    npc_id: npc.id.clone(),
                    region: npc.region_id,
                    sublocation_id: npc.sublocation_id.clone(),
                });
            }
            for &lvl in &npc.card_levels {
                if !(1..=7).contains(&lvl) {
                    return Err(WorldCatalogError::InvalidCardLevel(lvl, npc.id.clone()));
                }
            }
            for &cid in &npc.rare_card_ids {
                if usize::from(cid) >= CARD_COUNT {
                    return Err(WorldCatalogError::InvalidCardId(cid));
                }
            }
        }

        for step in &self.queen_quest {
            if usize::from(step.lose_card_id) >= CARD_COUNT {
                return Err(WorldCatalogError::InvalidCardId(step.lose_card_id));
            }
            if usize::from(step.created_card_id) >= CARD_COUNT {
                return Err(WorldCatalogError::InvalidCardId(step.created_card_id));
            }
            if !npc_ids.contains(step.target_npc_id.as_str()) {
                return Err(WorldCatalogError::UnknownNpcReference(
                    step.target_npc_id.clone(),
                ));
            }
        }

        for member in &self.cc_group {
            if !npc_ids.contains(member.npc_id.as_str()) {
                return Err(WorldCatalogError::UnknownNpcReference(
                    member.npc_id.clone(),
                ));
            }
            if let Some(cid) = member.rare_card_id
                && usize::from(cid) >= CARD_COUNT
            {
                return Err(WorldCatalogError::InvalidCardId(cid));
            }
        }

        for trial in &self.gf_trials {
            for &cid in &trial.reward_card_ids {
                if usize::from(cid) >= CARD_COUNT {
                    return Err(WorldCatalogError::InvalidCardId(cid));
                }
            }
        }

        Ok(())
    }

    pub fn region(&self, id: RegionId) -> Option<&RegionDef> {
        self.regions.iter().find(|r| r.id == id)
    }

    pub fn npc(&self, id: &str) -> Option<&NpcDef> {
        self.npcs.iter().find(|n| n.id == id)
    }

    pub fn npcs_in_region(&self, region: RegionId) -> Vec<&NpcDef> {
        self.npcs.iter().filter(|n| n.region_id == region).collect()
    }

    pub fn npcs_in_sublocation(&self, region: RegionId, sublocation_id: &str) -> Vec<&NpcDef> {
        self.npcs
            .iter()
            .filter(|n| n.region_id == region && n.sublocation_id == sublocation_id)
            .collect()
    }

    pub fn trial(&self, id: &str) -> Option<&GfTrialDef> {
        self.gf_trials.iter().find(|t| t.id == id)
    }

    pub fn cc_member_by_npc(&self, npc_id: &str) -> Option<&CcGroupMember> {
        self.cc_group.iter().find(|m| m.npc_id == npc_id)
    }

    pub fn queen_step_for_lost_card(&self, card_id: CardId) -> Option<&QueenQuestStep> {
        self.queen_quest.iter().find(|s| s.lose_card_id == card_id)
    }

    pub fn queen_step_for_created_card(&self, card_id: CardId) -> Option<&QueenQuestStep> {
        self.queen_quest
            .iter()
            .find(|s| s.created_card_id == card_id)
    }
}

/// Convert a snake_case rule name (`world.v1.json`) to its `RuleFlags` bitmask.
pub fn rule_name_to_bit(name: &str) -> Option<u8> {
    match name {
        "open" => Some(RuleFlags::OPEN),
        "same" => Some(RuleFlags::SAME),
        "plus" => Some(RuleFlags::PLUS),
        "random" => Some(RuleFlags::RANDOM),
        "sudden_death" => Some(RuleFlags::SUDDEN_DEATH),
        "same_wall" => Some(RuleFlags::SAME_WALL),
        "elemental" => Some(RuleFlags::ELEMENTAL),
        _ => None,
    }
}

/// Convert a single `RuleFlags` bit to its canonical snake_case key (`i18n.v1.json`).
pub const fn rule_bit_to_name(bit: u8) -> Option<&'static str> {
    match bit {
        RuleFlags::OPEN => Some("open"),
        RuleFlags::SAME => Some("same"),
        RuleFlags::PLUS => Some("plus"),
        RuleFlags::RANDOM => Some("random"),
        RuleFlags::SUDDEN_DEATH => Some("sudden_death"),
        RuleFlags::SAME_WALL => Some("same_wall"),
        RuleFlags::ELEMENTAL => Some("elemental"),
        _ => None,
    }
}

/// Map a field RNG byte (`0..=255`) to its rule bit per PS1 Field Script 8-bucket table (T3).
///
/// Bucket 5 (`160..=191`, unused `0x20` Retry slot) falls back to `RuleFlags::OPEN`,
/// giving `Open` double weight (`64/256 = 25%`) vs `32/256 = 12.5%` for the other 6 rules.
#[inline]
pub const fn rule_from_field_byte(r: u8) -> u8 {
    match r >> 5 {
        0 => RuleFlags::OPEN,
        1 => RuleFlags::SAME,
        2 => RuleFlags::PLUS,
        3 => RuleFlags::RANDOM,
        4 => RuleFlags::SUDDEN_DEATH,
        5 => RuleFlags::OPEN, // Unused bit 0x20 redirects to Open (25% total weight)
        6 => RuleFlags::SAME_WALL,
        7 => RuleFlags::ELEMENTAL,
        _ => unreachable!(),
    }
}

/// Configurable field-rule parameters isolating T5 unverified retry counts from T2/T3 facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRuleConfig {
    /// T5-1: Number of spread bucket draws attempted before falling back to abolish check.
    pub max_spread_attempts: u8,
    /// T3: Secondary roll threshold (`abolish_roll >= abolish_threshold`, canonical = `128`).
    pub abolish_threshold: u8,
    /// Consecutive mix refusals after which NPC drops mixing and adopts local rules.
    pub max_mix_refusals: u8,
}

impl Default for FieldRuleConfig {
    fn default() -> Self {
        Self {
            max_spread_attempts: 1,
            abolish_threshold: 128,
            max_mix_refusals: 3,
        }
    }
}

/// Result of resolving a regional rule-mixing check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuleMixOutcome {
    /// Target region already had all carried rules and was not full (no mixing triggered).
    NotApplicable,
    /// A rule from `carried_rules` permanently spread to `region`.
    Spread { region: RegionId, rule_bit: u8 },
    /// An existing rule was permanently abolished in `region`.
    Abolished { region: RegionId, rule_bit: u8 },
    /// Mixing check ran, but no rule changed.
    Nothing,
}

/// Summary of trade-rule economy updates triggered on challenge or match acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TradeEconomyEvent {
    /// Queen overrode her current region's trade rule (`90/256`).
    pub queen_local_override: Option<(RegionId, TradeRule)>,
    /// Queen's personal trade rule shifted one step (`220/256`).
    pub queen_personal_drift: Option<TradeRule>,
    /// Dominant region spread its trade rule (`25 * trade_rating / 256`).
    pub spread_to: Option<(RegionId, TradeRule)>,
    /// A region degenerated **directly to `TradeRule::One`** (`degeneration / 256`, T2/T3).
    pub degenerated_region: Option<RegionId>,
    /// Degeneration counter exceeded `250` and reset to `0`.
    pub degeneration_reset: bool,
}

/// Dynamic world rules, trade economy, and Queen of Cards state machine.
///
/// Mirrors PS1/Hyne save fields: `tt_rules[0..7]`, `tt_traderules[0..7]`, `tt_lastrules`,
/// `tt_cardqueen_location`, `tt_curtraderulequeen`, `tt_traderating_region`,
/// `tt_traderating`, and `tt_degeneration`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldRulesState {
    pub region_rules: [RuleFlags; REGION_COUNT],
    pub region_trade_rules: [TradeRule; REGION_COUNT],
    pub carried_rules: RuleFlags,
    pub carried_region: RegionId,
    pub queen_location: RegionId,
    pub queen_personal_trade_rule: TradeRule,
    pub queen_locked_at_crash_site: bool,
    pub dominant_region: RegionId,
    /// Dominance rating `0..=10` (`tt_traderating`).
    pub trade_rating: u8,
    /// Global degeneration counter `0..=255` (`tt_degeneration`, resets when `> 250`).
    pub degeneration: u8,
    pub consecutive_mix_refusals: u8,
    #[serde(default)]
    pub config: FieldRuleConfig,
}

impl Default for WorldRulesState {
    fn default() -> Self {
        Self::from_catalog(WorldCatalog::canonical())
    }
}

impl WorldRulesState {
    /// Initialize world rules from a [`WorldCatalog`] (all regions start at PS1 initial rules).
    pub fn from_catalog(world: &WorldCatalog) -> Self {
        let mut region_rules = [RuleFlags::empty(); REGION_COUNT];
        let mut region_trade_rules = [TradeRule::One; REGION_COUNT];
        for reg in &world.regions {
            let idx = reg.id.index();
            region_rules[idx] = reg.initial_rule_flags();
            region_trade_rules[idx] = reg.initial_trade_rule;
        }
        let balamb_rules = region_rules[RegionId::Balamb.index()];
        Self {
            region_rules,
            region_trade_rules,
            carried_rules: balamb_rules,
            carried_region: RegionId::Balamb,
            queen_location: RegionId::Balamb,
            queen_personal_trade_rule: TradeRule::One,
            queen_locked_at_crash_site: false,
            dominant_region: RegionId::Balamb,
            trade_rating: 0,
            degeneration: 0,
            consecutive_mix_refusals: 0,
            config: FieldRuleConfig::default(),
        }
    }

    #[inline]
    pub const fn rules_for(&self, region: RegionId) -> RuleFlags {
        self.region_rules[region.index()]
    }

    #[inline]
    pub const fn trade_rule_for(&self, region: RegionId) -> TradeRule {
        self.region_trade_rules[region.index()]
    }

    /// True when `carried_rules` contains at least one bit absent from `target_region` (T3).
    ///
    /// Note: Even dormant `Same Wall` (e.g. from Esthar) triggers mixing!
    #[inline]
    pub const fn would_offer_rule_mix(&self, target_region: RegionId) -> bool {
        (self.carried_rules.0 & !self.rules_for(target_region).0) != 0
    }

    /// Temporary union of local and carried rules used during an accepted mixed match.
    #[inline]
    pub const fn mixed_rules_for_match(&self, target_region: RegionId) -> RuleFlags {
        RuleFlags::from_bits(self.rules_for(target_region).0 | self.carried_rules.0)
    }

    /// Record a refusal of the rule-mix prompt. Returns `true` once the NPC stops asking
    /// and overwrites `carried_rules` with `target_region`'s local rules.
    pub fn refuse_rule_mix(&mut self, target_region: RegionId) -> bool {
        self.consecutive_mix_refusals = self.consecutive_mix_refusals.saturating_add(1);
        let threshold = self.config.max_mix_refusals.max(1);
        if self.consecutive_mix_refusals >= threshold {
            self.consecutive_mix_refusals = 0;
            self.carried_region = target_region;
            self.carried_rules = self.rules_for(target_region);
            true
        } else {
            false
        }
    }

    /// Resolve a regional rule-mixing check (spread / abolish / all-7 overflow abolish / nothing)
    /// using deterministic `&mut Mulberry32`, faithfully implementing `ff8-field-rules-rng.md` §1.3.
    pub fn resolve_rule_mix(
        &mut self,
        target_region: RegionId,
        rng: &mut Mulberry32,
    ) -> RuleMixOutcome {
        self.consecutive_mix_refusals = 0;
        let local = self.rules_for(target_region);
        let spreadable = RuleFlags::from_bits(self.carried_rules.0 & !local.0);

        // Case A: All 7 rules active (e.g., initial Lunar) -> overflow abolish only, never spread.
        if local.0 == RuleFlags::VALID_MASK {
            let pick_byte = rng.gen_range_u32(256) as u8;
            let abolish_roll = rng.gen_range_u32(256) as u8;
            let bit = rule_from_field_byte(pick_byte);
            let outcome = if local.has(bit) && abolish_roll >= self.config.abolish_threshold {
                self.region_rules[target_region.index()] = local.without(bit);
                RuleMixOutcome::Abolished {
                    region: target_region,
                    rule_bit: bit,
                }
            } else {
                RuleMixOutcome::Nothing
            };
            self.carried_region = target_region;
            self.carried_rules = self.rules_for(target_region);
            return outcome;
        }

        // Case B: Carried rules introduce at least one foreign rule -> attempt spread, then abolish.
        if spreadable.0 != 0 {
            let attempts = self.config.max_spread_attempts.max(1);
            for _ in 0..attempts {
                let r = rng.gen_range_u32(256) as u8;
                let bit = rule_from_field_byte(r);
                if spreadable.has(bit) {
                    self.region_rules[target_region.index()] = local.with(bit);
                    self.carried_region = target_region;
                    self.carried_rules = self.rules_for(target_region);
                    return RuleMixOutcome::Spread {
                        region: target_region,
                        rule_bit: bit,
                    };
                }
            }

            // No spread hit -> run abolish check (50% threshold >= 128 on an existing local rule).
            let pick_byte = rng.gen_range_u32(256) as u8;
            let abolish_roll = rng.gen_range_u32(256) as u8;
            let bit = rule_from_field_byte(pick_byte);
            let outcome = if local.has(bit) && abolish_roll >= self.config.abolish_threshold {
                self.region_rules[target_region.index()] = local.without(bit);
                RuleMixOutcome::Abolished {
                    region: target_region,
                    rule_bit: bit,
                }
            } else {
                RuleMixOutcome::Nothing
            };
            self.carried_region = target_region;
            self.carried_rules = self.rules_for(target_region);
            return outcome;
        }

        // Case C: Nothing new to mix.
        self.carried_region = target_region;
        self.carried_rules = local;
        RuleMixOutcome::NotApplicable
    }

    /// Balamb Harbor rule resetter (`balamb_rule_resetter`, T2/T3): clears ALL special rules
    /// in Balamb (including `Open`) without altering Balamb's trade rule.
    pub fn reset_balamb_rules(&mut self) {
        self.region_rules[RegionId::Balamb.index()] = RuleFlags::empty();
        self.carried_region = RegionId::Balamb;
        self.carried_rules = RuleFlags::empty();
        self.consecutive_mix_refusals = 0;
    }

    /// Queen of Cards paid rule addition (30,000 Gil, T3): adds the first missing rule in fixed
    /// priority order `Open -> Same -> Plus -> Random -> Sudden Death -> Same Wall -> Elemental`.
    pub fn queen_add_rule(&mut self, region: RegionId) -> Option<u8> {
        const PRIORITY: [u8; 7] = [
            RuleFlags::OPEN,
            RuleFlags::SAME,
            RuleFlags::PLUS,
            RuleFlags::RANDOM,
            RuleFlags::SUDDEN_DEATH,
            RuleFlags::SAME_WALL,
            RuleFlags::ELEMENTAL,
        ];
        let local = self.rules_for(region);
        for bit in PRIORITY {
            if !local.has(bit) {
                self.region_rules[region.index()] = local.with(bit);
                return Some(bit);
            }
        }
        None
    }

    /// Pre-match challenge trade-rule check (`ff8-field-rules-rng.md` §3.1, T3):
    /// - Queen local override (`90/256`) if challenging in Queen's current region;
    /// - Queen personal rule drift (`220/256`) if challenging Queen directly;
    /// - Dominant region & `trade_rating` (`0..=10`) update.
    pub fn on_challenge_trade_check(
        &mut self,
        target_region: RegionId,
        is_queen: bool,
        rng: &mut Mulberry32,
    ) -> TradeEconomyEvent {
        let mut event = TradeEconomyEvent::default();

        if !self.queen_locked_at_crash_site
            && target_region == self.queen_location
            && rng.gen_range_u32(256) < 90
        {
            let rule = self.queen_personal_trade_rule;
            self.region_trade_rules[target_region.index()] = rule;
            event.queen_local_override = Some((target_region, rule));
        }

        if is_queen && !self.queen_locked_at_crash_site && rng.gen_range_u32(256) < 220 {
            let next_rule = step_queen_trade_rule(self.queen_personal_trade_rule, rng);
            self.queen_personal_trade_rule = next_rule;
            event.queen_personal_drift = Some(next_rule);
        }

        if target_region == self.dominant_region {
            self.trade_rating = self.trade_rating.saturating_add(1).min(10);
        } else if self.trade_rating > 0 {
            self.trade_rating -= 1;
        } else {
            self.dominant_region = target_region;
        }

        event
    }

    /// Match-accepted trade economy update (`ff8-field-rules-rng.md` §3.2, T2/T3):
    /// - Increments `degeneration` by random `Δ ∈ 0..=7`;
    /// - Dominance spread check at `(25 * trade_rating) / 256`;
    /// - When spread triggers, runs independent degeneration check at `degeneration / 256`,
    ///   dropping a random region **directly to `TradeRule::One`** (never stepped);
    /// - Resets `degeneration = 0` once `degeneration > 250`.
    pub fn on_match_accepted_trade_update(&mut self, rng: &mut Mulberry32) -> TradeEconomyEvent {
        let mut event = TradeEconomyEvent::default();

        let delta = rng.gen_range_u32(8) as u8;
        self.degeneration = self.degeneration.saturating_add(delta);

        let spread_threshold = u32::from(self.trade_rating) * 25;
        if spread_threshold > 0 && rng.gen_range_u32(256) < spread_threshold {
            let spread_region = RegionId::ALL[rng.gen_range_usize(REGION_COUNT)];
            let dominant_rule = self.trade_rule_for(self.dominant_region);
            self.region_trade_rules[spread_region.index()] = dominant_rule;
            event.spread_to = Some((spread_region, dominant_rule));

            // Independent degeneration check runs immediately after spread (T2/T3).
            if rng.gen_range_u32(256) < u32::from(self.degeneration) {
                let degen_region = RegionId::ALL[rng.gen_range_usize(REGION_COUNT)];
                self.region_trade_rules[degen_region.index()] = TradeRule::One;
                event.degenerated_region = Some(degen_region);
            }
        }

        if self.degeneration > 250 {
            self.degeneration = 0;
            event.degeneration_reset = true;
        }

        event
    }

    /// Queen warns that players are growing conservative when `degeneration >= 128` (T3).
    #[inline]
    pub const fn is_high_degeneration(&self) -> bool {
        self.degeneration >= 128
    }

    /// Exact integer weights for Queen of Cards region jumps (`ff8-field-rules-rng.md` §2.2, T3).
    ///
    /// Non-Lunar rows have denominator `8` (`k/8`). Lunar Gate uses uniform `1/7` across
    /// the other 7 regions so the Queen never idles in place (T3/T5).
    pub const fn queen_jump_weights(from: RegionId) -> [(RegionId, u8); REGION_COUNT] {
        match from {
            // Balamb: Dollet 3/8, Galbadia 5/8
            RegionId::Balamb => [
                (RegionId::Balamb, 0),
                (RegionId::Galbadia, 5),
                (RegionId::Trabia, 0),
                (RegionId::Centra, 0),
                (RegionId::Dollet, 3),
                (RegionId::Fh, 0),
                (RegionId::Lunar, 0),
                (RegionId::Esthar, 0),
            ],
            // Dollet: Balamb 3/8, Galbadia 5/8
            RegionId::Dollet => [
                (RegionId::Balamb, 3),
                (RegionId::Galbadia, 5),
                (RegionId::Trabia, 0),
                (RegionId::Centra, 0),
                (RegionId::Dollet, 0),
                (RegionId::Fh, 0),
                (RegionId::Lunar, 0),
                (RegionId::Esthar, 0),
            ],
            // Galbadia: Balamb 1/8, Dollet 1/8, FH 5/8, Centra 1/8
            RegionId::Galbadia => [
                (RegionId::Balamb, 1),
                (RegionId::Galbadia, 0),
                (RegionId::Trabia, 0),
                (RegionId::Centra, 1),
                (RegionId::Dollet, 1),
                (RegionId::Fh, 5),
                (RegionId::Lunar, 0),
                (RegionId::Esthar, 0),
            ],
            // FH: Dollet 1/8, Centra 2/8, Esthar 5/8
            RegionId::Fh => [
                (RegionId::Balamb, 0),
                (RegionId::Galbadia, 0),
                (RegionId::Trabia, 0),
                (RegionId::Centra, 2),
                (RegionId::Dollet, 1),
                (RegionId::Fh, 0),
                (RegionId::Lunar, 0),
                (RegionId::Esthar, 5),
            ],
            // Trabia: Balamb 2/8, Dollet 4/8, Lunar 2/8
            RegionId::Trabia => [
                (RegionId::Balamb, 2),
                (RegionId::Galbadia, 0),
                (RegionId::Trabia, 0),
                (RegionId::Centra, 0),
                (RegionId::Dollet, 4),
                (RegionId::Fh, 0),
                (RegionId::Lunar, 2),
                (RegionId::Esthar, 0),
            ],
            // Centra: Dollet 3/8, Galbadia 3/8, FH 2/8
            RegionId::Centra => [
                (RegionId::Balamb, 0),
                (RegionId::Galbadia, 3),
                (RegionId::Trabia, 0),
                (RegionId::Centra, 0),
                (RegionId::Dollet, 3),
                (RegionId::Fh, 2),
                (RegionId::Lunar, 0),
                (RegionId::Esthar, 0),
            ],
            // Esthar: Dollet 1/8, FH 1/8, Trabia 2/8, Lunar 4/8
            RegionId::Esthar => [
                (RegionId::Balamb, 0),
                (RegionId::Galbadia, 0),
                (RegionId::Trabia, 2),
                (RegionId::Centra, 0),
                (RegionId::Dollet, 1),
                (RegionId::Fh, 1),
                (RegionId::Lunar, 4),
                (RegionId::Esthar, 0),
            ],
            // Lunar Gate: uniform across the other 7 regions (T3/T5)
            RegionId::Lunar => [
                (RegionId::Balamb, 1),
                (RegionId::Galbadia, 1),
                (RegionId::Trabia, 1),
                (RegionId::Centra, 1),
                (RegionId::Dollet, 1),
                (RegionId::Fh, 1),
                (RegionId::Lunar, 0),
                (RegionId::Esthar, 1),
            ],
        }
    }

    /// Move the Queen of Cards to her next region according to the 8×8 transition matrix.
    pub fn move_queen(&mut self, rng: &mut Mulberry32) -> RegionId {
        if self.queen_locked_at_crash_site {
            self.queen_location = RegionId::Lunar;
            return RegionId::Lunar;
        }
        let weights = Self::queen_jump_weights(self.queen_location);
        let total: u32 = weights.iter().map(|&(_, w)| u32::from(w)).sum();
        let mut roll = rng.gen_range_u32(total);
        for (region, w) in weights {
            let wu = u32::from(w);
            if wu == 0 {
                continue;
            }
            if roll < wu {
                self.queen_location = region;
                return region;
            }
            roll -= wu;
        }
        self.queen_location
    }

    /// Queen's regular card levels at her current residence (`ff8-field-rules-rng.md` §2.3, T3).
    pub const fn queen_card_levels(&self) -> &'static [u8] {
        if self.queen_locked_at_crash_site {
            return &[1, 2, 3, 4, 5, 6, 7];
        }
        match self.queen_location {
            RegionId::Balamb | RegionId::Trabia => &[1, 2],
            RegionId::Dollet => &[1, 2, 3, 4],
            RegionId::Galbadia | RegionId::Fh => &[1, 2, 3, 4, 5],
            RegionId::Centra | RegionId::Esthar | RegionId::Lunar => &[1, 2, 3, 4, 5, 6],
        }
    }

    /// Probability (0..=100) that the Queen deals a non-quest rare card she holds (T3).
    pub const fn queen_rare_return_chance(&self) -> u8 {
        if self.queen_locked_at_crash_site {
            return 100;
        }
        match self.queen_location {
            RegionId::Dollet => 80,
            RegionId::Centra | RegionId::Esthar => 40,
            RegionId::Balamb
            | RegionId::Galbadia
            | RegionId::Fh
            | RegionId::Trabia
            | RegionId::Lunar => 10,
        }
    }
}

fn step_queen_trade_rule(current: TradeRule, rng: &mut Mulberry32) -> TradeRule {
    match current {
        TradeRule::None | TradeRule::One => TradeRule::Diff,
        TradeRule::Diff => {
            if rng.next_bool() {
                TradeRule::Direct
            } else {
                TradeRule::One
            }
        }
        TradeRule::Direct => {
            if rng.next_bool() {
                TradeRule::All
            } else {
                TradeRule::Diff
            }
        }
        TradeRule::All => TradeRule::Direct,
    }
}
