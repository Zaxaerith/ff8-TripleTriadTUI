// SPDX-License-Identifier: GPL-3.0-only
//! Tests for `BotView` zero-leak isolation, `TTPos` bidirectional serialization,
//! `ReplayRecord` deterministic verification, `CardCatalog` Contract 6 validation,
//! `Mulberry32` determinism, and frozen Wave 1 exports.

use ttt_core::{
    CARD_COUNT, CardCatalog, CardCatalogError, CardCategory, CardDef, CardId, CardRanks, CellIdx,
    Dir, Element, Locale, MatchConfig, MatchOutcome, MatchState, MoveAction, Mulberry32,
    OpponentPoolPrior, Owner, PUPU_CARD_ID, ReplayRecord, RoundOutcome, RuleFlags, RuleProfile,
    TTPos, TTPosError, TTPosHandCard, TradeRule, pick4, resolve_trade,
};

// ============================================================================
// Contract 3: BotView strict information isolation (anti-cheat tests)
// ============================================================================

#[test]
fn bot_view_non_open_round0_hides_all_opponent_cards() {
    let state = MatchState::new(
        MatchConfig {
            seed: 42,
            rules: RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::PLUS),
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [84, 99, 100, 107, 109],
    )
    .unwrap();

    let p_view = state.to_bot_view(Owner::Player);
    assert_eq!(p_view.my_hand, vec![0, 1, 2, 3, 4]);
    assert_eq!(p_view.opp_hand_count, 5);
    assert_eq!(p_view.opp_known_cards, vec![None, None, None, None, None]);
    assert!(!p_view.is_open());
    assert!(!p_view.is_perfect_information());

    let o_view = state.to_bot_view(Owner::Opponent);
    assert_eq!(o_view.my_hand, vec![84, 99, 100, 107, 109]);
    assert_eq!(o_view.opp_hand_count, 5);
    assert_eq!(o_view.opp_known_cards, vec![None, None, None, None, None]);
}

#[test]
fn bot_view_mutating_hidden_opponent_hand_and_rng_seed_is_bitwise_identical() {
    let fixed_elements = [
        Element::None,
        Element::Fire,
        Element::None,
        Element::Ice,
        Element::None,
        Element::None,
        Element::Thunder,
        Element::None,
        Element::None,
    ];
    let prior = Some(OpponentPoolPrior {
        allowed_levels: vec![1, 2, 3],
        possible_rare_cards: vec![80],
    });

    let state_a = MatchState::new(
        MatchConfig {
            seed: 111_111,
            rules: RuleFlags::from_bits(RuleFlags::ELEMENTAL | RuleFlags::SAME),
            first_turn: Some(Owner::Player),
            custom_initial_elements: Some(fixed_elements),
            opponent_pool_prior: prior.clone(),
            ..MatchConfig::default()
        },
        [0, 12, 36, 84, 109],
        [1, 2, 3, 4, 5],
    )
    .unwrap();

    let state_b = MatchState::new(
        MatchConfig {
            seed: 999_999,
            rules: RuleFlags::from_bits(RuleFlags::ELEMENTAL | RuleFlags::SAME),
            first_turn: Some(Owner::Player),
            custom_initial_elements: Some(fixed_elements),
            opponent_pool_prior: prior,
            ..MatchConfig::default()
        },
        [0, 12, 36, 84, 109],
        [77, 88, 99, 107, 108], // Completely different hidden opponent hand!
    )
    .unwrap();

    let view_a = state_a.to_bot_view(Owner::Player);
    let view_b = state_b.to_bot_view(Owner::Player);
    assert_eq!(view_a, view_b);

    let bytes_a = serde_json::to_vec(&view_a).unwrap();
    let bytes_b = serde_json::to_vec(&view_b).unwrap();
    assert_eq!(
        bytes_a, bytes_b,
        "BotView JSON bytes must be bitwise identical when hidden opponent cards & seed change"
    );
    assert_eq!(view_a.to_ttpos().to_string(), view_b.to_ttpos().to_string());
}

