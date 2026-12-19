// SPDX-License-Identifier: GPL-3.0-only

use ttt_ai::{canonical_catalog, quick_position_eval};
use ttt_core::{
    CardCatalog, CardRanks, Element, MatchConfig, MatchState, MoveAction, Owner, RuleFlags,
};

fn test_match(winner: Option<Owner>) -> (MatchState, CardCatalog) {
    let mut catalog = CardCatalog::synthetic_test_catalog();
    for id in 0..10 {
        catalog.set_card_stats(id, CardRanks::new(5, 5, 5, 5), Element::None);
    }
    if let Some(side) = winner {
        let last_card = if side == Owner::Player { 4 } else { 9 };
        catalog.set_card_stats(last_card, CardRanks::new(10, 10, 10, 10), Element::None);
    }
    let state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            first_turn: Some(winner.unwrap_or(Owner::Player)),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    (state, catalog)
}

#[test]
fn quick_eval_keeps_blue_perspective_across_both_turns() {
    for (winner, expected_wdl) in [
        (Owner::Player, [1000, 0, 0]),
        (Owner::Opponent, [0, 0, 1000]),
    ] {
        let (mut state, catalog) = test_match(Some(winner));
        for cell in 0..7 {
            state
                .apply_move(MoveAction { hand_slot: 0, cell }, &catalog)
                .unwrap();
        }

        assert_eq!(state.turn(), winner.flip());
        let before_view = state.to_bot_view(state.turn());
        let before = quick_position_eval(&before_view, &catalog, 60, 1, 1);
        assert!(before.exact);
        assert_eq!(before.depth, 2);
        assert_eq!(before.player_wdl_permille, expected_wdl);
        assert_eq!(
            before.player_score_diff.signum(),
            if winner == Owner::Player { 1.0 } else { -1.0 }
        );

        let best = before.best_move.unwrap();
        assert!(before_view.legal_moves().contains(&best));
        state.apply_move(best, &catalog).unwrap();
        assert_eq!(state.turn(), winner);
        let after = quick_position_eval(&state.to_bot_view(state.turn()), &catalog, 60, 1, 1);
        assert!(after.exact);
        assert_eq!(after.depth, 1);
        assert_eq!(before.player_score_diff, after.player_score_diff);
        assert_eq!(before.player_wdl_permille, after.player_wdl_permille);
    }
}

#[test]
fn terminal_quick_eval_reports_exact_public_score_and_no_move() {
    for (winner, diff, wdl) in [
        (Some(Owner::Player), 4.0, [1000, 0, 0]),
        (None, 0.0, [0, 1000, 0]),
        (Some(Owner::Opponent), -4.0, [0, 0, 1000]),
    ] {
        let (mut state, catalog) = test_match(winner);
        for cell in 0..9 {
            state
                .apply_move(MoveAction { hand_slot: 0, cell }, &catalog)
                .unwrap();
        }
        for side in [Owner::Player, Owner::Opponent] {
            let eval = quick_position_eval(&state.to_bot_view(side), &catalog, 0, 4, 1);
            assert_eq!(eval.player_score_diff, diff);
            assert_eq!(eval.player_wdl_permille, wdl);
            assert_eq!(eval.best_move, None);
            assert_eq!(eval.depth, 0);
            assert!(eval.exact);
            assert_eq!(eval.elapsed_ms, 0);
        }
    }
}

#[test]
fn closed_quick_eval_is_identical_for_different_hidden_hands() {
    let catalog = canonical_catalog();
    let config = MatchConfig {
        first_turn: Some(Owner::Player),
        rules: RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::PLUS),
        ..MatchConfig::default()
    };
    let player_hand = [12, 36, 55, 84, 109];
    let mut first = MatchState::new(config.clone(), player_hand, [1, 2, 3, 4, 5]).unwrap();
    let mut second = MatchState::new(config, player_hand, [1, 2, 90, 91, 92]).unwrap();
    for ply in [0, 4] {
        while first.ply() < ply {
            let mv = MoveAction {
                hand_slot: 0,
                cell: first.ply(),
            };
            first.apply_move(mv, catalog).unwrap();
            second.apply_move(mv, catalog).unwrap();
        }
        let view_a = first.to_bot_view(Owner::Player);
        let view_b = second.to_bot_view(Owner::Player);
        assert_eq!(view_a, view_b);
        let mut eval_a = quick_position_eval(&view_a, catalog, 120, 4, 123);
        let mut eval_b = quick_position_eval(&view_b, catalog, 120, 4, 123);
        assert!(view_a.legal_moves().contains(&eval_a.best_move.unwrap()));
        assert_eq!(eval_a.player_wdl_permille.iter().sum::<u16>(), 1000);
        assert_eq!(
            eval_a.player_score_diff.to_bits(),
            eval_b.player_score_diff.to_bits()
        );
        // Wall-clock telemetry is independent of the deterministic evaluation.
        eval_a.elapsed_ms = 0;
        eval_b.elapsed_ms = 0;
        assert_eq!(eval_a, eval_b);
        assert!(!eval_a.exact);
    }
}
