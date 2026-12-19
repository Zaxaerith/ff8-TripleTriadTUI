// SPDX-License-Identifier: GPL-3.0-only
//! End-to-end headless smoke coverage for the W8 screens and their actions.

use super::*;
use crate::input::AnimSpeed;
use crate::renderer::sprite_loader::{SpriteOrigin, SpriteRegistry};
use crate::storage::{AiThreads, PersistedSettings};
use ratatui::{Terminal, backend::TestBackend};
use ttt_ai::{
    CoachPlyAnalysis, CoachSideSummary, MoveGrade, PuzzleVerdict, PuzzleVerificationReport,
    ReplayCoachReport,
};
use ttt_core::{
    DraftMode, DraftPhase, DraftReward, MatchConfig, MatchOutcome, MoveAction, NPC_QUEEN_OF_CARDS,
};
use unicode_width::UnicodeWidthStr;

fn app() -> App {
    App::new_in_memory(Some(Locale::En), Some(ThemeId::FF8Classic))
}

fn render(app: &mut App, w: u16, h: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    for rect in app
        .hits
        .button_rects
        .iter()
        .chain(&app.hits.list_rows)
        .chain(&app.hits.modal_button_rects)
    {
        assert!(rect.right() <= w && rect.bottom() <= h);
    }
    let mut text = String::new();
    for y in 0..h {
        let mut x = 0;
        while x < w {
            let symbol = terminal.backend().buffer()[(x, y)].symbol();
            text.push_str(symbol);
            x += symbol.width().max(1) as u16;
        }
        text.push('\n');
    }
    text
}

#[test]
fn queen_appears_in_only_the_current_residence() {
    let mut app = app();
    app.open_career_world();
    for (idx, region) in RegionId::ALL.into_iter().enumerate() {
        let expected = match region {
            RegionId::Balamb => "balamb_town",
            RegionId::Galbadia => "deling_city",
            RegionId::Dollet => "dollet_pub",
            RegionId::Fh => "fh_town",
            RegionId::Trabia => "shumi_village",
            RegionId::Centra => "winhill",
            RegionId::Esthar => "esthar_city",
            RegionId::Lunar => "lunar_gate",
        };
        app.career_region_idx = idx;
        app.career.world_rules.queen_location = region;
        let sublocs = app.sublocations_for_selected_region();
        for (sub_idx, (id, _)) in sublocs.iter().enumerate() {
            app.career_subloc_idx = sub_idx;
            let found = app
                .current_career_entries()
                .iter()
                .any(|e| matches!(e,career::CareerEntry::Npc(npc) if npc==NPC_QUEEN_OF_CARDS));
            assert_eq!(found, id == expected, "{region:?}/{id}");
        }
    }
}

