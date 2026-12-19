// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use ratatui::{Terminal, backend::TestBackend};
use ttt_core::{
    CardCatalog, CardRanks, ChronicleSort, Element, MatchOutcome, RareCardEventKind, TTPos,
    TournamentRound, TournamentStatus,
};
use unicode_width::UnicodeWidthStr;

fn render(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let symbol = buffer[(x, y)].symbol();
            text.push_str(symbol);
            x += symbol.width().max(1) as u16;
        }
        text.push('\n');
    }
    for token in [
        "{round}",
        "{count}",
        "{waves}",
        "{winner}",
        "{loser}",
        "practice.",
        "tournament.",
        "chronicle.",
        "menu.tournament",
        "menu.chronicle",
    ] {
        assert!(!text.contains(token), "{token} leaked: {text}");
    }
    text
}

fn assert_labels(app: &App, text: &str, keys: &[&str]) {
    for key in keys {
        assert!(text.contains(app.ui(key)), "{:?} {key}: {text}", app.locale);
    }
}

#[test]
fn wave10_frozen_catalog_and_hub_labels_are_complete_in_every_locale() {
    const KEYS: [&str; 55] = [
        "menu.tournament",
        "menu.chronicle",
        "practice.disabled_in_ranked",
        "practice.eval_bar",
        "practice.eval_thinking",
        "practice.eval_toggle",
        "practice.overlay_off",
        "practice.overlay_on",
        "practice.overlay_toggle",
        "practice.preview_basic",
        "practice.preview_combo",
        "practice.preview_flips",
        "practice.preview_plus",
        "practice.preview_same",
        "practice.preview_score",
        "tournament.abandon",
        "tournament.bracket_title",
        "tournament.champion",
        "tournament.eliminated",
        "tournament.final",
        "tournament.history_best",
        "tournament.history_runs",
        "tournament.history_titles",
        "tournament.next_match",
        "tournament.player_label",
        "tournament.quarterfinal",
        "tournament.resume",
        "tournament.round_16",
        "tournament.scout_title",
        "tournament.seed_label",
        "tournament.semifinal",
        "tournament.sim_result",
        "tournament.start",
        "tournament.subtitle",
        "tournament.title",
        "chronicle.col_captured",
        "chronicle.col_card",
        "chronicle.col_flipped",
        "chronicle.col_played",
        "chronicle.col_specials",
        "chronicle.col_winrate",
        "chronicle.empty_cards",
        "chronicle.empty_timeline",
        "chronicle.event_acquired",
        "chronicle.event_lost",
        "chronicle.event_queen",
        "chronicle.event_recovered",
        "chronicle.sort_captures",
        "chronicle.sort_id",
        "chronicle.sort_played",
        "chronicle.sort_winrate",
        "chronicle.tab_cards",
        "chronicle.tab_timeline",
        "chronicle.title",
        "chronicle.total_matches",
    ];
    for locale in Locale::ALL {
        let mut app = App::new_in_memory(Some(locale), None);
        for key in KEYS {
            assert!(!app.ui(key).trim().is_empty(), "{locale:?} {key}");
        }
        for (key, tokens) in [
            ("practice.preview_flips", &["{count}"][..]),
            ("practice.preview_combo", &["{waves}"][..]),
            ("tournament.sim_result", &["{winner}", "{loser}"][..]),
        ] {
            for token in tokens {
                assert_eq!(app.ui(key).matches(token).count(), 1, "{locale:?} {key}");
            }
        }
        app.screen = ScreenMode::Hub;
        app.hub_category = HubCategory::CareerWorld;
        let text = render(&mut app, 120, 40);
        assert_labels(&app, &text, &["menu.tournament", "menu.chronicle"]);
    }
}

