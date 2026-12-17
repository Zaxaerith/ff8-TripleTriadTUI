// SPDX-License-Identifier: GPL-3.0-only
//! Zero-I/O reverse-puzzle workshop kernel (`v1.1.0`, Wave 5 Track A).
//!
//! This module provides the fully deterministic, file-free endgame-workshop data
//! model used by the TUI's upcoming Workshop screen:
//!
//! - [`WorkshopDraft`] — a complete, `serde`-serializable editable position
//!   (board cards/owners/`Direct` origins, per-cell elements, both hands, the
//!   full rule set [`RuleFlags`] / [`RuleProfile`] / [`TradeRule`], a four-language
//!   title + description, and the puzzle [`PuzzleGoal`]).
//! - [`WorkshopEditor`] — interactive wrapper around a draft providing the
//!   bounded 40-step undo / redo history stack.
//! - [`WorkshopStorage`] — 8-slot local draft box, fully `serde`-serializable
//!   for Wave 6 `storage.rs` persistence.
//! - [`validate_draft`] / [`WorkshopDraft::validate`] — structured legality audit.
//! - Loss-free [`TTPos`] import / export and one-click conversion into a playable
//!   [`MatchState`], plus one-click cloning of all 32 curated official puzzles
//!   into independent editable drafts.
//!
//! Every operation is pure: no clocks, no filesystem, no randomness, so results
//! are 100% reproducible across platforms.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::CARD_COUNT;
use crate::i18n::Locale;
use crate::puzzles::{LocalizedText, PuzzleCatalog, PuzzleGoal, PuzzleSession};
use crate::state::{BoardCell, MatchState};
use crate::ttpos::{TTPos, TTPosError, TTPosHandCard};
use crate::types::{CardId, CellIdx, Element, Owner, RuleFlags, RuleProfile, TradeRule};

/// Maximum number of steps retained by [`WorkshopEditor`]'s undo stack.
pub const WORKSHOP_HISTORY_LIMIT: usize = 40;

/// Number of local draft slots in [`WorkshopStorage`].
pub const WORKSHOP_SLOT_COUNT: usize = 8;

/// Current on-disk schema version of [`WorkshopStorage`] / [`WorkshopDraft`].
pub const WORKSHOP_SCHEMA_VERSION: u32 = 1;

/// Maximum cards a single workshop hand may hold (FFVIII canonical `5`).
const MAX_HAND_CARDS: usize = 5;

/// Total cards that must exist across the board and both hands (FFVIII `10`).
const TOTAL_CARD_COUNT: usize = 10;

// ============================================================================
// Four-language owned text
// ============================================================================

/// Owned four-language text bundle (`zh-Hans`, `zh-Hant`, `en`, `ja`).
///
/// Unlike the `&'static str`-backed [`LocalizedText`], this variant stores
/// owned `String`s so user-authored workshop titles / descriptions survive
/// `serde` round-trips through [`WorkshopStorage`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorkshopText {
    pub zh_hans: String,
    pub zh_hant: String,
    pub en: String,
    pub ja: String,
}

impl WorkshopText {
    /// Build a new bundle from anything string-like.
    #[must_use]
    pub fn new(
        zh_hans: impl Into<String>,
        zh_hant: impl Into<String>,
        en: impl Into<String>,
        ja: impl Into<String>,
    ) -> Self {
        Self {
            zh_hans: zh_hans.into(),
            zh_hant: zh_hant.into(),
            en: en.into(),
            ja: ja.into(),
        }
    }

    /// Copy a static [`LocalizedText`] bundle into an owned one.
    #[must_use]
    pub fn from_localized(text: LocalizedText) -> Self {
        Self::new(text.zh_hans, text.zh_hant, text.en, text.ja)
    }

    /// Resolve the text for `locale`.
    #[must_use]
    pub fn get(&self, locale: Locale) -> &str {
        match locale {
            Locale::ZhHans => &self.zh_hans,
            Locale::ZhHant => &self.zh_hant,
            Locale::En => &self.en,
            Locale::Ja => &self.ja,
        }
    }

    /// True when every language slot is blank.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.zh_hans.trim().is_empty()
            && self.zh_hant.trim().is_empty()
            && self.en.trim().is_empty()
            && self.ja.trim().is_empty()
    }

    /// True when at least one language slot is non-blank.
    #[must_use]
    pub fn is_any_filled(&self) -> bool {
        !self.is_empty()
    }

    /// Empty bundle (no text in any language).
    #[must_use]
    pub fn blank() -> Self {
        Self::default()
    }
}

// ============================================================================
// Errors
// ============================================================================

