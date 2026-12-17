// SPDX-License-Identifier: GPL-3.0-only
//! Wave 2 (`W2-A1`) integration tests:
//! - PS1 `SLUS-008.92` 8-element bit order calibration
//! - Embedded `CardCatalog::canonical()`, `WorldCatalog::canonical()`, `I18nTable::canonical()`
//! - World rules mixing (Open 25% double weight, spread, abolish, all-7 overflow, Balamb reset)
//! - Trade rule economy (Queen override/drift, dominance spread, direct degeneration to One)
//! - Queen of Cards 8x8 jump matrix & 5-card creation quest + Dollet Artist's Son recovery
//! - General Caraway `Ifrit <-> Rinoa` event & Master Martine recovery
//! - CC Group 15-win unlock, 8-member chain & Ragnarok CC Diamond recovery (excluding PuPu)
//! - Lost rare card NPC retention & recovery, GF/Boss trials, and `CareerProfile` JSON roundtrip

use ttt_core::{
    CARD_COUNT, CC_UNLOCK_BALAMB_GARDEN_WINS, CardCatalog, CardRanks, CareerError, CareerProfile,
    Element, FIRST_RARE_CARD_ID, I18nTable, IFRIT_CARD_ID, Locale, MatchOutcome, Mulberry32,
    NPC_BALAMB_RULE_RESETTER, NPC_CC_KING, NPC_DOLLET_ARTIST_SON, NPC_GENERAL_CARAWAY,
    NPC_MASTER_MARTINE, NPC_QUEEN_CRASH_SITE, NPC_QUEEN_OF_CARDS, NPC_RAGNAROK_CC_DIAMOND, Owner,
    PUPU_CARD_ID, QUISTIS_CARD_ID, RINOA_CARD_ID, RareHolder, RegionId, RuleFlags, RuleMixOutcome,
    STARTER_HAND_CARD_IDS, TradeRule, TradeSettlement, TradeTransfer, WorldCatalog,
    WorldRulesState, rule_from_field_byte,
};

fn empty_settlement(rule: TradeRule) -> TradeSettlement {
    TradeSettlement {
        rule,
        no_claim: false,
        transfers: Vec::new(),
    }
}

fn single_transfer(rule: TradeRule, card_id: u8, from: Owner, to: Owner) -> TradeSettlement {
    TradeSettlement {
        rule,
        no_claim: false,
        transfers: vec![TradeTransfer { card_id, from, to }],
    }
}

// ============================================================================
// 1. PS1 Element Bit Order & Embedded Authoritative Data
// ============================================================================

#[test]
fn ps1_element_bit_order_matches_t1_t2_evidence_and_cards_json() {
    let expected = [
        Element::Fire,
        Element::Ice,
        Element::Thunder,
        Element::Earth,
        Element::Poison,
        Element::Wind,
        Element::Water,
        Element::Holy,
    ];
    assert_eq!(Element::PS1_BIT_ORDER, expected);
    assert_eq!(Element::None.ps1_bit_index(), None);
    assert_eq!(Element::None.ps1_bitmask(), 0x00);
    assert_eq!(Element::from_ps1_bitmask(0x00), Some(Element::None));
    assert_eq!(Element::from_ps1_bit(8), None);
    assert_eq!(Element::from_ps1_bitmask(0x03), None); // non-power-of-two

    for (bit, elem) in expected.into_iter().enumerate() {
        let b = bit as u8;
        assert_eq!(elem.ps1_bit_index(), Some(b));
        assert_eq!(elem.ps1_bitmask(), 1u8 << b);
        assert_eq!(Element::from_ps1_bit(b), Some(elem));
        assert_eq!(Element::from_ps1_bitmask(1u8 << b), Some(elem));
    }

    let catalog = CardCatalog::canonical();
    assert_eq!(catalog.element_bit_order.as_slice(), &expected);
}

