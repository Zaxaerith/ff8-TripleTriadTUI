// SPDX-License-Identifier: GPL-3.0-only

use ttt_ai::belief::opponent_card_weights;
use ttt_ai::fast_board::FastCatalog;
use ttt_ai::{
    AiDifficulty, CoachConfig, GoalMode, MoveGrade, PuzzleVerdict, SearchConfig, analyze_multipv,
    analyze_replay, canonical_catalog, verify_puzzle,
};
use ttt_core::{
    CardCatalog, CardRanks, Element, MatchConfig, MatchState, MoveAction, OpponentPoolPrior, Owner,
    RuleFlags,
};

fn equal_catalog() -> CardCatalog {
    let mut catalog = CardCatalog::synthetic_test_catalog();
    for id in 0..10 {
        catalog.set_card_stats(id, CardRanks::new(5, 5, 5, 5), Element::None);
    }
    catalog
}

#[test]
fn replay_coach_handles_sudden_death_duplicate_slots_and_corruption() {
    let catalog = equal_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::SUDDEN_DEATH),
            first_turn: Some(Owner::Player),
            max_sudden_death_rounds: Some(1),
            ..MatchConfig::default()
        },
        [0; 5],
        [5; 5],
    )
    .unwrap();
    for round in 0..2 {
        for _ in 0..9 {
            let mv = *state.legal_moves().last().unwrap();
            state.apply_move(mv, &catalog).unwrap();
        }
        if round == 0 {
            state.advance_sudden_death().unwrap();
        }
    }
    let mut replay = state.export_replay(None);
    let config = CoachConfig {
        max_depth: Some(1),
        ..CoachConfig::default()
    };
    let report = analyze_replay(&replay, &catalog, &config);
    assert_eq!(report.plies.len(), 18);
    assert!(report.skipped_plies.is_empty());
    assert!(report.warnings.is_empty());
    assert_eq!(report.player.analyzed_plies, 9);
    assert_eq!(report.opponent.analyzed_plies, 9);
    assert_eq!(report.player.grade_counts.iter().sum::<usize>(), 9);
    assert_eq!(report.opponent.grade_counts.iter().sum::<usize>(), 9);
    for ply in &report.plies {
        assert_eq!(ply.loss, (ply.best_diff - ply.played_diff).max(0.0));
        assert!((0.0..=100.0).contains(&report.player.accuracy_pct));
        assert_eq!(
            report.player_score_trend[ply.ply_index].unwrap(),
            -report.opponent_score_trend[ply.ply_index].unwrap()
        );
        assert_eq!(ply.best_pv.first(), Some(&ply.best_move));
    }
    replay.rounds[0].moves[4].cell = 99;
    let damaged = analyze_replay(&replay, &catalog, &config);
    assert_eq!(damaged.skipped_plies.len(), 5);
    assert_eq!(damaged.plies.len(), 13);
    assert_eq!(damaged.plies.last().unwrap().ply_index, 17);
    assert!(damaged.player_score_trend[4].is_none());
}

#[test]
fn puzzle_forced_win_draw_and_unresolved() {
    let mut catalog = equal_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    for cell in 0..7 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, &catalog)
            .unwrap();
    }
    let mut closed = state.to_bot_view(Owner::Opponent);
    closed.rules = RuleFlags::empty();
    closed.opp_known_cards = vec![None; usize::from(closed.opp_hand_count)];
    let unresolved = verify_puzzle(&closed, &catalog, 100);
    assert_eq!(unresolved.verdict, PuzzleVerdict::Unresolved);
    assert!(!unresolved.exact);
    assert!(!unresolved.is_unique_winning_move);
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 7,
            },
            &catalog,
        )
        .unwrap();
    let mut view = state.to_bot_view(Owner::Player);
    let draw = verify_puzzle(&view, &catalog, 100);
    assert_eq!(draw.verdict, PuzzleVerdict::ForcedDraw);
    assert!(draw.exact);
    assert!(!draw.is_unique_winning_move);

    catalog.set_card_stats(4, CardRanks::new(10, 10, 10, 10), Element::None);
    let win = verify_puzzle(&view, &catalog, 100);
    assert_eq!(win.verdict, PuzzleVerdict::ForcedWin);
    assert!(win.exact && win.is_unique_winning_move);
    assert_eq!(win.best_score_diff, Some(4.0));
    assert_eq!(
        win.optimal_pv,
        vec![MoveAction {
            hand_slot: 0,
            cell: 8
        }]
    );
    assert!((1..=5).contains(&win.suggested_stars));

    view.rules = RuleFlags::empty();
    view.opp_known_cards = vec![None];
    let closed_win = verify_puzzle(&view, &catalog, 100);
    assert_eq!(closed_win.verdict, PuzzleVerdict::ForcedWin);
    assert!(closed_win.exact);
}

#[test]
fn posterior_reweights_public_levels_and_parallel_worlds_are_bitwise_equal() {
    let catalog = canonical_catalog();
    let cat = FastCatalog::from_catalog(catalog);
    let mut state = MatchState::new(
        MatchConfig {
            first_turn: Some(Owner::Player),
            opponent_pool_prior: Some(OpponentPoolPrior {
                allowed_levels: (1..=7).collect(),
                possible_rare_cards: vec![109],
            }),
            ..MatchConfig::default()
        },
        [109, 12, 36, 55, 60],
        [65, 71, 44, 21, 33],
    )
    .unwrap();
    let base = state.to_bot_view(Owner::Player);
    let initial = opponent_card_weights(&base, &cat);
    for cell in 0..4 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, catalog)
            .unwrap();
    }
    let view = state.to_bot_view(Owner::Player);
    let posterior = opponent_card_weights(&view, &cat);
    assert_eq!(posterior[109], 0);
    assert!(posterior[65] * initial[1] > posterior[1] * initial[65]);
    assert!(posterior[1] > 0);

    let mut config = SearchConfig::for_difficulty(AiDifficulty::SeeD, 0x1234);
    config.goal = GoalMode::MaxDiff;
    config.movetime_ms = None;
    config.max_depth = Some(3);
    config.determinizations = 17;
    config.multipv = 45;
    let serial = analyze_multipv(&view, catalog, &config);
    config.threads = 4;
    let parallel = analyze_multipv(&view, catalog, &config);
    assert_eq!(serial.closed_worlds_sampled, 17);
    assert_eq!(serial.closed_worlds_sampled, parallel.closed_worlds_sampled);
    assert_eq!(serial.best_move, parallel.best_move);
    assert_eq!(
        serde_json::to_vec(&serial.lines).unwrap(),
        serde_json::to_vec(&parallel.lines).unwrap()
    );
    assert_eq!(serial.nodes, parallel.nodes);
}

#[test]
fn cli_coach_outputs_json_and_grade_codes_are_stable() {
    let catalog = canonical_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            first_turn: Some(Owner::Player),
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    for cell in 0..9 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, catalog)
            .unwrap();
    }
    let path = std::env::temp_dir().join(format!("ttt-coach-{}.json", std::process::id()));
    std::fs::write(&path, state.export_replay(None).to_json_string().unwrap()).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ttt-engine"))
        .arg("coach")
        .arg(&path)
        .args(["--movetime", "1", "--json"])
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: ttt_ai::ReplayCoachReport = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report.plies.len(), 9);
    assert_eq!(
        MoveGrade::ALL.map(|grade| (grade.code(), grade.symbol())),
        [
            ("brilliant", "!!"),
            ("best", "★"),
            ("good", "!"),
            ("inaccuracy", "?!"),
            ("mistake", "?"),
            ("blunder", "??"),
        ]
    );
}
