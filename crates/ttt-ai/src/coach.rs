// SPDX-License-Identifier: GPL-3.0-only
//! Observable-position replay coaching and exact single-round puzzle verification.

use serde::{Deserialize, Serialize};
use ttt_core::{
    BotView, CardCatalog, MatchConfig, MatchState, MoveAction, Owner, ReplayRecord, ReplayRound,
    RuleFlags,
};

use crate::fast_board::{FastCatalog, FastMove, FastState};
use crate::{AiDifficulty, GoalMode, SearchConfig, analyze_multipv};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum MoveGrade {
    Brilliant,
    Best,
    Good,
    Inaccuracy,
    Mistake,
    Blunder,
}

impl MoveGrade {
    pub const ALL: [Self; 6] = [
        Self::Brilliant,
        Self::Best,
        Self::Good,
        Self::Inaccuracy,
        Self::Mistake,
        Self::Blunder,
    ];

    pub const fn code(&self) -> &'static str {
        match self {
            Self::Brilliant => "brilliant",
            Self::Best => "best",
            Self::Good => "good",
            Self::Inaccuracy => "inaccuracy",
            Self::Mistake => "mistake",
            Self::Blunder => "blunder",
        }
    }

    pub const fn symbol(&self) -> &'static str {
        match self {
            Self::Brilliant => "!!",
            Self::Best => "★",
            Self::Good => "!",
            Self::Inaccuracy => "?!",
            Self::Mistake => "?",
            Self::Blunder => "??",
        }
    }
}

/// Search budget per recorded ply. A separate seed controls sampled worlds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoachConfig {
    pub movetime_ms: u64,
    pub max_depth: Option<u8>,
    pub determinizations: usize,
    pub threads: usize,
    pub seed: u32,
}