#[test]
fn canonical_cards_catalog_loads_and_matches_research_audit() {
    let cat = CardCatalog::canonical();
    assert_eq!(cat.cards().len(), CARD_COUNT);

    // Spot-check audited canonical cards from docs/research/ff8-element-bits-and-npc-tables.md
    let geezard = cat.card(0);
    assert_eq!(geezard.name_en, "Geezard");
    assert_eq!(geezard.ranks, CardRanks::new(1, 4, 1, 5));
    assert_eq!(geezard.element, Element::None);

    let fast_f = cat.card(7);
    assert_eq!(fast_f.name_en, "Fastitocalon-F");
    assert_eq!(fast_f.ranks, CardRanks::new(3, 5, 2, 1));
    assert_eq!(fast_f.element, Element::Earth);

    let abyss = cat.card(32);
    assert_eq!(abyss.name_en, "Abyss Worm");
    assert_eq!(abyss.ranks, CardRanks::new(7, 2, 3, 5));
    assert_eq!(abyss.element, Element::Earth);

    let pupu = cat.card(PUPU_CARD_ID);
    assert_eq!(pupu.name_en, "PuPu");
    assert!(pupu.excluded_from_npc_tier);

    let ifrit = cat.card(IFRIT_CARD_ID);
    assert_eq!(ifrit.name_en, "Ifrit");
    assert_eq!(ifrit.element, Element::Fire);

    let squall = cat.card(109);
    assert_eq!(squall.name_en, "Squall");
    assert_eq!(squall.ranks, CardRanks::new(10, 4, 6, 9));

    // Exact element distribution in canonical cards.v1.json (74 neutral + 36 elemental = 110)
    let count_elem = |e: Element| cat.cards().iter().filter(|c| c.element == e).count();
    assert_eq!(count_elem(Element::None), 74);
    assert_eq!(count_elem(Element::Fire), 7);
    assert_eq!(count_elem(Element::Ice), 3);
    assert_eq!(count_elem(Element::Thunder), 7);
    assert_eq!(count_elem(Element::Earth), 7);
    assert_eq!(count_elem(Element::Poison), 6);
    assert_eq!(count_elem(Element::Wind), 3);
    assert_eq!(count_elem(Element::Water), 2);
    assert_eq!(count_elem(Element::Holy), 1);
}

#[test]
fn canonical_world_and_i18n_tables_load_cleanly_with_full_cross_coverage() {
    let world = WorldCatalog::canonical();
    let i18n = I18nTable::canonical();

    assert_eq!(world.starter_hand_card_ids, STARTER_HAND_CARD_IDS.to_vec());
    assert_eq!(world.regions.len(), 8);
    assert_eq!(world.npcs.len(), 176);
    assert_eq!(world.queen_quest.len(), 5);
    assert_eq!(world.cc_group.len(), 8);
    assert_eq!(world.gf_trials.len(), 10);

    // Esthar starts with Elemental + dormant Same Wall (no Same!).
    let esthar = world.region(RegionId::Esthar).unwrap();
    let esthar_flags = esthar.initial_rule_flags();
    assert!(esthar_flags.has(RuleFlags::ELEMENTAL));
    assert!(esthar_flags.has(RuleFlags::SAME_WALL));
    assert!(!esthar_flags.has(RuleFlags::SAME));
    assert!(!esthar_flags.same_wall_active());

    // Lunar starts with all 7 rules!
    let lunar = world.region(RegionId::Lunar).unwrap();
    assert_eq!(lunar.initial_rule_flags().0, RuleFlags::VALID_MASK);

    // Every card, region, sublocation, and NPC has non-empty four-language i18n.
    for locale in Locale::ALL {
        for id in 0..CARD_COUNT as u8 {
            assert!(i18n.try_card_name(id, locale).is_some());
            assert!(!i18n.card_name(id, locale).is_empty());
        }
        for reg in &world.regions {
            assert_ne!(i18n.region_name(reg.id.as_str(), locale), "");
            for sub in &reg.sublocations {
                assert!(i18n.sublocations.contains_key(&sub.id));
                assert!(!i18n.sublocation_name(&sub.id, locale).is_empty());
            }
        }
        for npc in &world.npcs {
            assert!(i18n.npcs.contains_key(&npc.id));
            assert!(!i18n.npc_name(&npc.id, locale).is_empty());
        }
    }

    // Spot-check specific localized strings and graceful fallback on unknown keys (no panic).
    assert_eq!(i18n.card_name(0, Locale::ZhHans), "基扎德");
    assert_eq!(i18n.card_name(0, Locale::Ja), "ハウリザード");
    assert_eq!(i18n.rule_name("same_wall", Locale::Ja), "セイムウォール");
    assert_eq!(i18n.ui_text("app.title", Locale::En), "Triple Triad TUI");
    assert_eq!(i18n.card_name(255, Locale::En), "Unknown Card");
    assert_eq!(i18n.region_name("nonexistent", Locale::En), "nonexistent");
    assert_eq!(i18n.npc_name("missing_npc", Locale::ZhHans), "missing_npc");
    assert_eq!(i18n.ui_text("missing.key", Locale::Ja), "missing.key");
}

