// SPDX-License-Identifier: GPL-3.0-only
//! Additional edge-case, invariant, cross-round trade, and protocol boundary tests.

use ttt_core::{
    BoardCell, CaptureCause, CardCatalog, CardRanks, Element, MatchConfig, MatchError,
    MatchOutcome, MatchState, MoveAction, Owner, RuleError, RuleFlags, RuleProfile, SpecialBanner,
    TTPos, TradeRule, TradeSettlement, TradeTransfer, resolve_placement, resolve_trade,
};

fn cell(card_id: u8, owner: Owner) -> Option<BoardCell> {
    Some(BoardCell {
        card_id,
        owner,
        initial_owner: owner,
    })
}

fn custom_catalog(specs: &[(u8, [u8; 4], Element)]) -> CardCatalog {
    let mut cat = CardCatalog::synthetic_test_catalog();
    for &(id, [up, right, down, left], elem) in specs {
        cat.set_card_stats(id, CardRanks::new(up, right, down, left), elem);
    }
    cat
}

#[test]
fn elemental_ten_minus_one_loses_to_neutral_ten_and_one_plus_one_beats_one() {
    let cat = custom_catalog(&[
        (0, [10, 1, 1, 1], Element::None), // neutral 10 on neutral tile -> 10
        (1, [1, 1, 10, 1], Element::Ice),  // Ice 10 on Fire tile -> 9
        (2, [1, 1, 1, 1], Element::Fire),  // Fire 1 on Fire tile -> 2
        (3, [1, 1, 1, 1], Element::None),  // neutral 1 on neutral tile -> 1
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::ELEMENTAL);

    let mut b1 = [None; 9];
    b1[1] = cell(1, Owner::Opponent);
    let mut e1 = [Element::None; 9];
    e1[1] = Element::Fire; // opp card #1 (Ice) gets -1 -> 9
    let r1 = resolve_placement(
        &mut b1,
        &e1,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert_eq!(r1.initial_flips.len(), 1);
    assert_eq!(b1[1].unwrap().owner, Owner::Player);

    let mut b2 = [None; 9];
    b2[1] = cell(3, Owner::Opponent);
    let mut e2 = [Element::None; 9];
    e2[4] = Element::Fire; // placed card #2 (Fire) gets +1 -> 2
    let r2 = resolve_placement(
        &mut b2,
        &e2,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        2,
        4,
        &cat,
    );
    assert_eq!(r2.initial_flips.len(), 1);
    assert_eq!(b2[1].unwrap().owner, Owner::Player);
}

#[test]
fn same_wall_ignores_elemental_penalty_on_raw_ten() {
    // Card 0 at NW(0) on Fire tile (Ice card => -1 mod, so eff up=9, BUT raw up=10 == wall A!).
    // Right raw=5 matches enemy N(1) left=5 => Same Wall triggers!
    let cat = custom_catalog(&[
        (0, [10, 5, 1, 1], Element::Ice),
        (1, [1, 1, 1, 5], Element::None),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::SAME_WALL | RuleFlags::ELEMENTAL);
    let mut board = [None; 9];
    board[1] = cell(1, Owner::Opponent);
    let mut elems = [Element::None; 9];
    elems[0] = Element::Fire;

    let res = resolve_placement(
        &mut board,
        &elems,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        0,
        &cat,
    );
    assert_eq!(res.element_mod, -1);
    assert!(res.triggered_same);
    assert!(res.same_wall_used);
    assert_eq!(board[1].unwrap().owner, Owner::Player);
}

#[test]
fn same_wall_does_not_treat_elementally_boosted_nine_as_wall_ten() {
    // Card 0 at NW(0) on Fire tile (Fire card => +1 mod, so eff up=10, BUT raw up=9 != 10!).
    let cat = custom_catalog(&[
        (0, [9, 5, 1, 1], Element::Fire),
        (1, [1, 1, 1, 5], Element::None),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::SAME_WALL | RuleFlags::ELEMENTAL);
    let mut board = [None; 9];
    board[1] = cell(1, Owner::Opponent);
    let mut elems = [Element::None; 9];
    elems[0] = Element::Fire;

    let res = resolve_placement(
        &mut board,
        &elems,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        0,
        &cat,
    );
    assert_eq!(res.element_mod, 1);
    assert!(!res.triggered_same);
    assert!(!res.same_wall_used);
}

#[test]
fn plus_ignores_elemental_when_modifiers_would_falsely_equalize_sums() {
    // Center(4) on Fire tile (Fire card => +1):
    //   UP(1) enemy on neutral: raw 4 + 6 = 10 (eff 5 + 6 = 11)
    //   DOWN(7) friendly on Fire tile (Fire card => +1): raw 4 + 5 = 9 (eff 5 + 6 = 11)
    // Raw sums are 10 vs 9 (NOT equal!), so Plus MUST NOT trigger!
    let cat = custom_catalog(&[
        (0, [4, 1, 4, 1], Element::Fire),
        (1, [1, 1, 6, 1], Element::None),
        (2, [5, 1, 1, 1], Element::Fire),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::PLUS | RuleFlags::ELEMENTAL);
    let mut board = [None; 9];
    board[1] = cell(1, Owner::Opponent);
    board[7] = cell(2, Owner::Player);
    let mut elems = [Element::None; 9];
    elems[4] = Element::Fire;
    elems[7] = Element::Fire;

    let res = resolve_placement(
        &mut board,
        &elems,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(!res.triggered_plus);
    assert_eq!(board[1].unwrap().owner, Owner::Opponent);
}

#[test]
fn same_ge_sweep_captures_raw_greater_even_when_elemental_ties_basic() {
    // Center(4) on Fire tile (Ice card => -1): UP=5, DOWN=5 (2 friendly matches), RIGHT=7 (eff 6).
    // RIGHT(5) enemy on Fire tile (Fire card => +1): left=5 (eff 6).
    // Basic sees 6 == 6 (no capture), but PS1 Same Pass 2 sees raw 7 >= 5 -> CAPTURES!
    let cat = custom_catalog(&[
        (0, [5, 7, 5, 1], Element::Ice),
        (1, [1, 1, 5, 1], Element::None),
        (2, [5, 1, 1, 1], Element::None),
        (3, [1, 1, 1, 5], Element::Fire),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::ELEMENTAL);
    let mut elems = [Element::None; 9];
    elems[4] = Element::Fire;
    elems[5] = Element::Fire;

    let mut base = [None; 9];
    base[1] = cell(1, Owner::Player);
    base[7] = cell(2, Owner::Player);
    base[5] = cell(3, Owner::Opponent);

    let mut b_ps1 = base;
    let ps1 = resolve_placement(
        &mut b_ps1,
        &elems,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(ps1.triggered_same);
    assert_eq!(b_ps1[5].unwrap().owner, Owner::Player);

    let mut b_mod = base;
    let modern = resolve_placement(
        &mut b_mod,
        &elems,
        rules,
        RuleProfile::ModernStrict,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(!modern.triggered_same);
    assert!(modern.initial_flips.is_empty());
    assert_eq!(b_mod[5].unwrap().owner, Owner::Opponent);
}

#[test]
fn plus_only_banner_and_three_way_winning_sum() {
    // UP(1) friendly: sum 10 (count=1)
    // DOWN(7), LEFT(3), RIGHT(5) enemies: all sum 12 (count=3 > 1) -> all 3 captured!
    let cat = custom_catalog(&[
        (0, [4, 3, 2, 4], Element::None),
        (1, [1, 1, 6, 1], Element::None),  // UP: 4+6=10
        (2, [10, 1, 1, 1], Element::None), // DOWN: 2+10=12
        (3, [1, 8, 1, 1], Element::None),  // LEFT: 4+8=12
        (4, [1, 1, 1, 9], Element::None),  // RIGHT: 3+9=12
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::PLUS);
    let mut board = [None; 9];
    board[1] = cell(1, Owner::Player);
    board[7] = cell(2, Owner::Opponent);
    board[3] = cell(3, Owner::Opponent);
    board[5] = cell(4, Owner::Opponent);

    let res = resolve_placement(
        &mut board,
        &[Element::None; 9],
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(!res.triggered_same);
    assert!(res.triggered_plus);
    assert_eq!(res.banner(), Some(SpecialBanner::Plus));
    assert_eq!(res.initial_flips.len(), 3);
}

#[test]
fn combo_wave_never_retriggers_same_or_plus() {
    // NW(0) triggers Same on N(1) and W(3).
    // N(1) touches NE(2) (5 == 5) and Center(4) (5 == 5) — which WOULD be Same/Plus if
    // Combo checked Same/Plus, but Combo MUST ONLY run Basic capture (5 is not > 5)!
    let cat = custom_catalog(&[
        (0, [1, 4, 4, 1], Element::None), // NW(0): Same on N(1) & W(3)
        (1, [1, 5, 5, 4], Element::None), // N(1): right=5, down=5 (equals NE & Center!)
        (2, [1, 1, 1, 5], Element::None), // NE(2): left=5
        (3, [4, 1, 1, 1], Element::None), // W(3): up=4
        (4, [5, 1, 1, 1], Element::None), // Center(4): up=5
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::PLUS);
    let mut board = [None; 9];
    board[1] = cell(1, Owner::Opponent);
    board[2] = cell(2, Owner::Opponent);
    board[3] = cell(3, Owner::Opponent);
    board[4] = cell(4, Owner::Opponent);

    let res = resolve_placement(
        &mut board,
        &[Element::None; 9],
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        0,
        &cat,
    );
    assert!(res.triggered_same);
    assert!(
        res.combo_waves.is_empty(),
        "Combo must use Basic only, never Same/Plus"
    );
    assert_eq!(board[2].unwrap().owner, Owner::Opponent);
    assert_eq!(board[4].unwrap().owner, Owner::Opponent);
}

#[test]
fn duplicate_cards_in_hand_remove_exact_slot() {
    let cat = CardCatalog::synthetic_test_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 0, 1, 0, 2],
        [5, 5, 6, 7, 8],
    )
    .unwrap();

    let res = state
        .apply_move(
            MoveAction {
                hand_slot: 2,
                cell: 4,
            },
            &cat,
        )
        .unwrap();
    assert_eq!(res.card_id, 1);
    let remaining: Vec<u8> = state
        .hand(Owner::Player)
        .iter()
        .map(|e| e.card_id)
        .collect();
    assert_eq!(remaining, vec![0, 0, 0, 2]);
}

#[test]
fn trade_direct_and_one_across_sudden_death_use_round0_initial_owner() {
    // Round 0 ends 5-5 with Player capturing Opponent's card 5 and Opponent capturing Player's card 1.
    // In Sudden Death Round 1 (Opponent goes first), Player wins 6-4 by flipping card 1 BACK
    // while keeping card 5 (originally Opponent's!).
    // Direct must give Player ONLY card 5 (card 1 returned to its Round 0 owner Player!).
    // One must pick from Opponent's ORIGINAL Round 0 hand [5, 6, 7, 8, 9]!
    let cat = custom_catalog(&[
        (0, [5, 9, 5, 5], Element::None), // Player's strong right
        (1, [5, 5, 5, 5], Element::None),
        (2, [5, 5, 5, 5], Element::None),
        (3, [5, 5, 5, 5], Element::None),
        (4, [5, 5, 5, 5], Element::None),
        (5, [5, 5, 5, 5], Element::None),
        (6, [9, 5, 5, 5], Element::None), // Opponent's strong up
        (7, [5, 5, 5, 5], Element::None),
        (8, [5, 5, 5, 5], Element::None),
        (9, [5, 5, 5, 5], Element::None),
    ]);

    let run = |trade_rule: TradeRule| -> MatchState {
        let mut s = MatchState::new(
            MatchConfig {
                seed: 1,
                rules: RuleFlags::from_bits(RuleFlags::SUDDEN_DEATH),
                trade_rule,
                first_turn: Some(Owner::Player),
                ..MatchConfig::default()
            },
            [0, 1, 2, 3, 4],
            [5, 6, 7, 8, 9],
        )
        .unwrap();
        // Round 0 -> 5-5 with card 5 going to Player, card 1 going to Opponent.
        for mv in [
            MoveAction {
                hand_slot: 1,
                cell: 3,
            },
            MoveAction {
                hand_slot: 0,
                cell: 1,
            },
            MoveAction {
                hand_slot: 0,
                cell: 0,
            },
            MoveAction {
                hand_slot: 0,
                cell: 6,
            },
            MoveAction {
                hand_slot: 0,
                cell: 2,
            },
            MoveAction {
                hand_slot: 0,
                cell: 4,
            },
            MoveAction {
                hand_slot: 0,
                cell: 5,
            },
            MoveAction {
                hand_slot: 0,
                cell: 7,
            },
            MoveAction {
                hand_slot: 0,
                cell: 8,
            },
        ] {
            s.apply_move(mv, &cat).unwrap();
        }
        s.advance_sudden_death().unwrap();

        // Round 1 (Opponent first):
        // Opponent hand has card 1 (index 0: board cell 3), card 7 (1), card 6 (2), card 8 (3), card 9 (4).
        // Player hand has card 0 (index 0: board cell 0), card 5 (1), card 2 (2), card 3 (3), card 4 (4).
        // O plays card 1 at cell 1; P plays card 0 at cell 0 -> flips card 1 back to Player (6-4)!
        // Rest placed so card 6 (up=9) is at cell 2 (top row, cannot flip upward!).
        let r1_moves = [
            MoveAction {
                hand_slot: 0,
                cell: 1,
            }, // O: card 1 at cell 1
            MoveAction {
                hand_slot: 0,
                cell: 0,
            }, // P: card 0 at cell 0 (flips cell 1 -> P:6 O:4!)
            MoveAction {
                hand_slot: 1,
                cell: 2,
            }, // O: card 6 at cell 2 (top edge, no up neighbor)
            MoveAction {
                hand_slot: 0,
                cell: 3,
            }, // P: card 5
            MoveAction {
                hand_slot: 0,
                cell: 4,
            }, // O: card 7
            MoveAction {
                hand_slot: 0,
                cell: 5,
            }, // P: card 2
            MoveAction {
                hand_slot: 0,
                cell: 6,
            }, // O: card 8
            MoveAction {
                hand_slot: 0,
                cell: 7,
            }, // P: card 3
            MoveAction {
                hand_slot: 0,
                cell: 8,
            }, // O: card 9 (P keeps card 4 unplayed)
        ];
        for mv in r1_moves {
            s.apply_move(mv, &cat).unwrap();
        }
        assert_eq!(s.match_outcome(), Some(MatchOutcome::Win(Owner::Player)));
        assert_eq!(s.score(Owner::Player), 6);
        assert_eq!(s.score(Owner::Opponent), 4);
        s
    };

    let s_direct = run(TradeRule::Direct);
    let t_direct = resolve_trade(&s_direct, None, &cat).unwrap();
    assert_eq!(t_direct.gained_by(Owner::Player), vec![5]);
    assert!(t_direct.gained_by(Owner::Opponent).is_empty());

    let s_all = run(TradeRule::All);
    let t_all = resolve_trade(&s_all, None, &cat).unwrap();
    assert_eq!(t_all.gained_by(Owner::Player), vec![5, 6, 7, 8, 9]);
}

#[test]
fn trade_error_paths_unfinished_duplicate_and_out_of_range() {
    let cat = CardCatalog::synthetic_test_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            trade_rule: TradeRule::Diff,
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [100, 101, 102, 103, 104],
        [0, 1, 2, 3, 4],
    )
    .unwrap();

    // Unfinished match rejected
    assert_eq!(
        resolve_trade(&state, None, &cat),
        Err(RuleError::MatchNotFinished)
    );
    // Sudden Death advance rejected when InProgress
    assert!(matches!(
        state.advance_sudden_death(),
        Err(MatchError::SuddenDeathNotPending(_))
    ));

    // Finish match as dominant Player win
    for cell in 0..9u8 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, &cat)
            .unwrap();
    }
    let claim = resolve_trade(&state, None, &cat).unwrap().transfers.len();
    assert!(claim >= 2);

    // Duplicate slots rejected
    let dup: Vec<usize> = vec![0; claim];
    assert_eq!(
        resolve_trade(&state, Some(&dup), &cat),
        Err(RuleError::DuplicateTradeSlot { slot: 0 })
    );

    // Out-of-range slot rejected
    let mut oob: Vec<usize> = (0..claim).collect();
    oob[claim - 1] = 5;
    assert_eq!(
        resolve_trade(&state, Some(&oob), &cat),
        Err(RuleError::TradeSlotOutOfRange { slot: 5, max: 5 })
    );
}

#[test]
fn ttpos_accepts_unpadded_board_ids_and_preserves_sd_hand_origin() {
    let input = "B0,R84,.,.,.,.,.,.,./......... B 10:ps1:dir 1 5:r,1,2,3 6,7,8,1:b";
    let pos = TTPos::parse(input).unwrap();
    assert_eq!(pos.board[0].unwrap().card_id, 0);
    assert_eq!(pos.board[1].unwrap().card_id, 84);
    assert_eq!(
        pos.to_string(),
        "B000,R084,.,.,.,.,.,.,./......... B 10:ps1:dir 1 5:r,1,2,3 6,7,8,1:b"
    );

    let state = pos.into_match_state(7).unwrap();
    assert_eq!(state.hand(Owner::Player)[0].card_id, 5);
    assert_eq!(state.hand(Owner::Player)[0].initial_owner, Owner::Opponent);
    assert_eq!(state.hand(Owner::Opponent)[3].card_id, 1);
    assert_eq!(state.hand(Owner::Opponent)[3].initial_owner, Owner::Player);
    assert_eq!(TTPos::from_match_state(&state).to_string(), pos.to_string());
}

#[test]
fn replay_verify_accepts_valid_manual_one_choice_and_rejects_forged_card() {
    let cat = CardCatalog::synthetic_test_catalog();
    let mut state = MatchState::new(
        MatchConfig {
            seed: 9,
            trade_rule: TradeRule::One,
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [100, 101, 102, 103, 104],
        [0, 1, 2, 3, 4],
    )
    .unwrap();
    for cell in 0..9u8 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, &cat)
            .unwrap();
    }
    assert_eq!(
        state.match_outcome(),
        Some(MatchOutcome::Win(Owner::Player))
    );

    // Manual pick of slot 3 (card 3) must verify cleanly
    let valid_trade = resolve_trade(&state, Some(&[3]), &cat).unwrap();
    let valid_replay = state.export_replay(Some(valid_trade));
    assert!(valid_replay.verify(&cat).is_ok());

    // Forged trade claiming card 109 (not in Opponent's initial hand!) must fail verify
    let forged = TradeSettlement {
        rule: TradeRule::One,
        no_claim: false,
        transfers: vec![TradeTransfer {
            card_id: 109,
            from: Owner::Opponent,
            to: Owner::Player,
        }],
    };
    let forged_replay = state.export_replay(Some(forged));
    assert!(forged_replay.verify(&cat).is_err());
}

#[test]
fn match_state_rejects_invalid_initial_card_id_and_counts_total_flips() {
    let err =
        MatchState::new(MatchConfig::default(), [0, 1, 2, 3, 110], [5, 6, 7, 8, 9]).unwrap_err();
    assert_eq!(err, MatchError::InvalidCardId(110));

    // Verify MoveResolution::total_flips sums initial + combo waves
    let cat = custom_catalog(&[
        (0, [1, 5, 5, 1], Element::None),
        (1, [1, 9, 1, 5], Element::None),
        (2, [1, 1, 1, 1], Element::None),
        (3, [5, 1, 1, 1], Element::None),
        (4, [1, 1, 1, 1], Element::None),
        (5, [1, 1, 1, 1], Element::None),
        (6, [1, 1, 1, 1], Element::None),
        (7, [1, 1, 1, 1], Element::None),
        (8, [1, 1, 1, 1], Element::None),
        (9, [1, 1, 1, 1], Element::None),
    ]);
    let mut state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::SAME),
            first_turn: Some(Owner::Opponent),
            ..MatchConfig::default()
        },
        [0, 4, 5, 6, 7],
        [1, 2, 3, 8, 9],
    )
    .unwrap();
    // Place opponent cards at 1, 2, 3 (interleaved with player at 8, 7)
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 1,
            },
            &cat,
        )
        .unwrap(); // O: card 1
    state
        .apply_move(
            MoveAction {
                hand_slot: 1,
                cell: 8,
            },
            &cat,
        )
        .unwrap(); // P: card 4
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 2,
            },
            &cat,
        )
        .unwrap(); // O: card 2
    state
        .apply_move(
            MoveAction {
                hand_slot: 1,
                cell: 7,
            },
            &cat,
        )
        .unwrap(); // P: card 5
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 3,
            },
            &cat,
        )
        .unwrap(); // O: card 3
    let res = state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 0,
            },
            &cat,
        ) // P: card 0 at NW(0) -> Same (1,3) + Combo (2)!
        .unwrap();
    assert!(res.triggered_same);
    assert_eq!(res.initial_flips.len(), 2);
    assert_eq!(res.combo_waves.len(), 1);
    assert_eq!(res.combo_waves[0].len(), 1);
    assert_eq!(res.combo_waves[0][0].cause, CaptureCause::Combo { wave: 1 });
    assert_eq!(res.total_flips(), 3);
}
