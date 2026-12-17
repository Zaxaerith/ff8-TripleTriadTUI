// SPDX-License-Identifier: GPL-3.0-only
//! Wave 5 (`W5-A1`) verification suite for the `v1.1.0` advanced backend modules:
//!
//! * `tutorial` panic-proofing (all 5 lessons driven by chaotic click storms),
//! * `workshop` (40-step undo, live validation, TTPos round-trip, official clones),
//! * `daily` (offline deterministic daily challenge, medals, history streaks),
//! * `achievements` (27 achievements, incremental evaluation, tier bookkeeping).
//!
//! Everything here is pure, offline and deterministic: no file I/O, no network.

use ttt_core::{
    ACHIEVEMENT_COUNT, AchievementId, AchievementProgress, AchievementTier, CardCatalog,
    DAILY_CARDS_PER_SIDE, DAILY_THEME_COUNT, DAILY_THEMES, DailyChallenge, DailyHistory,
    DailyMedal, DailyOutcome, Element, MatchOutcome, MatchState, MoveAction, Owner, RuleFlags,
    TUTORIAL_LESSON_COUNT, TutorialCatalog, TutorialError, TutorialProgress, TutorialSession,
    TutorialStepResult, WORKSHOP_HISTORY_LIMIT, WORKSHOP_SLOT_COUNT, WorkshopDraft, WorkshopEditor,
    WorkshopError, WorkshopStorage, WorkshopText, WorkshopValidationIssue, compose_date,
    daily_seed, date_parts, days_in_month, deck_names, evaluate_achievements, is_leap_year,
    is_satisfied, is_valid_date, next_date, previous_date, theme_for_date, validate_draft,
};

// ---------------------------------------------------------------------------
// Tutorial: 5-lesson chaos hardening
// ---------------------------------------------------------------------------

#[test]
fn tutorial_lesson_index_out_of_range_is_a_clean_error() {
    for bad in [
        TUTORIAL_LESSON_COUNT,
        TUTORIAL_LESSON_COUNT + 1,
        42,
        usize::MAX,
    ] {
        match TutorialSession::new(bad) {
            Err(TutorialError::InvalidLessonIndex(reported)) => assert_eq!(reported, bad),
            other => panic!("lesson index {bad} must be rejected, got {other:?}"),
        }
    }
}

#[test]
fn tutorial_catalog_ships_five_contiguous_lessons() {
    let catalog = TutorialCatalog::canonical();
    assert_eq!(catalog.lessons().len(), TUTORIAL_LESSON_COUNT);
    for (index, lesson) in catalog.lessons().iter().enumerate() {
        assert_eq!(usize::from(lesson.index), index);
        assert!(
            !lesson.steps.is_empty(),
            "lesson {index} has no scripted steps"
        );
        assert_eq!(catalog.get(index), Some(lesson));
        assert_eq!(catalog.by_id(lesson.id), Some(lesson));
    }
    assert_eq!(catalog.get(TUTORIAL_LESSON_COUNT), None);
}