// ============================================================================
// 2. World Rules Ecosystem (Mixing, Spread, Abolish, Overflow, Reset, Economy, Queen)
// ============================================================================

#[test]
fn field_rule_byte_mapping_gives_open_exact_double_weight() {
    let mut counts = [0usize; 256];
    for r in 0..=255u8 {
        counts[usize::from(rule_from_field_byte(r))] += 1;
    }
    assert_eq!(counts[usize::from(RuleFlags::OPEN)], 64);
    assert_eq!(counts[usize::from(RuleFlags::SAME)], 32);
    assert_eq!(counts[usize::from(RuleFlags::PLUS)], 32);
    assert_eq!(counts[usize::from(RuleFlags::RANDOM)], 32);
    assert_eq!(counts[usize::from(RuleFlags::SUDDEN_DEATH)], 32);
    assert_eq!(counts[usize::from(RuleFlags::SAME_WALL)], 32);
    assert_eq!(counts[usize::from(RuleFlags::ELEMENTAL)], 32);
}

#[test]
fn rule_mixing_spreads_abolishes_handles_dormant_same_wall_and_all7_overflow() {
    let world = WorldCatalog::canonical();
    let mut rng = Mulberry32::new(2026);

    // Carrying Esthar's dormant Same Wall + Elemental to Balamb MUST trigger mix prompt.
    let mut esthar_carry = WorldRulesState::from_catalog(world);
    esthar_carry.carried_region = RegionId::Esthar;
    esthar_carry.carried_rules = esthar_carry.rules_for(RegionId::Esthar);
    assert!(esthar_carry.would_offer_rule_mix(RegionId::Balamb));

    // Repeated refusals drop mix prompt and overwrite carried rules with local rules.
    assert!(!esthar_carry.refuse_rule_mix(RegionId::Balamb));
    assert!(!esthar_carry.refuse_rule_mix(RegionId::Balamb));
    assert!(esthar_carry.refuse_rule_mix(RegionId::Balamb));
    assert_eq!(
        esthar_carry.carried_rules,
        esthar_carry.rules_for(RegionId::Balamb)
    );
    assert!(!esthar_carry.would_offer_rule_mix(RegionId::Balamb));

    // Verify both Spread and Abolished occur when carrying Galbadia (Same) to Balamb (Open).
    let mut saw_spread = false;
    let mut saw_abolish = false;
    for _ in 0..100 {
        let mut st = WorldRulesState::from_catalog(world);
        st.carried_region = RegionId::Galbadia;
        st.carried_rules = st.rules_for(RegionId::Galbadia); // Same
        match st.resolve_rule_mix(RegionId::Balamb, &mut rng) {
            RuleMixOutcome::Spread {
                region: RegionId::Balamb,
                rule_bit,
            } => {
                assert_eq!(rule_bit, RuleFlags::SAME);
                assert!(st.rules_for(RegionId::Balamb).has(RuleFlags::SAME));
                saw_spread = true;
            }
            RuleMixOutcome::Abolished {
                region: RegionId::Balamb,
                rule_bit,
            } => {
                assert_eq!(rule_bit, RuleFlags::OPEN);
                assert!(!st.rules_for(RegionId::Balamb).has(RuleFlags::OPEN));
                saw_abolish = true;
            }
            _ => {}
        }
    }
    assert!(saw_spread, "rule mix must be able to spread foreign rules");
    assert!(saw_abolish, "rule mix must be able to abolish local rules");

    // Lunar (all 7 rules): overflow MUST only abolish or nothing, NEVER spread!
    let mut lunar_abolished = false;
    for _ in 0..40 {
        let mut st = WorldRulesState::from_catalog(world);
        match st.resolve_rule_mix(RegionId::Lunar, &mut rng) {
            RuleMixOutcome::Spread { .. } => {
                panic!("all-7 Lunar region must never spread a rule")
            }
            RuleMixOutcome::Abolished { region, rule_bit } => {
                assert_eq!(region, RegionId::Lunar);
                assert!(!st.rules_for(RegionId::Lunar).has(rule_bit));
                lunar_abolished = true;
            }
            RuleMixOutcome::Nothing => {}
            RuleMixOutcome::NotApplicable => panic!("all-7 Lunar must run overflow check"),
        }
    }
    assert!(
        lunar_abolished,
        "all-7 Lunar must abolish a rule under overflow"
    );
}

