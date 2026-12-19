// SPDX-License-Identifier: GPL-3.0-only
//! Deterministic match replay records supporting multi-round Sudden Death & trade verification.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::CardCatalog;
use crate::rules::{TradeSettlement, diff_claim_count, resolve_trade};
use crate::state::{
    BoardCell, MatchConfig, MatchError, MatchOutcome, MatchState, MoveAction, MoveResolution,
    RoundOutcome,
};
use crate::types::{CardId, Element, Owner, RuleFlags, RuleProfile, TradeRule};

/// Recorded data for a round, including an optionally shorter final agreed draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayRound {
    pub sudden_death_round: u8,
    pub first_turn: Owner,
    pub cell_elements: [Element; 9],
    pub player_hand: Vec<CardId>,
    pub opponent_hand: Vec<CardId>,
    pub moves: Vec<MoveAction>,
    pub score_player: u8,
    pub score_opponent: u8,
    pub outcome: RoundOutcome,
}

/// Complete deterministic replay record for a Triple Triad match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayRecord {
    pub schema_version: u32,
    pub seed: u32,
    pub rules: RuleFlags,
    pub profile: RuleProfile,
    pub trade_rule: TradeRule,
    pub no_claim: bool,
    #[serde(default)]
    pub max_sudden_death_rounds: Option<u8>,
    #[serde(default)]
    pub initial_elements_override: Option<[Element; 9]>,
    pub initial_first_turn: Owner,
    pub initial_player_hand: [CardId; 5],
    pub initial_opponent_hand: [CardId; 5],
    pub rounds: Vec<ReplayRound>,
    pub final_outcome: Option<MatchOutcome>,
    pub trade_settlement: Option<TradeSettlement>,
}