/// Errors produced by workshop editing, validation, import/export, and play
/// conversion.
#[derive(Debug, Error)]
pub enum WorkshopError {
    #[error("board cell {0} out of range 0..9")]
    CellOutOfRange(CellIdx),
    #[error("card id {0} out of valid range 0..110")]
    CardOutOfRange(CardId),
    #[error("board cell {0} already contains a card")]
    CellOccupied(CellIdx),
    #[error("board cell {0} is empty")]
    CellEmpty(CellIdx),
    #[error("hand of {0:?} is full (max 5 cards)")]
    HandFull(Owner),
    #[error("hand slot {0} out of range for the current hand")]
    HandSlotOutOfRange(u8),
    #[error("draft validation failed with {0:?}")]
    InvalidDraft(Vec<WorkshopValidationIssue>),
    #[error("workshop storage slot {0} out of range 0..{WORKSHOP_SLOT_COUNT}")]
    SlotOutOfRange(usize),
    #[error("failed to parse TTPos: {0}")]
    TTPos(#[from] TTPosError),
    #[error("workshop draft has no official-puzzle source; use to_match_state instead")]
    NoPuzzleSource,
    #[error("unknown official puzzle id '{0}'")]
    UnknownPuzzle(String),
    #[error("puzzle engine error: {0}")]
    Puzzle(crate::puzzles::PuzzleError),
    #[error("storage (de)serialization failed: {0}")]
    Json(#[from] serde_json::Error),
}

// ============================================================================
// Structured validation issues
// ============================================================================

/// One structured legality problem discovered by [`WorkshopDraft::validate`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WorkshopValidationIssue {
    #[error("card id {card_id} out of valid range 0..{CARD_COUNT}")]
    CardOutOfRange { card_id: CardId },
    #[error("hand of {side:?} holds {cards} cards (max {MAX_HAND_CARDS})")]
    HandTooLarge { side: Owner, cards: usize },
    #[error("card id {card_id} appears {occurrences} times across the board and hands")]
    DuplicateCard { card_id: CardId, occurrences: usize },
    #[error("total card count is {total} (expected {TOTAL_CARD_COUNT} across board and hands)")]
    CardCountMismatch {
        board_cards: usize,
        player_hand: usize,
        opponent_hand: usize,
        total: usize,
    },
    #[error(
        "turn parity mismatch: turn={turn:?}, hands are player={player_hand} vs opponent={opponent_hand}"
    )]
    TurnParityMismatch {
        turn: Owner,
        player_hand: usize,
        opponent_hand: usize,
    },
    #[error("active side {side:?} has no cards left to play")]
    ActiveSideHasNoCards { side: Owner },
    #[error("board is already full ({filled_cells}/9 cells) — the draft would start finished")]
    DraftAlreadyFinished { filled_cells: usize },
    #[error("draft title is empty in all four languages")]
    EmptyTitle,
}

impl WorkshopValidationIssue {
    /// Stable machine-readable issue code (safe to persist / match in the TUI).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::CardOutOfRange { .. } => "card_out_of_range",
            Self::HandTooLarge { .. } => "hand_too_large",
            Self::DuplicateCard { .. } => "duplicate_card",
            Self::CardCountMismatch { .. } => "card_count_mismatch",
            Self::TurnParityMismatch { .. } => "turn_parity_mismatch",
            Self::ActiveSideHasNoCards { .. } => "active_side_has_no_cards",
            Self::DraftAlreadyFinished { .. } => "draft_already_finished",
            Self::EmptyTitle => "empty_title",
        }
    }
}

/// Validate a draft and return every issue found, in a fixed deterministic
/// order (board → hands → totals → parity → playability → metadata).
///
/// A draft with **no** issues is guaranteed to:
///
/// 1. reference only card IDs in `0..110` (per-cell and per-hand);
/// 2. hold at most 5 cards per hand;
/// 3. keep board cards + remaining hand cards summing to exactly 10;
/// 4. keep `turn`/hand sizes consistent with PS1 move parity;
/// 5. give the active side at least one playable card;
/// 6. not already be a finished (9/9) position;
/// 7. not contain duplicated card species across board and hands.
#[must_use]
pub fn validate_draft(draft: &WorkshopDraft) -> Vec<WorkshopValidationIssue> {
    draft.validate()
}

// ============================================================================
// WorkshopDraft — the editable position document
// ============================================================================

