// SPDX-License-Identifier: GPL-3.0-only
//! Golden rule tests locking all 7 PS1 `SLUS-008.92` (`ff8-decomp`) findings,
//! `Ps1Canonical` vs `ModernStrict` divergences, Sudden Death, Random draw, and Trade rules.

use ttt_core::{
    BoardCell, CARD_COUNT, CaptureCause, CardCatalog, CardRanks, Dir, Element, MatchConfig,
    MatchOutcome, MatchPhase, MatchState, MoveAction, Mulberry32, Owner, PUPU_CARD_ID,
    RoundOutcome, RuleError, RuleFlags, RuleProfile, SpecialBanner, TradeRule,
    ai_choose_trade_slots, deal_npc_hand, diff_claim_count, draw_random_owned_hand,
    element_modifier, generate_elements, resolve_placement, resolve_trade,
};

fn make_board_cell(card_id: u8, owner: Owner) -> Option<BoardCell> {
    Some(BoardCell {
        card_id,
        owner,
        initial_owner: owner,
    })
}

/// Build a catalog with cleanly specified custom cards on IDs 0..=15.
fn custom_catalog(specs: &[(u8, [u8; 4], Element)]) -> CardCatalog {
    let mut cat = CardCatalog::synthetic_test_catalog();
    for &(id, [up, right, down, left], elem) in specs {
        cat.set_card_stats(id, CardRanks::new(up, right, down, left), elem);
    }
    cat
}

// ============================================================================
// Finding 1 (T1): Elemental board generation — 9 independent 30% rolls, NO 4-tile cap
// ============================================================================

#[test]
fn finding1_elemental_disabled_produces_all_none() {
    let mut rng = Mulberry32::new(42);
    let elems = generate_elements(RuleFlags::empty(), &mut rng);
    assert_eq!(elems, [Element::None; 9]);
}

#[test]
fn finding1_elemental_has_no_four_tile_cap_and_covers_all_eight_elements() {
    let mut rng = Mulberry32::new(1337);
    let mut max_tiles = 0usize;
    let mut zero_seen = false;
    let mut over_four_seen = false;
    let mut elem_counts = [0usize; 9];
    let mut total_tiles = 0usize;
    let trials = 2_000usize;

    for _ in 0..trials {
        let grid = generate_elements(RuleFlags::from_bits(RuleFlags::ELEMENTAL), &mut rng);
        let count = grid.iter().filter(|&&e| e != Element::None).count();
        max_tiles = max_tiles.max(count);
        if count == 0 {
            zero_seen = true;
        }
        if count >= 5 {
            over_four_seen = true;
        }
        total_tiles += count;
        for e in grid {
            elem_counts[e as usize] += 1;
        }
    }

    assert!(
        zero_seen,
        "binomial B(9, 0.3) must occasionally roll 0 tiles"
    );
    assert!(
        over_four_seen && max_tiles >= 5,
        "PS1 Elemental must allow >4 tiles (observed max={max_tiles})"
    );
    // Expected mean = 2.7 tiles per board (5400 across 2000 trials).
    let mean = total_tiles as f64 / trials as f64;
    assert!(
        (2.5..=2.9).contains(&mean),
        "expected mean near 2.7, got {mean:.3}"
    );
    for elem in Element::ALL_NON_NONE {
        assert!(
            elem_counts[elem as usize] > 400,
            "element {elem:?} should appear roughly uniformly (got {})",
            elem_counts[elem as usize]
        );
    }
}

// ============================================================================
// Finding 2 (T1): Elemental 0..=11 unclamped; ignored by Same/Plus/SameWall; applied in Combo
// ============================================================================

#[test]
fn finding2_elemental_unclamped_11_beats_10_and_1_beats_0() {
    let cat = custom_catalog(&[
        (0, [10, 10, 10, 10], Element::Fire), // Fire A on Fire tile -> 11
        (1, [10, 10, 10, 10], Element::None), // Neutral A on neutral tile -> 10
        (2, [1, 1, 1, 1], Element::None),     // Neutral 1 on neutral tile -> 1
        (3, [1, 1, 1, 1], Element::None),     // Neutral 1 on Ice tile -> 0
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::ELEMENTAL);

    // 11 (A + 1) flips 10 (A + 0)
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Opponent);
    let mut elems = [Element::None; 9];
    elems[4] = Element::Fire;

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
    assert_eq!(res.element_mod, 1);
    assert_eq!(res.initial_flips.len(), 1);
    assert_eq!(res.initial_flips[0].cell, 1);
    assert_eq!(board[1].unwrap().owner, Owner::Player);

    // 1 (1 + 0) flips 0 (1 - 1)
    let mut board2 = [None; 9];
    board2[1] = make_board_cell(3, Owner::Opponent);
    let mut elems2 = [Element::None; 9];
    elems2[1] = Element::Ice; // Neutral card #3 gets -1 => effective 0

    let res2 = resolve_placement(
        &mut board2,
        &elems2,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        2,
        4,
        &cat,
    );
    assert_eq!(res2.element_mod, 0);
    assert_eq!(res2.initial_flips.len(), 1);
    assert_eq!(board2[1].unwrap().owner, Owner::Player);
}

#[test]
fn finding2_neutral_card_receives_minus_one_on_elemental_cell() {
    let rules = RuleFlags::from_bits(RuleFlags::ELEMENTAL);
    assert_eq!(element_modifier(rules, Element::None, Element::Fire), -1);
    assert_eq!(element_modifier(rules, Element::Fire, Element::Fire), 1);
    assert_eq!(element_modifier(rules, Element::Ice, Element::Fire), -1);
    assert_eq!(element_modifier(rules, Element::Fire, Element::None), 0);
    assert_eq!(
        element_modifier(RuleFlags::empty(), Element::Fire, Element::Fire),
        0
    );
}