#[test]
fn expedition_draft_pick_battle_bridge_reward_and_persistence_render() {
    let mut app = app();
    app.controls.anim_speed = AnimSpeed::Instant;
    app.open_draft();
    for ch in ['4', '2'] {
        app.on_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    render(&mut app, 80, 24);
    app.dispatch_action(InputAction::MoveDown);
    app.dispatch_action(InputAction::Confirm);
    assert_eq!(app.draft.save.run.as_ref().unwrap().seed(), 42);
    for round in 0..5 {
        for (w, h) in [(120, 40), (80, 24)] {
            let text = render(&mut app, w, h);
            assert!(text.contains(&format!("Round {}/5", round + 1)), "{text}");
            assert_eq!(app.hits.list_rows.len(), 3);
        }
        app.dispatch_action(InputAction::Confirm);
    }
    assert_eq!(
        app.draft.save.run.as_ref().unwrap().phase(),
        DraftPhase::Ready
    );
    render(&mut app, 120, 40);
    app.dispatch_action(InputAction::Confirm);
    assert_eq!(app.screen, ScreenMode::Tabletop);
    assert_eq!(
        app.draft.save.run.as_ref().unwrap().phase(),
        DraftPhase::InBattle
    );
    app.leave_draft_match();
    app.draft
        .save
        .run
        .as_mut()
        .unwrap()
        .record_match_result(MatchOutcome::Win(Owner::Player))
        .unwrap();
    render(&mut app, 80, 24);
    app.dispatch_action(InputAction::Confirm);
    render(&mut app, 120, 40);
    app.dispatch_action(InputAction::Confirm);
    render(&mut app, 80, 24);
    app.dispatch_action(InputAction::Confirm);
    assert_eq!(
        app.draft.save.run.as_ref().unwrap().phase(),
        DraftPhase::Ready
    );
    let persisted = PersistedSettings {
        draft: app.draft.save.clone(),
        ai_threads: AiThreads::Four,
        ..PersistedSettings::default()
    };
    let restored: PersistedSettings =
        serde_json::from_str(&serde_json::to_string(&persisted).unwrap()).unwrap();
    assert_eq!(restored.draft, persisted.draft);
    assert_eq!(restored.ai_threads.count(), 4);
    let old: PersistedSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(old.ai_threads.count(), 1);
    assert!(old.draft.run.is_none());
}

#[test]
fn exchange_card_backs_equip_radar_and_survey() {
    let mut app = app();
    app.career.common_counts.fill(9);
    let registry = SpriteRegistry::load_builtin_only();
    for id in [
        "default",
        "card_back_seed",
        "card_back_griever",
        "card_back_ragnarok",
        "card_back_chocobo",
    ] {
        let sprite = registry.card_back(id).unwrap();
        assert_eq!(
            sprite.slug(),
            if id == "default" { "card_back" } else { id }
        );
        assert_eq!(sprite.origin, SpriteOrigin::EmbeddedAsset);
        assert_eq!(sprite.detail().map(|g| (g.width, g.height)), Some((32, 40)));
        assert_eq!(sprite.board().map(|g| (g.width, g.height)), Some((16, 20)));
    }
    assert!(registry.card_back("unknown_card_back").is_none());
    app.open_exchange(ScreenMode::Hub);
    render(&mut app, 120, 40);
    app.dispatch_action(InputAction::MoveDown);
    app.dispatch_action(InputAction::Confirm);
    app.dispatch_action(InputAction::Confirm);
    assert_eq!(app.career.exchange.equipped_card_back, "card_back_seed");
    render(&mut app, 80, 24);
    // A real closed-hand tabletop must show different pixel cells for differently equipped backs.
    app.screen = ScreenMode::Tabletop;
    app.quick_cfg.mode = MatchMode::VsAi(AiDifficulty::Novice);
    app.match_state = Some(
        MatchState::new(
            MatchConfig {
                first_turn: Some(Owner::Player),
                rules: RuleFlags::empty(),
                ..Default::default()
            },
            [0, 1, 2, 3, 4],
            [5, 6, 7, 8, 9],
        )
        .unwrap(),
    );
    let mut table = Terminal::new(TestBackend::new(120, 40)).unwrap();
    table.draw(|f| app.render(f)).unwrap();
    let hidden = app.hits.opponent_hand_rects[0];
    let first = table.backend().buffer().clone();
    app.career.redeem_exchange("card_back_griever").unwrap();
    app.career.equip_card_back("card_back_griever").unwrap();
    table.draw(|f| app.render(f)).unwrap();
    let next = table.backend().buffer();
    assert!(
        (hidden.y..hidden.bottom())
            .any(|y| (hidden.x..hidden.right()).any(|x| first[(x, y)] != next[(x, y)]))
    );
    app.career.equip_card_back("card_back_seed").unwrap();
    app.open_settings();
    assert!(render(&mut app, 120, 40).contains("SeeD Emblem Card Back"));
    app.open_gallery();
    assert_eq!(app.gallery_stage.cards[110].slug, "card_back_seed");
    render(&mut app, 120, 40);
    app.career.redeem_exchange("queen_radar").unwrap();
    app.career.redeem_exchange("rule_survey_ticket").unwrap();
    app.open_career_dossier();
    app.dossier_tab = 2;
    assert!(render(&mut app, 120, 40).contains("Destination Odds"));
    app.modal = ActiveModal::RuleMixPrompt {
        npc_id: "queen_of_cards".into(),
        region: RegionId::Galbadia,
        cursor: 3,
    };
    app.handle_modal_action(InputAction::Confirm);
    assert_eq!(app.career.exchange.rule_survey_tickets, 0);
    let survey = app.rule_survey.unwrap();
    let text = render(&mut app, 80, 24);
    for chance in [
        survey.spread_chance_bps,
        survey.abolish_chance_bps,
        survey.no_change_chance_bps,
    ] {
        assert!(
            text.contains(&format!("{:.2}%", f32::from(chance) / 100.0)),
            "{text}"
        );
    }
}

#[test]
fn coach_and_workshop_result_views_render_and_route() {
    let mut app = app();
    let mut state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    for cell in 0..9 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, app.data.catalog)
            .unwrap();
    }
    app.storage
        .save_replay("Coach test", state.export_replay(None))
        .unwrap();
    app.open_replays(ScreenMode::Hub);
    app.open_replay_entry(0);
    app.dispatch_action(InputAction::MoveUp);
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while app.replays.coach_report.is_none() && std::time::Instant::now() < deadline {
        app.tick(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        app.replays.coach_report.is_some(),
        "coach worker did not return"
    );
    app.dispatch_action(InputAction::MoveUp);
    let analysis = CoachPlyAnalysis {
        ply_index: 0,
        round_index: 0,
        round_ply: 0,
        side: state.first_turn(),
        played_move: MoveAction {
            hand_slot: 0,
            cell: 0,
        },
        played_diff: -4.0,
        best_move: MoveAction {
            hand_slot: 1,
            cell: 4,
        },
        best_diff: 2.0,
        best_pv: vec![MoveAction {
            hand_slot: 1,
            cell: 4,
        }],
        loss: 6.0,
        grade: MoveGrade::Blunder,
        depth: 9,
        exact: true,
    };
    app.replays.coach_report = Some(ReplayCoachReport {
        plies: vec![analysis],
        player: CoachSideSummary {
            accuracy_pct: 75.0,
            ..Default::default()
        },
        opponent: CoachSideSummary {
            accuracy_pct: 90.0,
            ..Default::default()
        },
        player_score_trend: vec![Some(-4.0); 9],
        opponent_score_trend: vec![Some(4.0); 9],
        turning_point_ply: Some(0),
        ..Default::default()
    });
    app.dispatch_action(InputAction::MoveUp);
    app.dispatch_action(InputAction::MoveDown);
    assert_eq!(app.replays.step_cursor, 1);
    for (w, h) in [(120, 40), (80, 24)] {
        let text = render(&mut app, w, h);
        assert!(
            text.contains("75.0%") && text.contains("??") && text.contains("Score Loss"),
            "{text}"
        );
        assert_eq!(app.hits.button_rects.len(), 8);
    }
    app.open_workshop();
    app.workshop.report = Some(PuzzleVerificationReport {
        verdict: PuzzleVerdict::ForcedWin,
        is_unique_winning_move: true,
        best_move: Some(MoveAction {
            hand_slot: 0,
            cell: 4,
        }),
        best_score_diff: Some(2.0),
        optimal_pv: Vec::new(),
        nodes: 100,
        elapsed_ms: 1,
        exact: true,
        suggested_stars: 3,
        remaining_empty_cells: 1,
        optimal_pv_uses_special: false,
    });
    for (w, h) in [(120, 40), (80, 24)] {
        let text = render(&mut app, w, h);
        assert!(
            text.contains("Forced Win")
                && text.contains("Unique Winning Move")
                && text.contains("★★★"),
            "{text}"
        );
    }
    app.dispatch_action(InputAction::InspectBoard);
    render(&mut app, 80, 24);
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while app.workshop.report.is_none() && std::time::Instant::now() < deadline {
        app.tick(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        app.workshop.report.is_some(),
        "verification worker did not return"
    );
}

const FROZEN_W8_KEYS: [&str; 77] = [
    "menu.draft",
    "menu.exchange",
    "draft.title",
    "draft.subtitle",
    "draft.round",
    "draft.pick_prompt",
    "draft.region_progress",
    "draft.current_deck",
    "draft.points",
    "draft.reward_title",
    "draft.reward_capture",
    "draft.reward_abolish",
    "draft.replace_prompt",
    "draft.abolish_prompt",
    "draft.victory",
    "draft.defeated",
    "draft.best_streak",
    "draft.completions",
    "draft.start",
    "draft.resume",
    "draft.abandon",
    "draft.abandon_prompt",
    "exchange.title",
    "exchange.surplus_total",
    "exchange.protection_note",
    "exchange.default",
    "exchange.default_description",
    "exchange.card_back_seed",
    "exchange.card_back_seed_description",
    "exchange.card_back_griever",
    "exchange.card_back_griever_description",
    "exchange.card_back_ragnarok",
    "exchange.card_back_ragnarok_description",
    "exchange.card_back_chocobo",
    "exchange.card_back_chocobo_description",
    "exchange.queen_radar",
    "exchange.queen_radar_description",
    "exchange.rule_survey_ticket",
    "exchange.rule_survey_ticket_description",
    "exchange.unlocked",
    "exchange.equipped",
    "exchange.redeemable",
    "exchange.insufficient",
    "exchange.next_move_probability",
    "exchange.trade_decay_heat",
    "exchange.trade_decay_tip",
    "exchange.cost",
    "exchange.redeem",
    "exchange.equip",
    "coach.title",
    "coach.start",
    "coach.analyzing",
    "coach.accuracy",
    "coach.score_chart",
    "coach.turning_point_tip",
    "coach.played_move",
    "coach.best_move",
    "coach.score_loss",
    "coach.previous_turning_point",
    "coach.next_turning_point",
    "coach.grade_brilliant",
    "coach.grade_best",
    "coach.grade_good",
    "coach.grade_inaccuracy",
    "coach.grade_mistake",
    "coach.grade_blunder",
    "coach.analysis_complete",
    "workshop.verify_button",
    "workshop.verify_running",
    "workshop.verify_win",
    "workshop.verify_draw",
    "workshop.verify_loss",
    "workshop.verify_unknown",
    "workshop.verify_unique",
    "workshop.verify_multiple",
    "workshop.verify_stars",
    "workshop.verify_best_move",
];

fn assert_localized(screen: &str, locale: Locale, keys: &[&str]) {
    let i18n = ttt_core::I18nTable::canonical();
    for key in FROZEN_W8_KEYS {
        assert!(!screen.contains(key), "{locale:?}: leaked {key}\n{screen}");
    }
    assert!(
        !screen.contains("{round}") && !screen.contains("{cleared}"),
        "{screen}"
    );
    for &key in keys {
        let actual = i18n.ui[key].get(locale);
        assert!(
            screen.contains(actual),
            "{locale:?} missing {key} ({actual})\n{screen}"
        );
    }
}

#[test]
fn wave8_frozen_keys_and_four_locale_render_contract() {
    let table = ttt_core::I18nTable::canonical();
    for locale in Locale::ALL {
        for key in FROZEN_W8_KEYS {
            let translation = table.ui[key].get(locale);
            assert!(
                !translation.is_empty() && translation != key,
                "{locale:?} {key}"
            );
        }
        for (key, token) in [
            ("draft.round", "{round}"),
            ("draft.region_progress", "{cleared}"),
        ] {
            assert_eq!(table.ui[key].get(locale).matches(token).count(), 1);
        }
    }
    let mut app = app();
    app.open_draft();
    app.dispatch_action(InputAction::MoveDown);
    app.dispatch_action(InputAction::Confirm);
    let mut state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            ..Default::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    for cell in 0..9 {
        state
            .apply_move(MoveAction { hand_slot: 0, cell }, app.data.catalog)
            .unwrap();
    }
    app.storage
        .save_replay("#1", state.export_replay(None))
        .unwrap();
    let grade = CoachPlyAnalysis {
        ply_index: 0,
        round_index: 0,
        round_ply: 0,
        side: state.first_turn(),
        played_move: MoveAction {
            hand_slot: 0,
            cell: 0,
        },
        played_diff: -4.0,
        best_move: MoveAction {
            hand_slot: 1,
            cell: 4,
        },
        best_diff: 2.0,
        best_pv: vec![],
        loss: 6.0,
        grade: MoveGrade::Blunder,
        depth: 9,
        exact: true,
    };
    let coach = ReplayCoachReport {
        plies: vec![grade],
        player_score_trend: vec![Some(-4.0); 9],
        opponent_score_trend: vec![Some(4.0); 9],
        turning_point_ply: Some(0),
        ..Default::default()
    };
    let verification = PuzzleVerificationReport {
        verdict: PuzzleVerdict::ForcedWin,
        is_unique_winning_move: true,
        best_move: Some(MoveAction {
            hand_slot: 0,
            cell: 4,
        }),
        best_score_diff: Some(2.0),
        optimal_pv: vec![],
        nodes: 10,
        elapsed_ms: 1,
        exact: true,
        suggested_stars: 3,
        remaining_empty_cells: 1,
        optimal_pv_uses_special: false,
    };
    for _ in 0..4 {
        app.dispatch_action(InputAction::NextLocale);
        let locale = app.locale;
        app.open_draft();
        app.dispatch_action(InputAction::MoveDown);
        app.dispatch_action(InputAction::Confirm);
        let screen = render(&mut app, 120, 40);
        assert_localized(
            &screen,
            locale,
            &["draft.title", "draft.pick_prompt", "draft.current_deck"],
        );
        assert!(screen.contains(&table.ui["draft.round"].get(locale).replace("{round}", "1")));
        assert!(
            screen.contains(
                &table.ui["draft.region_progress"]
                    .get(locale)
                    .replace("{cleared}", "0")
            )
        );
        app.open_exchange(ScreenMode::Hub);
        let screen = render(&mut app, 120, 40);
        assert_localized(
            &screen,
            locale,
            &[
                "exchange.title",
                "exchange.surplus_total",
                "exchange.default",
            ],
        );
        app.open_replays(ScreenMode::Hub);
        app.open_replay_entry(0);
        app.replays.coach_report = Some(coach.clone());
        app.dispatch_action(InputAction::MoveUp);
        app.dispatch_action(InputAction::MoveDown);
        let screen = render(&mut app, 120, 40);
        assert_localized(
            &screen,
            locale,
            &[
                "coach.title",
                "coach.accuracy",
                "coach.grade_blunder",
                "coach.score_loss",
            ],
        );
        app.replay_step_to(2);
        let screen = render(&mut app, 120, 40);
        assert_localized(&screen, locale, &["coach.previous_turning_point"]);
        app.open_workshop();
        app.workshop.report = Some(verification.clone());
        let screen = render(&mut app, 120, 40);
        assert_localized(
            &screen,
            locale,
            &[
                "workshop.title",
                "workshop.verify_win",
                "workshop.verify_unique",
                "workshop.verify_stars",
            ],
        );
    }
}

#[test]
fn expedition_modes_abolition_and_terminal_honor_follow_core_contract() {
    for (selected, mode) in [(1, DraftMode::Standard), (2, DraftMode::Hardcore)] {
        let mut app = app();
        app.open_draft();
        app.draft.cursor = selected;
        app.dispatch_action(InputAction::Confirm);
        let run = app.draft.save.run.as_mut().unwrap();
        assert_eq!(run.mode(), mode);
        assert_eq!(
            run.retries_remaining(),
            u8::from(mode == DraftMode::Standard)
        );
        for _ in 0..5 {
            run.pick_card(0).unwrap();
        }
        run.start_match().unwrap();
        run.record_match_result(MatchOutcome::Win(Owner::Opponent))
            .unwrap();
        assert_eq!(
            run.phase(),
            if mode == DraftMode::Standard {
                DraftPhase::Ready
            } else {
                DraftPhase::Failed
            }
        );
        assert_eq!(run.retries_remaining(), 0);
    }
    let mut app = app();
    app.open_draft();
    app.draft.cursor = 1;
    app.dispatch_action(InputAction::Confirm);
    let run = app.draft.save.run.as_mut().unwrap();
    for _ in 0..5 {
        run.pick_card(0).unwrap();
    }
    run.start_match().unwrap();
    run.record_match_result(MatchOutcome::Win(Owner::Player))
        .unwrap();
    let options = run.reward_options().unwrap();
    let flag = crate::data::ALL_RULE_FLAGS
        .into_iter()
        .find(|&flag| options.abolishable_rules.has(flag))
        .unwrap();
    app.draft.cursor = 1; // abolish category
    app.dispatch_action(InputAction::Confirm);
    assert!(render(&mut app, 120, 40).contains(app.ui("draft.abolish_prompt")));
    app.dispatch_action(InputAction::Confirm);
    let run = app.draft.save.run.as_mut().unwrap();
    assert!(!run.current_stage().unwrap().rules.has(flag));
    assert_eq!(
        run.points(),
        ttt_core::DRAFT_WIN_POINTS - ttt_core::DRAFT_ABOLISH_COST
    );
    while run.cleared_stages() < 7 {
        run.start_match().unwrap();
        run.record_match_result(MatchOutcome::Win(Owner::Player))
            .unwrap();
        run.choose_reward(DraftReward::TakeCard {
            opponent_slot: 0,
            deck_slot: 0,
        })
        .unwrap();
    }
    run.start_match().unwrap();
    run.record_match_result(MatchOutcome::Win(Owner::Player))
        .unwrap();
    assert!(run.reward_options().unwrap().honor_available);
    let points = run.points();
    let screen = render(&mut app, 120, 40);
    assert!(screen.contains(&format!("+{}", ttt_core::DRAFT_HONOR_BONUS)));
    app.draft.cursor = 1; // honor is the second choice when no rule can be abolished
    app.dispatch_action(InputAction::Confirm);
    let run = app.draft.save.run.as_ref().unwrap();
    assert_eq!(run.phase(), DraftPhase::Completed);
    assert_eq!(run.points(), points + ttt_core::DRAFT_HONOR_BONUS);
    assert_eq!(app.draft.save.history.completed_runs, 1);
}

#[test]
fn all_five_equipped_card_backs_render_without_default_substitution() {
    let mut app = app();
    app.career.common_counts.fill(9);
    let ids = [
        "default",
        "card_back_seed",
        "card_back_griever",
        "card_back_ragnarok",
        "card_back_chocobo",
    ];
    for id in &ids[1..] {
        app.career.redeem_exchange(id).unwrap();
    }
    app.quick_cfg.mode = MatchMode::VsAi(AiDifficulty::Novice);
    app.match_state = Some(
        MatchState::new(
            MatchConfig {
                first_turn: Some(Owner::Player),
                rules: RuleFlags::empty(),
                ..Default::default()
            },
            [0, 1, 2, 3, 4],
            [5, 6, 7, 8, 9],
        )
        .unwrap(),
    );
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut rendered = Vec::new();
    for (idx, id) in ids.into_iter().enumerate() {
        app.career.equip_card_back(id).unwrap();
        app.open_exchange(ScreenMode::Hub);
        app.exchange.cursor = idx;
        let screen = render(&mut app, 120, 40);
        assert!(screen.contains(app.card_back_name(id)));
        app.open_gallery();
        app.gallery_stage.set_selected(110);
        assert_eq!(
            app.gallery_stage.cards[110].slug,
            crate::renderer::sprite_loader::card_back_slug(id)
        );
        let screen = render(&mut app, 120, 40);
        assert!(screen.contains(app.card_back_name(id)));
        app.screen = ScreenMode::Tabletop;
        terminal.draw(|f| app.render(f)).unwrap();
        let hidden = app.hits.opponent_hand_rects[0];
        let buf = terminal.backend().buffer();
        let cells: Vec<_> = (hidden.y..hidden.bottom())
            .flat_map(|y| (hidden.x..hidden.right()).map(move |x| buf[(x, y)].clone()))
            .collect();
        assert!(!rendered.contains(&cells), "{id} rendered an earlier back");
        rendered.push(cells);
    }
}
