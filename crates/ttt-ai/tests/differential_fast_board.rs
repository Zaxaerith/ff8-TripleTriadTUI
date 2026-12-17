// SPDX-License-Identifier: GPL-3.0-only
//! Differential tests comparing `ttt_ai::fast_board::FastState` against
//! authoritative `ttt_core::rules::resolve_placement` / `MatchState` across
//! 600+ randomized full games covering all rule combinations and both rule profiles.

use ttt_ai::canonical_catalog;
use ttt_ai::fast_board::{EMPTY_CELL, FastCatalog, FastMove, FastState};
use ttt_core::{
    CARD_COUNT, CardCatalog, CardRanks, Element, MatchConfig, MatchState, Mulberry32, Owner,
    RuleFlags, RuleProfile, TradeRule, resolve_placement,
};

#[test]
fn fast_state_is_compact_copy_struct() {
    assert!(
        std::mem::size_of::<FastState>() <= 64,
        "FastState must fit in <= 64 bytes (got {})",
        std::mem::size_of::<FastState>()
    );
}

#[test]
fn differential_600_random_games_match_ttt_core_bitwise() {
    let catalog = canonical_catalog();
    let fast_cat = FastCatalog::from_catalog(catalog);
    let mut rng = Mulberry32::new(0xD1FF_2026);

    let rule_combos: &[u8] = &[
        RuleFlags::NONE,
        RuleFlags::OPEN,
        RuleFlags::SAME,
        RuleFlags::PLUS,
        RuleFlags::ELEMENTAL,
        RuleFlags::SAME | RuleFlags::SAME_WALL,
        RuleFlags::SAME | RuleFlags::PLUS,
        RuleFlags::SAME | RuleFlags::ELEMENTAL,
        RuleFlags::PLUS | RuleFlags::ELEMENTAL,
        RuleFlags::SAME | RuleFlags::PLUS | RuleFlags::SAME_WALL,
        RuleFlags::SAME | RuleFlags::PLUS | RuleFlags::SAME_WALL | RuleFlags::ELEMENTAL,
        RuleFlags::OPEN
            | RuleFlags::SAME
            | RuleFlags::PLUS
            | RuleFlags::SAME_WALL
            | RuleFlags::ELEMENTAL
            | RuleFlags::SUDDEN_DEATH,
    ];

    let profiles = [RuleProfile::Ps1Canonical, RuleProfile::ModernStrict];

    let total_games = 600usize;
    let mut total_plies_checked = 0usize;

    for game_idx in 0..total_games {
        let rules = RuleFlags::from_bits(rule_combos[game_idx % rule_combos.len()]);
        let profile = profiles[(game_idx / rule_combos.len()) % profiles.len()];
        let allow_dups = game_idx % 5 == 0;

        let mut p_hand = [0u8; 5];
        let mut o_hand = [0u8; 5];
        for i in 0..5 {
            p_hand[i] = if allow_dups && i > 0 && rng.gen_range_u32(100) < 35 {
                p_hand[0]
            } else {
                rng.gen_range_usize(CARD_COUNT) as u8
            };
            o_hand[i] = if allow_dups && i > 0 && rng.gen_range_u32(100) < 35 {
                o_hand[0]
            } else {
                rng.gen_range_usize(CARD_COUNT) as u8
            };
        }

        let cfg = MatchConfig {
            seed: rng.next_u32(),
            rules,
            profile,
            trade_rule: TradeRule::Direct,
            first_turn: Some(if rng.next_bool() {
                Owner::Player
            } else {
                Owner::Opponent
            }),
            ..MatchConfig::default()
        };

        let mut core_state = MatchState::new(cfg, p_hand, o_hand).expect("valid match");
        let mut fast_state = FastState::from_raw(
            core_state.board(),
            core_state.cell_elements(),
            &p_hand,
            &o_hand,
            core_state.turn(),
            core_state.rules(),
            core_state.profile(),
            core_state.trade_rule(),
            core_state.sudden_death_round(),
        );

        assert_eq!(fast_state.zobrist, fast_state.compute_zobrist());

        for ply in 0..9 {
            let legal = core_state.legal_moves();
            assert!(!legal.is_empty());
            let action = legal[rng.gen_range_usize(legal.len())];

            // Convert compact MoveAction to FastMove using fast_state's current hand_mask.
            let side = usize::from(fast_state.turn);
            let fast_mv = FastMove::from_move_action(action, fast_state.hand_mask[side])
                .expect("MoveAction must map to valid FastMove");

            // Also verify round-trip FastMove -> MoveAction.
            assert_eq!(fast_mv.to_move_action(fast_state.hand_mask[side]), action);

            // Step both engines.
            let core_res = core_state
                .apply_move(action, catalog)
                .expect("core move must succeed");
            let fast_res = fast_state.apply_move(fast_mv, &fast_cat);

            // Verify exact board cell-by-cell identity.
            assert_eq!(fast_state.ply, core_state.ply());
            assert_eq!(fast_state.turn, core_state.turn() as u8);
            assert_eq!(fast_state.zobrist, fast_state.compute_zobrist());
            assert_eq!(
                fast_res.triggered_same, core_res.triggered_same,
                "game {game_idx} ply {ply} rules={rules:?} profile={profile:?}: triggered_same mismatch"
            );
            assert_eq!(
                fast_res.triggered_plus, core_res.triggered_plus,
                "game {game_idx} ply {ply} rules={rules:?} profile={profile:?}: triggered_plus mismatch"
            );
            assert_eq!(
                usize::from(fast_res.total_flips),
                core_res.total_flips(),
                "game {game_idx} ply {ply} rules={rules:?} profile={profile:?}: total_flips mismatch"
            );

            for cell in 0..9usize {
                match core_state.board()[cell] {
                    None => {
                        assert!(!fast_state.is_occupied(cell as u8));
                        assert_eq!(fast_state.cells_card[cell], EMPTY_CELL);
                    }
                    Some(bc) => {
                        assert!(
                            fast_state.is_occupied(cell as u8),
                            "game {game_idx} ply {ply} cell {cell} missing in FastState"
                        );
                        assert_eq!(fast_state.cells_card[cell], bc.card_id);
                        assert_eq!(
                            fast_state.cell_owner(cell as u8),
                            bc.owner as u8,
                            "game {game_idx} ply {ply} cell {cell} owner mismatch (rules={rules:?}, profile={profile:?})"
                        );
                    }
                }
            }

            assert_eq!(
                fast_state.score(Owner::Player as u8),
                core_state.score(Owner::Player)
            );
            assert_eq!(
                fast_state.score(Owner::Opponent as u8),
                core_state.score(Owner::Opponent)
            );

            total_plies_checked += 1;
        }
    }

    assert_eq!(total_plies_checked, 600 * 9);
}