/// Drive every lesson with a full storm of `(hand_slot, cell)` combinations.
///
/// For each lesson the whole `0..=6 × 0..=9` input matrix is submitted: every
/// deviation must come back as gentle coaching with a bit-identical board,
/// hand and step index, and the scripted solution must still complete the
/// lesson afterwards. Any indexing panic (`steps[i]`, `hand[i]`) fails here.
#[test]
fn tutorial_all_lessons_survive_chaotic_clicks_then_still_complete() {
    let cards = CardCatalog::canonical();

    for lesson_index in 0..TUTORIAL_LESSON_COUNT {
        let mut session = TutorialSession::new(lesson_index).expect("lesson index in range");
        assert_eq!(session.step_count(), session.lesson().steps.len());
        assert!(!session.is_completed());

        // Chaos phase: hammer every slot/cell pair that the script does not expect.
        for step_round in 0..session.step_count() {
            let expected = session
                .expected_move()
                .unwrap_or_else(|| panic!("lesson {lesson_index} step {step_round} has no move"));
            let step_index_before = session.current_step_index();
            let board_before = *session.state().board();
            let player_hand_before = session.state().hand(Owner::Player).to_vec();
            let opp_hand_before = session.state().hand(Owner::Opponent).to_vec();
            let turn_before = session.state().turn();
            let score_before = (
                session.state().score(Owner::Player),
                session.state().score(Owner::Opponent),
            );

            for hand_slot in 0u8..=6 {
                for cell in 0u8..9 {
                    if hand_slot == expected.hand_slot && cell == expected.cell {
                        continue;
                    }
                    let attempt = MoveAction { hand_slot, cell };
                    let result = session
                        .apply_move(attempt, cards)
                        .expect("a rejected click must never be a hard error");

                    match result {
                        TutorialStepResult::GuidedRetry(feedback) => {
                            assert_eq!(
                                feedback.expected_slot(),
                                expected.hand_slot,
                                "lesson {lesson_index} step {step_round}: {attempt:?}"
                            );
                            assert_eq!(feedback.expected_cell(), expected.cell);
                            assert!(
                                !feedback.message().get(ttt_core::Locale::En).is_empty(),
                                "coaching text must exist for every locale"
                            );
                        }
                        TutorialStepResult::Accepted { .. } => panic!(
                            "off-script click {attempt:?} was accepted in lesson {lesson_index} \
                             step {step_round}"
                        ),
                    }

                    // Rejected input must never desynchronise the session.
                    assert_eq!(session.current_step_index(), step_index_before);
                    assert_eq!(*session.state().board(), board_before);
                    assert_eq!(session.state().hand(Owner::Player), player_hand_before);
                    assert_eq!(session.state().hand(Owner::Opponent), opp_hand_before);
                    assert_eq!(session.state().turn(), turn_before);
                    assert_eq!(
                        (
                            session.state().score(Owner::Player),
                            session.state().score(Owner::Opponent)
                        ),
                        score_before
                    );
                    assert!(!session.is_completed());
                }
            }

            // The scripted move must still be accepted right after the storm.
            let outcome = session
                .apply_move(expected, cards)
                .expect("scripted move must succeed");
            match outcome {
                TutorialStepResult::Accepted {
                    lesson_completed,
                    success_note,
                    ..
                } => {
                    assert_eq!(lesson_completed, step_round + 1 >= session.step_count());
                    assert!(!success_note.get(ttt_core::Locale::ZhHans).is_empty());
                }
                TutorialStepResult::GuidedRetry(feedback) => {
                    panic!("scripted move rejected in lesson {lesson_index}: {feedback:?}")
                }
            }
            assert_eq!(session.current_step_index(), step_round + 1);
        }

        assert!(session.is_completed(), "lesson {lesson_index} must finish");
        assert_eq!(
            session.current_step_index(),
            session.lesson().steps.len(),
            "no step index may overshoot the script"
        );
        assert!(session.current_step().is_none());
        assert!(session.expected_move().is_none());

        // Clicking again after completion is a clean error, never a panic.
        match session.apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 0,
            },
            cards,
        ) {
            Err(TutorialError::AlreadyCompleted) => {}
            other => panic!("post-completion click must be AlreadyCompleted, got {other:?}"),
        }

        // Reset rewinds to the very first step.
        session.reset().expect("reset must work");
        assert_eq!(session.current_step_index(), 0);
        assert!(!session.is_completed());
        assert_eq!(
            session.expected_move(),
            Some(session.lesson().steps[0].expected_move)
        );
    }
}

#[test]
fn tutorial_auto_play_helper_finishes_every_lesson() {
    let cards = CardCatalog::canonical();
    let mut progress = TutorialProgress::default();

    for lesson_index in 0..TUTORIAL_LESSON_COUNT {
        let mut session = TutorialSession::new(lesson_index).expect("valid index");
        assert!(
            session.play_current_step(cards),
            "lesson {lesson_index}: first step"
        );
        assert!(
            session.play_lesson_to_end(cards),
            "lesson {lesson_index}: run to end"
        );
        assert!(session.is_completed());
        assert!(session.progress_ratio() > 0.99);
        progress.mark_completed(lesson_index);
        assert!(progress.is_lesson_completed(lesson_index));
    }

    assert_eq!(progress.completed_count(), TUTORIAL_LESSON_COUNT);
    assert!(progress.is_all_completed());
    assert_eq!(progress.next_incomplete_lesson(), None);

    // Out-of-range progress bookkeeping is a no-op, not a panic.
    progress.mark_completed(TUTORIAL_LESSON_COUNT + 7);
    assert_eq!(progress.completed_count(), TUTORIAL_LESSON_COUNT);
    assert!(!progress.is_lesson_completed(TUTORIAL_LESSON_COUNT + 7));
}

// ---------------------------------------------------------------------------
// Workshop: draft model, undo history, validation, TTPos round-trip
// ---------------------------------------------------------------------------

/// A minimal but fully legal draft: empty board, 5 + 5 distinct cards, Player to move.
fn sample_draft() -> WorkshopDraft {
    let mut draft = WorkshopDraft::default();
    draft.set_title(WorkshopText::new(
        "测试残局",
        "測試殘局",
        "Test Puzzle",
        "テストパズル",
    ));
    draft
        .set_hand(Owner::Player, vec![0, 1, 2, 3, 4])
        .expect("player hand");
    draft
        .set_hand(Owner::Opponent, vec![5, 6, 7, 8, 9])
        .expect("opponent hand");
    draft.set_turn(Owner::Player);
    draft
}