/// Complete editable workshop position (fully `serde`-serializable).
///
/// This is the **document** level model: it is pure data plus deterministic
/// derivation/serialization helpers. The interactive 40-step undo/redo stack
/// lives one level up in [`WorkshopEditor`], which owns a `WorkshopDraft`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkshopDraft {
    /// Save-schema version (currently [`WORKSHOP_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Four-language, user-editable title (falls back to a default when empty).
    pub title: WorkshopText,
    /// Four-language, user-editable long description / briefing.
    pub description: WorkshopText,
    /// 3×3 board, row-major (`row * 3 + col`). `None` = empty cell.
    /// Each [`BoardCell`] carries the placed card, its current `owner`, and the
    /// `initial_owner` (for `Direct` trade-rule fidelity and TTPos `:origin`).
    pub board: [Option<BoardCell>; 9],
    /// The 9 per-cell element tiles (`Element::None` = neutral).
    pub cell_elements: [Element; 9],
    /// Side whose turn it is to move in this position.
    pub turn: Owner,
    /// Remaining Player hand (ordered, `0..=5` cards).
    pub player_hand: Vec<CardId>,
    /// Remaining Opponent hand (ordered, `0..=5` cards).
    pub opponent_hand: Vec<CardId>,
    /// Active rule bitmask (7 PS1 `RuleFlags` bits).
    pub rules: RuleFlags,
    /// Rule fidelity profile (PS1 canonical or modern strict).
    pub profile: RuleProfile,
    /// Post-match trade rule.
    pub trade_rule: TradeRule,
    /// Sudden-Death round index carried into the position (usually `0`).
    pub sudden_death_round: u8,
    /// Victory condition evaluated by the practice/puzzle flow.
    pub goal: PuzzleGoal,
    /// When cloned from a curated official puzzle, its stable id
    /// (enables one-click [`PuzzleSession`] resurrection).
    pub source_puzzle_id: Option<String>,
}

impl Default for WorkshopDraft {
    /// A fresh, empty draft: blank board, no elements, Player to move, empty
    /// hands, no special rules, PS1 profile, `One` trade, plain `Win` goal.
    fn default() -> Self {
        Self::empty()
    }
}

impl WorkshopDraft {
    /// A fresh, empty draft (see [`Default`]).
    #[must_use]
    pub fn new() -> Self {
        Self::empty()
    }