/// Verification or serialization errors for [`ReplayRecord`].
#[derive(Debug, Error)]
pub enum ReplayError {
    #[error("failed to parse replay JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported replay schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
    #[error("engine error while replaying match: {0}")]
    Match(#[from] MatchError),
    #[error("round {round_index}: mismatch in {field}")]
    RoundMismatch {
        round_index: usize,
        field: &'static str,
    },
    #[error("round {round_index}: expected {expected} moves, found {actual}")]
    IncompleteRoundMoves {
        round_index: usize,
        expected: usize,
        actual: usize,
    },
    #[error("final outcome mismatch: recorded {recorded:?}, replayed {replayed:?}")]
    FinalOutcomeMismatch {
        recorded: Option<MatchOutcome>,
        replayed: Option<MatchOutcome>,
    },
    #[error("recorded trade settlement is inconsistent with replayed match: {0}")]
    TradeSettlementMismatch(&'static str),
}

impl ReplayRecord {
    /// Serialize this replay to JSON (zero file I/O).
    pub fn to_json_string(&self) -> Result<String, ReplayError> {
        Ok(serde_json::to_string(self)?)
    }

    /// Deserialize a replay from JSON (zero file I/O).
    pub fn from_json_str(json: &str) -> Result<Self, ReplayError> {
        Ok(serde_json::from_str(json)?)
    }

    /// Deterministically replay every recorded round and verify scores, elements,
    /// Sudden Death carry-over, first-turn inversion, final outcome, and trade settlement.
    pub fn verify(&self, catalog: &CardCatalog) -> Result<MatchState, ReplayError> {
        self.verify_with_resolutions(catalog, |_, _| {})
    }

    /// Visit the exact resolutions produced by replay validation. Callers must
    /// commit any derived statistics only after the entire record verifies.
    pub(crate) fn verify_with_resolutions(
        &self,
        catalog: &CardCatalog,
        mut visit: impl FnMut(&MoveResolution, &[Option<BoardCell>; 9]),
    ) -> Result<MatchState, ReplayError> {
        if self.schema_version != 1 {
            return Err(ReplayError::UnsupportedSchemaVersion(self.schema_version));
        }

        let config = MatchConfig {
            seed: self.seed,
            rules: self.rules,
            profile: self.profile,
            trade_rule: self.trade_rule,
            no_claim: self.no_claim,
            first_turn: Some(self.initial_first_turn),
            max_sudden_death_rounds: self.max_sudden_death_rounds,
            custom_initial_elements: self.initial_elements_override,
            opponent_pool_prior: None,
            player_pool_prior: None,
        };

        let mut state =
            MatchState::new(config, self.initial_player_hand, self.initial_opponent_hand)?;

        for (idx, round) in self.rounds.iter().enumerate() {
            if state.sudden_death_round() != round.sudden_death_round {
                return Err(ReplayError::RoundMismatch {
                    round_index: idx,
                    field: "sudden_death_round",
                });
            }
            if state.first_turn() != round.first_turn {
                return Err(ReplayError::RoundMismatch {
                    round_index: idx,
                    field: "first_turn",
                });
            }
            if *state.cell_elements() != round.cell_elements {
                return Err(ReplayError::RoundMismatch {
                    round_index: idx,
                    field: "cell_elements",
                });
            }
            let cur_p: Vec<CardId> = state
                .hand(Owner::Player)
                .iter()
                .map(|e| e.card_id)
                .collect();
            if cur_p != round.player_hand {
                return Err(ReplayError::RoundMismatch {
                    round_index: idx,
                    field: "player_hand",
                });
            }
            let cur_o: Vec<CardId> = state
                .hand(Owner::Opponent)
                .iter()
                .map(|e| e.card_id)
                .collect();
            if cur_o != round.opponent_hand {
                return Err(ReplayError::RoundMismatch {
                    round_index: idx,
                    field: "opponent_hand",
                });
            }
            let final_draw = idx + 1 == self.rounds.len()
                && round.outcome == RoundOutcome::Draw
                && self.final_outcome == Some(MatchOutcome::Draw);
            let partial_agreement = final_draw && state.can_agree_draw() && round.moves.len() < 9;
            if round.moves.len() != 9 && !partial_agreement {
                return Err(ReplayError::IncompleteRoundMoves {
                    round_index: idx,
                    expected: 9,
                    actual: round.moves.len(),
                });
            }

            let mut round_outcome = None;
            for &mv in &round.moves {
                let board_before = *state.board();
                let resolution = state.apply_move(mv, catalog)?;
                visit(&resolution, &board_before);
                round_outcome = resolution.round_outcome;
            }
            // A final Draw replacing a pending Sudden Death transition, or ending a
            // partial round, records mutual agreement using the existing v1 fields.
            if final_draw && state.can_agree_draw() {
                state.agree_draw()?;
                round_outcome = Some(RoundOutcome::Draw);
            }
            if state.score(Owner::Player) != round.score_player
                || state.score(Owner::Opponent) != round.score_opponent
            {
                return Err(ReplayError::RoundMismatch {
                    round_index: idx,
                    field: "scores",
                });
            }
            if round_outcome != Some(round.outcome) {
                return Err(ReplayError::RoundMismatch {
                    round_index: idx,
                    field: "outcome",
                });
            }

            if matches!(round.outcome, RoundOutcome::SuddenDeathTriggered { .. })
                && idx + 1 < self.rounds.len()
            {
                state.advance_sudden_death()?;
            }
        }

        if state.match_outcome() != self.final_outcome {
            return Err(ReplayError::FinalOutcomeMismatch {
                recorded: self.final_outcome,
                replayed: state.match_outcome(),
            });
        }

        if let Some(ref recorded_trade) = self.trade_settlement {
            verify_trade_settlement(&state, recorded_trade, catalog)?;
        }

        Ok(state)
    }
}

fn verify_trade_settlement(
    state: &MatchState,
    recorded: &TradeSettlement,
    catalog: &CardCatalog,
) -> Result<(), ReplayError> {
    let Some(outcome) = state.match_outcome() else {
        return Err(ReplayError::TradeSettlementMismatch(
            "trade recorded for unfinished match",
        ));
    };

    if recorded.rule != state.trade_rule() || recorded.no_claim != state.no_claim() {
        return Err(ReplayError::TradeSettlementMismatch(
            "rule or no_claim flag mismatch",
        ));
    }

    if state.no_claim()
        || matches!(
            state.trade_rule(),
            TradeRule::None | TradeRule::Direct | TradeRule::All
        )
        || matches!(outcome, MatchOutcome::Draw)
    {
        let expected = resolve_trade(state, None, catalog)
            .map_err(|_| ReplayError::TradeSettlementMismatch("failed to resolve trade"))?;
        if recorded != &expected {
            return Err(ReplayError::TradeSettlementMismatch(
                "transfers do not match deterministic settlement",
            ));
        }
        return Ok(());
    }

    // TradeRule::One or TradeRule::Diff on a Win(winner): winner may have chosen any valid subset.
    let MatchOutcome::Win(winner) = outcome else {
        unreachable!("Draw handled above");
    };
    let loser = winner.flip();
    let expected_count = match state.trade_rule() {
        TradeRule::One => 1,
        TradeRule::Diff => diff_claim_count(state.score(winner)),
        _ => unreachable!(),
    }
    .min(state.initial_hand(loser).len());

    if recorded.transfers.len() != expected_count {
        return Err(ReplayError::TradeSettlementMismatch(
            "unexpected transfer count",
        ));
    }

    let mut available: Vec<CardId> = state.initial_hand(loser).to_vec();
    for transfer in &recorded.transfers {
        if transfer.from != loser || transfer.to != winner {
            return Err(ReplayError::TradeSettlementMismatch(
                "invalid transfer direction",
            ));
        }
        let Some(pos) = available.iter().position(|&cid| cid == transfer.card_id) else {
            return Err(ReplayError::TradeSettlementMismatch(
                "transferred card not present in loser's initial hand",
            ));
        };
        available.swap_remove(pos);
    }

    Ok(())
}