#[test]
fn bot_view_open_rule_reveals_all_opponent_cards() {
    let state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [84, 99, 100, 107, 109],
    )
    .unwrap();

    let view = state.to_bot_view(Owner::Player);
    assert!(view.is_open());
    assert!(view.is_perfect_information());
    assert_eq!(
        view.opp_known_cards,
        vec![Some(84), Some(99), Some(100), Some(107), Some(109)]
    );
}

#[test]
fn bot_view_sudden_death_non_open_reveals_board_cards_but_hides_unplayed_tenth_card() {
    let mut cat = CardCatalog::synthetic_test_catalog();
    for id in [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 108] {
        cat.set_card_stats(id, CardRanks::new(5, 5, 5, 5), Element::None);
    }

    let play_to_sd = |tenth_card: CardId| -> MatchState {
        let mut s = MatchState::new(
            MatchConfig {
                seed: 7,
                rules: RuleFlags::from_bits(RuleFlags::SUDDEN_DEATH), // Non-Open!
                first_turn: Some(Owner::Player),
                ..MatchConfig::default()
            },
            [0, 1, 2, 3, 4],
            [5, 6, 7, 8, tenth_card],
        )
        .unwrap();
        for cell in 0..9u8 {
            s.apply_move(MoveAction { hand_slot: 0, cell }, &cat)
                .unwrap();
        }
        s.advance_sudden_death().unwrap();
        s
    };

    let s1 = play_to_sd(9);
    let s2 = play_to_sd(108);

    // Player saw Opponent's 4 board cards (5, 6, 7, 8) but NEVER saw the unplayed 10th card!
    let v1 = s1.to_bot_view(Owner::Player);
    let v2 = s2.to_bot_view(Owner::Player);
    assert_eq!(
        v1.opp_known_cards,
        vec![Some(5), Some(6), Some(7), Some(8), None]
    );
    assert_eq!(
        serde_json::to_vec(&v1).unwrap(),
        serde_json::to_vec(&v2).unwrap(),
        "unplayed 10th card in non-Open Sudden Death must remain completely hidden"
    );

    // Opponent saw ALL 5 of Player's cards on the board!
    let o_view = s1.to_bot_view(Owner::Opponent);
    assert_eq!(
        o_view.opp_known_cards,
        vec![Some(0), Some(1), Some(2), Some(3), Some(4)]
    );
    assert!(o_view.is_perfect_information());
}

#[test]
fn bot_view_legal_moves_and_scores() {
    let cat = CardCatalog::synthetic_test_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();

    let p_view = state.to_bot_view(Owner::Player);
    let o_view = state.to_bot_view(Owner::Opponent);
    assert_eq!(p_view.legal_moves().len(), 45);
    assert!(o_view.legal_moves().is_empty(), "not Opponent's turn");
    assert_eq!(p_view.score_player(), 5);
    assert_eq!(p_view.score_opponent(), 5);
    assert_eq!(o_view.score_player(), 5);
    assert_eq!(o_view.score_opponent(), 5);

    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 4,
            },
            &cat,
        )
        .unwrap();
    let o_view2 = state.to_bot_view(Owner::Opponent);
    assert_eq!(o_view2.legal_moves().len(), 40);
}

// ============================================================================
// Contract 4: TTPos bidirectional parse & serialize tests
// ============================================================================

#[test]
fn ttpos_parses_contract4_example_verbatim() {
    let raw = ".,B109,.,R084,.,.,.,.,./..F..I... B 87:ps1:one 0 0,12,45,88,109 ?,?,?,?,?";
    let pos = TTPos::parse(raw).expect("Contract 4 example must parse");

    assert_eq!(pos.board[1].unwrap().card_id, 109);
    assert_eq!(pos.board[1].unwrap().owner, Owner::Player);
    assert_eq!(pos.board[3].unwrap().card_id, 84);
    assert_eq!(pos.board[3].unwrap().owner, Owner::Opponent);
    assert_eq!(pos.cell_elements[2], Element::Fire);
    assert_eq!(pos.cell_elements[5], Element::Ice);
    assert_eq!(pos.turn, Owner::Player);
    assert_eq!(
        pos.rules,
        RuleFlags::from_bits(
            RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::PLUS | RuleFlags::ELEMENTAL
        )
    );
    assert_eq!(pos.profile, RuleProfile::Ps1Canonical);
    assert_eq!(pos.trade_rule, TradeRule::One);
    assert_eq!(pos.sudden_death_round, 0);
    assert_eq!(pos.player_hand.len(), 5);
    assert_eq!(pos.opponent_hand, vec![TTPosHandCard::Unknown; 5]);

    assert_eq!(pos.to_string(), raw);
}