#[test]
fn practice_preview_distinguishes_same_plus_and_combo_without_mutation_or_ranked_access() {
    let mut app = App::new_in_memory(Some(Locale::En), None);
    let mut catalog = CardCatalog::synthetic_test_catalog();
    for (id, ranks, element) in [
        (0, [5, 1, 5, 3], Element::Fire),
        (1, [1, 1, 5, 1], Element::None),
        (2, [5, 1, 1, 1], Element::None),
        (3, [1, 7, 1, 1], Element::None),
    ] {
        let [u, r, d, l] = ranks;
        catalog.set_card_stats(id, CardRanks::new(u, r, d, l), element);
    }
    app.data.catalog = Box::leak(Box::new(catalog));
    let state =
        TTPos::parse(".,R001,.,R003,.,.,.,B002,./....F.... B 86:ps1:none 0 0,10,11,12 13,14,15")
            .unwrap()
            .into_match_state(42)
            .unwrap();
    app.screen = ScreenMode::Tabletop;
    app.match_state = Some(state.clone());
    app.play_state = PlayInputState::PlaceCard;
    app.locked_hand_slot = Some(0);
    app.board_cursor = 4;
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert_labels(
            &app,
            &text,
            &[
                "practice.overlay_toggle",
                "practice.overlay_off",
                "practice.eval_toggle",
            ],
        );
    }
    app.dispatch_action(InputAction::TogglePracticePreview);
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert!(text.contains("★S") && text.contains("★P"), "{text}");
        assert_labels(
            &app,
            &text,
            &[
                "practice.overlay_on",
                "practice.preview_same",
                "practice.preview_plus",
                "practice.preview_score",
            ],
        );
        assert!(
            text.contains(&app.ui("practice.preview_flips").replace("{count}", "2")),
            "{text}"
        );
        render(&mut app, 80, 24);
    }
    assert_eq!(app.match_state.as_ref(), Some(&state));

    app.match_state = Some(
        TTPos::parse(".,R001,.,R003,.,.,.,B002,./....F.... B 80:ps1:none 0 0,10,11,12 13,14,15")
            .unwrap()
            .into_match_state(42)
            .unwrap(),
    );
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert_labels(&app, &text, &["practice.preview_basic"]);
    }

    let mut catalog = CardCatalog::synthetic_test_catalog();
    for (id, [u, r, d, l]) in [
        (0, [1, 5, 5, 1]),
        (1, [1, 8, 1, 5]),
        (2, [1, 1, 8, 2]),
        (3, [5, 1, 8, 1]),
        (4, [2, 8, 1, 1]),
        (5, [2, 1, 8, 1]),
        (6, [1, 8, 1, 2]),
        (7, [2, 1, 1, 2]),
    ] {
        catalog.set_card_stats(id, CardRanks::new(u, r, d, l), Element::None);
    }
    app.data.catalog = Box::leak(Box::new(catalog));
    app.match_state = Some(
        TTPos::parse(
            ".,R001:b,R002,R003:b,.,R005,R004:b,R006,R007/......... B 02:ps1:none 0 0,8 9",
        )
        .unwrap()
        .into_match_state(42)
        .unwrap(),
    );
    app.board_cursor = 0;
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert!(
            text.contains("★C1") && text.contains("★C2") && text.contains("★C3"),
            "{text}"
        );
        assert!(
            text.contains(&app.ui("practice.preview_combo").replace("{waves}", "3")),
            "{text}"
        );
        assert!(
            text.contains(&app.ui("practice.preview_flips").replace("{count}", "7")),
            "{text}"
        );
    }
    app.dispatch_action(InputAction::TogglePracticeEval);
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert_labels(&app, &text, &["practice.eval_thinking"]);
    }
    app.tick(Duration::ZERO);
    assert!(app.practice.eval_enabled);
    app.practice.result = Some((
        app.match_state.as_ref().unwrap().to_bot_view(Owner::Player),
        ttt_ai::PositionEvalSummary {
            player_score_diff: 1.5,
            player_wdl_permille: [650, 200, 150],
            best_move: None,
            depth: 2,
            exact: false,
            elapsed_ms: 20,
        },
    ));
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert_labels(&app, &text, &["practice.eval_bar"]);
        assert!(
            text.contains("65.0%") && text.contains("20.0%") && text.contains("15.0%"),
            "{text}"
        );
    }
    for context in [
        ActiveMatchContext::CareerNpc {
            npc_id: "queen".to_owned(),
            region_id: RegionId::Balamb,
            mixed_rules_accepted: false,
        },
        ActiveMatchContext::Tournament {
            region_id: RegionId::Balamb,
        },
        ActiveMatchContext::Draft {
            region_id: RegionId::Balamb,
        },
    ] {
        app.match_context = context;
        for locale in Locale::ALL {
            app.locale = locale;
            app.dispatch_action(InputAction::TogglePracticePreview);
            app.dispatch_action(InputAction::TogglePracticeEval);
            assert!(!app.practice.preview_enabled && !app.practice.eval_enabled);
            assert!(
                app.practice_preview(app.match_state.as_ref().unwrap(), Some(0), 0, true)
                    .is_none()
            );
            let text = render(&mut app, 120, 40);
            assert!(!text.contains("★C1"));
            assert_labels(&app, &text, &["practice.disabled_in_ranked"]);
        }
    }
}

