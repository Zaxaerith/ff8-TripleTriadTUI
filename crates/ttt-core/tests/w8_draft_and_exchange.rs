// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeSet;

use ttt_core::{
    CardCatalog, CareerProfile, DEFAULT_CARD_BACK_ID, DRAFT_ABOLISH_COST, DRAFT_HONOR_BONUS,
    DRAFT_REGIONS, DRAFT_WIN_POINTS, DraftError, DraftHistory, DraftMode, DraftPhase, DraftReward,
    DraftRunState, EXCHANGE_CATALOG, ExchangeError, ExchangeItem, ExchangeState,
    FIRST_RARE_CARD_ID, MatchOutcome, Owner, PUPU_CARD_ID, RareHolder, RegionId, RuleFlags,
    RuleProfile, TradeRule, WorldCatalog, WorldRulesState,
};

fn finish_draft(run: &mut DraftRunState) {
    for round in 0..5 {
        assert_eq!(run.draft_round(), Some(round));
        run.pick_card(0).unwrap();
    }
    assert_eq!(run.phase(), DraftPhase::Ready);
    assert_eq!(run.deck().len(), 5);
    assert_eq!(run.current_offer(), None);
}

#[test]
fn five_draft_offers_reproduce_and_stay_in_the_level_ladder() {
    let seed = 0x9abc_def0_1234_5678;
    let mut run = DraftRunState::new(seed);
    let mut same = DraftRunState::new(seed);
    let different = DraftRunState::new(seed ^ (1 << 40));
    assert_ne!(run.current_offer(), different.current_offer());
    assert_eq!(run.retries_remaining(), 1);
    let catalog = CardCatalog::canonical();

    for (round, (low, high)) in [(1, 3), (1, 3), (3, 5), (3, 5), (5, 7)]
        .into_iter()
        .enumerate()
    {
        let offer = run.current_offer().unwrap();
        assert_eq!(same.current_offer(), Some(offer));
        assert_eq!(offer.into_iter().collect::<BTreeSet<_>>().len(), 3);
        for id in offer {
            assert!((low..=high).contains(&catalog.card(id).level));
            assert_ne!(id, PUPU_CARD_ID);
        }
        let before = run.clone();
        assert_eq!(run.pick_card(3), Err(DraftError::InvalidPickSlot(3)));
        assert_eq!(run, before);
        let slot = round % 3;
        assert_eq!(run.pick_card(slot).unwrap(), offer[slot]);
        same.pick_card(slot).unwrap();
    }
    assert_eq!(run, same);
    assert_eq!(run.deck().len(), 5);
    assert_eq!(run.phase(), DraftPhase::Ready);
    assert!(run.pick_card(0).is_err());
    assert_eq!(
        serde_json::from_str::<DraftRunState>(&serde_json::to_string(&run).unwrap()).unwrap(),
        run
    );
}