impl Default for CoachConfig {
    fn default() -> Self {
        Self {
            movetime_ms: 150,
            max_depth: None,
            determinizations: 16,
            threads: 1,
            seed: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoachPlyAnalysis {
    /// Zero-based index across all recorded rounds, including skipped plies.
    pub ply_index: usize,
    pub round_index: usize,
    pub round_ply: usize,
    pub side: Owner,
    pub played_move: MoveAction,
    pub played_diff: f32,
    pub best_move: MoveAction,
    pub best_diff: f32,
    pub best_pv: Vec<MoveAction>,
    pub loss: f32,
    pub grade: MoveGrade,
    pub depth: u8,
    pub exact: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoachSkippedPly {
    pub ply_index: usize,
    pub round_index: usize,
    pub round_ply: usize,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CoachSideSummary {
    pub accuracy_pct: f32,
    pub analyzed_plies: usize,
    /// Indexed by MoveGrade::ALL in the same order.
    pub grade_counts: [usize; 6],
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReplayCoachReport {
    pub plies: Vec<CoachPlyAnalysis>,
    pub skipped_plies: Vec<CoachSkippedPly>,
    pub warnings: Vec<String>,
    pub player: CoachSideSummary,
    pub opponent: CoachSideSummary,
    /// Evaluated played-move net card diff from each side's fixed perspective.
    /// Missing entries correspond to skipped recorded plies.
    pub player_score_trend: Vec<Option<f32>>,
    pub opponent_score_trend: Vec<Option<f32>>,
    pub turning_point_ply: Option<usize>,
}

fn grade_move(
    best: f32,
    played: f32,
    second: Option<f32>,
    tactical_reversal: bool,
    exact: bool,
) -> MoveGrade {
    let loss = (best - played).max(0.0);
    if loss == 0.0 {
        if second.is_some_and(|score| best - score >= 2.0) || tactical_reversal {
            MoveGrade::Brilliant
        } else {
            MoveGrade::Best
        }
    } else if loss >= 5.0 || (exact && best > 0.0 && played < 0.0) {
        MoveGrade::Blunder
    } else if loss >= 4.0 {
        MoveGrade::Mistake
    } else if loss >= 3.0
        || (loss >= 2.0 && ((best > 0.0 && played <= 0.0) || (best >= 0.0 && played < 0.0)))
    {
        MoveGrade::Inaccuracy
    } else {
        MoveGrade::Good
    }
}

fn round_matches(state: &MatchState, round: &ReplayRound) -> bool {
    state.sudden_death_round() == round.sudden_death_round
        && state.first_turn() == round.first_turn
        && state.cell_elements() == &round.cell_elements
        && [Owner::Player, Owner::Opponent]
            .into_iter()
            .zip([&round.player_hand, &round.opponent_hand])
            .all(|(side, hand)| {
                state
                    .hand(side)
                    .iter()
                    .map(|entry| entry.card_id)
                    .eq(hand.iter().copied())
            })
}

fn recover_round(record: &ReplayRecord, round: &ReplayRound) -> Option<MatchState> {
    // A recorded round snapshot allows recovery after a corrupt earlier move.
    // Its recorded elements are fixed. No previous hidden-card visibility is guessed.
    MatchState::new(
        MatchConfig {
            rules: record.rules,
            profile: record.profile,
            trade_rule: record.trade_rule,
            no_claim: record.no_claim,
            first_turn: Some(round.first_turn),
            custom_initial_elements: Some(round.cell_elements),
            ..MatchConfig::default()
        },
        round.player_hand.as_slice().try_into().ok()?,
        round.opponent_hand.as_slice().try_into().ok()?,
    )
    .ok()
}

fn summarize(plies: &[CoachPlyAnalysis], side: Owner) -> CoachSideSummary {
    let mut summary = CoachSideSummary::default();
    let mut loss_sum = 0.0;
    for ply in plies.iter().filter(|ply| ply.side == side) {
        summary.analyzed_plies += 1;
        summary.grade_counts[ply.grade as usize] += 1;
        // The maximum possible drop in net card differential is 16.
        loss_sum += ply.loss;
    }
    if summary.analyzed_plies > 0 {
        summary.accuracy_pct =
            (100.0 * (1.0 - loss_sum / (16.0 * summary.analyzed_plies as f32))).clamp(0.0, 100.0);
    }
    summary
}

/// Reconstruct the recorded match and analyze every legal ply through the actor's BotView.
/// The replay seed is consumed only by the core replay state machine to reproduce recorded
/// elements and Sudden Death carry-over. Search uses the independent CoachConfig seed.
pub fn analyze_replay(
    record: &ReplayRecord,
    catalog: &CardCatalog,
    config: &CoachConfig,
) -> ReplayCoachReport {
    let mut report = ReplayCoachReport::default();
    let total_plies = record.rounds.iter().map(|round| round.moves.len()).sum();
    report.player_score_trend.resize(total_plies, None);
    report.opponent_score_trend.resize(total_plies, None);
    if record.schema_version != 1 {
        report.warnings.push(format!(
            "unsupported replay schema {}",
            record.schema_version
        ));
    }
    let mut state = MatchState::new(
        MatchConfig {
            seed: record.seed,
            rules: record.rules,
            profile: record.profile,
            trade_rule: record.trade_rule,
            no_claim: record.no_claim,
            first_turn: Some(record.initial_first_turn),
            max_sudden_death_rounds: record.max_sudden_death_rounds,
            custom_initial_elements: record.initial_elements_override,
            ..MatchConfig::default()
        },
        record.initial_player_hand,
        record.initial_opponent_hand,
    )
    .ok();

    let mut search = SearchConfig::for_difficulty(AiDifficulty::Grandmaster, config.seed);
    search.goal = GoalMode::MaxDiff;
    search.movetime_ms = Some(config.movetime_ms);
    search.max_depth = config.max_depth;
    search.exact_solve = config.max_depth.is_none();
    search.determinizations = config.determinizations;
    search.threads = config.threads;
    // All distinct root moves must be evaluated at the same completed depth/world prefix.
    search.multipv = 45;
    search.risk_aversion = 0;

    let mut offset = 0;
    for (round_index, round) in record.rounds.iter().enumerate() {
        if state
            .as_ref()
            .is_none_or(|state| !round_matches(state, round))
        {
            report.warnings.push(format!("round {round_index}: replay chain mismatch; recovering from recorded round snapshot"));
            state = recover_round(record, round);
        }
        if record.schema_version != 1 {
            state = None;
        }

        for (round_ply, &played_move) in round.moves.iter().enumerate() {
            let ply_index = offset + round_ply;
            let mut skip = |reason: String| {
                report.skipped_plies.push(CoachSkippedPly {
                    ply_index,
                    round_index,
                    round_ply,
                    reason,
                })
            };
            let Some(current) = &mut state else {
                skip("round unavailable after invalid replay data".into());
                continue;
            };
            let mut view = current.to_bot_view(current.turn());
            view.sudden_death_round = round.sudden_death_round;
            let side = view.side;
            let before = f32::from(view.score_player()) - f32::from(view.score_opponent());
            let resolution = match current.apply_move(played_move, catalog) {
                Ok(resolution) => resolution,
                Err(error) => {
                    skip(error.to_string());
                    // The subsequent position cannot be reconstructed from an illegal action.
                    state = None;
                    continue;
                }
            };

            search.seed = config.seed.wrapping_add(ply_index as u32);
            let result = analyze_multipv(&view, catalog, &search);
            let mut lines = result.lines;
            lines.sort_by(|a, b| b.score_diff.total_cmp(&a.score_diff));
            let Some(best) = lines.first() else {
                skip("search returned no evaluated moves".into());
                continue;
            };
            // The engine deduplicates equivalent copies of the same card in a hand.
            let played = lines.iter().find(|line| {
                line.best_move.cell == played_move.cell
                    && view.my_hand[usize::from(line.best_move.hand_slot)]
                        == view.my_hand[usize::from(played_move.hand_slot)]
            });
            let Some(played) = played else {
                skip("recorded move was not evaluated".into());
                continue;
            };
            let after = f32::from(resolution.score_player) - f32::from(resolution.score_opponent);
            let sign = if side == Owner::Player { 1.0 } else { -1.0 };
            let tactical_reversal = (resolution.triggered_same
                || resolution.triggered_plus
                || !resolution.combo_waves.is_empty())
                && before * sign <= 0.0
                && after * sign > 0.0;
            let exact = best.exact && played.exact;
            let loss = (best.score_diff - played.score_diff).max(0.0);
            let grade = grade_move(
                best.score_diff,
                played.score_diff,
                lines.get(1).map(|line| line.score_diff),
                tactical_reversal,
                exact,
            );
            report.player_score_trend[ply_index] = Some(sign * played.score_diff);
            report.opponent_score_trend[ply_index] = Some(-sign * played.score_diff);
            report.plies.push(CoachPlyAnalysis {
                ply_index,
                round_index,
                round_ply,
                side,
                played_move,
                played_diff: played.score_diff,
                best_move: best.best_move,
                best_diff: best.score_diff,
                best_pv: best.pv.clone(),
                loss,
                grade,
                depth: best.depth,
                exact,
            });
        }

        if let Some(current) = &mut state
            && round_index + 1 < record.rounds.len()
            && current.advance_sudden_death().is_err()
        {
            state = None;
        }
        offset += round.moves.len();
    }

    report.player = summarize(&report.plies, Owner::Player);
    report.opponent = summarize(&report.plies, Owner::Opponent);
    report.turning_point_ply = report
        .plies
        .iter()
        .filter(|ply| ply.loss > 0.0)
        .max_by(|a, b| {
            a.loss
                .total_cmp(&b.loss)
                .then_with(|| b.ply_index.cmp(&a.ply_index))
        })
        .map(|ply| ply.ply_index);
    report
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PuzzleVerdict {
    ForcedWin,
    ForcedDraw,
    ForcedLoss,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PuzzleVerificationReport {
    pub verdict: PuzzleVerdict,
    pub is_unique_winning_move: bool,
    pub best_move: Option<MoveAction>,
    pub best_score_diff: Option<f32>,
    pub optimal_pv: Vec<MoveAction>,
    pub nodes: u64,
    pub elapsed_ms: u64,
    pub exact: bool,
    pub suggested_stars: u8,
    pub remaining_empty_cells: u8,
    pub optimal_pv_uses_special: bool,
}

fn pv_uses_special(view: &BotView, catalog: &CardCatalog, pv: &[MoveAction]) -> bool {
    let cat = FastCatalog::from_catalog(catalog);
    let perfect = FastState::from_perfect_bot_view(view);
    let mut state = perfect.unwrap_or_else(|| {
        FastState::from_bot_view_with_opp_hand(view, &vec![0; usize::from(view.opp_hand_count)])
    });
    let length = if perfect.is_some() {
        pv.len()
    } else {
        pv.len().min(1)
    };
    for &action in &pv[..length] {
        let mask = state.hand_mask[usize::from(state.turn)];
        let mv = FastMove::from_move_action(action, mask).expect("search PV contains a legal move");
        let result = state.apply_move(mv, &cat);
        if (result.triggered_same || result.triggered_plus) && result.total_flips > 0 {
            return true;
        }
    }
    false
}

fn verdict_for_diff(diff: f32, rules: RuleFlags) -> PuzzleVerdict {
    if diff > 0.0 {
        PuzzleVerdict::ForcedWin
    } else if diff < 0.0 {
        PuzzleVerdict::ForcedLoss
    } else if rules.has(RuleFlags::SUDDEN_DEATH) {
        // A tied round with Sudden Death active leaves a future round unresolved.
        PuzzleVerdict::Unresolved
    } else {
        PuzzleVerdict::ForcedDraw
    }
}

/// Prove the optimal result and uniqueness of a distinct winning root move within the budget.
/// Unrevealed opponent cards make a sampled result provisional. Identical copies of a card
/// are treated as the same strategic move, as in the search engine's root deduplication.
pub fn verify_puzzle(
    view: &BotView,
    catalog: &CardCatalog,
    time_budget_ms: u64,
) -> PuzzleVerificationReport {
    let remaining_empty_cells = 9u8.saturating_sub(view.ply);
    let mut config = SearchConfig::for_difficulty(AiDifficulty::Grandmaster, 1);
    config.goal = GoalMode::MaxDiff;
    config.movetime_ms = Some(time_budget_ms);
    config.multipv = 2;
    config.risk_aversion = 0;
    let result = analyze_multipv(view, catalog, &config);
    let best = result.lines.first();
    let best_score_diff = best.map(|line| line.score_diff).or_else(|| {
        (view.ply == 9).then(|| {
            let diff = f32::from(view.score_player()) - f32::from(view.score_opponent());
            if view.side == Owner::Player {
                diff
            } else {
                -diff
            }
        })
    });
    // With one empty cell, even a hidden unplayed card cannot affect the round's score.
    let final_move = view.ply == 8 && best.is_some();
    let exact_round = view.ply == 9 || final_move || best.is_some_and(|line| line.exact);
    let verdict = if exact_round {
        verdict_for_diff(
            best_score_diff.expect("exact search has a score"),
            view.rules,
        )
    } else {
        PuzzleVerdict::Unresolved
    };
    let exact = exact_round && verdict != PuzzleVerdict::Unresolved;
    let is_unique_winning_move = verdict == PuzzleVerdict::ForcedWin
        && best.is_some()
        && result
            .lines
            .get(1)
            .is_none_or(|line| (line.exact || final_move) && line.score_diff <= 0.0);
    let optimal_pv = best.map_or_else(Vec::new, |line| line.pv.clone());
    let optimal_pv_uses_special = pv_uses_special(view, catalog, &optimal_pv);
    let suggested_stars = (1
        + remaining_empty_cells.saturating_sub(1) / 3
        + u8::from(is_unique_winning_move)
        + u8::from(optimal_pv_uses_special))
    .min(5);
    PuzzleVerificationReport {
        verdict,
        is_unique_winning_move,
        best_move: result.best_move,
        best_score_diff,
        optimal_pv,
        nodes: result.nodes,
        elapsed_ms: result.elapsed_ms,
        exact,
        suggested_stars,
        remaining_empty_cells,
        optimal_pv_uses_special,
    }
}

#[cfg(test)]
mod tests {
    use super::{MoveGrade, grade_move};

    #[test]
    fn grade_loss_thresholds_and_tactical_reversal() {
        assert_eq!(
            grade_move(4.0, 4.0, Some(2.0), false, true),
            MoveGrade::Brilliant
        );
        assert_eq!(
            grade_move(2.0, 2.0, Some(2.0), true, true),
            MoveGrade::Brilliant
        );
        assert_eq!(
            grade_move(2.0, 2.0, Some(2.0), false, true),
            MoveGrade::Best
        );
        assert_eq!(grade_move(4.0, 2.0, None, false, true), MoveGrade::Good);
        assert_eq!(
            grade_move(2.0, 0.0, None, false, true),
            MoveGrade::Inaccuracy
        );
        assert_eq!(
            grade_move(4.0, 1.0, None, false, false),
            MoveGrade::Inaccuracy
        );
        assert_eq!(grade_move(6.0, 2.0, None, false, true), MoveGrade::Mistake);
        assert_eq!(grade_move(6.0, 1.0, None, false, false), MoveGrade::Blunder);
        assert_eq!(grade_move(2.0, -2.0, None, false, true), MoveGrade::Blunder);
    }
}