#[test]
fn ttpos_roundtrips_all_nine_elements_profiles_and_trade_rules() {
    let raw = ".,.,.,.,.,.,.,.,./.FITEPWAH R df:mod:dir 3 0,47,109 -";
    let pos: TTPos = raw.parse().unwrap();
    assert_eq!(
        pos.cell_elements,
        [
            Element::None,
            Element::Fire,
            Element::Ice,
            Element::Thunder,
            Element::Earth,
            Element::Poison,
            Element::Wind,
            Element::Water,
            Element::Holy,
        ]
    );
    assert_eq!(pos.turn, Owner::Opponent);
    assert_eq!(pos.rules, RuleFlags::from_bits(RuleFlags::VALID_MASK));
    assert_eq!(pos.profile, RuleProfile::ModernStrict);
    assert_eq!(pos.trade_rule, TradeRule::Direct);
    assert_eq!(pos.sudden_death_round, 3);
    assert!(pos.opponent_hand.is_empty());
    assert_eq!(pos.to_string(), raw);

    for (code, expected) in [
        ("none", TradeRule::None),
        ("one", TradeRule::One),
        ("diff", TradeRule::Diff),
        ("dir", TradeRule::Direct),
        ("all", TradeRule::All),
    ] {
        let s = format!(".,.,.,.,.,.,.,.,./......... B 00:ps1:{code} 0 0,1,2,3,4 5,6,7,8,9");
        let parsed = TTPos::parse(&s).unwrap();
        assert_eq!(parsed.trade_rule, expected);
        assert_eq!(parsed.to_string(), s);
    }
}

#[test]
fn ttpos_roundtrips_match_state_including_direct_origin_suffixes() {
    let mut cat = CardCatalog::synthetic_test_catalog();
    cat.set_card_stats(0, CardRanks::new(9, 9, 9, 9), Element::None);
    cat.set_card_stats(5, CardRanks::new(1, 1, 1, 1), Element::None);

    let mut state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::ELEMENTAL),
            profile: RuleProfile::ModernStrict,
            trade_rule: TradeRule::Direct,
            first_turn: Some(Owner::Opponent),
            custom_initial_elements: Some([
                Element::Fire,
                Element::None,
                Element::Water,
                Element::None,
                Element::Holy,
                Element::None,
                Element::None,
                Element::Wind,
                Element::None,
            ]),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();

    // O plays card 5 at cell 1; P plays card 0 at cell 0 -> flips cell 1 (B005:r)!
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 1,
            },
            &cat,
        )
        .unwrap();
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 0,
            },
            &cat,
        )
        .unwrap();

    let ttpos = TTPos::from_match_state(&state);
    let encoded = ttpos.to_string();
    assert!(
        encoded.contains("B005:r"),
        "flipped card must encode original owner suffix :r, got {encoded}"
    );

    let reparsed = TTPos::parse(&encoded).unwrap();
    assert_eq!(reparsed, ttpos);

    let restored = reparsed.into_match_state(99).unwrap();
    assert_eq!(restored.board(), state.board());
    assert_eq!(restored.cell_elements(), state.cell_elements());
    assert_eq!(restored.turn(), state.turn());
    assert_eq!(restored.first_turn(), state.first_turn());
    assert_eq!(restored.ply(), state.ply());
    assert_eq!(restored.rules(), state.rules());
    assert_eq!(restored.profile(), state.profile());
    assert_eq!(restored.trade_rule(), state.trade_rule());
}