    /// A fresh, empty draft with blank board/hands/elements.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            schema_version: WORKSHOP_SCHEMA_VERSION,
            title: WorkshopText::blank(),
            description: WorkshopText::blank(),
            board: [None; 9],
            cell_elements: [Element::None; 9],
            turn: Owner::Player,
            player_hand: Vec::new(),
            opponent_hand: Vec::new(),
            rules: RuleFlags::empty(),
            profile: RuleProfile::Ps1Canonical,
            trade_rule: TradeRule::One,
            sudden_death_round: 0,
            goal: PuzzleGoal::Win,
            source_puzzle_id: None,
        }
    }

    /// Four-language title, falling back to a generic default when blank.
    #[must_use]
    pub fn effective_title(&self, locale: Locale) -> String {
        if self.title.is_any_filled() {
            self.title.get(locale).to_owned()
        } else {
            DEFAULT_TITLE.get(locale).to_owned()
        }
    }

    /// Number of currently occupied board cells (`0..=9`).
    #[must_use]
    pub fn filled_cells(&self) -> usize {
        self.board.iter().flatten().count()
    }

    /// Number of empty board cells (`0..=9`).
    #[must_use]
    pub fn empty_cells(&self) -> usize {
        self.board.len() - self.filled_cells()
    }

    /// Remaining hand cards of `side` (`0..=5`).
    #[must_use]
    pub fn hand(&self, side: Owner) -> &[CardId] {
        match side {
            Owner::Player => &self.player_hand,
            Owner::Opponent => &self.opponent_hand,
        }
    }

    /// Every card id referenced by this draft, board cells first (row-major),
    /// then the Player hand, then the Opponent hand.
    pub fn all_card_ids(&self) -> impl Iterator<Item = CardId> + '_ {
        self.board
            .iter()
            .flatten()
            .map(|cell| cell.card_id)
            .chain(self.player_hand.iter().copied())
            .chain(self.opponent_hand.iter().copied())
    }

    /// Deterministic legality audit; see [`validate_draft`].
    #[must_use]
    pub fn validate(&self) -> Vec<WorkshopValidationIssue> {
        let mut issues = Vec::new();

        // 1. Card IDs in range + hand size caps.
        if self.player_hand.len() > MAX_HAND_CARDS {
            issues.push(WorkshopValidationIssue::HandTooLarge {
                side: Owner::Player,
                cards: self.player_hand.len(),
            });
        }
        if self.opponent_hand.len() > MAX_HAND_CARDS {
            issues.push(WorkshopValidationIssue::HandTooLarge {
                side: Owner::Opponent,
                cards: self.opponent_hand.len(),
            });
        }

        // 2. Duplicate card species across board + both hands.
        let mut occurrences = [0usize; CARD_COUNT];
        let mut out_of_range: Vec<CardId> = Vec::new();
        for card_id in self.all_card_ids() {
            if usize::from(card_id) >= CARD_COUNT {
                if !out_of_range.contains(&card_id) {
                    out_of_range.push(card_id);
                }
            } else {
                occurrences[usize::from(card_id)] += 1;
            }
        }
        for card_id in out_of_range {
            issues.push(WorkshopValidationIssue::CardOutOfRange { card_id });
        }
        for (card_id, &count) in occurrences.iter().enumerate() {
            if count > 1 {
                issues.push(WorkshopValidationIssue::DuplicateCard {
                    card_id: card_id as CardId,
                    occurrences: count,
                });
            }
        }

        // 3. Board cards + remaining hands must sum to exactly 10.
        let board_cards = self.filled_cells();
        let total = board_cards + self.player_hand.len() + self.opponent_hand.len();
        if total != TOTAL_CARD_COUNT {
            issues.push(WorkshopValidationIssue::CardCountMismatch {
                board_cards,
                player_hand: self.player_hand.len(),
                opponent_hand: self.opponent_hand.len(),
                total,
            });
        }

        // 4. Turn/hand parity identical to the TTPos contract:
        //    ply even  -> hands equal;
        //    ply odd   -> the side that moved first (turn.flip()) is one card down.
        if total == TOTAL_CARD_COUNT {
            let p = self.player_hand.len();
            let o = self.opponent_hand.len();
            let parity_ok = if (board_cards & 1) == 0 {
                p == o
            } else {
                match self.turn.flip() {
                    Owner::Player => o == p + 1,
                    Owner::Opponent => p == o + 1,
                }
            };
            if !parity_ok {
                issues.push(WorkshopValidationIssue::TurnParityMismatch {
                    turn: self.turn,
                    player_hand: p,
                    opponent_hand: o,
                });
            }

            // 5. Active side must hold at least one playable card.
            if self.hand(self.turn).is_empty() {
                issues.push(WorkshopValidationIssue::ActiveSideHasNoCards { side: self.turn });
            }

            // 6. The position must not already be finished.
            if board_cards == 9 {
                issues.push(WorkshopValidationIssue::DraftAlreadyFinished {
                    filled_cells: board_cards,
                });
            }
        }

        // 7. Metadata.
        if self.title.is_empty() {
            issues.push(WorkshopValidationIssue::EmptyTitle);
        }

        issues
    }

    /// True when the draft has zero validation issues.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.validate().is_empty()
    }

    /// True when the draft is immediately playable (can be turned into a
    /// [`MatchState`] via [`WorkshopDraft::to_match_state`]).
    ///
    /// This mirrors [`Self::to_ttpos`] exactly, so advisory issues such as an
    /// empty title or a reused card species do not disable the Play button.
    #[must_use]
    pub fn is_playable(&self) -> bool {
        self.to_ttpos().is_ok()
    }

    // ----- Deterministic edit primitives (document level, no history) -----

    /// Place `card_id` onto `cell`, owned by `owner` with `initial_owner`
    /// as its `Direct` origin. Fails when the cell is out of range, already
    /// occupied, or the card id is out of range.
    pub fn place_card(
        &mut self,
        cell: CellIdx,
        card_id: CardId,
        owner: Owner,
        initial_owner: Owner,
    ) -> Result<(), WorkshopError> {
        if usize::from(cell) >= 9 {
            return Err(WorkshopError::CellOutOfRange(cell));
        }
        if self.board[usize::from(cell)].is_some() {
            return Err(WorkshopError::CellOccupied(cell));
        }
        if usize::from(card_id) >= CARD_COUNT {
            return Err(WorkshopError::CardOutOfRange(card_id));
        }
        self.board[usize::from(cell)] = Some(BoardCell {
            card_id,
            owner,
            initial_owner,
        });
        Ok(())
    }

    /// Convenience: place a card whose `initial_owner` equals its `owner`.
    pub fn place_card_native(
        &mut self,
        cell: CellIdx,
        card_id: CardId,
        owner: Owner,
    ) -> Result<(), WorkshopError> {
        self.place_card(cell, card_id, owner, owner)
    }

    /// Replace the whole board cell (or clear it with `None`).
    pub fn set_cell(
        &mut self,
        cell: CellIdx,
        entry: Option<BoardCell>,
    ) -> Result<(), WorkshopError> {
        if usize::from(cell) >= 9 {
            return Err(WorkshopError::CellOutOfRange(cell));
        }
        if let Some(bc) = entry
            && usize::from(bc.card_id) >= CARD_COUNT
        {
            return Err(WorkshopError::CardOutOfRange(bc.card_id));
        }
        self.board[usize::from(cell)] = entry;
        Ok(())
    }

    /// Remove the card from `cell` (fails when already empty).
    pub fn remove_card(&mut self, cell: CellIdx) -> Result<BoardCell, WorkshopError> {
        if usize::from(cell) >= 9 {
            return Err(WorkshopError::CellOutOfRange(cell));
        }
        self.board
            .get_mut(usize::from(cell))
            .and_then(|slot| slot.take())
            .ok_or(WorkshopError::CellEmpty(cell))
    }

    /// Flip the *current* owner of the card on `cell` while keeping its
    /// `initial_owner` (used to simulate captures / test `Direct` outcomes).
    pub fn flip_cell_owner(&mut self, cell: CellIdx) -> Result<Owner, WorkshopError> {
        if usize::from(cell) >= 9 {
            return Err(WorkshopError::CellOutOfRange(cell));
        }
        let slot = &mut self.board[usize::from(cell)];
        let bc = slot.as_mut().ok_or(WorkshopError::CellEmpty(cell))?;
        bc.owner = bc.owner.flip();
        Ok(bc.owner)
    }

    /// Set the element tile of `cell`.
    pub fn set_element(&mut self, cell: CellIdx, element: Element) -> Result<(), WorkshopError> {
        if usize::from(cell) >= 9 {
            return Err(WorkshopError::CellOutOfRange(cell));
        }
        self.cell_elements[usize::from(cell)] = element;
        Ok(())
    }

    /// Replace the whole 9-element tile row.
    pub fn set_elements(&mut self, elements: [Element; 9]) {
        self.cell_elements = elements;
    }

    /// Replace the remaining hand of `side` (max 5 cards, ids `0..110`).
    pub fn set_hand(&mut self, side: Owner, cards: Vec<CardId>) -> Result<(), WorkshopError> {
        if cards.len() > MAX_HAND_CARDS {
            return Err(WorkshopError::HandFull(side));
        }
        for &cid in &cards {
            if usize::from(cid) >= CARD_COUNT {
                return Err(WorkshopError::CardOutOfRange(cid));
            }
        }
        match side {
            Owner::Player => self.player_hand = cards,
            Owner::Opponent => self.opponent_hand = cards,
        }
        Ok(())
    }

    /// Append a card to the hand of `side`.
    pub fn push_hand_card(&mut self, side: Owner, card_id: CardId) -> Result<(), WorkshopError> {
        if usize::from(card_id) >= CARD_COUNT {
            return Err(WorkshopError::CardOutOfRange(card_id));
        }
        let hand = match side {
            Owner::Player => &mut self.player_hand,
            Owner::Opponent => &mut self.opponent_hand,
        };
        if hand.len() >= MAX_HAND_CARDS {
            return Err(WorkshopError::HandFull(side));
        }
        hand.push(card_id);
        Ok(())
    }

    /// Remove the hand card at `slot` from `side`'s hand, returning it.
    pub fn remove_hand_card(&mut self, side: Owner, slot: u8) -> Result<CardId, WorkshopError> {
        let hand = match side {
            Owner::Player => &mut self.player_hand,
            Owner::Opponent => &mut self.opponent_hand,
        };
        if usize::from(slot) >= hand.len() {
            return Err(WorkshopError::HandSlotOutOfRange(slot));
        }
        Ok(hand.remove(usize::from(slot)))
    }

    /// Set which side is to move.
    pub fn set_turn(&mut self, side: Owner) {
        self.turn = side;
    }

    /// Set the active rule bitmask.
    pub fn set_rules(&mut self, rules: RuleFlags) {
        self.rules = rules;
    }

    /// Toggle a single [`RuleFlags`] bit (e.g. `RuleFlags::SAME`).
    pub fn toggle_rule(&mut self, flag: u8) {
        self.rules = if self.rules.has(flag) {
            self.rules.without(flag)
        } else {
            self.rules.with(flag)
        };
    }

    /// Set the fidelity profile.
    pub fn set_profile(&mut self, profile: RuleProfile) {
        self.profile = profile;
    }

    /// Set the post-match trade rule.
    pub fn set_trade_rule(&mut self, rule: TradeRule) {
        self.trade_rule = rule;
    }

    /// Set the victory condition.
    pub fn set_goal(&mut self, goal: PuzzleGoal) {
        self.goal = goal;
    }

    /// Set the four-language title.
    pub fn set_title(&mut self, title: WorkshopText) {
        self.title = title;
    }

    /// Set the four-language description.
    pub fn set_description(&mut self, description: WorkshopText) {
        self.description = description;
    }

    // ----- Import / export -----

    /// Serialize this draft to a canonical [`TTPos`] string (validated first;
    /// an invalid draft yields [`WorkshopError::InvalidDraft`]).
    pub fn to_ttpos_string(&self) -> Result<String, WorkshopError> {
        Ok(self.to_ttpos()?.to_string())
    }

    /// Convert this draft into a structured [`TTPos`] (validated first).
    ///
    /// Two validation issues are advisory only and never block the conversion:
    ///
    /// * [`WorkshopValidationIssue::EmptyTitle`] — `TTPos` carries no metadata.
    /// * [`WorkshopValidationIssue::DuplicateCard`] — the PS1 catalog legitimately
    ///   reuses card species (7 of the 32 official puzzles do, and a player may own
    ///   several copies of a common card); the rules engine accepts such positions.
    ///
    /// Everything else (card counts, parity, ownership, ranges) is a hard error.
    pub fn to_ttpos(&self) -> Result<TTPos, WorkshopError> {
        let issues: Vec<WorkshopValidationIssue> = self
            .validate()
            .into_iter()
            .filter(|issue| {
                !matches!(
                    issue,
                    WorkshopValidationIssue::EmptyTitle
                        | WorkshopValidationIssue::DuplicateCard { .. }
                )
            })
            .collect();
        if !issues.is_empty() {
            return Err(WorkshopError::InvalidDraft(issues));
        }
        let player_hand = self
            .player_hand
            .iter()
            .map(|&card_id| TTPosHandCard::Known {
                card_id,
                initial_owner: Owner::Player,
            })
            .collect();
        let opponent_hand = self
            .opponent_hand
            .iter()
            .map(|&card_id| TTPosHandCard::Known {
                card_id,
                initial_owner: Owner::Opponent,
            })
            .collect();
        Ok(TTPos {
            board: self.board,
            cell_elements: self.cell_elements,
            turn: self.turn,
            rules: self.rules,
            profile: self.profile,
            trade_rule: self.trade_rule,
            sudden_death_round: self.sudden_death_round,
            player_hand,
            opponent_hand,
        })
    }

    /// Import a draft from a parsed [`TTPos`] position.
    ///
    /// Fails with [`TTPosError::ContainsUnknownCards`] when hidden `?` cards
    /// are present (a workshop position must be fully specified).
    pub fn from_ttpos(pos: &TTPos) -> Result<Self, WorkshopError> {
        let mut player_hand = Vec::with_capacity(pos.player_hand.len());
        for entry in &pos.player_hand {
            match *entry {
                TTPosHandCard::Known { card_id, .. } => player_hand.push(card_id),
                TTPosHandCard::Unknown => return Err(TTPosError::ContainsUnknownCards.into()),
            }
        }
        let mut opponent_hand = Vec::with_capacity(pos.opponent_hand.len());
        for entry in &pos.opponent_hand {
            match *entry {
                TTPosHandCard::Known { card_id, .. } => opponent_hand.push(card_id),
                TTPosHandCard::Unknown => return Err(TTPosError::ContainsUnknownCards.into()),
            }
        }
        Ok(Self {
            schema_version: WORKSHOP_SCHEMA_VERSION,
            title: WorkshopText::blank(),
            description: WorkshopText::blank(),
            board: pos.board,
            cell_elements: pos.cell_elements,
            turn: pos.turn,
            player_hand,
            opponent_hand,
            rules: pos.rules,
            profile: pos.profile,
            trade_rule: pos.trade_rule,
            sudden_death_round: pos.sudden_death_round,
            goal: PuzzleGoal::Win,
            source_puzzle_id: None,
        })
    }

    /// Parse a `TTPos` string into a draft.
    pub fn from_ttpos_str(input: &str) -> Result<Self, WorkshopError> {
        Self::from_ttpos(&TTPos::parse(input)?)
    }

    /// Import a draft from a live [`MatchState`] (mid-match or finished).
    #[must_use]
    pub fn from_match_state(state: &MatchState) -> Self {
        let pos = TTPos::from_match_state(state);
        // from_match_state never emits `?` cards, so this cannot fail.
        Self::from_ttpos(&pos).unwrap_or_else(|_| Self::empty())
    }

    // ----- Official puzzle cloning -----

    /// Clone the curated official puzzle `id` into an independent editable
    /// draft (rules, elements, position, goal, and localized title/briefing).
    pub fn from_official_puzzle(puzzle_id: &str) -> Result<Self, WorkshopError> {
        let puzzle = PuzzleCatalog::canonical()
            .by_id(puzzle_id)
            .ok_or_else(|| WorkshopError::UnknownPuzzle(puzzle_id.to_owned()))?;
        let mut draft = Self::from_ttpos_str(puzzle.ttpos)?;
        draft.set_title(WorkshopText::from_localized(puzzle.title));
        draft.set_description(WorkshopText::from_localized(puzzle.briefing));
        draft.set_goal(puzzle.goal);
        draft.source_puzzle_id = Some(puzzle.id.to_owned());
        Ok(draft)
    }

    /// Clone the curated official puzzle with 1-based `number` (`1..=32`).
    pub fn from_official_puzzle_number(number: u16) -> Result<Self, WorkshopError> {
        let puzzle = PuzzleCatalog::canonical()
            .by_number(number)
            .ok_or_else(|| WorkshopError::UnknownPuzzle(format!("number #{number}")))?;
        Self::from_official_puzzle(puzzle.id)
    }

    /// Clone every curated official puzzle into an independent draft
    /// (32 entries, ordered by catalog order).
    #[must_use]
    pub fn all_official_puzzle_drafts() -> Vec<Self> {
        PuzzleCatalog::canonical()
            .all()
            .iter()
            .filter_map(|puzzle| Self::from_official_puzzle(puzzle.id).ok())
            .collect()
    }

    // ----- Play conversion -----

    /// One-click conversion into a fully playable [`MatchState`] at `seed`.
    ///
    /// The draft is validated first; an invalid draft returns
    /// [`WorkshopError::InvalidDraft`] with the full issue list.
    pub fn to_match_state(&self, seed: u32) -> Result<MatchState, WorkshopError> {
        self.to_ttpos()?.into_match_state(seed).map_err(Into::into)
    }

    /// When this draft was cloned from a curated official puzzle, resurrect the
    /// original [`PuzzleSession`] (scripted opponent replies + hints intact).
    pub fn to_puzzle_session(&self) -> Result<PuzzleSession, WorkshopError> {
        let source = self
            .source_puzzle_id
            .as_deref()
            .ok_or(WorkshopError::NoPuzzleSource)?;
        let puzzle = PuzzleCatalog::canonical()
            .by_id(source)
            .ok_or_else(|| WorkshopError::UnknownPuzzle(source.to_owned()))?;
        PuzzleSession::new(puzzle).map_err(WorkshopError::Puzzle)
    }

    /// Evaluate the draft's [`PuzzleGoal`] against a live match state
    /// (the workshop's "did I reach the goal?" check, zero-I/O).
    #[must_use]
    pub fn goal_is_satisfied(&self, state: &MatchState) -> bool {
        self.goal.is_satisfied(state)
    }
}

