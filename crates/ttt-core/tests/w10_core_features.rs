// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeSet;

use ttt_core::{
    AiTier, CaptureCause, CardCatalog, CardChronicle, CardRanks, CareerProfile, ChronicleSort,
    Element, MatchConfig, MatchError, MatchOutcome, MatchState, MoveAction, MovePreview,
    MoveResolution, Mulberry32, NPC_DOLLET_ARTIST_SON, NPC_QUEEN_OF_CARDS, Owner,
    RARE_CARD_TIMELINE_LIMIT, RareCardEventKind, RuleFlags, RuleProfile, TTPos, TournamentEntrant,
    TournamentError, TournamentHistory, TournamentRound, TournamentRunState, TournamentStatus,
    TradeRule, TradeSettlement, TradeTransfer, WorldCatalog, preview_hand_slot_all_cells,
    simulate_move_preview,
};

fn catalog_with(specs: &[(u8, [u8; 4], Element)]) -> CardCatalog {
    let mut catalog = CardCatalog::synthetic_test_catalog();
    for &(id, [up, right, down, left], element) in specs {
        catalog.set_card_stats(id, CardRanks::new(up, right, down, left), element);
    }
    catalog
}

fn assert_preview(preview: &MovePreview, actual: &MoveResolution) {
    assert_eq!(preview.actor, actual.actor);
    assert_eq!(preview.card_id, actual.card_id);
    assert_eq!(preview.cell, actual.cell);
    assert_eq!(preview.element_mod, actual.element_mod);
    assert_eq!(preview.triggered_same, actual.triggered_same);
    assert_eq!(preview.triggered_plus, actual.triggered_plus);
    assert_eq!(preview.same_wall_used, actual.same_wall_used);
    assert_eq!(preview.initial_flips, actual.initial_flips);
    assert_eq!(preview.combo_waves, actual.combo_waves);
    assert_eq!(usize::from(preview.total_flips), actual.total_flips());
    assert_eq!(preview.score_player, actual.score_player);
    assert_eq!(preview.score_opponent, actual.score_opponent);
    assert_eq!(preview.round_outcome, actual.round_outcome);
}

fn preview_and_compare(
    state: &MatchState,
    action: MoveAction,
    catalog: &CardCatalog,
) -> MovePreview {
    let original = state.clone();
    let preview = simulate_move_preview(state, action, catalog).unwrap();
    assert_eq!(*state, original);
    let mut played = original.clone();
    let resolution = played.apply_move(action, catalog).unwrap();
    assert_preview(&preview, &resolution);
    let all = preview_hand_slot_all_cells(state, action.hand_slot, catalog);
    assert_eq!(
        all.iter().map(|p| p.cell).collect::<Vec<_>>(),
        original
            .legal_moves()
            .iter()
            .filter(|mv| mv.hand_slot == action.hand_slot)
            .map(|mv| mv.cell)
            .collect::<Vec<_>>()
    );
    for item in all {
        let mut copy = original.clone();
        let action = MoveAction {
            hand_slot: action.hand_slot,
            cell: item.cell,
        };
        assert_preview(&item, &copy.apply_move(action, catalog).unwrap());
    }
    assert_eq!(*state, original);
    preview
}

#[test]
fn preview_same_plus_elemental_and_errors_in_both_profiles() {
    let catalog = catalog_with(&[
        (0, [5, 1, 5, 3], Element::Fire),
        (1, [1, 1, 5, 1], Element::None),
        (2, [5, 1, 1, 1], Element::None),
        (3, [1, 7, 1, 1], Element::None),
    ]);
    for profile in ["ps1", "mod"] {
        let pos = format!(
            ".,R001,.,R003,.,.,.,B002,./....F.... B 86:{profile}:none 0 0,10,11,12 13,14,15"
        );
        let state = TTPos::parse(&pos).unwrap().into_match_state(42).unwrap();
        let preview = preview_and_compare(
            &state,
            MoveAction {
                hand_slot: 0,
                cell: 4,
            },
            &catalog,
        );
        assert!(preview.triggered_same && preview.triggered_plus);
        assert_eq!(preview.element_mod, 1);
        assert_eq!(
            preview
                .initial_flips
                .iter()
                .map(|flip| flip.cause)
                .collect::<Vec<_>>(),
            vec![CaptureCause::Same, CaptureCause::Plus]
        );
        assert!(matches!(
            simulate_move_preview(
                &state,
                MoveAction {
                    hand_slot: 0,
                    cell: 1
                },
                &catalog
            ),
            Err(MatchError::CellOccupied(1))
        ));
        assert!(matches!(
            simulate_move_preview(
                &state,
                MoveAction {
                    hand_slot: 9,
                    cell: 4
                },
                &catalog
            ),
            Err(MatchError::InvalidHandSlot { .. })
        ));
        assert!(preview_hand_slot_all_cells(&state, 9, &catalog).is_empty());
    }
}

