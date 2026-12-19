// SPDX-License-Identifier: GPL-3.0-only
//! Read-only tactical previews of the authoritative match engine.

use crate::cards::CardCatalog;
use crate::state::{FlipEvent, MatchError, MatchState, MoveAction, MoveResolution, RoundOutcome};
use crate::types::{CardId, CellIdx, Owner};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePreview {
    pub actor: Owner,
    pub card_id: CardId,
    pub cell: CellIdx,
    pub element_mod: i8,
    pub triggered_same: bool,
    pub triggered_plus: bool,
    pub same_wall_used: bool,
    pub initial_flips: Vec<FlipEvent>,
    pub combo_waves: Vec<Vec<FlipEvent>>,
    pub total_flips: u8,
    pub score_player: u8,
    pub score_opponent: u8,
    pub round_outcome: Option<RoundOutcome>,
}

impl From<MoveResolution> for MovePreview {
    fn from(resolution: MoveResolution) -> Self {
        Self {
            total_flips: resolution.total_flips() as u8,
            actor: resolution.actor,
            card_id: resolution.card_id,
            cell: resolution.cell,
            element_mod: resolution.element_mod,
            triggered_same: resolution.triggered_same,
            triggered_plus: resolution.triggered_plus,
            same_wall_used: resolution.same_wall_used,
            initial_flips: resolution.initial_flips,
            combo_waves: resolution.combo_waves,
            score_player: resolution.score_player,
            score_opponent: resolution.score_opponent,
            round_outcome: resolution.round_outcome,
        }
    }
}

/// Evaluate a move on an independent copy, retaining the original state and history.
pub fn simulate_move_preview(
    state: &MatchState,
    mv: MoveAction,
    catalog: &CardCatalog,
) -> Result<MovePreview, MatchError> {
    state.clone().apply_move(mv, catalog).map(MovePreview::from)
}

/// Previews for one hand slot on each legal empty cell, in ascending cell order.
pub fn preview_hand_slot_all_cells(
    state: &MatchState,
    hand_slot: u8,
    catalog: &CardCatalog,
) -> Vec<MovePreview> {
    state
        .legal_moves()
        .into_iter()
        .filter(|mv| mv.hand_slot == hand_slot)
        .map(|mv| simulate_move_preview(state, mv, catalog).expect("legal move"))
        .collect()
}
