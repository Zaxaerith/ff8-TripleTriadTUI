// SPDX-License-Identifier: GPL-3.0-only
//! Strictly information-isolated [`BotView`] projection for AI & external TTI engines (Contract 3).

use serde::{Deserialize, Serialize};

use crate::state::{BoardCell, MoveAction};
use crate::ttpos::TTPos;
use crate::types::{CardId, Element, Owner, RuleFlags, RuleProfile, TradeRule};

/// Publicly observable opponent card-pool prior (e.g. an NPC's known tier mask
/// and possible rare cards in Career mode; never leaks hidden dealt hand IDs).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OpponentPoolPrior {
    /// Allowed card levels (`1..=7`) this opponent draws common cards from.
    pub allowed_levels: Vec<u8>,
    /// Publicly known candidate rare cards (`77..=109`) this opponent may carry.
    pub possible_rare_cards: Vec<CardId>,
}

/// Information-isolated view of a match state for AI / TTI engines (Contract 3).
///
/// Invariants:
/// - Contains NO RNG state or seed.
/// - When `!rules.has(RuleFlags::OPEN)` and `sudden_death_round == 0`,
///   `opp_known_cards` is guaranteed to contain exclusively `None`.
/// - Modifying any unrevealed card in the opponent's hand yields a bitwise-identical
///   `BotView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotView {
    pub side: Owner,
    pub turn: Owner,
    pub ply: u8,
    pub sudden_death_round: u8,
    pub rules: RuleFlags,
    pub profile: RuleProfile,
    pub trade_rule: TradeRule,
    pub board: [Option<BoardCell>; 9],
    pub cell_elements: [Element; 9],
    pub my_hand: Vec<CardId>,
    pub opp_hand_count: u8,
    /// Known opponent hand cards (`Some(card_id)` iff `Open` is active or the card
    /// was previously revealed face-up on the board in an earlier Sudden Death round;
    /// otherwise `None`).
    pub opp_known_cards: Vec<Option<CardId>>,
    pub opp_pool_prior: Option<OpponentPoolPrior>,
}

impl BotView {
    /// Whether `Open` is active in this view.
    #[inline]
    pub const fn is_open(&self) -> bool {
        self.rules.has(RuleFlags::OPEN)
    }

    /// Whether every card in the opponent's remaining hand is known.
    pub fn is_perfect_information(&self) -> bool {
        self.opp_known_cards.len() == usize::from(self.opp_hand_count)
            && self.opp_known_cards.iter().all(Option::is_some)
    }

    /// Legal moves for `self.side` if it is currently `self.side`'s turn.
    pub fn legal_moves(&self) -> Vec<MoveAction> {
        if self.turn != self.side || self.ply >= 9 {
            return Vec::new();
        }
        let mut moves = Vec::with_capacity(self.my_hand.len() * (9 - usize::from(self.ply)));
        for slot in 0..self.my_hand.len() {
            for cell in 0..9u8 {
                if self.board[usize::from(cell)].is_none() {
                    moves.push(MoveAction {
                        hand_slot: slot as u8,
                        cell,
                    });
                }
            }
        }
        moves
    }

    /// Publicly observable score for `Owner::Player` (blue).
    pub fn score_player(&self) -> u8 {
        let on_board = self
            .board
            .iter()
            .filter(|c| matches!(c, Some(bc) if bc.owner == Owner::Player))
            .count() as u8;
        let in_hand = match self.side {
            Owner::Player => self.my_hand.len() as u8,
            Owner::Opponent => self.opp_hand_count,
        };
        on_board + in_hand
    }

    /// Publicly observable score for `Owner::Opponent` (red).
    pub fn score_opponent(&self) -> u8 {
        let on_board = self
            .board
            .iter()
            .filter(|c| matches!(c, Some(bc) if bc.owner == Owner::Opponent))
            .count() as u8;
        let in_hand = match self.side {
            Owner::Opponent => self.my_hand.len() as u8,
            Owner::Player => self.opp_hand_count,
        };
        on_board + in_hand
    }

    /// Convert this `BotView` into an information-preserving `TTPos` (emitting `?`
    /// for every hidden opponent card).
    pub fn to_ttpos(&self) -> TTPos {
        TTPos::from_bot_view(self)
    }
}
