// SPDX-License-Identifier: GPL-3.0-only
//! Card definitions and `cards.v1.json` catalog schema/validation (Contract 6).
//!
//! Strictly zero file I/O: callers pass JSON strings or construct in-memory catalogs.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{CardId, Dir, Element};

const CANONICAL_CARDS_JSON: &str = include_str!("../../../assets/data/cards.v1.json");
static CANONICAL_CATALOG: OnceLock<CardCatalog> = OnceLock::new();

/// Total canonical card count in FFVIII (`0..=109`).
pub const CARD_COUNT: usize = 110;
/// Number of card levels (`1..=10`).
pub const LEVEL_COUNT: usize = 10;
/// Exact number of cards per level (`11 * 10 = 110`).
pub const CARDS_PER_LEVEL: usize = 11;
/// Canonical card ID of PuPu (`0x2F`), excluded from standard NPC tier dealing.
pub const PUPU_CARD_ID: CardId = 47;
/// First rare singleton card ID (Lv8–Lv10: `77..=109`, 33 cards).
pub const FIRST_RARE_CARD_ID: CardId = 77;

/// Card classification matching `assets/data/cards.v1.json` (Contract 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardCategory {
    Monster,
    Boss,
    Gf,
    Character,
}

/// Four-directional card ranks (`1..=10`, where `10` is displayed as `A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CardRanks {
    pub up: u8,
    pub right: u8,
    pub down: u8,
    pub left: u8,
}

impl CardRanks {
    #[inline]
    pub const fn new(up: u8, right: u8, down: u8, left: u8) -> Self {
        Self {
            up,
            right,
            down,
            left,
        }
    }

    /// Read the raw rank (`1..=10`) facing `dir`.
    #[inline]
    pub const fn side(self, dir: Dir) -> u8 {
        match dir {
            Dir::Up => self.up,
            Dir::Down => self.down,
            Dir::Left => self.left,
            Dir::Right => self.right,
        }
    }

    /// Check all four edges lie in `1..=10`.
    #[inline]
    pub const fn is_valid(self) -> bool {
        (self.up >= 1 && self.up <= 10)
            && (self.right >= 1 && self.right <= 10)
            && (self.down >= 1 && self.down <= 10)
            && (self.left >= 1 && self.left <= 10)
    }
}

/// Single canonical Triple Triad card definition (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardDef {
    pub id: CardId,
    pub slug: String,
    pub name_en: String,
    pub level: u8,
    pub category: CardCategory,
    pub ranks: CardRanks,
    pub element: Element,
    pub is_rare_singleton: bool,
    pub excluded_from_npc_tier: bool,
}

impl CardDef {
    /// Read the raw rank (`1..=10`) on the edge facing `dir`.
    #[inline]
    pub const fn rank(&self, dir: Dir) -> u8 {
        self.ranks.side(dir)
    }
}

/// Validation or deserialization failure for `CardCatalog`.
#[derive(Debug, Error)]
pub enum CardCatalogError {
    #[error("failed to parse cards JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported cards schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
    #[error("invalid element_bit_order: expected 8 distinct non-none elements")]
    InvalidElementBitOrder,
    #[error("expected {CARD_COUNT} cards, found {0}")]
    InvalidCardCount(usize),
    #[error("card at index {index} has mismatched id {id}")]
    MismatchedCardId { index: usize, id: CardId },
    #[error("card {id} has empty slug or name_en")]
    EmptyText { id: CardId },
    #[error("card {id} has invalid level {level} (expected 1..=10)")]
    InvalidLevel { id: CardId, level: u8 },
    #[error("level {level} has {count} cards (expected {CARDS_PER_LEVEL})")]
    InvalidLevelCount { level: u8, count: usize },
    #[error("card {id} has out-of-range ranks {ranks:?} (expected 1..=10)")]
    InvalidRanks { id: CardId, ranks: CardRanks },
    #[error("card {PUPU_CARD_ID} (PuPu) must have excluded_from_npc_tier == true")]
    PupuNotExcluded,
    #[error("card {id} has invalid is_rare_singleton={actual} (expected {expected})")]
    InvalidRareFlag {
        id: CardId,
        expected: bool,
        actual: bool,
    },
}