#[test]
fn expedition_advances_through_all_regions_with_exclusive_rewards_and_history() {
    let mut history = DraftHistory::default();
    let mut run = history.start_run(42, DraftMode::Standard);
    assert_eq!(history.total_runs, 1);
    assert_eq!(history.recent_seed, Some(42));
    assert_eq!(
        history.record_finished(&mut run),
        Err(DraftError::NotFinished)
    );
    finish_draft(&mut run);
    let catalog = CardCatalog::canonical();
    let world = WorldCatalog::canonical();
    let mut rare_ids = BTreeSet::new();

    for (index, region) in DRAFT_REGIONS.into_iter().enumerate() {
        let stage = run.current_stage().unwrap().clone();
        assert_eq!(stage.region, region);
        let canonical = world.region(region).unwrap().initial_rule_flags();
        let expected = if region == RegionId::Dollet {
            canonical.without(RuleFlags::RANDOM)
        } else {
            canonical
        };
        assert_eq!(stage.rules, expected);
        assert_eq!(
            stage
                .opponent_hand
                .into_iter()
                .collect::<BTreeSet<_>>()
                .len(),
            5
        );
        for id in stage.opponent_hand {
            let level = catalog.card(id).level;
            assert!((stage.level_range.0..=stage.level_range.1).contains(&level));
            assert_ne!(id, PUPU_CARD_ID);
            if id >= FIRST_RARE_CARD_ID {
                assert!(rare_ids.insert(id));
            }
        }

        let state = run.start_match().unwrap();
        assert_eq!(state.profile(), RuleProfile::Ps1Canonical);
        assert_eq!(state.rules(), expected);
        assert_eq!(state.trade_rule(), TradeRule::None);
        assert!(state.no_claim());
        assert_eq!(state.initial_hand(Owner::Opponent), &stage.opponent_hand);
        let mut match_deck = state.initial_hand(Owner::Player).to_vec();
        let mut expedition_deck = run.deck().to_vec();
        match_deck.sort_unstable();
        expedition_deck.sort_unstable();
        assert_eq!(match_deck, expedition_deck);
        assert_eq!(run.match_state().unwrap(), state);
        assert!(run.start_match().is_err());
        assert_eq!(
            run.record_match_result(MatchOutcome::Win(Owner::Player))
                .unwrap(),
            DraftPhase::Reward
        );
        assert!(
            run.record_match_result(MatchOutcome::Win(Owner::Player))
                .is_err()
        );
        assert_eq!(run.cleared_stages(), (index + 1) as u8);
        let options = run.reward_options().unwrap();
        assert_eq!(options.opponent_hand, stage.opponent_hand);

        if index == 1 {
            let before = run.clone();
            assert_eq!(
                run.choose_reward(DraftReward::AbolishRule {
                    rule_bit: RuleFlags::RANDOM | RuleFlags::ELEMENTAL
                }),
                Err(DraftError::InvalidAbolition(
                    RuleFlags::RANDOM | RuleFlags::ELEMENTAL
                ))
            );
            assert_eq!(
                run.choose_reward(DraftReward::Honor),
                Err(DraftError::HonorUnavailable)
            );
            assert_eq!(run, before);
            assert!(options.abolishable_rules.has(RuleFlags::RANDOM));
            assert_eq!(run.next_stage().unwrap().region, RegionId::Dollet);
            let points = run.points();
            run.choose_reward(DraftReward::AbolishRule {
                rule_bit: RuleFlags::RANDOM,
            })
            .unwrap();
            assert_eq!(run.points(), points - DRAFT_ABOLISH_COST);
        } else if index == 7 {
            assert!(options.honor_available);
            assert_eq!(run.next_stage(), None);
            assert_eq!(
                run.choose_reward(DraftReward::Honor).unwrap(),
                DraftPhase::Completed
            );
        } else {
            let before = run.clone();
            assert_eq!(
                run.choose_reward(DraftReward::TakeCard {
                    opponent_slot: 5,
                    deck_slot: 0
                }),
                Err(DraftError::InvalidRewardSlot(5))
            );
            assert_eq!(run, before);
            run.choose_reward(DraftReward::TakeCard {
                opponent_slot: 0,
                deck_slot: index % 5,
            })
            .unwrap();
            assert_eq!(run.deck()[index % 5], stage.opponent_hand[0]);
        }
        assert!(run.choose_reward(DraftReward::Honor).is_err());
        run = serde_json::from_str(&serde_json::to_string(&run).unwrap()).unwrap();
    }

    assert_eq!(run.phase(), DraftPhase::Completed);
    assert_eq!(run.cleared_stages(), 8);
    assert_eq!(
        run.points(),
        8 * DRAFT_WIN_POINTS - DRAFT_ABOLISH_COST + DRAFT_HONOR_BONUS
    );
    assert_eq!(run.best_win_streak(), 8);
    assert!(run.start_match().is_err());
    history.record_finished(&mut run).unwrap();
    assert_eq!(history.completed_runs, 1);
    assert_eq!(history.highest_win_streak, 8);
    assert_eq!(history.best_points, run.points());
    assert_eq!(
        history.record_finished(&mut run),
        Err(DraftError::AlreadyRecorded)
    );
    assert_eq!(
        serde_json::from_str::<DraftHistory>(&serde_json::to_string(&history).unwrap()).unwrap(),
        history
    );
}