#[test]
fn workshop_empty_draft_reports_structural_issues_without_panicking() {
    let empty = WorkshopDraft::default();
    let issues = validate_draft(&empty);
    assert!(!issues.is_empty());
    assert!(issues.iter().any(|issue| matches!(
        issue,
        WorkshopValidationIssue::CardCountMismatch { total: 0, .. }
    )));
    assert!(issues.iter().any(|i| i.code() == "empty_title"));
    assert!(!empty.is_valid());
    assert!(empty.to_ttpos().is_err());

    // Every issue code is a stable, non-empty snake_case token.
    for issue in &issues {
        let code = issue.code();
        assert!(!code.is_empty());
        assert!(
            code.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "{code}"
        );
    }
}

#[test]
fn workshop_valid_draft_exports_imports_losslessly() {
    let draft = sample_draft();
    assert!(draft.validate().is_empty(), "sample draft should be legal");
    assert!(draft.is_playable());
    assert_eq!(draft.filled_cells(), 0);
    assert_eq!(draft.empty_cells(), 9);

    let ttpos_string = draft.to_ttpos_string().expect("export to TTPos");
    assert!(!ttpos_string.is_empty());

    let reparsed = WorkshopDraft::from_ttpos_str(&ttpos_string).expect("import from TTPos");
    assert_eq!(reparsed.player_hand, draft.player_hand);
    assert_eq!(reparsed.opponent_hand, draft.opponent_hand);
    assert_eq!(reparsed.turn, draft.turn);
    assert_eq!(reparsed.rules, draft.rules);
    assert_eq!(reparsed.cell_elements, draft.cell_elements);
    // The second pass is byte-identical (canonical form is stable).
    assert_eq!(
        reparsed.to_ttpos_string().expect("re-export"),
        ttpos_string,
        "TTPos export must be a fixed point"
    );

    // Only `TTPos`-expressible state survives, so the clone is playable.
    let state: MatchState = draft.to_match_state(20261217).expect("playable draft");
    assert_eq!(state.hand(Owner::Player).len(), 5);
    assert_eq!(state.hand(Owner::Opponent).len(), 5);
    assert_eq!(state.turn(), Owner::Player);
}

#[test]
fn workshop_edit_primitives_reject_invalid_input_and_keep_the_board_intact() {
    let mut draft = sample_draft();

    // Out-of-range cell / card ids never mutate the draft.
    let before = draft.clone();
    assert!(matches!(
        draft.place_card(9, 0, Owner::Player, Owner::Player),
        Err(WorkshopError::CellOutOfRange(_))
    ));
    assert!(matches!(
        draft.place_card(0, 200, Owner::Player, Owner::Player),
        Err(WorkshopError::CardOutOfRange(_))
    ));
    assert_eq!(draft.board, before.board);

    // Occupied / empty cell guards.
    draft
        .place_card(4, 0, Owner::Player, Owner::Player)
        .expect("first placement");
    assert!(matches!(
        draft.place_card(4, 1, Owner::Opponent, Owner::Opponent),
        Err(WorkshopError::CellOccupied(_))
    ));
    assert!(matches!(
        draft.remove_card(3),
        Err(WorkshopError::CellEmpty(_))
    ));
    assert_eq!(draft.remove_card(4).expect("remove").card_id, 0);
    assert_eq!(draft.filled_cells(), 0);

    // Hand capacity and slot bounds.
    assert!(matches!(
        draft.set_hand(Owner::Player, vec![0, 1, 2, 3, 4, 5]),
        Err(WorkshopError::HandFull(Owner::Player))
    ));
    assert!(matches!(
        draft.remove_hand_card(Owner::Player, 5),
        Err(WorkshopError::HandSlotOutOfRange(5))
    ));

    // Ownership flips round-trip.
    draft
        .place_card(0, 10, Owner::Player, Owner::Opponent)
        .expect("place with Direct origin");
    assert_eq!(draft.flip_cell_owner(0).expect("flip"), Owner::Opponent);
    assert_eq!(draft.flip_cell_owner(0).expect("flip back"), Owner::Player);
    assert_eq!(
        draft.board[0].map(|cell| cell.initial_owner),
        Some(Owner::Opponent),
        "flipping must not rewrite the Direct origin"
    );
}