#[test]
fn ttpos_roundtrips_bot_view_with_hidden_cards_for_both_sides() {
    let state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::SAME),
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 12, 36, 84, 109],
        [5, 6, 7, 8, 9],
    )
    .unwrap();

    for side in [Owner::Player, Owner::Opponent] {
        let view = state.to_bot_view(side);
        let s = view.to_ttpos().to_string();
        let reparsed = TTPos::parse(&s).unwrap();
        let rebuilt = reparsed.to_bot_view(side).unwrap();
        assert_eq!(rebuilt, view);
    }
}

#[test]
fn ttpos_rejects_malformed_inputs_and_invalid_invariants() {
    // Wrong field count
    assert!(matches!(
        TTPos::parse("only three fields"),
        Err(TTPosError::InvalidFieldCount(3))
    ));
    // Missing '/'
    assert!(matches!(
        TTPos::parse(".,.,.,.,.,.,.,.,.. B 00:ps1:one 0 - -"),
        Err(TTPosError::MissingBoardElementSeparator)
    ));
    // Out-of-range card ID 110
    assert!(matches!(
        TTPos::parse("B110,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 - -"),
        Err(TTPosError::CardIdOutOfRange(110))
    ));
    // Unsupported reserved bit 0x20
    assert!(matches!(
        TTPos::parse(".,.,.,.,.,.,.,.,./......... B 20:ps1:one 0 0,1,2,3,4 5,6,7,8,9"),
        Err(TTPosError::UnsupportedRuleBits(0x20))
    ));
    // Bad element letter 'X'
    assert!(matches!(
        TTPos::parse(".,.,.,.,.,.,.,.,./....X.... B 00:ps1:one 0 0,1,2,3,4 5,6,7,8,9"),
        Err(TTPosError::InvalidElementChar('X'))
    ));
    // Contains '?' rejected by into_match_state
    let hidden =
        TTPos::parse(".,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 0,1,2,3,4 ?,?,?,?,?").unwrap();
    assert_eq!(
        hidden.into_match_state(1).unwrap_err(),
        TTPosError::ContainsUnknownCards
    );
    // Own hand contains '?' rejected by to_bot_view
    assert_eq!(
        hidden.to_bot_view(Owner::Opponent).unwrap_err(),
        TTPosError::OwnHandContainsUnknown(Owner::Opponent)
    );
    // Wrong total card count (9 instead of 10)
    let bad_total =
        TTPos::parse(".,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 0,1,2,3 5,6,7,8,9").unwrap();
    assert_eq!(
        bad_total.into_match_state(1).unwrap_err(),
        TTPosError::InvalidTotalCardCount { total: 9 }
    );
    // Inconsistent turn parity (ply=0 even, but 4 vs 5 + 1 on board -> try ply=1 with 5 vs 4 wrong side)
    let bad_parity =
        TTPos::parse("B000,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 1,2,3,4 5,6,7,8,9").unwrap();
    assert!(matches!(
        bad_parity.into_match_state(1),
        Err(TTPosError::InconsistentTurnParity { .. })
    ));
}

// ============================================================================
// ReplayRecord deterministic replay & tamper detection
// ============================================================================

#[test]
fn replay_verifies_single_round_match_with_rng_coin_toss_and_elemental_json_roundtrip() {
    let cat = CardCatalog::synthetic_test_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            seed: 20260401,
            rules: RuleFlags::from_bits(
                RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::PLUS | RuleFlags::ELEMENTAL,
            ),
            profile: RuleProfile::Ps1Canonical,
            trade_rule: TradeRule::Diff,
            first_turn: None, // Random coin toss from seed!
            ..MatchConfig::default()
        },
        [0, 36, 47, 84, 109],
        [1, 2, 3, 4, 5],
    )
    .unwrap();

    for cell in 0..9u8 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, &cat)
            .unwrap();
    }
    let trade = resolve_trade(&state, None, &cat).unwrap();
    let replay = state.export_replay(Some(trade));
    let json = replay.to_json_string().unwrap();
    let loaded = ReplayRecord::from_json_str(&json).unwrap();
    let replayed = loaded
        .verify(&cat)
        .expect("replay must verify deterministically");

    assert_eq!(replayed.board(), state.board());
    assert_eq!(replayed.cell_elements(), state.cell_elements());
    assert_eq!(replayed.match_outcome(), state.match_outcome());
}