#[test]
fn balamb_reset_clears_special_rules_but_preserves_trade_rule_and_queen_priority_add() {
    let world = WorldCatalog::canonical();
    let mut st = WorldRulesState::from_catalog(world);
    st.region_rules[RegionId::Balamb.index()] =
        RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::RANDOM);
    st.region_trade_rules[RegionId::Balamb.index()] = TradeRule::All;

    st.reset_balamb_rules();
    assert_eq!(st.rules_for(RegionId::Balamb), RuleFlags::empty());
    assert_eq!(st.carried_rules, RuleFlags::empty());
    assert_eq!(st.trade_rule_for(RegionId::Balamb), TradeRule::All);

    // Queen paid addition follows exact priority Open -> Same -> Plus -> ...
    assert_eq!(st.queen_add_rule(RegionId::Balamb), Some(RuleFlags::OPEN));
    assert_eq!(st.queen_add_rule(RegionId::Balamb), Some(RuleFlags::SAME));
    assert_eq!(st.queen_add_rule(RegionId::Balamb), Some(RuleFlags::PLUS));
    assert_eq!(st.queen_add_rule(RegionId::Balamb), Some(RuleFlags::RANDOM));
    assert_eq!(
        st.queen_add_rule(RegionId::Balamb),
        Some(RuleFlags::SUDDEN_DEATH)
    );
    assert_eq!(
        st.queen_add_rule(RegionId::Balamb),
        Some(RuleFlags::SAME_WALL)
    );
    assert_eq!(
        st.queen_add_rule(RegionId::Balamb),
        Some(RuleFlags::ELEMENTAL)
    );
    assert_eq!(st.queen_add_rule(RegionId::Balamb), None);
}

#[test]
fn trade_economy_spreads_dominant_rule_and_degenerates_directly_from_all_to_one() {
    let world = WorldCatalog::canonical();
    let mut st = WorldRulesState::from_catalog(world);
    let mut rng = Mulberry32::new(777);

    // Set every region to TradeRule::All, max dominance rating = 10, and high degeneration = 240.
    st.region_trade_rules = [TradeRule::All; 8];
    st.dominant_region = RegionId::Balamb;
    st.trade_rating = 10;
    st.degeneration = 240;
    assert!(st.is_high_degeneration());

    let mut saw_direct_drop_to_one = false;
    let mut saw_reset = false;
    for _ in 0..30 {
        let ev = st.on_match_accepted_trade_update(&mut rng);
        if let Some(region) = ev.degenerated_region {
            // T2/T3 critical invariant: All drops DIRECTLY to One (never Direct or Diff!).
            assert_eq!(st.trade_rule_for(region), TradeRule::One);
            saw_direct_drop_to_one = true;
        }
        if ev.degeneration_reset {
            assert_eq!(st.degeneration, 0);
            saw_reset = true;
        }
    }
    assert!(
        saw_direct_drop_to_one,
        "high degeneration must directly drop a region from All to One"
    );
    assert!(saw_reset, "degeneration > 250 must reset to 0");

    // Verify challenge dominant-region rating tracking & Queen drift.
    let mut st2 = WorldRulesState::from_catalog(world);
    st2.dominant_region = RegionId::Balamb;
    st2.trade_rating = 1;
    st2.on_challenge_trade_check(RegionId::Galbadia, false, &mut rng);
    assert_eq!(st2.trade_rating, 0);
    assert_eq!(st2.dominant_region, RegionId::Balamb);
    st2.on_challenge_trade_check(RegionId::Galbadia, false, &mut rng);
    assert_eq!(st2.dominant_region, RegionId::Galbadia);
}