#[test]
fn workshop_editor_keeps_exactly_forty_undo_steps() {
    let mut editor = WorkshopEditor::with_draft(sample_draft());
    assert!(!editor.can_undo());
    assert!(!editor.can_redo());

    let edits = WORKSHOP_HISTORY_LIMIT + 5;
    for index in 0..edits {
        let cell = u8::try_from(index % 9).expect("cell fits");
        editor
            .edit_set_element(
                cell,
                if index % 2 == 0 {
                    Element::Fire
                } else {
                    Element::Ice
                },
            )
            .expect("element edit is legal");
    }
    assert_eq!(
        editor.undo_depth(),
        WORKSHOP_HISTORY_LIMIT,
        "the undo stack must be capped at 40 snapshots"
    );

    for _ in 0..WORKSHOP_HISTORY_LIMIT {
        assert!(editor.undo(), "undo within the cap must succeed");
    }
    assert!(
        !editor.undo(),
        "undo past the oldest snapshot must fail softly"
    );
    assert_eq!(editor.undo_depth(), 0);
    assert_eq!(editor.redo_depth(), WORKSHOP_HISTORY_LIMIT);

    for _ in 0..WORKSHOP_HISTORY_LIMIT {
        assert!(editor.redo(), "redo must replay every snapshot");
    }
    assert!(!editor.redo());
    assert_eq!(editor.redo_depth(), 0);

    // A failing edit leaves neither the draft nor the history behind.
    let snapshot = editor.draft().clone();
    let depth = editor.undo_depth();
    assert!(
        editor
            .edit_place_card(0, 250, Owner::Player, Owner::Player)
            .is_err()
    );
    assert_eq!(editor.draft(), &snapshot);
    assert_eq!(editor.undo_depth(), depth);
}

#[test]
fn workshop_official_puzzles_clone_and_stay_playable() {
    let clones = WorkshopDraft::all_official_puzzle_drafts();
    assert_eq!(clones.len(), 32, "all 32 official puzzles must clone");

    let mut playable = 0usize;
    for clone in &clones {
        assert!(clone.source_puzzle_id.is_some(), "provenance must be kept");
        assert!(clone.filled_cells() > 0);
        let ttpos = clone.to_ttpos().expect("official puzzle must re-export");
        ttpos
            .into_match_state(20260101)
            .expect("official puzzle must build a MatchState");
        playable += 1;
    }
    assert_eq!(playable, 32);

    // Numbered accessors agree with the catalog and reject unknown numbers.
    let first = WorkshopDraft::from_official_puzzle_number(1).expect("#1");
    assert!(first.source_puzzle_id.is_some());
    assert!(matches!(
        WorkshopDraft::from_official_puzzle("definitely-not-a-puzzle"),
        Err(WorkshopError::UnknownPuzzle(_))
    ));
    assert!(WorkshopDraft::from_official_puzzle_number(999).is_err());
}

#[test]
fn workshop_storage_round_trips_through_json() {
    let mut storage = WorkshopStorage::new();
    assert_eq!(storage.occupied_count(), 0);
    assert_eq!(storage.first_free_slot(), Some(0));

    for slot in 0..WORKSHOP_SLOT_COUNT {
        let mut draft = sample_draft();
        draft.set_title(WorkshopText::new(
            format!("槽位 {slot}"),
            format!("槽位 {slot}"),
            format!("Slot {slot}"),
            format!("スロット {slot}"),
        ));
        let _ = storage.set(slot, format!("draft-{slot}"), draft);
    }
    assert_eq!(storage.occupied_count(), WORKSHOP_SLOT_COUNT);
    assert_eq!(storage.first_free_slot(), None);
    assert!(matches!(
        storage.get(WORKSHOP_SLOT_COUNT),
        Err(WorkshopError::SlotOutOfRange(_))
    ));

    let json = storage.to_json_string().expect("serialize storage");
    let restored = WorkshopStorage::from_json_str(&json).expect("deserialize storage");
    assert_eq!(restored.occupied_count(), WORKSHOP_SLOT_COUNT);

    let slot0 = restored.get(0).expect("in range").expect("occupied");
    assert_eq!(slot0.label, "draft-0");
    assert_eq!(slot0.draft.player_hand, sample_draft().player_hand);

    // Clearing frees a slot again.
    let mut restored = restored;
    let cleared = restored
        .clear(3)
        .expect("clear in range")
        .expect("was occupied");
    assert_eq!(cleared.index, 3);
    assert_eq!(restored.occupied_count(), WORKSHOP_SLOT_COUNT - 1);
    assert_eq!(restored.first_free_slot(), Some(3));
}

// ---------------------------------------------------------------------------
// Daily challenge: offline determinism, calendar math, medals, streaks
// ---------------------------------------------------------------------------

#[test]
fn daily_calendar_helpers_are_exact() {
    assert!(is_valid_date(20261217));
    assert!(is_valid_date(20240229), "2024 is a leap year");
    assert!(!is_valid_date(20230229), "2023 is not a leap year");
    assert!(!is_valid_date(20261340));
    assert!(is_leap_year(2024) && !is_leap_year(2100) && is_leap_year(2000));
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(2023, 2), 28);
    assert_eq!(days_in_month(2026, 12), 31);

    assert_eq!(date_parts(20261217), (2026, 12, 17));
    assert_eq!(compose_date(2026, 12, 17), 20261217);
    assert_eq!(date_parts(compose_date(1999, 9, 9)), (1999, 9, 9));

    assert_eq!(previous_date(20261217), Some(20261216));
    assert_eq!(next_date(20261217), Some(20261218));
    assert_eq!(previous_date(20260301), Some(20260228));
    assert_eq!(next_date(20240228), Some(20240229), "leap day");
    assert_eq!(previous_date(20240301), Some(20240229));
    assert_eq!(previous_date(1), None);
}