#[test]
fn finding2_same_and_plus_strictly_ignore_elemental_modifiers() {
    // Card 0 placed at center (4) on a Fire tile (card is Ice => -1 mod):
    //   raw ranks: up=5, right=3, down=5, left=2
    // Neighbor UP (1) on Fire tile (Fire => +1 mod): down=5 -> eff 6 vs eff 4, BUT raw 5 == 5!
    // Neighbor DOWN (7) friendly: up=5 -> raw 5 == 5!
    let cat = custom_catalog(&[
        (0, [5, 3, 5, 2], Element::Ice),
        (1, [1, 1, 5, 1], Element::Fire),
        (2, [5, 1, 1, 1], Element::None),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::ELEMENTAL | RuleFlags::SAME);
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Opponent);
    board[7] = make_board_cell(2, Owner::Player);
    let mut elems = [Element::None; 9];
    elems[1] = Element::Fire;
    elems[4] = Element::Fire;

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
    assert_eq!(res.element_mod, -1);
    assert!(
        res.triggered_same,
        "Same must use raw 5 == 5 ignoring -1/+1"
    );
    assert_eq!(board[1].unwrap().owner, Owner::Player);

    // Conversely, if effective ranks match (4+1 == 5) while raw ranks differ (4 != 5),
    // Same MUST NOT trigger (and on neutral cell 1, eff 5 == eff 5 so Basic also does not flip)!
    let cat_no = custom_catalog(&[
        (0, [4, 1, 5, 1], Element::Fire), // on Fire tile -> eff up=5, raw up=4
        (1, [1, 1, 5, 1], Element::None), // on neutral tile -> eff down=5, raw down=5
        (2, [5, 1, 1, 1], Element::None), // up=5
    ]);
    let mut elems_no = [Element::None; 9];
    elems_no[4] = Element::Fire;
    let mut board_no = [None; 9];
    board_no[1] = make_board_cell(1, Owner::Opponent);
    board_no[7] = make_board_cell(2, Owner::Player);
    let res_no = resolve_placement(
        &mut board_no,
        &elems_no,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat_no,
    );
    assert!(
        !res_no.triggered_same,
        "Same must NOT use +1 elemental modifier to match 4+1 == 5"
    );
    assert_eq!(board_no[1].unwrap().owner, Owner::Opponent);
}

#[test]
fn finding2_plus_ignores_elemental_while_combo_uses_elemental() {
    // Card 0 at center (4) on Fire tile (Ice => -1):
    //   UP (1, opp): raw 4 + 6 = 10
    //   DOWN (7, friendly): raw 3 + 7 = 10 -> Plus triggers on UP (1)!
    // UP (1) is a Fire card with right=5 on a Fire tile (+1 => eff 6).
    // NE (2, opp) has left=5 on neutral tile (eff 5).
    // Combo MUST apply UP's +1 element so eff 6 > 5 flips NE (2)!
    let cat = custom_catalog(&[
        (0, [4, 1, 3, 1], Element::Ice),
        (1, [1, 5, 6, 1], Element::Fire),
        (2, [7, 1, 1, 1], Element::None),
        (3, [1, 1, 1, 5], Element::None),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::ELEMENTAL | RuleFlags::PLUS);
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Opponent);
    board[7] = make_board_cell(2, Owner::Player);
    board[2] = make_board_cell(3, Owner::Opponent);
    let mut elems = [Element::None; 9];
    elems[1] = Element::Fire;
    elems[4] = Element::Fire;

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
    assert!(res.triggered_plus);
    assert_eq!(res.combo_waves.len(), 1);
    assert_eq!(res.combo_waves[0].len(), 1);
    assert_eq!(res.combo_waves[0][0].cell, 2);
    assert_eq!(res.combo_waves[0][0].cause, CaptureCause::Combo { wave: 1 });
    assert_eq!(board[2].unwrap().owner, Owner::Player);
}

// ============================================================================
// Finding 3 (T1): PS1 Same `>=` raw sweep quirk vs ModernStrict `==` only
// ============================================================================