#[test]
fn queen_jump_matrix_matches_exact_8x8_probabilities_and_crash_site_lock() {
    let world = WorldCatalog::canonical();
    let mut rng = Mulberry32::new(9001);

    // From Balamb: ONLY Dollet (3/8 = 37.5%) and Galbadia (5/8 = 62.5%).
    let mut dollet = 0usize;
    let mut galbadia = 0usize;
    let trials = 1_600usize;
    for _ in 0..trials {
        let mut st = WorldRulesState::from_catalog(world);
        st.queen_location = RegionId::Balamb;
        match st.move_queen(&mut rng) {
            RegionId::Dollet => dollet += 1,
            RegionId::Galbadia => galbadia += 1,
            other => panic!("Queen cannot jump from Balamb to {other:?}"),
        }
    }
    let dollet_ratio = dollet as f64 / trials as f64;
    assert!(
        (0.33..=0.42).contains(&dollet_ratio),
        "expected ~37.5% Dollet, got {dollet_ratio:.3}"
    );
    assert_eq!(dollet + galbadia, trials);

    // From Lunar Gate: never stays at Lunar, visits all other 7 regions.
    let mut visited = [false; 8];
    for _ in 0..200 {
        let mut st = WorldRulesState::from_catalog(world);
        st.queen_location = RegionId::Lunar;
        let dest = st.move_queen(&mut rng);
        assert_ne!(dest, RegionId::Lunar);
        visited[dest.index()] = true;
    }
    for r in RegionId::ALL {
        if r != RegionId::Lunar {
            assert!(visited[r.index()], "Lunar jump must reach {r:?}");
        }
    }

    // Locked at Crash Site: stays at Lunar forever.
    let mut locked = WorldRulesState::from_catalog(world);
    locked.queen_locked_at_crash_site = true;
    assert_eq!(locked.move_queen(&mut rng), RegionId::Lunar);
    assert_eq!(locked.queen_rare_return_chance(), 100);
}

// ============================================================================
// 3. CareerProfile: Starter Hand, Queen Quest, Caraway, CC Group, Lost Rares, JSON
// ============================================================================

#[test]
fn career_starts_with_authentic_seven_elevator_cards_and_34_unique_rare_holders() {
    let world = WorldCatalog::canonical();
    let mut profile = CareerProfile::new("Squall", world);

    assert_eq!(profile.seed_rank, 1);
    assert_eq!(profile.unique_owned_cards(), 7);
    for &cid in &STARTER_HAND_CARD_IDS {
        assert_eq!(profile.owned_count(cid), 1);
        assert!(profile.seen_cards[usize::from(cid)]);
    }
    assert_eq!(profile.active_deck, [0, 1, 3, 5, 6]);
    assert_eq!(profile.rare_holders.len(), 34); // 33 Lv8-10 + #47 PuPu

    // Deck validation rejects unowned card
    assert_eq!(
        profile.set_active_deck([0, 1, 3, 5, 109]),
        Err(CareerError::InsufficientCardCopies { card_id: 109 })
    );
    // Valid swap with starter card #9 succeeds
    assert!(profile.set_active_deck([0, 1, 3, 7, 9]).is_ok());
}