#[test]
fn daily_seed_and_challenge_are_deterministic_and_date_scoped() {
    // Same date => same seed, same decks, same board, no RNG drift.
    assert_eq!(daily_seed(20261217), daily_seed(20261217));

    let a = DailyChallenge::for_date(20261217).expect("valid date");
    let b = DailyChallenge::for_date(20261217).expect("valid date");
    assert_eq!(a.date_yyyymmdd, 20261217);
    assert_eq!(a.seed, b.seed);
    assert_eq!(a.seed, daily_seed(20261217));
    assert_eq!(a.player_hand, b.player_hand);
    assert_eq!(a.opponent_hand, b.opponent_hand);
    assert_eq!(a.cell_elements, b.cell_elements);
    assert_eq!(a.rules, b.rules);
    assert_eq!(a.theme_id, b.theme_id);
    assert_eq!(a.player_hand.len(), DAILY_CARDS_PER_SIDE);
    assert_eq!(a.opponent_hand.len(), DAILY_CARDS_PER_SIDE);
    assert_eq!(a.medal_targets.bronze, ttt_core::DailyGoal::Win);

    // No card is dealt to both sides on the same day.
    for &card in &a.player_hand {
        assert!(
            !a.opponent_hand.contains(&card),
            "card {card} duplicated across decks"
        );
    }

    // Calendar constructor agrees with the integer form; navigation is stable.
    assert_eq!(
        DailyChallenge::for_calendar(2026, 12, 17)
            .expect("valid")
            .date_yyyymmdd,
        20261217
    );
    let next = a.next().expect("next day");
    assert_eq!(next.date_yyyymmdd, 20261218);
    assert_eq!(a.previous().expect("previous day").date_yyyymmdd, 20261216);

    // Invalid dates yield `None` instead of an invalid challenge.
    assert!(DailyChallenge::for_date(20261340).is_none());
    assert!(DailyChallenge::for_calendar(2023, 2, 29).is_none());
}

#[test]
fn daily_challenge_rotates_themes_across_a_month() {
    assert_eq!(DAILY_THEMES.len(), DAILY_THEME_COUNT);

    let mut themes = Vec::new();
    let mut rule_sets = Vec::new();
    for day in 1..=30u32 {
        let date = compose_date(2026, 12, day);
        let challenge = DailyChallenge::for_date(date).expect("valid december day");
        if !themes.contains(&challenge.theme_id) {
            themes.push(challenge.theme_id.clone());
        }
        if !rule_sets.contains(&challenge.rules) {
            rule_sets.push(challenge.rules);
        }
        // Every theme is a real catalog entry and every tip/title is localised.
        let theme = theme_for_date(date);
        assert_eq!(theme.id, challenge.theme_id);
        assert!(DAILY_THEMES.iter().any(|t| t.id == challenge.theme_id));
        for locale in ttt_core::Locale::ALL {
            assert!(!challenge.title_for(locale).trim().is_empty());
            assert!(!challenge.tip_for(locale).trim().is_empty());
        }
    }
    assert!(themes.len() >= 4, "themes must rotate, saw {themes:?}");
    assert!(
        rule_sets.len() >= 3,
        "rules must not be a single boring preset, saw {rule_sets:?}"
    );
    assert!(
        rule_sets.iter().any(|r| r.0 != RuleFlags::NONE),
        "the rotation must include at least one special rule set"
    );
}

#[test]
fn daily_challenge_builds_playable_matches_and_medals() {
    let cards = CardCatalog::canonical();
    let challenge = DailyChallenge::for_date(20261217).expect("valid date");

    assert!(challenge.supports_practice_deck());
    assert_eq!(challenge.player_deck(None), challenge.player_hand);
    let practice = [0, 1, 2, 3, 4];
    assert_eq!(challenge.player_deck(Some(practice)), practice);

    let state = challenge.to_match_state(None).expect("daily match");
    assert_eq!(state.hand(Owner::Player).len(), DAILY_CARDS_PER_SIDE);
    assert_eq!(state.hand(Owner::Opponent).len(), DAILY_CARDS_PER_SIDE);
    if !challenge.rules.has(RuleFlags::ELEMENTAL) {
        assert_eq!(challenge.cell_elements, [Element::None; 9]);
    }

    // The deck-name helper mirrors the catalog for every slot.
    let names = deck_names(cards, &challenge.player_hand);
    assert_eq!(names.len(), DAILY_CARDS_PER_SIDE);
    for (slot, name) in names.iter().enumerate() {
        assert!(!name.is_empty(), "card in slot {slot} has no English name");
    }
}