#[test]
fn differential_ps1_quirks_same_ge_plus_tie_and_elemental_unclamped() {
    let mut catalog = CardCatalog::synthetic_test_catalog();

    // Setup targeted cards to trigger:
    // 1. PS1 Same >= sweep with Same Wall at NW corner (cell 0):
    //    Card 10 has Up=10 (wall), Left=10 (wall), Right=8, Down=2.
    //    Enemy at cell 1 has Left=5 (< 8, NOT equal!).
    //    PS1 sweeps cell 1 via Same >= and sets triggered_same = true; ModernStrict does not!
    catalog.set_card_stats(10, CardRanks::new(10, 8, 2, 10), Element::None);
    catalog.set_card_stats(11, CardRanks::new(3, 3, 3, 5), Element::None);

    // 2. PS1 Plus U/D/L/R first winning sum quirk at center (cell 4):
    //    Up=friendly (Down=5), Down=friendly (Up=5), Left=enemy (Right=6), Right=enemy (Left=6).
    //    Placed card 12 has Up=5, Down=5 (sum=10, count=2 first!), Left=6, Right=6 (sum=12, count=2 second).
    //    PS1 locks winning_sum=10 (friendly only -> no flip); ModernStrict flips Left & Right!
    catalog.set_card_stats(12, CardRanks::new(5, 6, 5, 6), Element::None);
    catalog.set_card_stats(13, CardRanks::new(5, 1, 5, 1), Element::None);
    catalog.set_card_stats(14, CardRanks::new(1, 6, 1, 6), Element::None);

    // 3. Unclamped Elemental 0..=11:
    //    Fire card 15 (Right=10) on Fire cell (+1 -> 11) beats non-Fire card 16 (Left=10) on neutral cell (10)!
    catalog.set_card_stats(15, CardRanks::new(1, 10, 1, 1), Element::Fire);
    catalog.set_card_stats(16, CardRanks::new(1, 1, 1, 10), Element::None);

    let fast_cat = FastCatalog::from_catalog(&catalog);

    // Case 1: Same >= sweep with Same Wall
    for profile in [RuleProfile::Ps1Canonical, RuleProfile::ModernStrict] {
        let mut board = [None; 9];
        board[1] = Some(ttt_core::BoardCell {
            card_id: 11,
            owner: Owner::Opponent,
            initial_owner: Owner::Opponent,
        });
        let elems = [Element::None; 9];
        let rules = RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::SAME_WALL);

        let mut fs = FastState::from_raw(
            &board,
            &elems,
            &[10, 0, 1, 2, 3],
            &[0, 1, 2, 3],
            Owner::Player,
            rules,
            profile,
            TradeRule::One,
            0,
        );
        let core_out = resolve_placement(
            &mut board,
            &elems,
            rules,
            profile,
            Owner::Player,
            Owner::Player,
            10,
            0,
            &catalog,
        );
        let fast_out = fs.apply_move(FastMove::new(0, 0), &fast_cat);
        assert_eq!(fast_out.triggered_same, core_out.triggered_same);
        assert_eq!(
            fast_out.triggered_same,
            profile == RuleProfile::Ps1Canonical
        );
        assert_eq!(fs.cell_owner(1), board[1].unwrap().owner as u8);
    }

    // Case 2: Plus double-sum tie-break at center
    for profile in [RuleProfile::Ps1Canonical, RuleProfile::ModernStrict] {
        let mut board = [None; 9];
        board[1] = Some(ttt_core::BoardCell {
            card_id: 13,
            owner: Owner::Player,
            initial_owner: Owner::Player,
        });
        board[7] = Some(ttt_core::BoardCell {
            card_id: 13,
            owner: Owner::Player,
            initial_owner: Owner::Player,
        });
        board[3] = Some(ttt_core::BoardCell {
            card_id: 14,
            owner: Owner::Opponent,
            initial_owner: Owner::Opponent,
        });
        board[5] = Some(ttt_core::BoardCell {
            card_id: 14,
            owner: Owner::Opponent,
            initial_owner: Owner::Opponent,
        });
        let elems = [Element::None; 9];
        let rules = RuleFlags::from_bits(RuleFlags::PLUS);

        let mut fs = FastState::from_raw(
            &board,
            &elems,
            &[12, 0, 1],
            &[0, 1, 2],
            Owner::Player,
            rules,
            profile,
            TradeRule::One,
            0,
        );
        let core_out = resolve_placement(
            &mut board,
            &elems,
            rules,
            profile,
            Owner::Player,
            Owner::Player,
            12,
            4,
            &catalog,
        );
        let fast_out = fs.apply_move(FastMove::new(0, 4), &fast_cat);
        assert_eq!(fast_out.triggered_plus, core_out.triggered_plus);
        assert_eq!(
            fast_out.triggered_plus,
            profile == RuleProfile::ModernStrict
        );
        for c in [3u8, 5u8] {
            assert_eq!(fs.cell_owner(c), board[usize::from(c)].unwrap().owner as u8);
        }
    }

    // Case 3: Elemental 10+1=11 beats 10
    {
        let mut board = [None; 9];
        board[1] = Some(ttt_core::BoardCell {
            card_id: 16,
            owner: Owner::Opponent,
            initial_owner: Owner::Opponent,
        });
        let mut elems = [Element::None; 9];
        elems[0] = Element::Fire;
        let rules = RuleFlags::from_bits(RuleFlags::ELEMENTAL);

        let mut fs = FastState::from_raw(
            &board,
            &elems,
            &[15, 0, 1, 2, 3],
            &[0, 1, 2, 3],
            Owner::Player,
            rules,
            RuleProfile::Ps1Canonical,
            TradeRule::One,
            0,
        );
        let core_out = resolve_placement(
            &mut board,
            &elems,
            rules,
            RuleProfile::Ps1Canonical,
            Owner::Player,
            Owner::Player,
            15,
            0,
            &catalog,
        );
        let fast_out = fs.apply_move(FastMove::new(0, 0), &fast_cat);
        assert_eq!(
            usize::from(fast_out.total_flips),
            core_out.initial_flips.len()
        );
        assert_eq!(fast_out.total_flips, 1);
        assert_eq!(fs.cell_owner(1), Owner::Player as u8);
    }
}