#[test]
fn queen_five_card_quest_dollet_son_recovery_and_direct_net_zero_no_move() {
    let cat = CardCatalog::canonical();
    let world = WorldCatalog::canonical();
    let mut rng = Mulberry32::new(555);
    let mut profile = CareerProfile::new("Squall", world);

    // Give player MiniMog (#80) and Alexander (#94) as if won from Running Boy & Piet.
    profile.rare_holders.insert(80, RareHolder::Player);
    profile.rare_holders.insert(94, RareHolder::Player);

    // Step 4 out-of-order (allowed!): lose Alexander (#94) to Queen -> creates Doomtrain (#97) at timber_bearded_bartender,
    // and moves Alexander (#94) to DolletArtistSon! Queen MUST jump to a new region.
    let before_loc = profile.world_rules.queen_location;
    let r4 = profile
        .apply_match_result(
            NPC_QUEEN_OF_CARDS,
            MatchOutcome::Win(Owner::Opponent),
            &single_transfer(TradeRule::One, 94, Owner::Player, Owner::Opponent),
            false,
            world,
            &mut rng,
        )
        .unwrap();
    assert_eq!(
        r4.queen_quest_created,
        vec![(4, 97, "timber_bearded_bartender".to_owned())]
    );
    assert!(r4.queen_moved_to.is_some());
    assert_ne!(profile.world_rules.queen_location, before_loc);
    assert_eq!(
        profile.rare_holder(97),
        Some(&RareHolder::Npc("timber_bearded_bartender".to_owned()))
    );
    assert_eq!(profile.rare_holder(94), Some(&RareHolder::DolletArtistSon));

    // Dollet Artist's Son now has Alexander (#94) in his public pool prior!
    let son_setup = profile
        .build_npc_match_setup(NPC_DOLLET_ARTIST_SON, false, cat, world, &mut rng)
        .unwrap();
    assert!(
        son_setup
            .opponent_pool_prior
            .possible_rare_cards
            .contains(&94)
    );

    // Win Alexander (#94) back from Dollet Artist's Son!
    profile
        .apply_match_result(
            NPC_DOLLET_ARTIST_SON,
            MatchOutcome::Win(Owner::Player),
            &single_transfer(TradeRule::One, 94, Owner::Opponent, Owner::Player),
            false,
            world,
            &mut rng,
        )
        .unwrap();
    assert_eq!(profile.rare_holder(94), Some(&RareHolder::Player));

    // Step 5 (requires Step 4, now satisfied!): win Doomtrain (#97) then lose it to Queen -> creates Phoenix (#95)!
    profile.rare_holders.insert(97, RareHolder::Player);
    let r5 = profile
        .apply_match_result(
            NPC_QUEEN_OF_CARDS,
            MatchOutcome::Win(Owner::Opponent),
            &single_transfer(TradeRule::One, 97, Owner::Player, Owner::Opponent),
            false,
            world,
            &mut rng,
        )
        .unwrap();
    assert_eq!(
        r5.queen_quest_created,
        vec![(5, 95, "esthar_presidential_aide".to_owned())]
    );
    assert_eq!(
        profile.rare_holder(95),
        Some(&RareHolder::Npc("esthar_presidential_aide".to_owned()))
    );
    assert_eq!(profile.rare_holder(97), Some(&RareHolder::DolletArtistSon));

    // Direct trade net-zero boundary (T3): win 1 rare from Queen AND lose 1 rare to Queen in same match -> Queen does NOT move!
    profile.rare_holders.insert(103, RareHolder::QueenOfCards);
    let loc_before_direct = profile.world_rules.queen_location;
    let direct_net_zero = TradeSettlement {
        rule: TradeRule::Direct,
        no_claim: false,
        transfers: vec![
            TradeTransfer {
                card_id: 103,
                from: Owner::Opponent,
                to: Owner::Player,
            },
            TradeTransfer {
                card_id: 80,
                from: Owner::Player,
                to: Owner::Opponent,
            },
        ],
    };
    let r_direct = profile
        .apply_match_result(
            NPC_QUEEN_OF_CARDS,
            MatchOutcome::Draw,
            &direct_net_zero,
            false,
            world,
            &mut rng,
        )
        .unwrap();
    assert_eq!(
        r_direct.queen_moved_to, None,
        "Queen must NOT move on net-zero rare exchange under Direct"
    );
    assert_eq!(profile.world_rules.queen_location, loc_before_direct);
    // Step 1 (MiniMog #80 -> Kiros #100) still triggered!
    assert_eq!(
        r_direct.queen_quest_created,
        vec![(1, 100, "deling_man_in_black".to_owned())]
    );
}