/// Fallback title used when the user left all four language slots blank.
static DEFAULT_TITLE: LocalizedText = LocalizedText::new(
    "未命名残局草稿",
    "未命名殘局草稿",
    "Unnamed Endgame Draft",
    "無名のエンドゲーム草案",
);

// ============================================================================
// WorkshopEditor — 40-step bounded undo/redo
// ============================================================================

/// Interactive workshop editor: a [`WorkshopDraft`] plus the bounded 40-step
/// undo / redo history stack required by the W5-A1 contract.
///
/// Every successful edit (`apply` / `apply_*` / `edit_*`) automatically pushes
/// the previous draft onto the undo stack (capped at
/// [`WORKSHOP_HISTORY_LIMIT`] snapshots, oldest silently dropped) and clears
/// the redo stack. Rejected edits push nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorkshopEditor {
    /// Current editable document.
    pub draft: WorkshopDraft,
    /// Bounded undo history (most recent snapshot last).
    #[serde(skip)]
    undo: VecDeque<WorkshopDraft>,
    /// Redo history (most recent snapshot last).
    #[serde(skip)]
    redo: Vec<WorkshopDraft>,
}

impl WorkshopEditor {
    /// Wrap a fresh empty draft.
    #[must_use]
    pub fn new() -> Self {
        Self::with_draft(WorkshopDraft::empty())
    }