#[test]
fn duplicate_card_pruning_and_zobrist_order_invariance() {
    let catalog = canonical_catalog();
    let fast_cat = FastCatalog::from_catalog(catalog);

    // Player holds 3 copies of card 0 and 2 copies of card 109.
    let board = [None; 9];
    let elems = [Element::None; 9];
    let st = FastState::from_raw(
        &board,
        &elems,
        &[0, 0, 0, 109, 109],
        &[1, 2, 3, 4, 5],
        Owner::Player,
        RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::RANDOM),
        RuleProfile::Ps1Canonical,
        TradeRule::One,
        0,
    );

    // Only 2 distinct cards × 9 empty cells = 18 deduplicated moves (down from 45!).
    let mut moves = [FastMove::NONE; 45];
    let count = st.generate_moves(&mut moves);
    assert_eq!(count, 18);

    // Playing slot 0 (card 0) onto cell 4 yields the EXACT same Zobrist key as playing slot 2 (card 0) onto cell 4!
    let mut a = st;
    a.apply_move(FastMove::new(0, 4), &fast_cat);
    let mut b = st;
    b.apply_move(FastMove::new(2, 4), &fast_cat);
    assert_eq!(a.zobrist, b.zobrist);
    assert_eq!(a.zobrist, a.compute_zobrist());
    assert_eq!(b.zobrist, b.compute_zobrist());
}