#[test]
fn caraway_ifrit_to_rinoa_event_and_martine_recovery() {
    let cat = CardCatalog::canonical();
    let world = WorldCatalog::canonical();
    let mut rng = Mulberry32::new(321);
    let mut profile = CareerProfile::new("Squall", world);

    // Complete Fire Cavern trial to win Ifrit (#84).
    let rewards = profile.complete_trial("trial_fire_cavern", world).unwrap();
    assert_eq!(rewards, vec![IFRIT_CARD_ID]);
    assert_eq!(
        profile.rare_holder(IFRIT_CARD_ID),
        Some(&RareHolder::Player)
    );

    // Before losing Ifrit: Caraway plays Lv1 only and does NOT offer Rinoa (#106).
    let before = profile
        .build_npc_match_setup(NPC_GENERAL_CARAWAY, false, cat, world, &mut rng)
        .unwrap();
    assert_eq!(before.opponent_pool_prior.allowed_levels, vec![1]);
    assert!(
        !before
            .opponent_pool_prior
            .possible_rare_cards
            .contains(&RINOA_CARD_ID)
    );

    // Lose Ifrit (#84) to General Caraway -> triggers event & moves Ifrit to FH Master Martine!
    let report = profile
        .apply_match_result(
            NPC_GENERAL_CARAWAY,
            MatchOutcome::Win(Owner::Opponent),
            &single_transfer(
                TradeRule::One,
                IFRIT_CARD_ID,
                Owner::Player,
                Owner::Opponent,
            ),
            false,
            world,
            &mut rng,
        )
        .unwrap();
    assert!(report.caraway_ifrit_triggered);
    assert!(profile.caraway_ifrit_event_triggered);
    assert_eq!(
        profile.rare_holder(IFRIT_CARD_ID),
        Some(&RareHolder::Npc(NPC_MASTER_MARTINE.to_owned()))
    );

    // After event: Caraway unlocks Lv1-4 + Rinoa (#106), and Master Martine holds Ifrit (#84)!
    let after = profile
        .build_npc_match_setup(NPC_GENERAL_CARAWAY, false, cat, world, &mut rng)
        .unwrap();
    assert_eq!(after.opponent_pool_prior.allowed_levels, vec![1, 2, 3, 4]);
    assert!(
        after
            .opponent_pool_prior
            .possible_rare_cards
            .contains(&RINOA_CARD_ID)
    );

    let martine = profile
        .build_npc_match_setup(NPC_MASTER_MARTINE, false, cat, world, &mut rng)
        .unwrap();
    assert!(
        martine
            .opponent_pool_prior
            .possible_rare_cards
            .contains(&IFRIT_CARD_ID)
    );
}

#[test]
fn cc_group_15_win_unlock_chain_and_ragnarok_recovery_excludes_pupu() {
    let cat = CardCatalog::canonical();
    let world = WorldCatalog::canonical();
    let mut rng = Mulberry32::new(888);
    let mut profile = CareerProfile::new("Squall", world);

    // Locked initially
    assert!(!profile.is_cc_group_unlocked());
    assert_eq!(
        profile.build_npc_match_setup("cc_jack", false, cat, world, &mut rng),
        Err(CareerError::NpcLocked("cc_jack".to_owned()))
    );
    assert_eq!(
        profile.build_npc_match_setup(NPC_RAGNAROK_CC_DIAMOND, false, cat, world, &mut rng),
        Err(CareerError::NpcLocked(NPC_RAGNAROK_CC_DIAMOND.to_owned()))
    );

    // Win 15 matches in Balamb Garden
    for _ in 0..CC_UNLOCK_BALAMB_GARDEN_WINS {
        profile
            .apply_match_result(
                "bg_gatekeeper",
                MatchOutcome::Win(Owner::Player),
                &empty_settlement(TradeRule::One),
                false,
                world,
                &mut rng,
            )
            .unwrap();
    }
    assert!(profile.is_cc_group_unlocked());
    assert!(profile.is_cc_member_unlocked("cc_jack", world));
    assert!(!profile.is_cc_member_unlocked("cc_club", world));

    // Beat the mandatory CC chain in order (plus optional Joker after Jack).
    let chain = [
        "cc_jack",
        "cc_joker",
        "cc_club",
        "cc_diamond",
        "cc_spade",
        "cc_heart",
        "bg_dr_kadowaki",
        NPC_CC_KING,
    ];
    for npc_id in chain {
        assert!(
            profile.is_cc_member_unlocked(npc_id, world),
            "{npc_id} should now be unlocked"
        );
        let rep = profile
            .apply_match_result(
                npc_id,
                MatchOutcome::Win(Owner::Player),
                &empty_settlement(TradeRule::One),
                false,
                world,
                &mut rng,
            )
            .unwrap();
        assert_eq!(rep.cc_defeated_now.as_deref(), Some(npc_id));
        if npc_id == NPC_CC_KING {
            assert!(rep.ragnarok_unlocked);
        }
    }
    assert!(profile.is_ragnarok_cc_unlocked());

    // Ragnarok CC Diamond can recover all 33 unowned Lv8-10 rares, STRICTLY excluding PuPu (#47)!
    let diamond = profile
        .build_npc_match_setup(NPC_RAGNAROK_CC_DIAMOND, false, cat, world, &mut rng)
        .unwrap();
    assert_eq!(diamond.opponent_pool_prior.possible_rare_cards.len(), 33);
    assert!(
        !diamond
            .opponent_pool_prior
            .possible_rare_cards
            .contains(&PUPU_CARD_ID)
    );
    for cid in FIRST_RARE_CARD_ID..CARD_COUNT as u8 {
        assert!(
            diamond
                .opponent_pool_prior
                .possible_rare_cards
                .contains(&cid)
        );
    }
}