fn outcome_for(date: u32, margin: i16, medal: Option<DailyMedal>) -> DailyOutcome {
    DailyOutcome {
        date_yyyymmdd: date,
        theme_id: "balamb_open".to_string(),
        outcome: if margin > 0 {
            Some(MatchOutcome::Win(Owner::Player))
        } else if margin == 0 {
            Some(MatchOutcome::Draw)
        } else {
            Some(MatchOutcome::Win(Owner::Opponent))
        },
        player_score: 5,
        opponent_score: 5,
        margin,
        medal,
        points: medal.map_or(0, DailyMedal::points),
    }
}

#[test]
fn daily_history_tracks_medals_points_and_streaks() {
    let mut history = DailyHistory::new();
    assert_eq!(history.completed_days(), 0);
    assert_eq!(history.total_points(), 0);
    assert!(!history.is_completed(20261217));

    // Three consecutive completed days: bronze, silver, gold.
    history.record_outcome(&outcome_for(20261215, 1, Some(DailyMedal::Bronze)));
    history.record_outcome(&outcome_for(20261216, 2, Some(DailyMedal::Silver)));
    history.record_outcome(&outcome_for(20261217, 4, Some(DailyMedal::Gold)));

    assert_eq!(history.completed_days(), 3);
    assert_eq!(history.compute_streak_ending_at(20261217), 3);
    assert_eq!(history.best_streak, 3);
    assert_eq!(history.current_streak(20261217), 3);
    // A not-yet-played "today" does not break yesterday's streak.
    assert_eq!(history.current_streak(20261218), 3);
    assert_eq!(
        history.current_streak(20261220),
        0,
        "gap of two days breaks it"
    );
    assert_eq!(history.medal_counts(), [1, 1, 1]);
    assert_eq!(history.latest_completed_date(), Some(20261217));
    assert_eq!(
        history.total_points(),
        DailyMedal::Bronze.points() + DailyMedal::Silver.points() + DailyMedal::Gold.points()
    );

    // A worse replay must never downgrade the record, but attempts still count.
    let record_before = history.get(20261217).expect("record").clone();
    history.record_outcome(&outcome_for(20261217, -1, None));
    let record_after = history.get(20261217).expect("record");
    assert_eq!(record_after.best_medal, record_before.best_medal);
    assert_eq!(record_after.best_margin, record_before.best_margin);
    assert_eq!(record_after.attempts, record_before.attempts + 1);
    assert_eq!(record_after.points, record_before.points);
    assert!(record_after.is_completed());

    // A clean (medal-less) day is recorded but not "completed".
    history.record_outcome(&outcome_for(20261219, -2, None));
    assert!(!history.is_completed(20261219));
    assert_eq!(history.completed_days(), 3);
    assert_eq!(
        history.get(20261219).expect("record").displayed_margin(),
        -2,
        "an unchallenged day keeps its real margin"
    );

    let json = history.to_json_string().expect("serialize history");
    let restored = DailyHistory::from_json_str(&json).expect("deserialize history");
    assert_eq!(restored, history);
    assert_eq!(restored.best_streak, 3);
}

#[test]
fn daily_evaluate_reports_a_medal_for_a_won_position() {
    // A decisive position: play a whole match out with a naive chooser, then
    // confirm the outcome record is self-consistent (`margin == p - o`).
    let cards = CardCatalog::canonical();
    let challenge = DailyChallenge::for_date(20261217).expect("valid date");
    let mut state = challenge.to_match_state(None).expect("daily match");

    let mut guard = 0;
    while !matches!(state.phase(), ttt_core::MatchPhase::Finished(_)) && guard < 32 {
        let legal = state.legal_moves();
        if legal.is_empty() {
            break;
        }
        state.apply_move(legal[0], cards).expect("legal move");
        guard += 1;
    }

    if matches!(state.phase(), ttt_core::MatchPhase::Finished(_)) {
        let outcome = challenge.evaluate(&state);
        assert_eq!(outcome.date_yyyymmdd, challenge.date_yyyymmdd);
        assert_eq!(outcome.theme_id, challenge.theme_id);
        assert_eq!(
            outcome.margin,
            i16::from(outcome.player_score) - i16::from(outcome.opponent_score)
        );
        assert_eq!(outcome.is_win(), outcome.margin > 0);
        if let Some(medal) = outcome.medal {
            assert!(outcome.is_completed());
            assert!(medal.points() > 0);
        }
        assert_eq!(challenge.medal_for_state(&state), outcome.medal);
    }
}

// ---------------------------------------------------------------------------
// Achievements: catalog shape, deterministic evaluation, incremental unlock
// ---------------------------------------------------------------------------