#[test]
fn replay_verifies_multi_round_sudden_death_and_detects_tampering() {
    let mut cat = CardCatalog::synthetic_test_catalog();
    for id in 0..10u8 {
        cat.set_card_stats(id, CardRanks::new(5, 5, 5, 5), Element::None);
    }
    // Card 0 has Fire element so on a Fire tile in Sudden Death it can break the tie!
    cat.set_card_stats(0, CardRanks::new(5, 5, 5, 5), Element::Fire);

    let mut state = MatchState::new(
        MatchConfig {
            seed: 42,
            rules: RuleFlags::from_bits(RuleFlags::SUDDEN_DEATH | RuleFlags::ELEMENTAL),
            trade_rule: TradeRule::Direct,
            first_turn: Some(Owner::Player),
            custom_initial_elements: Some([Element::None; 9]),
            max_sudden_death_rounds: Some(3),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();

    // Round 0: all neutral cells -> guaranteed 5-5 -> Sudden Death!
    for cell in 0..9u8 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, &cat)
            .unwrap();
    }
    assert!(matches!(
        state.export_replay(None).rounds[0].outcome,
        RoundOutcome::SuddenDeathTriggered { next_round: 1 }
    ));

    // Play subsequent Sudden Death rounds until finished.
    while state.match_outcome().is_none() {
        state.advance_sudden_death().unwrap();
        for cell in 0..9u8 {
            state
                .apply_move(MoveAction { hand_slot: 0, cell }, &cat)
                .unwrap();
        }
    }

    let trade = resolve_trade(&state, None, &cat).unwrap();
    let replay = state.export_replay(Some(trade));
    assert!(replay.rounds.len() >= 2);
    let verified = replay.verify(&cat).expect("SD replay must verify");
    assert_eq!(verified.sudden_death_round(), state.sudden_death_round());
    assert_eq!(verified.match_outcome(), state.match_outcome());

    // Tamper 1: alter recorded score
    let mut bad_score = replay.clone();
    bad_score.rounds[0].score_player = 9;
    assert!(bad_score.verify(&cat).is_err());

    // Tamper 2: alter final outcome
    let mut bad_outcome = replay.clone();
    bad_outcome.final_outcome = match bad_outcome.final_outcome {
        Some(MatchOutcome::Draw) => Some(MatchOutcome::Win(Owner::Player)),
        _ => Some(MatchOutcome::Draw),
    };
    assert!(bad_outcome.verify(&cat).is_err());

    // Tamper 3: unsupported schema_version
    let mut bad_ver = replay.clone();
    bad_ver.schema_version = 99;
    assert!(bad_ver.verify(&cat).is_err());
}

// ============================================================================
// CardCatalog Contract 6 validation & Mulberry32 & Frozen Exports
// ============================================================================