#[test]
fn lost_rare_card_retention_balamb_resetter_endgame_crash_site_and_json_roundtrip() {
    let cat = CardCatalog::canonical();
    let world = WorldCatalog::canonical();
    let mut rng = Mulberry32::new(404);
    let mut profile = CareerProfile::new("Squall", world);

    // Grant Quistis (#103) then lose it to a standard NPC (`bg_gatekeeper`).
    profile
        .rare_holders
        .insert(QUISTIS_CARD_ID, RareHolder::Player);
    profile
        .apply_match_result(
            "bg_gatekeeper",
            MatchOutcome::Win(Owner::Opponent),
            &single_transfer(
                TradeRule::One,
                QUISTIS_CARD_ID,
                Owner::Player,
                Owner::Opponent,
            ),
            false,
            world,
            &mut rng,
        )
        .unwrap();
    assert_eq!(
        profile.rare_holder(QUISTIS_CARD_ID),
        Some(&RareHolder::LostToNpc("bg_gatekeeper".to_owned()))
    );

    // That NPC now includes Quistis (#103) in its match pool and deals it reliably (80% rate).
    let mut dealt_back = false;
    for _ in 0..20 {
        let setup = profile
            .build_npc_match_setup("bg_gatekeeper", false, cat, world, &mut rng)
            .unwrap();
        assert!(
            setup
                .opponent_pool_prior
                .possible_rare_cards
                .contains(&QUISTIS_CARD_ID)
        );
        if setup.opponent_hand.contains(&QUISTIS_CARD_ID) {
            dealt_back = true;
            break;
        }
    }
    assert!(
        dealt_back,
        "NPC holding lost rare card must deal it for recovery"
    );

    // Challenging Balamb Rule Resetter clears Balamb's rules.
    assert!(
        profile
            .world_rules
            .rules_for(RegionId::Balamb)
            .has(RuleFlags::OPEN)
    );
    let reset_rep = profile
        .apply_match_result(
            NPC_BALAMB_RULE_RESETTER,
            MatchOutcome::Win(Owner::Player),
            &empty_settlement(TradeRule::One),
            false,
            world,
            &mut rng,
        )
        .unwrap();
    assert!(reset_rep.balamb_rules_reset);
    assert_eq!(
        profile.world_rules.rules_for(RegionId::Balamb),
        RuleFlags::empty()
    );

    // Endgame Crash Site Queen uses fixed all-except-Open + One and deals uncreated Queen Quest cards.
    profile.enter_endgame_crash_site();
    let crash = profile
        .build_npc_match_setup(NPC_QUEEN_CRASH_SITE, false, cat, world, &mut rng)
        .unwrap();
    assert_eq!(crash.rules.0, RuleFlags::VALID_MASK & !RuleFlags::OPEN);
    assert_eq!(crash.trade_rule, TradeRule::One);
    assert!(crash.opponent_pool_prior.possible_rare_cards.contains(&100)); // Kiros

    // Trial rank gating & UFO PuPu reward
    assert!(!profile.is_trial_unlocked("trial_ufo_pupu", world));
    assert!(matches!(
        profile.complete_trial("trial_ufo_pupu", world),
        Err(CareerError::TrialLocked { required: 8, .. })
    ));
    profile.seed_rank = 8;
    let pupu_reward = profile.complete_trial("trial_ufo_pupu", world).unwrap();
    assert_eq!(pupu_reward, vec![PUPU_CARD_ID]);
    assert_eq!(profile.owned_count(PUPU_CARD_ID), 1);
    assert_eq!(profile.rare_holder(PUPU_CARD_ID), Some(&RareHolder::Player));

    // Full CareerProfile JSON serialization roundtrip!
    let json = profile.to_json_string().unwrap();
    let restored = CareerProfile::from_json_str(&json).unwrap();
    assert_eq!(restored, profile);
}