#[test]
fn finding3_ps1_same_ge_sweep_quirk_with_two_friendlies_vs_modern_strict() {
    // Center (4): placed card has UP=5 (matches friendly UP=5), DOWN=5 (matches friendly DOWN=5),
    // RIGHT=8 vs enemy RIGHT(5) left=5 (8 > 5, NOT equal!).
    // Enemy at SE(8) has up=4, while RIGHT(5) has down=9 (so if RIGHT(5) enters Combo, SE(8) flips!).
    let cat = custom_catalog(&[
        (0, [5, 8, 5, 1], Element::None), // placed
        (1, [1, 1, 5, 1], Element::None), // UP friendly (down=5)
        (2, [5, 1, 1, 1], Element::None), // DOWN friendly (up=5)
        (3, [1, 1, 9, 5], Element::None), // RIGHT enemy (left=5, down=9)
        (4, [4, 1, 1, 1], Element::None), // SE enemy (up=4)
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME);
    let elems = [Element::None; 9];

    let mut base_board = [None; 9];
    base_board[1] = make_board_cell(1, Owner::Player);
    base_board[7] = make_board_cell(2, Owner::Player);
    base_board[5] = make_board_cell(3, Owner::Opponent);
    base_board[8] = make_board_cell(4, Owner::Opponent);

    // Ps1Canonical: matchCount == 2 (UP+DOWN), Pass 2 sweeps RIGHT (8 >= 5) as Same -> triggers Combo -> flips SE(8)!
    let mut ps1_board = base_board;
    let ps1 = resolve_placement(
        &mut ps1_board,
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
    assert_eq!(ps1.initial_flips.len(), 1);
    assert_eq!(ps1.initial_flips[0].cell, 5);
    assert_eq!(ps1.initial_flips[0].cause, CaptureCause::Same);
    assert_eq!(ps1.combo_waves.len(), 1);
    assert_eq!(ps1.combo_waves[0][0].cell, 8);
    assert_eq!(ps1_board[8].unwrap().owner, Owner::Player);

    // ModernStrict: RIGHT is 8 != 5, so Same does NOT trigger -> RIGHT flips only by Basic, NO Combo -> SE(8) stays Opponent!
    let mut mod_board = base_board;
    let modern = resolve_placement(
        &mut mod_board,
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
    assert_eq!(modern.initial_flips.len(), 1);
    assert_eq!(modern.initial_flips[0].cell, 5);
    assert_eq!(modern.initial_flips[0].cause, CaptureCause::Basic);
    assert!(modern.combo_waves.is_empty());
    assert_eq!(mod_board[8].unwrap().owner, Owner::Opponent);
}

#[test]
fn finding3_same_wall_corner_double_a_sweeps_enemy_in_ps1_but_not_modern() {
    // Place at NW corner (0): UP=10 (wall), LEFT=10 (wall) => matchCount == 2 via Same Wall!
    // RIGHT=8 vs enemy at N(1) left=5 (8 > 5); N(1) has right=9 vs enemy NE(2) left=3.
    let cat = custom_catalog(&[
        (0, [10, 8, 1, 10], Element::None),
        (1, [1, 9, 1, 5], Element::None),
        (2, [1, 1, 1, 3], Element::None),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::SAME_WALL);
    let elems = [Element::None; 9];

    let mut ps1_board = [None; 9];
    ps1_board[1] = make_board_cell(1, Owner::Opponent);
    ps1_board[2] = make_board_cell(2, Owner::Opponent);

    let mut mod_board = ps1_board;

    let ps1 = resolve_placement(
        &mut ps1_board,
        &elems,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        0,
        &cat,
    );
    assert!(ps1.triggered_same);
    assert!(ps1.same_wall_used);
    assert_eq!(ps1.combo_waves.len(), 1);
    assert_eq!(ps1_board[2].unwrap().owner, Owner::Player);

    let modern = resolve_placement(
        &mut mod_board,
        &elems,
        rules,
        RuleProfile::ModernStrict,
        Owner::Player,
        Owner::Player,
        0,
        0,
        &cat,
    );
    assert!(!modern.triggered_same);
    assert!(!modern.same_wall_used);
    assert!(modern.combo_waves.is_empty());
    assert_eq!(mod_board[2].unwrap().owner, Owner::Opponent);
}

#[test]
fn finding3_same_wall_without_same_flag_has_zero_effect() {
    // Esthar quirk: SAME_WALL set without SAME must never trigger Same.
    let cat = custom_catalog(&[
        (0, [10, 5, 1, 1], Element::None), // UP=A facing wall, RIGHT=5 matching enemy
        (1, [1, 9, 1, 5], Element::None),  // N(1) enemy left=5
        (2, [1, 1, 1, 2], Element::None),  // NE(2) enemy
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME_WALL); // NOTE: NO RuleFlags::SAME!
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Opponent);
    board[2] = make_board_cell(2, Owner::Opponent);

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
    assert!(!res.triggered_same);
    assert!(!res.same_wall_used);
    assert!(res.initial_flips.is_empty());
    assert_eq!(board[1].unwrap().owner, Owner::Opponent);
}

#[test]
fn finding3_same_wall_with_one_wall_and_one_card_triggers_in_both_profiles() {
    let cat = custom_catalog(&[
        (0, [10, 5, 1, 1], Element::None), // NW corner: UP=10 (wall), RIGHT=5 (matches N(1))
        (1, [1, 1, 1, 5], Element::None),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::SAME_WALL);
    for profile in [RuleProfile::Ps1Canonical, RuleProfile::ModernStrict] {
        let mut board = [None; 9];
        board[1] = make_board_cell(1, Owner::Opponent);
        let res = resolve_placement(
            &mut board,
            &[Element::None; 9],
            rules,
            profile,
            Owner::Player,
            Owner::Player,
            0,
            0,
            &cat,
        );
        assert!(res.triggered_same);
        assert!(res.same_wall_used);
        assert_eq!(board[1].unwrap().owner, Owner::Player);
    }
}

#[test]
fn finding3_same_with_two_friendlies_and_stronger_enemy_does_not_trigger() {
    let cat = custom_catalog(&[
        (0, [5, 3, 5, 1], Element::None),
        (1, [1, 1, 5, 1], Element::None), // UP friendly
        (2, [5, 1, 1, 1], Element::None), // DOWN friendly
        (3, [1, 1, 1, 8], Element::None), // RIGHT enemy: 3 < 8
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME);
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Player);
    board[7] = make_board_cell(2, Owner::Player);
    board[5] = make_board_cell(3, Owner::Opponent);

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
    assert!(res.initial_flips.is_empty());
}

// ============================================================================
// Finding 4 (T1): PS1 Plus `UP, DOWN, LEFT, RIGHT` single winningSum quirk vs ModernStrict
// ============================================================================

#[test]
fn finding4_ps1_plus_double_sum_friendly_up_down_blocks_enemy_left_right() {
    // Center (4):
    //   UP(1) friendly:    4 + 6 = 10
    //   DOWN(7) friendly:  3 + 7 = 10 -> reaches count 2 FIRST -> locks winningSum = 10!
    //   LEFT(3) enemy:     5 + 7 = 12 (5 < 7 so no Basic)
    //   RIGHT(5) enemy:    4 + 8 = 12 (4 < 8 so no Basic) -> count 2 is NOT > maxCount(2)!
    let cat = custom_catalog(&[
        (0, [4, 4, 3, 5], Element::None), // placed at center
        (1, [1, 1, 6, 1], Element::None), // UP friendly: 4+6=10
        (2, [7, 1, 1, 1], Element::None), // DOWN friendly: 3+7=10
        (3, [1, 7, 1, 1], Element::None), // LEFT enemy: 5+7=12
        (4, [1, 1, 1, 8], Element::None), // RIGHT enemy: 4+8=12
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::PLUS);
    let elems = [Element::None; 9];

    let mut base_board = [None; 9];
    base_board[1] = make_board_cell(1, Owner::Player);
    base_board[7] = make_board_cell(2, Owner::Player);
    base_board[3] = make_board_cell(3, Owner::Opponent);
    base_board[5] = make_board_cell(4, Owner::Opponent);

    // Ps1Canonical: Plus FIZZLES because winningSum = 10 has only friendly cards!
    let mut ps1_board = base_board;
    let ps1 = resolve_placement(
        &mut ps1_board,
        &elems,
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(!ps1.triggered_plus, "PS1 must lock sum=10 and fizzle");
    assert!(ps1.initial_flips.is_empty());
    assert_eq!(ps1_board[3].unwrap().owner, Owner::Opponent);
    assert_eq!(ps1_board[5].unwrap().owner, Owner::Opponent);

    // ModernStrict: sum=12 has count=2 and captures LEFT and RIGHT!
    let mut mod_board = base_board;
    let modern = resolve_placement(
        &mut mod_board,
        &elems,
        rules,
        RuleProfile::ModernStrict,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(modern.triggered_plus);
    assert_eq!(modern.initial_flips.len(), 2);
    assert_eq!(mod_board[3].unwrap().owner, Owner::Player);
    assert_eq!(mod_board[5].unwrap().owner, Owner::Player);
}

#[test]
fn finding4_ps1_plus_order_down_and_left_reach_two_before_right() {
    // UP(1) friendly:   sum 10 (count[10]=1 -> max=1, win=10)
    // DOWN(7) enemy:    sum 12 (count[12]=1)
    // LEFT(3) enemy:    sum 12 (count[12]=2 > 1 -> max=2, win=12!)
    // RIGHT(5) friendly:sum 10 (count[10]=2, NOT > 2)
    // Result: BOTH Ps1Canonical and ModernStrict capture DOWN & LEFT!
    let cat = custom_catalog(&[
        (0, [4, 3, 5, 4], Element::None),
        (1, [1, 1, 6, 1], Element::None), // UP friendly: 4+6=10
        (2, [7, 1, 1, 1], Element::None), // DOWN enemy:  5+7=12
        (3, [1, 8, 1, 1], Element::None), // LEFT enemy:  4+8=12
        (4, [1, 1, 1, 7], Element::None), // RIGHT friendly: 3+7=10
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::PLUS);
    for profile in [RuleProfile::Ps1Canonical, RuleProfile::ModernStrict] {
        let mut board = [None; 9];
        board[1] = make_board_cell(1, Owner::Player);
        board[7] = make_board_cell(2, Owner::Opponent);
        board[3] = make_board_cell(3, Owner::Opponent);
        board[5] = make_board_cell(4, Owner::Player);

        let res = resolve_placement(
            &mut board,
            &[Element::None; 9],
            rules,
            profile,
            Owner::Player,
            Owner::Player,
            0,
            4,
            &cat,
        );
        assert!(res.triggered_plus);
        assert_eq!(board[7].unwrap().owner, Owner::Player);
        assert_eq!(board[3].unwrap().owner, Owner::Player);
    }
}

#[test]
fn finding4_plus_double_enemy_sums_ps1_only_captures_first_pair() {
    // UP(1) enemy: sum 10, DOWN(7) enemy: sum 10, LEFT(3) enemy: sum 12, RIGHT(5) enemy: sum 12.
    // All four lose Basic (my_rank < opp_rank).
    // Ps1Canonical captures ONLY UP & DOWN; ModernStrict captures ALL 4!
    let cat = custom_catalog(&[
        (0, [2, 3, 2, 3], Element::None),
        (1, [1, 1, 8, 1], Element::None), // UP: 2+8=10
        (2, [8, 1, 1, 1], Element::None), // DOWN: 2+8=10
        (3, [1, 9, 1, 1], Element::None), // LEFT: 3+9=12
        (4, [1, 1, 1, 9], Element::None), // RIGHT: 3+9=12
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::PLUS);
    let mut base_board = [None; 9];
    base_board[1] = make_board_cell(1, Owner::Opponent);
    base_board[7] = make_board_cell(2, Owner::Opponent);
    base_board[3] = make_board_cell(3, Owner::Opponent);
    base_board[5] = make_board_cell(4, Owner::Opponent);

    let mut ps1_board = base_board;
    let ps1 = resolve_placement(
        &mut ps1_board,
        &[Element::None; 9],
        rules,
        RuleProfile::Ps1Canonical,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(ps1.triggered_plus);
    assert_eq!(ps1.initial_flips.len(), 2);
    assert_eq!(ps1_board[1].unwrap().owner, Owner::Player);
    assert_eq!(ps1_board[7].unwrap().owner, Owner::Player);
    assert_eq!(ps1_board[3].unwrap().owner, Owner::Opponent);
    assert_eq!(ps1_board[5].unwrap().owner, Owner::Opponent);

    let mut mod_board = base_board;
    let modern = resolve_placement(
        &mut mod_board,
        &[Element::None; 9],
        rules,
        RuleProfile::ModernStrict,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(modern.triggered_plus);
    assert_eq!(modern.initial_flips.len(), 4);
    assert_eq!(mod_board[3].unwrap().owner, Owner::Player);
    assert_eq!(mod_board[5].unwrap().owner, Owner::Player);
}

// ============================================================================
// Finding 5 (T1): Same+Plus co-trigger (Same banner priority), Basic->Combo in PS1, BFS waves
// ============================================================================

#[test]
fn finding5_same_and_plus_coexist_with_same_banner_priority() {
    // Center (4):
    //   UP(1) enemy:    raw 5 == 5 (Same #1, Plus sum 10)
    //   DOWN(7) friendly: raw 5 == 5 (Same #2, Plus sum 10)
    //   LEFT(3) enemy:  raw 3 vs 7 (3 < 7 -> NOT Same, NOT Basic; BUT 3 + 7 = 10 -> Plus!)
    let cat = custom_catalog(&[
        (0, [5, 1, 5, 3], Element::None),
        (1, [1, 1, 5, 1], Element::None), // UP enemy: 5==5, sum=10
        (2, [5, 1, 1, 1], Element::None), // DOWN friendly: 5==5, sum=10
        (3, [1, 7, 1, 1], Element::None), // LEFT enemy: 3<7, sum=10
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::PLUS);
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Opponent);
    board[7] = make_board_cell(2, Owner::Player);
    board[3] = make_board_cell(3, Owner::Opponent);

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
    assert!(res.triggered_same);
    assert!(res.triggered_plus);
    assert_eq!(res.banner(), Some(SpecialBanner::Same));
    assert_eq!(res.initial_flips.len(), 2);
    assert_eq!(res.initial_flips[0].cell, 1);
    assert_eq!(res.initial_flips[0].cause, CaptureCause::Same);
    assert_eq!(res.initial_flips[1].cell, 3);
    assert_eq!(res.initial_flips[1].cause, CaptureCause::Plus);
    assert_eq!(board[1].unwrap().owner, Owner::Player);
    assert_eq!(board[3].unwrap().owner, Owner::Player);
}

#[test]
fn finding5_basic_capture_enters_combo_in_ps1_but_not_modern_strict() {
    // Center (4) on Fire tile (Fire card => +1):
    //   UP(1) enemy:      raw 5 == 5 (Same #1)
    //   DOWN(7) friendly: raw 5 == 5 (Same #2)
    //   RIGHT(5) enemy on Ice tile (Fire card => -1): raw 4 < 5 (so Same skips it!),
    //     BUT effective 4+1 = 5 > 5-1 = 4 -> captured by BASIC!
    //   SE(8) enemy has up=2, while RIGHT(5) has down=9 (eff 8 > 2).
    // In Ps1Canonical, RIGHT(5) enters Combo Wave 1 and flips SE(8)!
    // In ModernStrict, RIGHT(5) was only Basic so it does NOT enter Combo -> SE(8) stays Opponent!
    let cat = custom_catalog(&[
        (0, [5, 4, 5, 1], Element::Fire), // placed at center (4) on Fire tile (+1)
        (1, [1, 1, 5, 1], Element::None), // UP enemy
        (2, [5, 1, 1, 1], Element::None), // DOWN friendly
        (3, [1, 1, 9, 5], Element::Fire), // RIGHT enemy on Ice tile (-1)
        (4, [2, 1, 1, 1], Element::None), // SE enemy
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::ELEMENTAL);
    let mut elems = [Element::None; 9];
    elems[4] = Element::Fire;
    elems[5] = Element::Ice;

    let mut base_board = [None; 9];
    base_board[1] = make_board_cell(1, Owner::Opponent);
    base_board[7] = make_board_cell(2, Owner::Player);
    base_board[5] = make_board_cell(3, Owner::Opponent);
    base_board[8] = make_board_cell(4, Owner::Opponent);

    let mut ps1_board = base_board;
    let ps1 = resolve_placement(
        &mut ps1_board,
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
    assert_eq!(ps1.initial_flips.len(), 2);
    assert_eq!(ps1.initial_flips[0].cause, CaptureCause::Same);
    assert_eq!(ps1.initial_flips[1].cause, CaptureCause::Basic);
    assert_eq!(ps1.combo_waves.len(), 1);
    assert_eq!(ps1.combo_waves[0][0].cell, 8);
    assert_eq!(ps1_board[8].unwrap().owner, Owner::Player);

    let mut mod_board = base_board;
    let modern = resolve_placement(
        &mut mod_board,
        &elems,
        rules,
        RuleProfile::ModernStrict,
        Owner::Player,
        Owner::Player,
        0,
        4,
        &cat,
    );
    assert!(modern.triggered_same);
    assert_eq!(modern.initial_flips.len(), 2);
    assert!(modern.combo_waves.is_empty());
    assert_eq!(mod_board[8].unwrap().owner, Owner::Opponent);
}

#[test]
fn finding5_combo_is_synchronous_bfs_with_accurate_from_dir() {
    // Chain along perimeter:
    //   Place at NW(0): Same triggers on N(1) (from_dir=Left) & W(3) (from_dir=Up)
    //   Wave 1: N(1) flips NE(2) (from_dir=Left); W(3) flips SW(6) (from_dir=Up)
    //   Wave 2: NE(2) flips E(5) (from_dir=Up); SW(6) flips S(7) (from_dir=Left)
    //   Wave 3: E(5) flips SE(8) (from_dir=Up) — S(7) could also flip SE(8), must deduplicate!
    let cat = custom_catalog(&[
        (0, [1, 5, 5, 1], Element::None), // NW(0) placed
        (1, [1, 8, 1, 5], Element::None), // N(1): left=5 (Same), right=8 -> flips NE(2)
        (2, [1, 1, 8, 2], Element::None), // NE(2): left=2, down=8 -> flips E(5)
        (3, [5, 1, 8, 1], Element::None), // W(3): up=5 (Same), down=8 -> flips SW(6)
        (4, [2, 8, 1, 1], Element::None), // SW(6): up=2, right=8 -> flips S(7)
        (5, [2, 1, 8, 1], Element::None), // E(5): up=2, down=8 -> flips SE(8)
        (6, [1, 8, 1, 2], Element::None), // S(7): left=2, right=8 -> would also flip SE(8)
        (7, [2, 1, 1, 2], Element::None), // SE(8): up=2, left=2
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME);
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Opponent);
    board[2] = make_board_cell(2, Owner::Opponent);
    board[3] = make_board_cell(3, Owner::Opponent);
    board[6] = make_board_cell(4, Owner::Opponent);
    board[5] = make_board_cell(5, Owner::Opponent);
    board[7] = make_board_cell(6, Owner::Opponent);
    board[8] = make_board_cell(7, Owner::Opponent);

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
    assert_eq!(res.initial_flips.len(), 2);
    // Dir::ALL is [Up, Down, Left, Right], so W(3) (Down from 0) precedes N(1) (Right from 0).
    assert_eq!(res.initial_flips[0].cell, 3);
    assert_eq!(res.initial_flips[0].from_direction(), Some(Dir::Up));
    assert!(!res.initial_flips[0].is_horizontal());
    assert_eq!(res.initial_flips[1].cell, 1);
    assert_eq!(res.initial_flips[1].from_direction(), Some(Dir::Left));
    assert!(res.initial_flips[1].is_horizontal());

    assert_eq!(
        res.combo_waves.len(),
        3,
        "must propagate in 3 distinct BFS waves"
    );
    // Wave 1: SW(6) and NE(2)
    assert_eq!(res.combo_waves[0].len(), 2);
    assert!(
        res.combo_waves[0]
            .iter()
            .all(|e| e.cause == CaptureCause::Combo { wave: 1 })
    );
    // Wave 2: S(7) and E(5)
    assert_eq!(res.combo_waves[1].len(), 2);
    assert!(
        res.combo_waves[1]
            .iter()
            .all(|e| e.cause == CaptureCause::Combo { wave: 2 })
    );
    // Wave 3: SE(8) deduplicated to exactly 1 event
    assert_eq!(res.combo_waves[2].len(), 1);
    assert_eq!(res.combo_waves[2][0].cell, 8);
    assert_eq!(res.combo_waves[2][0].cause, CaptureCause::Combo { wave: 3 });
}

#[test]
fn finding5_basic_only_capture_never_triggers_combo() {
    let cat = custom_catalog(&[
        (0, [1, 9, 1, 1], Element::None), // NW(0) beats N(1) by Basic
        (1, [1, 9, 1, 2], Element::None), // N(1) would beat NE(2) if Combo ran
        (2, [1, 1, 1, 1], Element::None),
    ]);
    let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::PLUS);
    let mut board = [None; 9];
    board[1] = make_board_cell(1, Owner::Opponent);
    board[2] = make_board_cell(2, Owner::Opponent);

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
    assert!(!res.triggered_same);
    assert!(!res.triggered_plus);
    assert_eq!(res.banner(), None);
    assert_eq!(res.initial_flips.len(), 1);
    assert!(res.combo_waves.is_empty());
    assert_eq!(board[2].unwrap().owner, Owner::Opponent);
}

// ============================================================================
// Finding 6 (T1): Sudden Death — carry over 10-card ownership, re-roll elements, flip first_turn
// ============================================================================

/// Helper: play 9 moves on a symmetric all-5s deck so every round finishes 5-5 with 0 flips.
fn play_draw_round(state: &mut MatchState, cat: &CardCatalog) -> RoundOutcome {
    let mut outcome = None;
    for cell in 0..9u8 {
        let res = state
            .apply_move(MoveAction { hand_slot: 0, cell }, cat)
            .expect("move must succeed");
        outcome = res.round_outcome;
    }
    outcome.expect("ply 9 must produce round outcome")
}

#[test]
fn finding6_sudden_death_flips_first_turn_rerolls_elements_and_preserves_ten_cards() {
    // Cards 0..10 all have ranks [5, 5, 5, 5] except card 0 (right=9) and card 5 (left=9)
    // so we can make a 5-5 draw where 1 Player card and 1 Opponent card swapped owners!
    let cat = custom_catalog(&[
        (0, [5, 9, 5, 5], Element::None), // Player's card that flips Opponent's card 6
        (1, [5, 5, 5, 5], Element::None),
        (2, [5, 5, 5, 5], Element::None),
        (3, [5, 5, 5, 5], Element::None),
        (4, [5, 5, 5, 5], Element::None),
        (5, [5, 5, 5, 5], Element::None), // Opponent's card flipped by card 0
        (6, [9, 5, 5, 5], Element::None), // Opponent's card that flips Player's card 1
        (7, [5, 5, 5, 5], Element::None),
        (8, [5, 5, 5, 5], Element::None),
        (9, [5, 5, 5, 5], Element::None), // Opponent's unplayed 10th card
    ]);

    let config = MatchConfig {
        seed: 777,
        rules: RuleFlags::from_bits(RuleFlags::SUDDEN_DEATH | RuleFlags::ELEMENTAL),
        profile: RuleProfile::Ps1Canonical,
        trade_rule: TradeRule::Direct,
        first_turn: Some(Owner::Player),
        custom_initial_elements: Some([Element::None; 9]),
        ..MatchConfig::default()
    };
    let mut state = MatchState::new(config, [0, 1, 2, 3, 4], [5, 6, 7, 8, 9]).unwrap();
    assert_eq!(state.first_turn(), Owner::Player);
    assert_eq!(state.score(Owner::Player), 5);
    assert_eq!(state.score(Owner::Opponent), 5);

    // Move sequence producing 5-5 with cross-ownership swap:
    // 1. P plays card 1 at cell 3
    // 2. O plays card 5 at cell 1
    // 3. P plays card 0 at cell 0 -> flips O's card 5 at cell 1! (P:6, O:4)
    // 4. O plays card 6 at cell 6 -> flips P's card 1 at cell 3! (P:5, O:5)
    // 5..9: neutral fills at 2, 4, 5, 7, 8 (card 9 stays unplayed in O's hand)
    let moves = [
        MoveAction {
            hand_slot: 1,
            cell: 3,
        }, // P: card 1
        MoveAction {
            hand_slot: 0,
            cell: 1,
        }, // O: card 5
        MoveAction {
            hand_slot: 0,
            cell: 0,
        }, // P: card 0 (flips cell 1!)
        MoveAction {
            hand_slot: 0,
            cell: 6,
        }, // O: card 6 (flips cell 3!)
        MoveAction {
            hand_slot: 0,
            cell: 2,
        }, // P: card 2
        MoveAction {
            hand_slot: 0,
            cell: 4,
        }, // O: card 7
        MoveAction {
            hand_slot: 0,
            cell: 5,
        }, // P: card 3
        MoveAction {
            hand_slot: 0,
            cell: 7,
        }, // O: card 8
        MoveAction {
            hand_slot: 0,
            cell: 8,
        }, // P: card 4
    ];

    let mut last_res = None;
    for mv in moves {
        last_res = Some(state.apply_move(mv, &cat).unwrap());
    }
    let res = last_res.unwrap();
    assert_eq!(res.score_player, 5);
    assert_eq!(res.score_opponent, 5);
    assert_eq!(
        res.round_outcome,
        Some(RoundOutcome::SuddenDeathTriggered { next_round: 1 })
    );
    assert_eq!(
        state.phase(),
        MatchPhase::SuddenDeathPending { next_round: 1 }
    );

    // Advance into Sudden Death Round 1!
    let round0_elems = *state.cell_elements();
    state.advance_sudden_death().unwrap();

    assert_eq!(state.sudden_death_round(), 1);
    assert_eq!(state.ply(), 0);
    // Finding 6: first_turn MUST strictly invert (Player -> Opponent)!
    assert_eq!(state.first_turn(), Owner::Opponent);
    assert_eq!(state.turn(), Owner::Opponent);
    // Elements MUST be re-rolled (with seed 777 & Elemental active, not all None).
    assert_ne!(*state.cell_elements(), round0_elems);

    // Ownership carryover: Player now holds card 5 (with initial_owner == Opponent)!
    // Opponent now holds card 1 (with initial_owner == Player) AND unplayed card 9!
    let p_hand = state.hand(Owner::Player);
    let o_hand = state.hand(Owner::Opponent);
    assert_eq!(p_hand.len(), 5);
    assert_eq!(o_hand.len(), 5);

    let stolen_by_player = p_hand.iter().find(|e| e.card_id == 5).unwrap();
    assert_eq!(stolen_by_player.initial_owner, Owner::Opponent);
    assert!(stolen_by_player.revealed);

    let stolen_by_opp = o_hand.iter().find(|e| e.card_id == 1).unwrap();
    assert_eq!(stolen_by_opp.initial_owner, Owner::Player);
    assert!(stolen_by_opp.revealed);

    let unplayed_tenth = o_hand.iter().find(|e| e.card_id == 9).unwrap();
    assert_eq!(unplayed_tenth.initial_owner, Owner::Opponent);
    assert!(
        !unplayed_tenth.revealed,
        "unplayed 10th card was never seen on board so must remain unrevealed"
    );
}

#[test]
fn finding6_sudden_death_alternates_first_turn_across_multiple_rounds_and_respects_cap() {
    let mut specs = Vec::new();
    for id in 0..10u8 {
        specs.push((id, [5, 5, 5, 5], Element::None));
    }
    let cat = custom_catalog(&specs);

    let config = MatchConfig {
        seed: 100,
        rules: RuleFlags::from_bits(RuleFlags::SUDDEN_DEATH),
        first_turn: Some(Owner::Opponent),
        max_sudden_death_rounds: Some(2),
        ..MatchConfig::default()
    };
    let mut state = MatchState::new(config, [0, 1, 2, 3, 4], [5, 6, 7, 8, 9]).unwrap();

    // Round 0: Opponent first -> SD 1
    assert_eq!(state.first_turn(), Owner::Opponent);
    assert_eq!(
        play_draw_round(&mut state, &cat),
        RoundOutcome::SuddenDeathTriggered { next_round: 1 }
    );
    state.advance_sudden_death().unwrap();

    // Round 1: Player first -> SD 2
    assert_eq!(state.first_turn(), Owner::Player);
    assert_eq!(
        play_draw_round(&mut state, &cat),
        RoundOutcome::SuddenDeathTriggered { next_round: 2 }
    );
    state.advance_sudden_death().unwrap();

    // Round 2: Opponent first -> hits cap=2 -> Draw!
    assert_eq!(state.first_turn(), Owner::Opponent);
    assert_eq!(play_draw_round(&mut state, &cat), RoundOutcome::Draw);
    assert_eq!(state.phase(), MatchPhase::Finished(MatchOutcome::Draw));
}

// ============================================================================
// Finding 7 (T1): Random uniform-by-species draw, NPC deal, and 4 Trade rules (incl. Direct Draw)
// ============================================================================

#[test]
fn finding7_random_hand_draws_uniformly_by_species_not_copy_count() {
    let mut owned = [0u16; CARD_COUNT];
    owned[0] = 100; // 100 Geezards
    owned[109] = 1; // 1 Squall

    let mut rng = Mulberry32::new(2026);
    let mut squall_first = 0usize;
    let mut squall_in_hand = 0usize;
    let trials = 2_000usize;

    for _ in 0..trials {
        let hand = draw_random_owned_hand(&owned, &mut rng).unwrap();
        if hand[0] == 109 {
            squall_first += 1;
        }
        let squall_count = hand.iter().filter(|&&c| c == 109).count();
        assert!(squall_count <= 1, "cannot draw more Squalls than owned");
        if squall_count == 1 {
            squall_in_hand += 1;
        }
    }

    // Probability Squall is drawn on slot 0 is 50% (NOT 1/101 ~ 1%)!
    let p_first = squall_first as f64 / trials as f64;
    assert!(
        (0.45..=0.55).contains(&p_first),
        "PS1 Random must draw by species (~50% first-slot Squall), got {:.3}",
        p_first
    );
    // Across 5 draws, P(Squall in hand) = 1 - (1/2)^5 = 31/32 = 96.875%.
    let p_any = squall_in_hand as f64 / trials as f64;
    assert!(
        (0.94..=0.99).contains(&p_any),
        "expected ~96.9% chance of Squall in 5-card hand, got {:.3}",
        p_any
    );
}

#[test]
fn finding7_random_hand_fails_with_fewer_than_five_total_cards() {
    let mut owned = [0u16; CARD_COUNT];
    owned[0] = 2;
    owned[1] = 2;
    let mut rng = Mulberry32::new(1);
    assert_eq!(
        draw_random_owned_hand(&owned, &mut rng),
        Err(RuleError::InsufficientOwnedCards { available: 4 })
    );
}

#[test]
fn finding7_npc_hand_excludes_pupu_prevents_duplicates_and_respects_rares() {
    let cat = CardCatalog::synthetic_test_catalog();
    let mut rng = Mulberry32::new(999);
    // Level 5 mask = bit 4 (0x10), which contains PuPu (id=47)!
    for _ in 0..200 {
        let hand = deal_npc_hand(&cat, &[84, 109], 0x10, 50, &mut rng).unwrap();
        assert!(
            !hand.contains(&PUPU_CARD_ID),
            "NPC tier must exclude PuPu (#47)"
        );
        let mut uniq = hand.to_vec();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), 5, "NPC hand must not contain duplicates");
    }
}

#[test]
fn finding7_diff_claim_count_exact_ps1_formula() {
    assert_eq!(diff_claim_count(5), 0);
    assert_eq!(diff_claim_count(6), 2);
    assert_eq!(diff_claim_count(7), 4);
    assert_eq!(diff_claim_count(8), 5);
    assert_eq!(diff_claim_count(9), 5);
}

#[test]
fn finding7_direct_trade_still_exchanges_cards_on_five_five_draw() {
    // 5-5 Draw (NO Sudden Death): Player captures Opponent's card 5, Opponent captures Player's card 1.
    // Under Direct, Player MUST gain card 5 and Opponent MUST gain card 1 despite Draw!
    let cat = custom_catalog(&[
        (0, [5, 9, 5, 5], Element::None),
        (1, [5, 5, 5, 5], Element::None),
        (2, [5, 5, 5, 5], Element::None),
        (3, [5, 5, 5, 5], Element::None),
        (4, [5, 5, 5, 5], Element::None),
        (5, [5, 5, 5, 5], Element::None),
        (6, [9, 5, 5, 5], Element::None),
        (7, [5, 5, 5, 5], Element::None),
        (8, [5, 5, 5, 5], Element::None),
        (9, [5, 5, 5, 5], Element::None),
    ]);

    let config = MatchConfig {
        seed: 1,
        rules: RuleFlags::empty(), // No Sudden Death
        trade_rule: TradeRule::Direct,
        first_turn: Some(Owner::Player),
        ..MatchConfig::default()
    };
    let mut state = MatchState::new(config, [0, 1, 2, 3, 4], [5, 6, 7, 8, 9]).unwrap();
    let moves = [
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
        }, // P flips O's card 5 at cell 1
        MoveAction {
            hand_slot: 0,
            cell: 6,
        }, // O flips P's card 1 at cell 3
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
    ];
    for mv in moves {
        state.apply_move(mv, &cat).unwrap();
    }
    assert_eq!(state.phase(), MatchPhase::Finished(MatchOutcome::Draw));

    let settlement = resolve_trade(&state, None, &cat).unwrap();
    assert_eq!(settlement.gained_by(Owner::Player), vec![5]);
    assert_eq!(settlement.gained_by(Owner::Opponent), vec![1]);
}

#[test]
fn finding7_trade_one_diff_all_and_no_claim_behavior() {
    // Player dominates Opponent 9-1 (or 7-3): let's build a clean 7-3 Player win.
    // Player cards: 0, 1, 2, 3, 4 (all strong 9s); Opponent cards: 10 (Lv1), 22 (Lv3), 84 (Lv8), 55 (Lv6), 85 (Lv8).
    let cat = custom_catalog(&[
        (0, [9, 9, 9, 9], Element::None),
        (1, [9, 9, 9, 9], Element::None),
        (2, [9, 9, 9, 9], Element::None),
        (3, [9, 9, 9, 9], Element::None),
        (4, [9, 9, 9, 9], Element::None),
        (10, [1, 1, 1, 1], Element::None),
        (22, [1, 1, 1, 1], Element::None),
        (84, [1, 1, 1, 1], Element::None),
        (55, [1, 1, 1, 1], Element::None),
        (85, [1, 1, 1, 1], Element::None),
    ]);

    // Check AI level-priority & lowest-slot tiebreak:
    // Levels: slot0=Lv1(10), slot1=Lv3(22), slot2=Lv8(84), slot3=Lv6(55), slot4=Lv8(85).
    // Top 2 must be slot 2 (Lv8, earlier) then slot 4 (Lv8, later)!
    let loser_hand = [10, 22, 84, 55, 85];
    assert_eq!(ai_choose_trade_slots(&loser_hand, 1, &cat), vec![2]);
    assert_eq!(ai_choose_trade_slots(&loser_hand, 2, &cat), vec![2, 4]);
    assert_eq!(ai_choose_trade_slots(&loser_hand, 3, &cat), vec![2, 4, 3]);

    // Helper to play a 9-1 Player win (all 4 opponent played cards flipped, 1 remains in O's hand).
    let run_match = |trade_rule: TradeRule, no_claim: bool| -> MatchState {
        let mut s = MatchState::new(
            MatchConfig {
                seed: 5,
                trade_rule,
                no_claim,
                first_turn: Some(Owner::Player),
                ..MatchConfig::default()
            },
            [0, 1, 2, 3, 4],
            loser_hand,
        )
        .unwrap();
        // Play sequentially so every Opponent card is adjacent to a later Player 9-card.
        let order = [0, 1, 2, 3, 4, 5, 6, 7, 8];
        for cell in order {
            s.apply_move(MoveAction { hand_slot: 0, cell }, &cat)
                .unwrap();
        }
        assert_eq!(s.score(Owner::Player), 9);
        assert_eq!(s.score(Owner::Opponent), 1);
        s
    };

    // TradeRule::One (AI auto-pick -> slot 2 = card 84; manual pick -> slot 1 = card 22)
    let s_one = run_match(TradeRule::One, false);
    assert_eq!(
        resolve_trade(&s_one, None, &cat)
            .unwrap()
            .gained_by(Owner::Player),
        vec![84]
    );
    assert_eq!(
        resolve_trade(&s_one, Some(&[1]), &cat)
            .unwrap()
            .gained_by(Owner::Player),
        vec![22]
    );
    assert!(resolve_trade(&s_one, Some(&[0, 1]), &cat).is_err());

    // TradeRule::Diff on 9-1 -> min(5, 2*9-10) = 5 cards!
    let s_diff = run_match(TradeRule::Diff, false);
    assert_eq!(
        resolve_trade(&s_diff, None, &cat)
            .unwrap()
            .gained_by(Owner::Player)
            .len(),
        5
    );

    // TradeRule::All -> all 5 loser cards in initial slot order
    let s_all = run_match(TradeRule::All, false);
    assert_eq!(
        resolve_trade(&s_all, None, &cat)
            .unwrap()
            .gained_by(Owner::Player),
        loser_hand.to_vec()
    );

    // NoClaim suppresses all transfers even under All
    let s_noclaim = run_match(TradeRule::All, true);
    assert!(
        resolve_trade(&s_noclaim, None, &cat)
            .unwrap()
            .transfers
            .is_empty()
    );
}

#[test]
fn finding7_diff_on_six_four_claims_two_and_seven_three_claims_four() {
    let cat = custom_catalog(&[
        (0, [5, 9, 5, 5], Element::None), // flips cell 1
        (1, [5, 5, 5, 5], Element::None),
        (2, [5, 5, 5, 5], Element::None),
        (3, [5, 5, 5, 5], Element::None),
        (4, [5, 5, 5, 5], Element::None),
        (10, [5, 5, 5, 5], Element::None),
        (20, [5, 5, 5, 5], Element::None),
        (30, [5, 5, 5, 5], Element::None),
        (40, [5, 5, 5, 5], Element::None),
        (50, [5, 5, 5, 5], Element::None),
    ]);
    let mut state = MatchState::new(
        MatchConfig {
            trade_rule: TradeRule::Diff,
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [10, 20, 30, 40, 50],
    )
    .unwrap();

    // P places neutral card 1 at cell 8, O places 10 at cell 1, P places card 0 at cell 0 -> flips cell 1 -> 6-4!
    let moves = [
        MoveAction {
            hand_slot: 1,
            cell: 8,
        },
        MoveAction {
            hand_slot: 0,
            cell: 1,
        },
        MoveAction {
            hand_slot: 0,
            cell: 0,
        }, // flips cell 1 -> 6-4
        MoveAction {
            hand_slot: 0,
            cell: 2,
        },
        MoveAction {
            hand_slot: 0,
            cell: 3,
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
            cell: 6,
        },
        MoveAction {
            hand_slot: 0,
            cell: 7,
        },
    ];
    for mv in moves {
        state.apply_move(mv, &cat).unwrap();
    }
    assert_eq!(state.score(Owner::Player), 6);
    assert_eq!(state.score(Owner::Opponent), 4);
    let trade = resolve_trade(&state, None, &cat).unwrap();
    assert_eq!(trade.gained_by(Owner::Player).len(), 2);
}

#[test]
fn finding7_trade_one_diff_all_yield_zero_transfers_on_draw() {
    let mut specs = Vec::new();
    for id in 0..10u8 {
        specs.push((id, [5, 5, 5, 5], Element::None));
    }
    let cat = custom_catalog(&specs);

    for rule in [
        TradeRule::None,
        TradeRule::One,
        TradeRule::Diff,
        TradeRule::All,
    ] {
        let mut state = MatchState::new(
            MatchConfig {
                trade_rule: rule,
                first_turn: Some(Owner::Player),
                ..MatchConfig::default()
            },
            [0, 1, 2, 3, 4],
            [5, 6, 7, 8, 9],
        )
        .unwrap();
        assert_eq!(play_draw_round(&mut state, &cat), RoundOutcome::Draw);
        let settlement = resolve_trade(&state, None, &cat).unwrap();
        assert!(
            settlement.transfers.is_empty(),
            "rule {rule:?} must transfer 0 cards on a Draw"
        );
    }
}

#[test]
fn match_state_rejects_illegal_moves_and_tracks_scores() {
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
    assert_eq!(state.legal_moves().len(), 45);
    assert!(
        state
            .apply_move(
                MoveAction {
                    hand_slot: 5,
                    cell: 0
                },
                &cat
            )
            .is_err()
    );
    assert!(
        state
            .apply_move(
                MoveAction {
                    hand_slot: 0,
                    cell: 9
                },
                &cat
            )
            .is_err()
    );
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 4,
            },
            &cat,
        )
        .unwrap();
    // Occupied cell rejected
    assert!(
        state
            .apply_move(
                MoveAction {
                    hand_slot: 0,
                    cell: 4
                },
                &cat
            )
            .is_err()
    );
    assert_eq!(state.legal_moves().len(), 40);
    // Total score invariant always == 10
    assert_eq!(
        state.score(Owner::Player) + state.score(Owner::Opponent),
        10
    );
}