#[test]
fn card_catalog_synthetic_roundtrips_json_and_enforces_contract6() {
    let cat = CardCatalog::synthetic_test_catalog();
    assert_eq!(cat.cards().len(), CARD_COUNT);
    assert!(cat.card(PUPU_CARD_ID).excluded_from_npc_tier);
    assert!(cat.card(77).is_rare_singleton);
    assert!(!cat.card(76).is_rare_singleton);
    assert_eq!(cat.card(0).category, CardCategory::Monster);
    assert_eq!(cat.card(55).category, CardCategory::Boss);
    assert_eq!(cat.card(77).category, CardCategory::Gf);
    assert_eq!(cat.card(99).category, CardCategory::Character);

    let json = serde_json::to_string(&cat).unwrap();
    let parsed = CardCatalog::from_json_str(&json).unwrap();
    assert_eq!(parsed, cat);

    // Reject wrong schema_version
    let mut bad = cat.clone();
    bad.schema_version = 2;
    assert!(matches!(
        bad.validate(),
        Err(CardCatalogError::UnsupportedSchemaVersion(2))
    ));

    // Reject PuPu without excluded_from_npc_tier
    let mut bad_pupu = cat.clone();
    bad_pupu.cards[usize::from(PUPU_CARD_ID)].excluded_from_npc_tier = false;
    assert!(matches!(
        bad_pupu.validate(),
        Err(CardCatalogError::PupuNotExcluded)
    ));

    // Reject rank 0 or 11
    let mut bad_rank = cat.clone();
    bad_rank.cards[0].ranks.up = 11;
    assert!(matches!(
        bad_rank.validate(),
        Err(CardCatalogError::InvalidRanks { id: 0, .. })
    ));

    // Reject wrong card count
    let mut short = cat.clone();
    short.cards.pop();
    assert!(matches!(
        short.validate(),
        Err(CardCatalogError::InvalidCardCount(109))
    ));

    // Reject rare card (#77) marked non-rare
    let mut bad_rare = cat.clone();
    bad_rare.cards[77].is_rare_singleton = false;
    assert!(matches!(
        bad_rare.validate(),
        Err(CardCatalogError::InvalidRareFlag { id: 77, .. })
    ));

    // Reject uneven level counts
    let mut bad_levels = cat.clone();
    bad_levels.cards[0].level = 2;
    assert!(matches!(
        bad_levels.validate(),
        Err(CardCatalogError::InvalidLevelCount {
            level: 1,
            count: 10
        })
    ));

    // Reject duplicate element in element_bit_order
    let mut bad_elem = cat.clone();
    bad_elem.element_bit_order[0] = bad_elem.element_bit_order[1];
    assert!(matches!(
        bad_elem.validate(),
        Err(CardCatalogError::InvalidElementBitOrder)
    ));

    // Reject empty slug
    let mut bad_text: Vec<CardDef> = cat.cards().to_vec();
    bad_text[10].slug.clear();
    assert!(matches!(
        CardCatalog::from_cards(bad_text),
        Err(CardCatalogError::EmptyText { id: 10 })
    ));
}

#[test]
fn mulberry32_is_deterministic_and_within_bounds() {
    let mut a = Mulberry32::new(0);
    let mut b = Mulberry32::new(0);
    for _ in 0..100 {
        assert_eq!(a.next_u32(), b.next_u32());
    }
    assert_eq!(a.state(), b.state());

    for bound in [1u32, 2, 8, 100, 110] {
        for _ in 0..50 {
            assert!(a.gen_range_u32(bound) < bound);
        }
    }

    let mut xs = [0, 1, 2, 3, 4, 5, 6, 7, 8];
    let mut ys = xs;
    let mut ra = Mulberry32::new(12345);
    let mut rb = Mulberry32::new(12345);
    ra.shuffle(&mut xs);
    rb.shuffle(&mut ys);
    assert_eq!(xs, ys);
}

#[test]
fn frozen_wave1_exports_and_dir_geometry_remain_intact() {
    // Verify frozen symbols compile with exact expected signatures.
    let _cid: CardId = 109;
    let _cell: CellIdx = 4;
    assert_eq!(Owner::Player.flip(), Owner::Opponent);
    assert_eq!(Owner::Opponent.index(), 0);
    assert_eq!(Owner::Player.index(), 1);
    assert_eq!(pick4(Locale::En, "a", "b", "c", "d"), "c");
    assert_eq!(Locale::from_cli("zh-hans"), Some(Locale::ZhHans));

    // Dir neighbor geometry on 3x3 board
    assert_eq!(Dir::Up.neighbor(0), None);
    assert_eq!(Dir::Left.neighbor(0), None);
    assert_eq!(Dir::Right.neighbor(0), Some(1));
    assert_eq!(Dir::Down.neighbor(0), Some(3));
    assert_eq!(Dir::Up.neighbor(4), Some(1));
    assert_eq!(Dir::Down.neighbor(4), Some(7));
    assert_eq!(Dir::Left.neighbor(4), Some(3));
    assert_eq!(Dir::Right.neighbor(4), Some(5));
    assert_eq!(Dir::Down.neighbor(8), None);
    assert_eq!(Dir::Right.neighbor(8), None);
    assert_eq!(Dir::Up.opposite(), Dir::Down);
    assert_eq!(Dir::Left.opposite(), Dir::Right);
}