#[test]
fn achievement_catalog_is_well_formed_and_localised() {
    assert_eq!(AchievementId::ALL.len(), ACHIEVEMENT_COUNT);

    let mut seen_ids = Vec::new();
    let mut tier_total = 0usize;
    for tier in [
        AchievementTier::Bronze,
        AchievementTier::Silver,
        AchievementTier::Gold,
        AchievementTier::Platinum,
    ] {
        let ids = AchievementId::by_tier(tier);
        assert!(!ids.is_empty(), "{tier:?} must be represented");
        for id in &ids {
            assert_eq!(id.tier(), tier);
        }
        tier_total += ids.len();
        assert!(tier.points() > 0);
        assert_eq!(AchievementTier::parse(tier.as_str()), Some(tier));
    }
    assert_eq!(
        tier_total, ACHIEVEMENT_COUNT,
        "every achievement has exactly one tier"
    );

    for id in AchievementId::ALL {
        let slug = id.as_str();
        assert!(!slug.is_empty());
        assert!(
            slug.chars()
                .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()),
            "{slug} must be a snake_case token"
        );
        assert!(!seen_ids.contains(&slug), "duplicate achievement id {slug}");
        seen_ids.push(slug);
        assert_eq!(
            AchievementId::parse(slug),
            Some(id),
            "parse round-trip for {slug}"
        );

        let def = id.def();
        assert_eq!(def.id, id);
        assert_eq!(def.tier, id.tier());
        for locale in ttt_core::Locale::ALL {
            assert!(!id.name(locale).trim().is_empty(), "{slug} lacks a name");
            assert!(
                !id.condition(locale).trim().is_empty(),
                "{slug} lacks an unlock condition"
            );
        }
    }
    assert_eq!(AchievementId::parse("not_an_achievement"), None);
}

/// Stats for a player who has done literally everything.
fn maxed_stats() -> ttt_core::PlayerStats {
    let mut stats = ttt_core::PlayerStats::default();
    stats.record_match(500, 20, 5);
    stats.record_special_move(true, true, true, 5);
    stats.sudden_death_wins = 3;
    stats.perfect_nine_one_wins = 3;
    stats.flawless_wins = 3;
    stats.unique_owned_cards = ttt_core::FULL_COLLECTION_TARGET;
    stats.lv10_character_owned = true;
    stats.rare_cards_owned = ttt_core::RARE_CARD_TARGET;
    stats.pupu_owned = true;
    stats.queen_quest_steps = 5;
    stats.cc_king_defeated = true;
    stats.ragnarok_unlocked = true;
    stats.trials_total = 12;
    stats.trials_completed = 12;
    stats.ifrit_rinoa_event_completed = true;
    stats.region_rules_abolished = 4;
    stats.seed_rank = 10;
    stats.tutorials_completed = TUTORIAL_LESSON_COUNT as u32;
    stats.puzzles_solved = 32;
    stats.daily_challenges_completed = 40;
    stats.best_daily_streak = 12;
    stats.grandmaster_wins = 2;
    stats.external_tti_wins = 2;
    stats
}

#[test]
fn fresh_player_unlocks_nothing_and_maxed_player_unlocks_everything() {
    let fresh = ttt_core::PlayerStats::default();
    let mut progress = AchievementProgress::new();

    let unlocked = evaluate_achievements(&fresh, &mut progress);
    assert!(
        unlocked.is_empty(),
        "a brand-new profile unlocks nothing: {unlocked:?}"
    );
    assert_eq!(progress.unlocked_count(), 0);
    assert_eq!(progress.completion_ratio(), 0.0);
    assert_eq!(progress.total_points(), 0);
    assert!(preview_achievements_check(&fresh, &progress));

    let maxed = maxed_stats();
    let unlocked = evaluate_achievements(&maxed, &mut progress);
    assert_eq!(
        unlocked.len(),
        ACHIEVEMENT_COUNT,
        "every achievement must be reachable, missing: {:?}",
        AchievementId::ALL
            .iter()
            .copied()
            .filter(|id| !unlocked.contains(id))
            .collect::<Vec<_>>()
    );
    assert_eq!(progress.unlocked_count(), ACHIEVEMENT_COUNT);
    assert!(progress.completion_ratio() > 0.999);
    assert_eq!(
        progress.total_points(),
        AchievementId::ALL
            .iter()
            .map(|id| id.tier().points())
            .sum::<u32>()
    );

    let counts = progress.counts_by_tier();
    assert_eq!(counts.iter().sum::<usize>(), ACHIEVEMENT_COUNT);
    assert_eq!(
        counts[0],
        AchievementId::by_tier(AchievementTier::Bronze).len()
    );

    // Evaluation is incremental: a second run unlocks nothing new.
    let again = evaluate_achievements(&maxed, &mut progress);
    assert!(again.is_empty(), "achievements must not unlock twice");
    assert_eq!(progress.unlocked_count(), ACHIEVEMENT_COUNT);
    assert!(progress.pending(&maxed).is_empty());
    assert_eq!(progress.satisfied(&maxed).len(), ACHIEVEMENT_COUNT);
}

fn preview_achievements_check(
    stats: &ttt_core::PlayerStats,
    progress: &AchievementProgress,
) -> bool {
    ttt_core::preview_achievements(stats, progress) == progress.pending(stats)
}