#[test]
fn regroup_is_single_use_hardcore_has_no_retry_and_draws_rematch() {
    let mut run = DraftRunState::new(11);
    finish_draft(&mut run);
    let first = run.start_match().unwrap();
    run.record_match_result(MatchOutcome::Draw).unwrap();
    assert_eq!(run.retries_remaining(), 1);
    assert_eq!(run.phase(), DraftPhase::Ready);
    let second = run.start_match().unwrap();
    assert_ne!(first.seed(), second.seed());
    assert_eq!(
        first.initial_hand(Owner::Opponent),
        second.initial_hand(Owner::Opponent)
    );
    run.record_match_result(MatchOutcome::Win(Owner::Opponent))
        .unwrap();
    assert_eq!(run.retries_remaining(), 0);
    assert_eq!(run.cleared_stages(), 0);
    assert_eq!(run.phase(), DraftPhase::Ready);
    assert!(
        run.record_match_result(MatchOutcome::Win(Owner::Opponent))
            .is_err()
    );
    run.start_match().unwrap();
    assert_eq!(
        run.record_match_result(MatchOutcome::Win(Owner::Opponent))
            .unwrap(),
        DraftPhase::Failed
    );

    let mut history = DraftHistory::default();
    history.record_finished(&mut run).unwrap();
    assert_eq!(history.total_runs, 1);
    assert_eq!(history.completed_runs, 0);
    let mut hardcore = history.start_run(11, DraftMode::Hardcore);
    assert_eq!(hardcore.retries_remaining(), 0);
    finish_draft(&mut hardcore);
    hardcore.start_match().unwrap();
    assert_eq!(
        hardcore
            .record_match_result(MatchOutcome::Win(Owner::Opponent))
            .unwrap(),
        DraftPhase::Failed
    );
    history.record_finished(&mut hardcore).unwrap();
    assert_eq!(history.total_runs, 2);
    assert_eq!(history.completed_runs, 0);
}

#[test]
fn exchange_protects_bottom_copies_and_singletons_and_rejects_reunlock() {
    let mut career = CareerProfile::default();
    career.common_counts[0] = 4;
    career.common_counts[1] = 4;
    career.common_counts[11] = 4;
    career.common_counts[76] = 2;
    career.common_counts[usize::from(PUPU_CARD_ID)] = 100;
    career.rare_holders.insert(PUPU_CARD_ID, RareHolder::Player);
    career.rare_holders.insert(109, RareHolder::Player);
    let rares_before = career.rare_holders.clone();
    let counts_before = career.common_counts.clone();
    assert_eq!(career.surplus_card_count(), 10);
    assert!(!career.can_exchange("card_back_griever"));
    assert!(career.can_exchange("card_back_seed"));
    let receipt = career.redeem_exchange("card_back_seed").unwrap();
    assert_eq!(receipt.item, ExchangeItem::CardBackSeed);
    assert_eq!(receipt.consumed, vec![(0, 3), (1, 3), (11, 3), (76, 1)]);
    assert_eq!(career.surplus_card_count(), 0);
    for (id, before) in counts_before.into_iter().enumerate() {
        if id == usize::from(PUPU_CARD_ID) {
            assert_eq!(career.common_counts[id], before);
        } else {
            assert_eq!(career.common_counts[id], u8::from(before > 0));
        }
    }
    assert_eq!(career.rare_holders, rares_before);
    career.common_counts[0] = 30;
    let before = career.clone();
    assert!(!career.can_exchange("card_back_seed"));
    assert_eq!(
        career.redeem_exchange("card_back_seed"),
        Err(ExchangeError::AlreadyUnlocked("card_back_seed".to_owned()))
    );
    assert_eq!(career, before);

    assert_eq!(career.exchange.equipped_card_back, DEFAULT_CARD_BACK_ID);
    career.equip_card_back("card_back_seed").unwrap();
    assert_eq!(career.exchange.equipped_card_back, "card_back_seed");
    assert_eq!(
        career.equip_card_back("card_back_griever"),
        Err(ExchangeError::CardBackLocked(
            "card_back_griever".to_owned()
        ))
    );
    assert!(career.equip_card_back("queen_radar").is_err());
    career.equip_card_back(DEFAULT_CARD_BACK_ID).unwrap();
    assert_eq!(career.exchange.equipped_card_back, DEFAULT_CARD_BACK_ID);
}

