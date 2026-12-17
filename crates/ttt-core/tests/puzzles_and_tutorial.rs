// SPDX-License-Identifier: GPL-3.0-only
//! Wave 3 (`W3-A1`) verification suite for the 32-puzzle catalog and
//! Balamb Garden 5-lesson interactive tutorial kernel.

use ttt_core::{
    CardCatalog, CoachingFeedback, Locale, MatchOutcome, MoveAction, Owner, PuzzleCatalog,
    PuzzleDifficulty, PuzzleProgress, PuzzleSession, PuzzleStatus, RoundOutcome,
    TUTORIAL_LESSON_COUNT, TradeRule, TutorialCatalog, TutorialProgress, TutorialSession,
    TutorialStepResult, verify_puzzle_solvable,
};

#[test]
fn all_32_puzzles_parse_solve_have_non_empty_i18n_and_are_non_trivial() {
    let cards = CardCatalog::canonical();
    let catalog = PuzzleCatalog::canonical();
    let all = catalog.all();

    assert!(all.len() >= 30, "must ship at least 30 curated puzzles");
    assert_eq!(all.len(), 32);

    // Check difficulty distribution (8 per tier) and sequential numbering 1..=32.
    for diff in PuzzleDifficulty::ALL {
        assert_eq!(
            catalog.by_difficulty(diff).len(),
            8,
            "expected 8 puzzles in tier {diff:?}"
        );
    }

    let mut failures = Vec::new();
    for (idx, puzzle) in all.iter().enumerate() {
        assert_eq!(puzzle.number, (idx + 1) as u16);
        assert_eq!(catalog.by_id(puzzle.id), Some(puzzle));
        assert_eq!(catalog.by_number(puzzle.number), Some(puzzle));

        // 1. Reference solution must solve cleanly & all 4 locales must be non-empty.
        if let Err(err) = verify_puzzle_solvable(puzzle, cards) {
            failures.push(format!("#{} {}: {}", puzzle.number, puzzle.id, err));
            continue;
        }

        // 2. Non-triviality check: at least one other legal first move must fail (for 1-move puzzles)
        //    or not immediately win identically with every move.
        let session = PuzzleSession::new(puzzle).unwrap();
        let legal = session.state().legal_moves();
        assert!(
            legal.len() >= 2,
            "puzzle #{} {} must offer genuine choices (legal={})",
            puzzle.number,
            puzzle.id,
            legal.len()
        );
        if puzzle.max_player_moves == 1 {
            let mut any_wrong_fails = false;
            for &mv in &legal {
                if mv == puzzle.reference_solution[0] {
                    continue;
                }
                let mut alt = PuzzleSession::new(puzzle).unwrap();
                let res = alt.apply_player_move(mv, cards).unwrap();
                if res.status == PuzzleStatus::Failed {
                    any_wrong_fails = true;
                    break;
                }
            }
            if !any_wrong_fails {
                failures.push(format!(
                    "#{} {}: trivial — every legal move solves!",
                    puzzle.number, puzzle.id
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "Puzzle verification failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn puzzle_showcase_mechanics_actually_trigger_intended_ps1_rules() {
    let cards = CardCatalog::canonical();
    let cat = PuzzleCatalog::canonical();

    let run_first = |id: &str| {
        let p = cat.by_id(id).unwrap();
        let mut s = PuzzleSession::new(p).unwrap();
        let out = s.apply_player_move(p.reference_solution[0], cards).unwrap();
        (s, out)
    };

    // p05: Elemental 11 > 10 (+1 mod)
    let (_, out05) = run_first("p05_elemental_eleven_beats_ace");
    assert_eq!(out05.player_resolution.element_mod, 1);
    assert_eq!(out05.status, PuzzleStatus::Solved);

    // p07: Classic 2-enemy Same
    let (_, out07) = run_first("p07_same_classic_pair");
    assert!(out07.player_resolution.triggered_same);

    // p08: Classic 2-enemy Plus
    let (_, out08) = run_first("p08_plus_classic_pair");
    assert!(out08.player_resolution.triggered_plus);

    // p11: Ally-assisted Same
    let (_, out11) = run_first("p11_same_ally_assist");
    assert!(out11.player_resolution.triggered_same);

    // p12: Same Wall edge A
    let (_, out12) = run_first("p12_same_wall_edge_ace");
    assert!(out12.player_resolution.triggered_same);
    assert!(out12.player_resolution.same_wall_used);

    // p13: Esthar dormant Same Wall (NO Same!)
    let (_, out13) = run_first("p13_same_wall_dormant_trap");
    assert!(!out13.player_resolution.triggered_same);
    assert!(!out13.player_resolution.same_wall_used);
    assert_eq!(out13.player_resolution.element_mod, 1);

    // p14: Ally-assisted Plus
    let (_, out14) = run_first("p14_plus_ally_assist");
    assert!(out14.player_resolution.triggered_plus);

    // p15: Same + Combo Wave 1
    let (_, out15) = run_first("p15_combo_wave_one");
    assert!(out15.player_resolution.triggered_same);
    assert!(!out15.player_resolution.combo_waves.is_empty());

    // p17: Same ignores Elemental -1
    let (_, out17) = run_first("p17_same_ignores_element");
    assert_eq!(out17.player_resolution.element_mod, -1);
    assert!(out17.player_resolution.triggered_same);

    // p18: Raw Plus into boosted Fire Combo
    let (_, out18) = run_first("p18_plus_ignores_element_combo_uses_it");
    assert!(out18.player_resolution.triggered_plus);
    assert!(!out18.player_resolution.combo_waves.is_empty());

    // p19: PS1 Same >= sweep quirk
    let (_, out19) = run_first("p19_ps1_same_ge_sweep_ally");
    assert!(out19.player_resolution.triggered_same);
    assert!(!out19.player_resolution.combo_waves.is_empty());

    // p20: PS1 Corner double-A Same Wall sweep + Combo
    let (_, out20) = run_first("p20_ps1_same_wall_corner_double_a");
    assert!(out20.player_resolution.triggered_same);
    assert!(out20.player_resolution.same_wall_used);
    assert!(!out20.player_resolution.combo_waves.is_empty());

    // p21: Plus into 2-wave Combo
    let (_, out21) = run_first("p21_plus_combo_two_waves");
    assert!(out21.player_resolution.triggered_plus);
    assert!(
        out21.player_resolution.combo_waves.len() >= 2,
        "p21 must trigger >=2 BFS combo waves"
    );

    // p22: Same + Plus co-trigger
    let (_, out22) = run_first("p22_same_plus_cotrigger");
    assert!(out22.player_resolution.triggered_same);
    assert!(out22.player_resolution.triggered_plus);

    // p23: Sudden Death triggered on 5-5
    let (_, out23) = run_first("p23_sudden_death_carryover");
    let final_outcome = out23
        .opp_reply
        .as_ref()
        .and_then(|(_, r)| r.round_outcome)
        .or(out23.player_resolution.round_outcome);
    assert_eq!(
        final_outcome,
        Some(RoundOutcome::SuddenDeathTriggered { next_round: 1 })
    );

    // p25: PS1 Plus U/D/L/R lock trap
    let (_, out25) = run_first("p25_ps1_plus_udlr_order_trap");
    assert!(out25.player_resolution.triggered_plus);

    // p26: PS1 Basic joins Combo
    let (_, out26) = run_first("p26_ps1_basic_joins_combo");
    assert!(out26.player_resolution.triggered_same);
    assert!(!out26.player_resolution.combo_waves.is_empty());

    // p27: 3-wave BFS sweep
    let (_, out27) = run_first("p27_combo_three_wave_sweep");
    assert!(
        out27.player_resolution.combo_waves.len() >= 3,
        "p27 must trigger >=3 BFS combo waves (got {})",
        out27.player_resolution.combo_waves.len()
    );

    // p31: Direct guard Edea + Same steal Diablos
    let (_, out31) = run_first("p31_direct_steal_and_guard");
    assert!(out31.player_resolution.triggered_same);
    assert_eq!(out31.status, PuzzleStatus::Solved);
}

#[test]
fn puzzle_session_hints_reset_and_progress_persistence() {
    let cards = CardCatalog::canonical();
    let p = PuzzleCatalog::canonical().by_number(1).unwrap();
    let mut session = PuzzleSession::new(p).unwrap();

    assert_eq!(session.hints_revealed(), 0);
    let h1 = session.reveal_next_hint(Locale::ZhHans);
    assert!(h1.is_some());
    assert_eq!(session.hints_revealed(), 1);
    let h2 = session.reveal_next_hint(Locale::Ja);
    assert!(h2.is_some());
    assert!(session.reveal_next_hint(Locale::En).is_none());
    assert_eq!(session.revealed_hints(Locale::ZhHant).len(), 2);

    let out = session
        .apply_player_move(p.reference_solution[0], cards)
        .unwrap();
    assert_eq!(out.status, PuzzleStatus::Solved);
    // Reject further moves after completion
    assert!(
        session
            .apply_player_move(
                MoveAction {
                    hand_slot: 0,
                    cell: 0
                },
                cards
            )
            .is_err()
    );

    // Reset restores InProgress & clears hints
    session.reset().unwrap();
    assert_eq!(session.status(), PuzzleStatus::InProgress);
    assert_eq!(session.hints_revealed(), 0);

    // PuzzleProgress serde roundtrip
    let mut progress = PuzzleProgress::default();
    progress.record_solve(p.id, 2);
    progress.record_solve(p.id, 1);
    assert!(progress.is_solved(p.id));
    assert_eq!(progress.solved_count(), 1);
    assert_eq!(progress.best_hints_used.get(p.id), Some(&1));
    let json = serde_json::to_string(&progress).unwrap();
    let restored: PuzzleProgress = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, progress);
}

#[test]
fn all_5_balamb_tutorial_lessons_complete_with_coaching_and_live_rules() {
    let cards = CardCatalog::canonical();
    let catalog = TutorialCatalog::canonical();
    assert_eq!(catalog.lessons().len(), TUTORIAL_LESSON_COUNT);

    let mut progress = TutorialProgress::default();
    assert_eq!(progress.next_incomplete_lesson(), Some(0));

    for (idx, lesson) in catalog.lessons().iter().enumerate() {
        assert_eq!(usize::from(lesson.index), idx);
        assert_eq!(catalog.by_id(lesson.id), Some(lesson));
        assert!(lesson.title.all_non_empty());
        assert!(lesson.subtitle.all_non_empty());
        assert!(lesson.summary.all_non_empty());
        assert!(!lesson.steps.is_empty());

        for locale in Locale::ALL {
            assert!(!lesson.title.get(locale).is_empty());
        }

        let mut session = TutorialSession::new(idx).unwrap();
        assert!(!session.is_completed());

        for (step_idx, step) in lesson.steps.iter().enumerate() {
            assert!(step.prompt.all_non_empty());
            assert!(step.wrong_slot_hint.all_non_empty());
            assert!(step.wrong_cell_hint.all_non_empty());
            assert!(step.success_note.all_non_empty());
            assert_eq!(session.expected_move(), Some(step.expected_move));

            let snapshot_board = *session.state().board();

            // 1. Wrong hand slot -> GuidedRetry(WrongHandSlot), state untouched!
            let wrong_slot = if step.expected_move.hand_slot == 0 {
                1
            } else {
                0
            };
            let retry_slot = session
                .apply_move(
                    MoveAction {
                        hand_slot: wrong_slot,
                        cell: step.expected_move.cell,
                    },
                    cards,
                )
                .unwrap();
            assert!(matches!(
                retry_slot,
                TutorialStepResult::GuidedRetry(CoachingFeedback::WrongHandSlot { .. })
            ));
            assert_eq!(*session.state().board(), snapshot_board);

            // 2. Wrong board cell -> GuidedRetry(WrongCell), state untouched!
            let wrong_cell = (step.expected_move.cell + 1) % 9;
            let retry_cell = session
                .apply_move(
                    MoveAction {
                        hand_slot: step.expected_move.hand_slot,
                        cell: wrong_cell,
                    },
                    cards,
                )
                .unwrap();
            assert!(matches!(
                retry_cell,
                TutorialStepResult::GuidedRetry(CoachingFeedback::WrongCell { .. })
            ));
            assert_eq!(*session.state().board(), snapshot_board);

            // 3. Expected guided move -> Accepted!
            let accepted = session.apply_move(step.expected_move, cards).unwrap();
            let TutorialStepResult::Accepted {
                player_resolution,
                lesson_completed,
                ..
            } = accepted
            else {
                panic!("expected Accepted on guided move");
            };

            // Verify live mechanics demonstrated in each lesson!
            match (idx, step_idx) {
                (1, 0) => {
                    assert_eq!(player_resolution.element_mod, 1);
                    assert_eq!(player_resolution.initial_flips.len(), 1);
                }
                (1, 1) => {
                    // 1 > 0 capture on Ice-penalized Geezard
                    assert_eq!(player_resolution.initial_flips.len(), 1);
                }
                (2, 0) => assert!(player_resolution.triggered_same),
                (2, 1) => {
                    assert!(player_resolution.triggered_same);
                    assert!(player_resolution.same_wall_used);
                }
                (3, 0) => {
                    assert!(player_resolution.triggered_plus);
                    assert_eq!(player_resolution.combo_waves.len(), 2);
                }
                _ => {}
            }

            if step_idx + 1 == lesson.steps.len() {
                assert!(lesson_completed);
            } else {
                assert!(!lesson_completed);
            }
        }

        assert!(session.is_completed());
        assert_eq!(session.expected_move(), None);
        // Lesson 5 specifically proves Direct trade swaps cards even on a 5-5 Draw!
        if idx == 4 {
            assert_eq!(session.state().match_outcome(), Some(MatchOutcome::Draw));
            let trade = session
                .trade_settlement()
                .expect("Lesson 5 must compute Direct trade settlement");
            assert_eq!(trade.rule, TradeRule::Direct);
            assert_eq!(trade.gained_by(Owner::Player), vec![0]);
            assert_eq!(trade.gained_by(Owner::Opponent), vec![9]);
        }

        progress.mark_completed(idx);
    }

    assert!(progress.is_all_completed());
    assert_eq!(progress.completed_count(), TUTORIAL_LESSON_COUNT);
    assert_eq!(progress.next_incomplete_lesson(), None);

    let json = serde_json::to_string(&progress).unwrap();
    let restored: TutorialProgress = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, progress);
}