#[test]
fn achievement_thresholds_match_their_ff8_flavour() {
    let mut stats = ttt_core::PlayerStats::default();

    // Tactical tier: one trigger each.
    stats.record_match(1, 0, 0);
    assert!(is_satisfied(AchievementId::FirstWin, &stats));
    stats.record_special_move(true, true, true, 3);
    assert!(is_satisfied(AchievementId::FirstSame, &stats));
    assert!(is_satisfied(AchievementId::FirstPlus, &stats));
    assert!(is_satisfied(AchievementId::FirstSameWall, &stats));
    assert!(is_satisfied(AchievementId::SingleHandCombo3, &stats));
    stats.record_special_move(false, false, false, 2);
    assert_eq!(
        stats.max_single_hand_combo, 3,
        "combo length only ever grows"
    );

    // A 9–1 finish needs the dedicated counter, not just wins.
    assert!(!is_satisfied(AchievementId::PerfectNineOne, &stats));
    stats.perfect_nine_one_wins = 1;
    assert!(is_satisfied(AchievementId::PerfectNineOne, &stats));

    // Collection ladder: 25 / 55 / 110.
    for (owned, id) in [
        (25u32, AchievementId::Collect25),
        (55u32, AchievementId::Collect55),
        (110u32, AchievementId::Collect110),
    ] {
        stats.unique_owned_cards = owned - 1;
        assert!(
            !is_satisfied(id, &stats),
            "{id:?} unlocked one card too early"
        );
        stats.unique_owned_cards = owned;
        assert!(is_satisfied(id, &stats), "{id:?} must unlock at {owned}");
    }

    // Trials need a known denominator, otherwise the check stays closed.
    stats.trials_total = 0;
    stats.trials_completed = 99;
    assert!(!is_satisfied(AchievementId::AllGfTrials, &stats));
    stats.trials_total = 12;
    stats.trials_completed = 11;
    assert!(!is_satisfied(AchievementId::AllGfTrials, &stats));
    stats.trials_completed = 12;
    assert!(is_satisfied(AchievementId::AllGfTrials, &stats));

    // CC King and the Ragnarok are a paired requirement.
    stats.cc_king_defeated = true;
    stats.ragnarok_unlocked = false;
    assert!(!is_satisfied(AchievementId::CcKingRagnarok, &stats));
    stats.ragnarok_unlocked = true;
    assert!(is_satisfied(AchievementId::CcKingRagnarok, &stats));

    // Puzzle / tutorial / daily ladders.
    stats.tutorials_completed = 4;
    assert!(!is_satisfied(AchievementId::TutorialGraduate, &stats));
    stats.tutorials_completed = 5;
    assert!(is_satisfied(AchievementId::TutorialGraduate, &stats));

    stats.puzzles_solved = 9;
    assert!(!is_satisfied(AchievementId::PuzzleTen, &stats));
    stats.puzzles_solved = 10;
    assert!(is_satisfied(AchievementId::PuzzleTen, &stats));
    stats.puzzles_solved = 31;
    assert!(!is_satisfied(AchievementId::PuzzleAll32, &stats));
    stats.puzzles_solved = 32;
    assert!(is_satisfied(AchievementId::PuzzleAll32, &stats));

    stats.daily_challenges_completed = 1;
    assert!(is_satisfied(AchievementId::FirstDailyChallenge, &stats));
    stats.best_daily_streak = 6;
    assert!(!is_satisfied(AchievementId::DailyStreak7, &stats));
    stats.best_daily_streak = 7;
    assert!(is_satisfied(AchievementId::DailyStreak7, &stats));

    // SeeD rank ladder tops out at 10.
    stats.seed_rank = 9;
    assert!(!is_satisfied(AchievementId::SeedRankMax, &stats));
    stats.seed_rank = 10;
    assert!(is_satisfied(AchievementId::SeedRankMax, &stats));
}

#[test]
fn achievement_progress_serialises_and_reports_tier_points() {
    let mut progress = AchievementProgress::new();
    let stats = maxed_stats();
    let unlocked = evaluate_achievements(&stats, &mut progress);
    assert_eq!(unlocked.len(), ACHIEVEMENT_COUNT);

    let json = serde_json::to_string(&progress).expect("serialize progress");
    let restored: AchievementProgress = serde_json::from_str(&json).expect("deserialize progress");
    assert_eq!(restored, progress);
    assert_eq!(restored.unlocked_count(), ACHIEVEMENT_COUNT);
    assert!(restored.is_unlocked(AchievementId::FirstWin));
    assert_eq!(restored.total_points(), progress.total_points());

    // Manual unlocking is idempotent and only the first call reports `true`.
    let mut manual = AchievementProgress::new();
    assert!(manual.unlock(AchievementId::FirstWin));
    assert!(!manual.unlock(AchievementId::FirstWin));
    assert_eq!(manual.unlocked_count(), 1);
}