#[test]
fn preview_same_wall_and_profile_differences() {
    let catalog = catalog_with(&[
        (0, [10, 8, 7, 10], Element::None),
        (1, [1, 1, 1, 8], Element::None),
        (2, [4, 1, 1, 1], Element::None),
    ]);
    for profile in ["ps1", "mod"] {
        let pos = format!(
            ".,R001:b,.,R002,.,.,.,.,./......... B 42:{profile}:none 0 0,10,11,12 13,14,15,16"
        );
        let state = TTPos::parse(&pos).unwrap().into_match_state(42).unwrap();
        let preview = preview_and_compare(
            &state,
            MoveAction {
                hand_slot: 0,
                cell: 0,
            },
            &catalog,
        );
        assert!(preview.triggered_same && preview.same_wall_used);
        assert_eq!(preview.total_flips, 2);
        let down = preview
            .initial_flips
            .iter()
            .find(|flip| flip.cell == 3)
            .unwrap();
        assert_eq!(
            down.cause,
            if profile == "ps1" {
                CaptureCause::Same
            } else {
                CaptureCause::Basic
            }
        );
    }
}

fn multiwave_catalog() -> CardCatalog {
    catalog_with(&[
        (0, [1, 5, 5, 1], Element::None),
        (1, [1, 8, 1, 5], Element::None),
        (2, [1, 1, 8, 2], Element::None),
        (3, [5, 1, 8, 1], Element::None),
        (4, [2, 8, 1, 1], Element::None),
        (5, [2, 1, 8, 1], Element::None),
        (6, [1, 8, 1, 2], Element::None),
        (7, [2, 1, 1, 2], Element::None),
    ])
}

fn multiwave_state(profile: &str) -> MatchState {
    let pos = format!(
        ".,R001:b,R002,R003:b,.,R005,R004:b,R006,R007/......... B 02:{profile}:none 0 0,8 9"
    );
    TTPos::parse(&pos).unwrap().into_match_state(42).unwrap()
}

#[test]
fn preview_combo_three_bfs_waves_and_chronicle_capture_sources() {
    let catalog = multiwave_catalog();
    for profile in ["ps1", "mod"] {
        let mut state = multiwave_state(profile);
        let action = MoveAction {
            hand_slot: 0,
            cell: 0,
        };
        let preview = preview_and_compare(&state, action, &catalog);
        assert_eq!(preview.total_flips, 7);
        assert_eq!(
            preview.combo_waves.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![2, 2, 1]
        );
        let before = *state.board();
        let resolution = state.apply_move(action, &catalog).unwrap();
        let mut chronicle = CardChronicle::default();
        chronicle.record_ply_resolution(&resolution, &before);
        assert_eq!(chronicle.card_stats(0).unwrap().captures_made, 2);
        assert_eq!(chronicle.card_stats(0).unwrap().same_triggers, 1);
        assert_eq!(chronicle.card_stats(1).unwrap().captures_made, 1);
        assert_eq!(chronicle.card_stats(3).unwrap().captures_made, 1);
        assert_eq!(
            (1..=7)
                .map(|id| chronicle.card_stats(id).unwrap().times_flipped)
                .sum::<u32>(),
            7
        );
        assert_eq!(
            (0..=7)
                .map(|id| chronicle.card_stats(id).unwrap().captures_made)
                .sum::<u32>(),
            7
        );
    }
}