#[test]
fn exchange_catalog_costs_and_repeatable_tickets_use_largest_stacks_first() {
    let expected = [
        ("card_back_seed", 10),
        ("card_back_griever", 20),
        ("card_back_ragnarok", 30),
        ("card_back_chocobo", 15),
        ("queen_radar", 25),
        ("rule_survey_ticket", 5),
    ];
    for (item, (id, cost)) in EXCHANGE_CATALOG.into_iter().zip(expected) {
        assert_eq!(item.id(), id);
        assert_eq!(item.cost(), cost);
        assert_eq!(ExchangeItem::from_id(id), Some(item));
    }
    let mut career = CareerProfile::default();
    career.common_counts[0] = 6;
    career.common_counts[1] = 7;
    career.common_counts[11] = 6;
    let receipt = career.redeem_exchange("rule_survey_ticket").unwrap();
    assert_eq!(receipt.consumed, vec![(0, 2), (1, 2), (11, 1)]);
    career.redeem_exchange("rule_survey_ticket").unwrap();
    assert_eq!(career.exchange.rule_survey_tickets, 2);
    career.exchange.rule_survey_tickets = u16::MAX;
    let before = career.clone();
    assert_eq!(
        career.redeem_exchange("rule_survey_ticket"),
        Err(ExchangeError::TicketLimit)
    );
    assert_eq!(career, before);
}

#[test]
fn radar_and_survey_use_live_world_state_and_consume_only_tickets() {
    let mut career = CareerProfile::default();
    assert!(career.queen_radar().is_none());
    assert_eq!(
        career.use_rule_survey_ticket(RegionId::Galbadia),
        Err(ExchangeError::NoSurveyTicket)
    );
    career.common_counts[0] = 100;
    career.common_counts[1] = 100;
    for item in EXCHANGE_CATALOG {
        career.redeem_exchange(item.id()).unwrap();
    }
    for item in EXCHANGE_CATALOG
        .into_iter()
        .filter(|item| item.is_card_back())
    {
        career.equip_card_back(item.id()).unwrap();
    }
    career.redeem_exchange("rule_survey_ticket").unwrap();
    let radar = career.queen_radar().unwrap();
    assert_eq!(radar.location, RegionId::Balamb);
    assert_eq!(
        radar.jump_weights,
        WorldRulesState::queen_jump_weights(RegionId::Balamb)
    );
    assert_eq!(radar.jump_weight_total, 8);
    career.world_rules.degeneration = 150;
    assert!(career.queen_radar().unwrap().high_degeneration);
    career.world_rules.queen_location = RegionId::Lunar;
    career.world_rules.queen_locked_at_crash_site = true;
    let locked = career.queen_radar().unwrap();
    assert_eq!(locked.jump_weight_total, 1);
    assert_eq!(
        locked.jump_weights[RegionId::Lunar.index()],
        (RegionId::Lunar, 1)
    );

    let world_before = career.world_rules.clone();
    let counts_before = career.common_counts.clone();
    assert_eq!(
        career.use_rule_survey_ticket(RegionId::Balamb),
        Err(ExchangeError::NoRuleSurvey(RegionId::Balamb))
    );
    assert_eq!(career.exchange.rule_survey_tickets, 2);
    let survey = career.use_rule_survey_ticket(RegionId::Galbadia).unwrap();
    assert_eq!(
        survey.spreadable_rules,
        RuleFlags::from_bits(RuleFlags::OPEN)
    );
    assert_eq!(
        survey.abolishable_rules,
        RuleFlags::from_bits(RuleFlags::SAME)
    );
    assert_eq!(
        (
            survey.spread_chance_bps,
            survey.abolish_chance_bps,
            survey.no_change_chance_bps
        ),
        (2500, 468, 7032)
    );
    let overflow = career.use_rule_survey_ticket(RegionId::Lunar).unwrap();
    assert_eq!(
        (
            overflow.spread_chance_bps,
            overflow.abolish_chance_bps,
            overflow.no_change_chance_bps
        ),
        (0, 5000, 5000)
    );
    assert_eq!(career.exchange.rule_survey_tickets, 0);
    assert_eq!(career.world_rules, world_before);
    assert_eq!(career.common_counts, counts_before);
}

#[test]
fn previous_career_json_and_new_exchange_state_round_trip() {
    let original = CareerProfile::default();
    let mut legacy = serde_json::to_value(&original).unwrap();
    legacy.as_object_mut().unwrap().remove("exchange");
    let mut restored = CareerProfile::from_json_str(&legacy.to_string()).unwrap();
    assert_eq!(restored, original);
    assert_eq!(restored.exchange, ExchangeState::default());
    restored.common_counts[0] = 100;
    restored.redeem_exchange("card_back_griever").unwrap();
    restored.redeem_exchange("queen_radar").unwrap();
    restored.redeem_exchange("rule_survey_ticket").unwrap();
    restored.equip_card_back("card_back_griever").unwrap();
    assert_eq!(
        CareerProfile::from_json_str(&restored.to_json_string().unwrap()).unwrap(),
        restored
    );
}