    /// Wrap `draft` with empty history.
    #[must_use]
    pub fn with_draft(draft: WorkshopDraft) -> Self {
        Self {
            draft,
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }

    /// Current draft (read-only view).
    #[must_use]
    pub const fn draft(&self) -> &WorkshopDraft {
        &self.draft
    }

    /// Number of steps currently undoable (`0..=40`).
    #[must_use]
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Number of steps currently redoable.
    #[must_use]
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Forget all history (keeps the current draft).
    pub fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Push `self.draft` onto the undo stack, bounded to 40 snapshots.
    fn push_undo_snapshot(&mut self) {
        if self.undo.len() >= WORKSHOP_HISTORY_LIMIT {
            self.undo.pop_front();
        }
        let snapshot = self.draft.clone();
        self.undo.push_back(snapshot);
        self.redo.clear();
    }

    /// Run `edit` with automatic history bookkeeping: the pre-edit snapshot is
    /// pushed **only if** the edit reports success.
    pub fn apply(
        &mut self,
        edit: impl FnOnce(&mut WorkshopDraft) -> Result<(), WorkshopError>,
    ) -> Result<(), WorkshopError> {
        // Rehearse on a clone first so failed edits never half-mutate the draft.
        let mut staged = self.draft.clone();
        edit(&mut staged)?;
        self.push_undo_snapshot();
        self.draft = staged;
        Ok(())
    }

    /// Run `edit` with history bookkeeping, ignoring failures (returns whether
    /// the draft changed).
    pub fn apply_lossy(
        &mut self,
        edit: impl FnOnce(&mut WorkshopDraft) -> Result<(), WorkshopError>,
    ) -> bool {
        self.apply(edit).is_ok()
    }

    /// Undo the last edit; returns `false` when the history is exhausted.
    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.draft, previous));
        true
    }

    /// Redo the last undone edit; returns `false` when nothing is redoable.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push_back(std::mem::replace(&mut self.draft, next));
        true
    }

    // ----- Convenience edits (history-tracked) -----

    /// History-tracked [`WorkshopDraft::place_card`].
    pub fn edit_place_card(
        &mut self,
        cell: CellIdx,
        card_id: CardId,
        owner: Owner,
        initial_owner: Owner,
    ) -> Result<(), WorkshopError> {
        self.apply(|d| d.place_card(cell, card_id, owner, initial_owner))
    }

    /// History-tracked [`WorkshopDraft::remove_card`].
    pub fn edit_remove_card(&mut self, cell: CellIdx) -> Result<BoardCell, WorkshopError> {
        let mut removed = None;
        self.apply(|d| {
            removed = Some(d.remove_card(cell)?);
            Ok(())
        })?;
        removed.ok_or(WorkshopError::CellEmpty(cell))
    }

    /// History-tracked [`WorkshopDraft::set_element`].
    pub fn edit_set_element(
        &mut self,
        cell: CellIdx,
        element: Element,
    ) -> Result<(), WorkshopError> {
        self.apply(|d| d.set_element(cell, element))
    }

    /// History-tracked [`WorkshopDraft::set_hand`].
    pub fn edit_set_hand(&mut self, side: Owner, cards: Vec<CardId>) -> Result<(), WorkshopError> {
        self.apply(|d| d.set_hand(side, cards))
    }

    /// History-tracked [`WorkshopDraft::set_turn`].
    pub fn edit_set_turn(&mut self, side: Owner) {
        self.apply_lossy(|d| {
            d.set_turn(side);
            Ok(())
        });
    }

    /// History-tracked [`WorkshopDraft::toggle_rule`].
    pub fn edit_toggle_rule(&mut self, flag: u8) {
        self.apply_lossy(|d| {
            d.toggle_rule(flag);
            Ok(())
        });
    }

    /// History-tracked [`WorkshopDraft::set_goal`].
    pub fn edit_set_goal(&mut self, goal: PuzzleGoal) {
        self.apply_lossy(|d| {
            d.set_goal(goal);
            Ok(())
        });
    }

    /// Replace the whole draft (history-tracked).
    pub fn edit_replace_draft(&mut self, draft: WorkshopDraft) {
        self.apply_lossy(|d| {
            *d = draft;
            Ok(())
        });
    }
}