#[test]
fn cup_resumes_and_advances_through_all_four_rounds() {
    let mut app = App::new_in_memory(Some(Locale::En), None);
    app.open_tournament();
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert_labels(
            &app,
            &text,
            &[
                "tournament.title",
                "tournament.seed_label",
                "tournament.start",
                "tournament.history_titles",
                "tournament.history_runs",
                "tournament.history_best",
            ],
        );
        render(&mut app, 80, 24);
    }
    app.tournament.seed = "202610".to_owned();
    app.tournament.cursor = 2;
    app.dispatch_action(InputAction::Confirm);
    assert_eq!(app.tournament.save.history.total_runs, 1);
    let persisted = PersistedSettings {
        tournament: app.tournament.save.clone(),
        ..PersistedSettings::default()
    };
    let recovered: PersistedSettings =
        serde_json::from_str(&serde_json::to_string(&persisted).unwrap()).unwrap();
    assert_eq!(persisted.tournament, recovered.tournament);
    for round in TournamentRound::ALL {
        assert_eq!(
            app.tournament.save.run.as_ref().unwrap().current_round(),
            round
        );
        for locale in Locale::ALL {
            app.locale = locale;
            let text = render(&mut app, 120, 40);
            assert_labels(
                &app,
                &text,
                &[
                    "tournament.bracket_title",
                    "tournament.scout_title",
                    "tournament.next_match",
                    "tournament.player_label",
                ],
            );
            assert!(text.contains(app.tournament_round_name(round)), "{text}");
            let results = app
                .tournament
                .save
                .run
                .as_ref()
                .unwrap()
                .simulated_matches();
            if let Some(last) = results.last() {
                let game = results
                    .iter()
                    .find(|game| game.round == last.round)
                    .unwrap();
                let result = app
                    .ui("tournament.sim_result")
                    .replace(
                        "{winner}",
                        app.data.npc_name(&game.winner_name_key_or_id, locale),
                    )
                    .replace(
                        "{loser}",
                        app.data.npc_name(&game.loser_name_key_or_id, locale),
                    );
                let line = format!("{result} {}:{}", game.winner_score, game.loser_score);
                for part in tutorial::wrap_text_cols(&line, 46) {
                    assert!(text.contains(&part), "{locale:?} {part}: {text}");
                }
            }
            render(&mut app, 80, 24);
        }
        app.dispatch_action(InputAction::Confirm);
        assert_eq!(app.screen, ScreenMode::Tabletop);
        assert!(app.tournament.save.run.as_ref().unwrap().match_started());
        app.finish_tournament_match(MatchOutcome::Win(Owner::Player));
        assert_eq!(app.screen, ScreenMode::Tournament);
    }
    assert_eq!(
        app.tournament.save.run.as_ref().unwrap().status(),
        TournamentStatus::Champion
    );
    assert_eq!(app.tournament.save.history.championships, 1);
    assert_eq!(app.tournament.save.history.total_wins, 4);
    for locale in Locale::ALL {
        app.locale = locale;
        let text = render(&mut app, 120, 40);
        assert_labels(&app, &text, &["tournament.champion"]);
        render(&mut app, 80, 24);
    }
}

#[test]
fn chronicle_tabs_sorts_timeline_and_four_locales() {
    for locale in Locale::ALL {
        let mut app = App::new_in_memory(Some(locale), None);
        app.open_chronicle(ScreenMode::Hub);
        app.dispatch_action(InputAction::NextTab);
        let text = render(&mut app, 120, 40);
        assert_labels(&app, &text, &["chronicle.empty_timeline"]);
        app.dispatch_action(InputAction::PrevTab);
        app.career
            .chronicle
            .record_rare_event(
                109,
                RareCardEventKind::Acquired,
                Some("balamb".to_owned()),
                Some("bg_dr_kadowaki".to_owned()),
            )
            .unwrap();
        app.career
            .chronicle
            .record_rare_event(
                109,
                RareCardEventKind::Recovered,
                Some("balamb".to_owned()),
                Some("bg_dr_kadowaki".to_owned()),
            )
            .unwrap();
        for kind in [
            RareCardEventKind::LostToNpc,
            RareCardEventKind::GivenToQueen,
        ] {
            app.career
                .chronicle
                .record_rare_event(
                    109,
                    kind,
                    Some("balamb".to_owned()),
                    Some("bg_dr_kadowaki".to_owned()),
                )
                .unwrap();
        }
        for (sort, key) in [
            (ChronicleSort::TimesPlayed, "chronicle.sort_played"),
            (ChronicleSort::WinRate, "chronicle.sort_winrate"),
            (ChronicleSort::CapturesMade, "chronicle.sort_captures"),
            (ChronicleSort::CardId, "chronicle.sort_id"),
        ] {
            assert_eq!(app.chronicle_ui.sort, sort);
            let text = render(&mut app, 120, 40);
            assert!(text.contains(app.data.card_name(0, locale)));
            assert_labels(
                &app,
                &text,
                &[
                    "chronicle.title",
                    "chronicle.tab_cards",
                    "chronicle.tab_timeline",
                    "chronicle.col_card",
                    "chronicle.col_played",
                    "chronicle.col_winrate",
                    "chronicle.col_captured",
                    "chronicle.col_flipped",
                    "chronicle.col_specials",
                    "chronicle.empty_cards",
                    "chronicle.total_matches",
                    key,
                ],
            );
            render(&mut app, 80, 24);
            app.dispatch_action(InputAction::MoveRight);
        }
        app.dispatch_action(InputAction::NextTab);
        let text = render(&mut app, 120, 40);
        assert!(text.contains(app.data.card_name(109, locale)));
        assert!(text.find("#2").unwrap() < text.find("#1").unwrap());
        for key in [
            "chronicle.event_queen",
            "chronicle.event_lost",
            "chronicle.event_recovered",
            "chronicle.event_acquired",
        ] {
            let text = render(&mut app, 120, 40);
            assert_labels(&app, &text, &[key]);
            app.dispatch_action(InputAction::MoveDown);
        }
        render(&mut app, 80, 24);
        app.dispatch_action(InputAction::PrevTab);
        assert!(!app.chronicle_ui.timeline);
    }
}