/// Deserialization wire envelope matching `assets/data/cards.v1.json` (Contract 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardCatalog {
    pub schema_version: u32,
    pub baseline: String,
    pub element_bit_order: Vec<Element>,
    pub cards: Vec<CardDef>,
}

impl CardCatalog {
    /// Return the embedded canonical 110-card PS1 `SLUS-008.92` catalog
    /// parsed and validated once from `assets/data/cards.v1.json` (zero file I/O).
    pub fn canonical() -> &'static Self {
        CANONICAL_CATALOG.get_or_init(|| {
            Self::from_json_str(CANONICAL_CARDS_JSON)
                .expect("embedded assets/data/cards.v1.json must satisfy Contract 6")
        })
    }

    /// Parse and validate a `cards.v1.json` document from a JSON string.
    pub fn from_json_str(json: &str) -> Result<Self, CardCatalogError> {
        let catalog: Self = serde_json::from_str(json)?;
        catalog.validate()?;
        Ok(catalog)
    }

    /// Construct and validate an in-memory `CardCatalog` from 110 `CardDef` entries.
    pub fn from_cards(cards: Vec<CardDef>) -> Result<Self, CardCatalogError> {
        let catalog = Self {
            schema_version: 1,
            baseline: "PS1_SLUS_00892".to_owned(),
            element_bit_order: Element::PS1_BIT_ORDER.to_vec(),
            cards,
        };
        catalog.validate()?;
        Ok(catalog)
    }

    /// Validate all Contract 6 invariants on this catalog.
    pub fn validate(&self) -> Result<(), CardCatalogError> {
        if self.schema_version != 1 {
            return Err(CardCatalogError::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }

        if self.element_bit_order.len() != 8 {
            return Err(CardCatalogError::InvalidElementBitOrder);
        }
        let mut seen_elem = [false; 9];
        for &elem in &self.element_bit_order {
            if elem == Element::None || seen_elem[elem as usize] {
                return Err(CardCatalogError::InvalidElementBitOrder);
            }
            seen_elem[elem as usize] = true;
        }

        if self.cards.len() != CARD_COUNT {
            return Err(CardCatalogError::InvalidCardCount(self.cards.len()));
        }

        let mut level_counts = [0usize; LEVEL_COUNT];
        for (index, card) in self.cards.iter().enumerate() {
            if usize::from(card.id) != index {
                return Err(CardCatalogError::MismatchedCardId { index, id: card.id });
            }
            if card.slug.trim().is_empty() || card.name_en.trim().is_empty() {
                return Err(CardCatalogError::EmptyText { id: card.id });
            }
            if !(1..=10).contains(&card.level) {
                return Err(CardCatalogError::InvalidLevel {
                    id: card.id,
                    level: card.level,
                });
            }
            level_counts[usize::from(card.level - 1)] += 1;

            if !card.ranks.is_valid() {
                return Err(CardCatalogError::InvalidRanks {
                    id: card.id,
                    ranks: card.ranks,
                });
            }
            if card.id == PUPU_CARD_ID && !card.excluded_from_npc_tier {
                return Err(CardCatalogError::PupuNotExcluded);
            }
            if card.id >= FIRST_RARE_CARD_ID && !card.is_rare_singleton {
                return Err(CardCatalogError::InvalidRareFlag {
                    id: card.id,
                    expected: true,
                    actual: false,
                });
            }
            if card.id < FIRST_RARE_CARD_ID && card.id != PUPU_CARD_ID && card.is_rare_singleton {
                return Err(CardCatalogError::InvalidRareFlag {
                    id: card.id,
                    expected: false,
                    actual: true,
                });
            }
        }

        for (idx, &count) in level_counts.iter().enumerate() {
            if count != CARDS_PER_LEVEL {
                return Err(CardCatalogError::InvalidLevelCount {
                    level: (idx + 1) as u8,
                    count,
                });
            }
        }

        Ok(())
    }

    /// Build a pure in-memory, Contract-6-valid 110-card catalog for unit tests
    /// and Wave 1 placeholder use (before `assets/data/cards.v1.json` is bundled).
    pub fn synthetic_test_catalog() -> Self {
        let mut cards = Vec::with_capacity(CARD_COUNT);
        for id in 0..CARD_COUNT as u8 {
            let level = (id / CARDS_PER_LEVEL as u8) + 1;
            let category = match level {
                1..=5 => CardCategory::Monster,
                6..=7 => CardCategory::Boss,
                8..=9 => CardCategory::Gf,
                _ => CardCategory::Character,
            };
            let base = level.min(8);
            let up = ((base + (id % 3)).clamp(1, 10)).min(10);
            let right = ((base + ((id + 1) % 3)).clamp(1, 10)).min(10);
            let down = ((base + ((id + 2) % 3)).clamp(1, 10)).min(10);
            let left = ((base + (id % 2)).clamp(1, 10)).min(10);
            let element = if id % 4 == 0 {
                Element::None
            } else {
                Element::ALL_NON_NONE[(id as usize) % 8]
            };

            cards.push(CardDef {
                id,
                slug: format!("{id:03}_test_card"),
                name_en: format!("Test Card {id}"),
                level,
                category,
                ranks: CardRanks::new(up, right, down, left),
                element,
                is_rare_singleton: id >= FIRST_RARE_CARD_ID,
                excluded_from_npc_tier: id == PUPU_CARD_ID,
            });
        }

        // Populate a few iconic cards with PS1 canonical stats for readable tests.
        cards[0].slug = "000_geezard".to_owned();
        cards[0].name_en = "Geezard".to_owned();
        cards[0].ranks = CardRanks::new(1, 4, 1, 5);
        cards[0].element = Element::None;

        cards[36].slug = "036_bomb".to_owned();
        cards[36].name_en = "Bomb".to_owned();
        cards[36].ranks = CardRanks::new(2, 7, 6, 3);
        cards[36].element = Element::Fire;

        cards[47].slug = "047_pupu".to_owned();
        cards[47].name_en = "PuPu".to_owned();
        cards[47].ranks = CardRanks::new(3, 10, 2, 1);
        cards[47].element = Element::None;
        cards[47].excluded_from_npc_tier = true;

        cards[84].slug = "084_ifrit".to_owned();
        cards[84].name_en = "Ifrit".to_owned();
        cards[84].ranks = CardRanks::new(9, 6, 2, 8);
        cards[84].element = Element::Fire;

        cards[109].slug = "109_squall".to_owned();
        cards[109].name_en = "Squall".to_owned();
        cards[109].ranks = CardRanks::new(10, 4, 6, 9);
        cards[109].element = Element::None;

        Self::from_cards(cards).expect("synthetic_test_catalog must be valid")
    }

    /// Replace a card's ranks and element in-place (handy for targeted rule tests).
    ///
    /// # Panics
    /// Panics if `id >= 110` or `!ranks.is_valid()`.
    pub fn set_card_stats(&mut self, id: CardId, ranks: CardRanks, element: Element) {
        assert!(usize::from(id) < CARD_COUNT, "card id out of range");
        assert!(ranks.is_valid(), "card ranks must be in 1..=10");
        let card = &mut self.cards[usize::from(id)];
        card.ranks = ranks;
        card.element = element;
    }

    /// Lookup a card by ID, returning `None` if `id >= 110`.
    #[inline]
    pub fn get(&self, id: CardId) -> Option<&CardDef> {
        self.cards.get(usize::from(id))
    }

    /// Lookup a card by ID.
    ///
    /// # Panics
    /// Panics if `id >= 110`.
    #[inline]
    pub fn card(&self, id: CardId) -> &CardDef {
        &self.cards[usize::from(id)]
    }

    #[inline]
    pub fn cards(&self) -> &[CardDef] {
        &self.cards
    }
}