// ============================================================================
// WorkshopStorage — 8-slot local draft box
// ============================================================================

/// One occupied slot of the [`WorkshopStorage`] draft box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkshopDraftSlot {
    /// Slot index (`0..=7`, fixed by [`WorkshopStorage::set`]).
    pub index: usize,
    /// Short user-facing label (may be blank; defaults to the draft title).
    pub label: String,
    /// Stored draft document.
    pub draft: WorkshopDraft,
}

/// Persistent 8-slot workshop draft box, fully `serde`-serializable so Wave 6
/// `storage.rs` can drop it straight into the on-disk profile JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkshopStorage {
    pub schema_version: u32,
    slots: Vec<Option<WorkshopDraftSlot>>,
}

impl Default for WorkshopStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkshopStorage {
    /// Fresh storage with all [`WORKSHOP_SLOT_COUNT`] slots empty.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schema_version: WORKSHOP_SCHEMA_VERSION,
            slots: (0..WORKSHOP_SLOT_COUNT).map(|_| None).collect(),
        }
    }

    /// Read the slot at `index` (`0..=7`).
    pub fn get(&self, index: usize) -> Result<Option<&WorkshopDraftSlot>, WorkshopError> {
        if index >= WORKSHOP_SLOT_COUNT {
            return Err(WorkshopError::SlotOutOfRange(index));
        }
        Ok(self.slots[index].as_ref())
    }

    /// Store `draft` into `index`, overwriting any previous content.
    /// `label` may be empty, in which case the English draft title is used.
    pub fn set(
        &mut self,
        index: usize,
        label: impl Into<String>,
        draft: WorkshopDraft,
    ) -> Result<(), WorkshopError> {
        if index >= WORKSHOP_SLOT_COUNT {
            return Err(WorkshopError::SlotOutOfRange(index));
        }
        let label = label.into();
        let label = if label.trim().is_empty() {
            draft.title.en.trim().to_owned()
        } else {
            label
        };
        self.slots[index] = Some(WorkshopDraftSlot {
            index,
            label,
            draft,
        });
        Ok(())
    }

    /// Empty the slot at `index`, returning the removed slot if it was occupied.
    pub fn clear(&mut self, index: usize) -> Result<Option<WorkshopDraftSlot>, WorkshopError> {
        if index >= WORKSHOP_SLOT_COUNT {
            return Err(WorkshopError::SlotOutOfRange(index));
        }
        Ok(self.slots[index].take())
    }

    /// First empty slot index, or `None` when all 8 slots are occupied.
    #[must_use]
    pub fn first_free_slot(&self) -> Option<usize> {
        self.slots.iter().position(Option::is_none)
    }

    /// Number of occupied slots (`0..=8`).
    #[must_use]
    pub fn occupied_count(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// All occupied slots in index order.
    #[must_use]
    pub fn occupied_slots(&self) -> Vec<&WorkshopDraftSlot> {
        self.slots.iter().flatten().collect()
    }

    /// Serialize to a pretty JSON string (for Wave 6 `storage.rs`).
    pub fn to_json_string(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Deserialize from a JSON string produced by [`Self::to_json_string`].
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}