#[test]
fn tournament_seed_bracket_scout_and_four_round_championship() {
    let catalog = CardCatalog::canonical();
    let world = WorldCatalog::canonical();
    let mut history = TournamentHistory::default();
    let seed = 0xabcdef0123456789;
    let deck = [0, 1, 2, 3, 4];
    let mut run = history.start_run(seed, deck).unwrap();
    let mut same = TournamentRunState::new(seed, deck).unwrap();
    assert_eq!(run.entrants(), same.entrants());
    assert_ne!(
        run.entrants(),
        TournamentRunState::new(seed ^ (1 << 40), deck)
            .unwrap()
            .entrants()
    );
    assert_eq!(run.entrants()[0], TournamentEntrant::Player);
    let npcs = run.entrants()[1..]
        .iter()
        .map(|entrant| {
            let TournamentEntrant::Npc(npc) = entrant else {
                panic!("NPC seat")
            };
            assert!(world.npc(&npc.npc_id).is_some());
            npc.npc_id.as_str()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(npcs.len(), 15);
    assert!(matches!(
        run.current_opponent_scout().unwrap().ai_tier,
        AiTier::Novice | AiTier::Tactician
    ));
    assert_eq!(history.total_runs, 1);
    assert_eq!(history.recent_seed, Some(seed));

    for round in TournamentRound::ALL {
        assert_eq!(run.current_round(), round);
        let scout = run.current_opponent_scout().unwrap();
        assert_eq!(scout, same.current_opponent_scout().unwrap());
        assert_eq!(scout.match_region_id, round.region());
        assert_eq!(
            scout.rules,
            world.region(round.region()).unwrap().initial_rule_flags()
        );
        let state = run.start_match(catalog).unwrap();
        assert_eq!(state, same.start_match(catalog).unwrap());
        assert_eq!(state, run.match_state(catalog).unwrap());
        assert_eq!(state.profile(), RuleProfile::Ps1Canonical);
        assert_eq!(state.rules(), scout.rules);
        assert_eq!(state.trade_rule(), TradeRule::None);
        assert!(state.no_claim());
        let mut actual = state.initial_hand(Owner::Player).to_vec();
        actual.sort_unstable();
        assert_eq!(actual, deck);
        if !scout.rules.has(RuleFlags::OPEN) {
            assert!(
                state
                    .to_bot_view(Owner::Player)
                    .opp_known_cards
                    .iter()
                    .all(Option::is_none)
            );
        }
        assert!(matches!(
            run.start_match(catalog),
            Err(TournamentError::MatchAlreadyStarted)
        ));
        let outcome = MatchOutcome::Win(Owner::Player);
        assert_eq!(
            run.record_player_match_result(outcome).unwrap(),
            same.record_player_match_result(outcome).unwrap()
        );
        assert_eq!(run.bracket(), same.bracket());
        assert_eq!(run.simulated_matches(), same.simulated_matches());
        assert_eq!(run.player_wins(), (round.index() + 1) as u8);
        run = serde_json::from_str(&serde_json::to_string(&run).unwrap()).unwrap();
    }
    assert_eq!(run.status(), TournamentStatus::Champion);
    assert_eq!(run.bracket()[3].matches[0].winner_slot, Some(0));
    assert_eq!(run.simulated_matches().len(), 11);
    for (index, round) in run.bracket().iter().enumerate() {
        assert_eq!(round.matches.len(), 8 >> index);
        for (match_index, game) in round.matches.iter().enumerate() {
            assert!(game.slots.contains(&game.winner_slot));
            if index < 3 {
                assert_eq!(
                    run.bracket()[index + 1].matches[match_index / 2].slots[match_index % 2],
                    game.winner_slot
                );
            }
            if match_index > 0 {
                assert_eq!(game.scores.unwrap().iter().sum::<u8>(), 10);
            }
        }
    }
    assert!(
        run.simulated_matches()
            .iter()
            .all(|game| (6..=9).contains(&game.winner_score)
                && game.winner_score + game.loser_score == 10)
    );
    assert!(run.current_opponent_scout().is_none());
    history.record_finished(&mut run).unwrap();
    assert_eq!(history.championships, 1);
    assert_eq!(history.total_wins, 4);
    assert_eq!(history.best_round, Some(TournamentRound::Final));
    assert!(matches!(
        history.record_finished(&mut run),
        Err(TournamentError::AlreadyRecorded)
    ));
    assert_eq!(
        serde_json::from_str::<TournamentHistory>(&serde_json::to_string(&history).unwrap())
            .unwrap(),
        history
    );
}

#[test]
fn tournament_draw_retry_elimination_and_owned_deck_validation() {
    let catalog = CardCatalog::canonical();
    let career = CareerProfile::default();
    let mut history = TournamentHistory::default();
    assert!(history.start_from_career(9, &career, Some([0; 5])).is_err());
    assert_eq!(history.total_runs, 0);
    let mut run = history.start_from_career(9, &career, None).unwrap();
    assert_eq!(run.player_deck(), &career.active_deck);
    let scout = run.current_opponent_scout().unwrap();
    let first = run.start_match(catalog).unwrap();
    let bracket = run.bracket().clone();
    run.record_player_match_result(MatchOutcome::Draw).unwrap();
    assert_eq!(run.current_round(), TournamentRound::RoundOf16);
    assert_eq!(run.current_opponent_scout().unwrap(), scout);
    assert_eq!(run.bracket(), &bracket);
    assert!(run.simulated_matches().is_empty());
    assert_eq!(run.player_wins(), 0);
    assert!(matches!(
        run.record_player_match_result(MatchOutcome::Draw),
        Err(TournamentError::MatchNotStarted)
    ));
    let second = run.start_match(catalog).unwrap();
    assert_ne!(first.seed(), second.seed());
    run.record_player_match_result(MatchOutcome::Win(Owner::Player))
        .unwrap();
    assert_eq!(run.current_round(), TournamentRound::Quarterfinal);
    run.start_match(catalog).unwrap();
    assert_eq!(
        run.record_player_match_result(MatchOutcome::Win(Owner::Opponent))
            .unwrap(),
        TournamentStatus::Eliminated
    );
    assert_eq!(run.current_round(), TournamentRound::Quarterfinal);
    assert_eq!(run.player_wins(), 1);
    assert_eq!(run.simulated_matches().len(), 10);
    assert!(run.current_opponent_scout().is_none());
    assert!(run.start_match(catalog).is_err());
    history.record_finished(&mut run).unwrap();
    assert_eq!(history.total_wins, 1);
    assert_eq!(history.best_round, Some(TournamentRound::Quarterfinal));
    assert_eq!(history.championships, 0);
}

#[test]
fn chronicle_replay_and_incremental_accounting_identical_and_atomic() {
    let mut catalog = CardCatalog::synthetic_test_catalog();
    for id in 0..10 {
        catalog.set_card_stats(id, CardRanks::new(1, 1, 1, 1), Element::None);
    }
    catalog.set_card_stats(0, CardRanks::new(10, 10, 10, 10), Element::None);
    let mut state = MatchState::new(
        MatchConfig {
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 0, 1, 2, 3],
        [4, 5, 6, 7, 8],
    )
    .unwrap();
    let mut incremental = CardChronicle::default();
    for cell in 0..9 {
        let before = *state.board();
        let resolution = state
            .apply_move(MoveAction { hand_slot: 0, cell }, &catalog)
            .unwrap();
        incremental.record_ply_resolution(&resolution, &before);
    }
    let outcome = state.match_outcome().unwrap();
    assert_eq!(outcome, MatchOutcome::Win(Owner::Player));
    incremental.record_match_summary(outcome);
    let replay = state.export_replay(None);
    let mut imported = CardChronicle::default();
    imported.record_replay(&replay, &catalog).unwrap();
    assert_eq!(imported, incremental);
    imported.record_replay(&replay, &catalog).unwrap();
    let zero = imported.card_stats(0).unwrap();
    assert_eq!(
        (
            zero.times_played,
            zero.matches_won_with,
            zero.captures_made,
            zero.win_rate_pct()
        ),
        (4, 2, 2, Some(100.0))
    );
    assert_eq!(imported.card_stats(4).unwrap().times_flipped, 2);
    assert_eq!(imported.card_stats(4).unwrap().matches_lost_with, 2);
    assert_eq!(imported.card_stats(4).unwrap().win_rate_pct(), Some(0.0));
    assert_eq!(imported.card_stats(109).unwrap().win_rate_pct(), None);
    assert_eq!(imported.sorted_cards(ChronicleSort::TimesPlayed)[0].0, 0);
    assert_eq!(imported.sorted_cards(ChronicleSort::CapturesMade)[0].0, 0);
    assert_eq!(imported.sorted_cards(ChronicleSort::WinRate)[0].0, 0);
    assert_eq!(imported.sorted_cards(ChronicleSort::WinRate)[109].0, 109);
    assert_eq!(
        imported
            .sorted_cards(ChronicleSort::CardId)
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        (0..110).collect::<Vec<_>>()
    );
    let before = imported.clone();
    let mut forged = replay.clone();
    forged.rounds[0].score_player = 9;
    assert!(imported.record_replay(&forged, &catalog).is_err());
    assert_eq!(imported, before);
}

fn transfer(profile: &mut CareerProfile, npc: &str, card: u8, to: Owner, rng: &mut Mulberry32) {
    profile
        .apply_match_result(
            npc,
            MatchOutcome::Win(to),
            &TradeSettlement {
                rule: TradeRule::One,
                no_claim: false,
                transfers: vec![TradeTransfer {
                    card_id: card,
                    from: to.flip(),
                    to,
                }],
            },
            false,
            WorldCatalog::canonical(),
            rng,
        )
        .unwrap();
}

#[test]
fn career_rare_transfers_and_trial_rewards_record_actual_timeline() {
    let mut career = CareerProfile::default();
    let mut rng = Mulberry32::new(42);
    let npc = "bg_running_boy";
    transfer(&mut career, npc, 80, Owner::Player, &mut rng);
    transfer(&mut career, npc, 80, Owner::Opponent, &mut rng);
    transfer(&mut career, npc, 80, Owner::Player, &mut rng);
    let queen_region = career.world_rules.queen_location;
    transfer(
        &mut career,
        NPC_QUEEN_OF_CARDS,
        80,
        Owner::Opponent,
        &mut rng,
    );
    transfer(
        &mut career,
        NPC_DOLLET_ARTIST_SON,
        80,
        Owner::Player,
        &mut rng,
    );
    let events: Vec<_> = career.chronicle.rare_events_for(80).collect();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        vec![
            RareCardEventKind::Acquired,
            RareCardEventKind::LostToNpc,
            RareCardEventKind::Recovered,
            RareCardEventKind::GivenToQueen,
            RareCardEventKind::Recovered
        ]
    );
    assert_eq!(events[0].npc_id.as_deref(), Some(npc));
    assert_eq!(events[3].region_id.as_deref(), Some(queen_region.as_str()));
    assert_eq!(events[4].npc_id.as_deref(), Some(NPC_DOLLET_ARTIST_SON));
    assert_eq!(events[4].sequence, 5);
    career
        .complete_trial("trial_fire_cavern", WorldCatalog::canonical())
        .unwrap();
    career
        .complete_trial("trial_fire_cavern", WorldCatalog::canonical())
        .unwrap();
    let trial = career.chronicle.rare_events_for(84).collect::<Vec<_>>();
    assert_eq!(trial.len(), 1);
    assert_eq!(trial[0].kind, RareCardEventKind::Acquired);
    assert!(trial[0].npc_id.is_none());
    assert_eq!(
        CareerProfile::from_json_str(&career.to_json_string().unwrap()).unwrap(),
        career
    );
}

#[test]
fn chronicle_timeline_is_bounded_monotonic_and_legacy_save_defaults() {
    let mut chronicle = CardChronicle::default();
    for sequence in 1..=205 {
        assert_eq!(
            chronicle
                .record_rare_event(47, RareCardEventKind::Acquired, None, None)
                .unwrap(),
            sequence
        );
    }
    assert_eq!(chronicle.rare_events().len(), RARE_CARD_TIMELINE_LIMIT);
    assert_eq!(chronicle.rare_events().front().unwrap().sequence, 6);
    assert_eq!(chronicle.rare_events().back().unwrap().sequence, 205);
    let mut restored: CardChronicle =
        serde_json::from_str(&serde_json::to_string(&chronicle).unwrap()).unwrap();
    assert_eq!(
        restored
            .record_rare_event(109, RareCardEventKind::LostToNpc, None, None)
            .unwrap(),
        206
    );
    assert_eq!(restored.rare_events().front().unwrap().sequence, 7);
    assert!(
        restored
            .record_rare_event(0, RareCardEventKind::Acquired, None, None)
            .is_err()
    );
    let career = CareerProfile::default();
    let mut value = serde_json::to_value(&career).unwrap();
    value.as_object_mut().unwrap().remove("chronicle");
    assert_eq!(
        CareerProfile::from_json_str(&value.to_string()).unwrap(),
        career
    );
}
