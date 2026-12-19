// SPDX-License-Identifier: GPL-3.0-only

use serde_json::json;
use ttt_core::{
    CardCatalog, CardRanks, Element, I18nTable, Locale, MatchConfig, MatchError, MatchOutcome,
    MatchPhase, MatchState, MoveAction, Owner, ReplayRecord, RoundOutcome, RuleFlags,
    SUDDEN_DEATH_DRAW_OFFER_THRESHOLD, TTPos, TradeRule, resolve_trade,
};

fn draw_match() -> (MatchState, CardCatalog) {
    let mut catalog = CardCatalog::synthetic_test_catalog();
    for id in 0..10 {
        catalog.set_card_stats(id, CardRanks::new(5, 5, 5, 5), Element::None);
    }
    for id in [0, 5] {
        catalog.set_card_stats(id, CardRanks::new(6, 5, 5, 5), Element::None);
    }
    let state = MatchState::new(
        MatchConfig {
            first_turn: Some(Owner::Player),
            rules: RuleFlags::from_bits(RuleFlags::SUDDEN_DEATH),
            trade_rule: TradeRule::Direct,
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    (state, catalog)
}

fn play_card(state: &mut MatchState, catalog: &CardCatalog, card_id: u8, cell: u8) {
    let hand_slot = state
        .hand(state.turn())
        .iter()
        .position(|entry| entry.card_id == card_id)
        .unwrap() as u8;
    state
        .apply_move(MoveAction { hand_slot, cell }, catalog)
        .unwrap();
}

fn play_draw_round(state: &mut MatchState, catalog: &CardCatalog) {
    if state.sudden_death_round() == 0 {
        // Each side captures one opposing card, leaving a real Direct-trade exchange.
        for (card, cell) in [
            (1, 0),
            (6, 1),
            (0, 4),
            (5, 3),
            (2, 2),
            (7, 5),
            (3, 6),
            (8, 7),
            (4, 8),
        ] {
            play_card(state, catalog, card, cell);
        }
    } else {
        // Place the two stronger upward edges in the top row so no further flips occur.
        for cell in 0..9 {
            let side = state.turn();
            let card = if cell < 2 {
                if side == Owner::Player { 0 } else { 5 }
            } else {
                state.hand(side)[0].card_id
            };
            play_card(state, catalog, card, cell);
        }
    }
    assert_eq!(state.score(Owner::Player), 5);
    assert_eq!(state.score(Owner::Opponent), 5);
    assert!(matches!(
        state.phase(),
        MatchPhase::SuddenDeathPending { .. }
    ));
}

fn advance_to_round_five(state: &mut MatchState, catalog: &CardCatalog) {
    for round in 0..SUDDEN_DEATH_DRAW_OFFER_THRESHOLD {
        assert_eq!(state.sudden_death_round(), round);
        assert!(!state.can_agree_draw());
        let before = state.clone();
        assert_eq!(
            state.agree_draw(),
            Err(MatchError::DrawAgreementUnavailable)
        );
        assert_eq!(*state, before);
        play_draw_round(state, catalog);
        assert!(!state.can_agree_draw());
        assert_eq!(
            state.agree_draw(),
            Err(MatchError::DrawAgreementUnavailable)
        );
        state.advance_sudden_death().unwrap();
    }
    assert_eq!(state.sudden_death_round(), 5);
    assert!(state.can_agree_draw());
}

fn assert_agreement(state: &mut MatchState, catalog: &CardCatalog, expected_moves: usize) {
    let before_player = state.to_bot_view(Owner::Player);
    let before_opponent = state.to_bot_view(Owner::Opponent);
    assert_eq!(state.agree_draw(), Ok(MatchOutcome::Draw));
    assert_eq!(state.phase(), MatchPhase::Finished(MatchOutcome::Draw));
    assert!(state.is_agreed_draw());
    assert_eq!(
        (state.score(Owner::Player), state.score(Owner::Opponent)),
        (5, 5)
    );
    assert!(state.legal_moves().is_empty());
    assert!(!state.can_agree_draw());
    assert_eq!(
        state.agree_draw(),
        Err(MatchError::DrawAgreementUnavailable)
    );
    assert!(state.advance_sudden_death().is_err());
    assert!(
        state
            .apply_move(
                MoveAction {
                    hand_slot: 0,
                    cell: 0
                },
                catalog
            )
            .is_err()
    );

    // The BotView continues to represent the physical board, including hidden-card isolation.
    for (side, before) in [
        (Owner::Player, before_player),
        (Owner::Opponent, before_opponent),
    ] {
        let view = state.to_bot_view(side);
        assert_eq!(view, before);
        assert_eq!(view.score_player() + view.score_opponent(), 10);
        assert_eq!(view.opp_known_cards.len(), usize::from(view.opp_hand_count));
    }

    let trade = resolve_trade(state, None, catalog).unwrap();
    assert_eq!(trade.rule, TradeRule::Direct);
    assert!(trade.transfers.is_empty());
    let replay = state.export_replay(Some(trade));
    let last = replay.rounds.last().unwrap();
    assert_eq!(last.outcome, RoundOutcome::Draw);
    assert_eq!((last.score_player, last.score_opponent), (5, 5));
    assert_eq!(last.moves.len(), expected_moves);
    let restored = ReplayRecord::from_json_str(&replay.to_json_string().unwrap()).unwrap();
    assert_eq!(restored.verify(catalog).unwrap(), *state);
    let restored_state: MatchState =
        serde_json::from_str(&serde_json::to_string(state).unwrap()).unwrap();
    assert_eq!(restored_state, *state);
    assert!(
        resolve_trade(&restored_state, None, catalog)
            .unwrap()
            .transfers
            .is_empty()
    );
}

#[test]
fn agreement_is_available_after_five_ties_and_records_an_empty_final_round() {
    let (mut state, catalog) = draw_match();
    advance_to_round_five(&mut state, &catalog);
    assert_agreement(&mut state, &catalog, 0);
}

#[test]
fn agreement_mid_round_preserves_position_and_settles_as_five_five() {
    let (mut state, catalog) = draw_match();
    advance_to_round_five(&mut state, &catalog);
    play_card(&mut state, &catalog, 1, 0);
    play_card(&mut state, &catalog, 0, 3);
    assert_ne!(state.score(Owner::Player), 5);
    assert_agreement(&mut state, &catalog, 2);
}

#[test]
fn agreement_is_optional_and_available_during_a_later_pending_round() {
    let (mut state, catalog) = draw_match();
    advance_to_round_five(&mut state, &catalog);
    play_draw_round(&mut state, &catalog);
    assert!(state.can_agree_draw());
    state.advance_sudden_death().unwrap();
    assert_eq!(state.sudden_death_round(), 6);
    play_draw_round(&mut state, &catalog);
    assert!(
        state
            .board()
            .iter()
            .flatten()
            .any(|cell| cell.initial_owner != cell.owner)
    );
    assert_agreement(&mut state, &catalog, 9);
}

#[test]
fn agreement_requires_sudden_death_even_at_a_high_round_number() {
    let pos =
        TTPos::parse(".,.,.,.,.,.,.,.,./......... B 00:ps1:dir 5 0,1,2,3,4 5,6,7,8,9").unwrap();
    let mut state = pos.into_match_state(1).unwrap();
    assert!(!state.can_agree_draw());
    assert_eq!(
        state.agree_draw(),
        Err(MatchError::DrawAgreementUnavailable)
    );
}

#[test]
fn npc_notes_default_to_empty_and_query_all_four_locales() {
    let mut value = serde_json::to_value(I18nTable::canonical()).unwrap();
    value.as_object_mut().unwrap().remove("npc_notes");
    let legacy = I18nTable::from_json_str(&value.to_string()).unwrap();
    assert!(legacy.npc_notes.is_empty());
    assert!(
        !serde_json::to_value(&legacy)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("npc_notes")
    );

    value["npc_notes"] = json!({
        "bg_running_boy": { "zh-Hans": "简体简介", "zh-Hant": "繁體簡介", "en": "English note", "ja": "日本語の紹介" }
    });
    let table = I18nTable::from_json_str(&value.to_string()).unwrap();
    for (locale, expected) in
        Locale::ALL
            .into_iter()
            .zip(["简体简介", "繁體簡介", "English note", "日本語の紹介"])
    {
        assert_eq!(table.npc_note("bg_running_boy", locale), Some(expected));
        assert_eq!(table.npc_note("missing_npc", locale), None);
        assert_eq!(legacy.npc_note("bg_running_boy", locale), None);
    }
}
