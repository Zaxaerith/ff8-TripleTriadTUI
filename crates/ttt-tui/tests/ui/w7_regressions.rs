// SPDX-License-Identifier: GPL-3.0-only
//! Headless W7 world tour and Sudden Death UI regression tests.

use super::*;
use crate::data::{ALL_RULE_FLAGS, rule_flag_label};
use crate::input::AnimSpeed;
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, layout::Rect};
use ttt_core::{MatchConfig, MatchOutcome, NPC_QUEEN_OF_CARDS, TTPos};
use unicode_width::UnicodeWidthStr;

fn text_in(buf: &Buffer, area: Rect) -> String {
    let mut text = String::new();
    for y in area.y..area.bottom() {
        let mut x = area.x;
        while x < area.right() {
            let symbol = buf[(x, y)].symbol();
            text.push_str(symbol);
            x += symbol.width().max(1) as u16;
        }
        text.push('\n');
    }
    text
}

fn queen_world(locale: Locale) -> App {
    let mut app = App::new_in_memory(Some(locale), Some(ThemeId::FF8Classic));
    app.screen = ScreenMode::CareerWorld;
    app.career_region_idx = RegionId::Balamb as usize;
    app.career_filter = CareerFilter::RareAndQuests;
    app.career_entry_cursor = app
        .current_career_entries()
        .iter()
        .position(|entry| matches!(entry, career::CareerEntry::Npc(id) if id == NPC_QUEEN_OF_CARDS))
        .unwrap();
    app
}

#[test]
fn world_tour_standard_preserves_every_map_label_rule_and_localized_queen_note() {
    for locale in Locale::ALL {
        let mut app = queen_world(locale);
        let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|frame| app.render(frame)).unwrap();
        let buffer = term.backend().buffer();
        let screen = text_in(buffer, buffer.area);
        for (idx, region) in RegionId::ALL.into_iter().enumerate() {
            let label = app.hits.world_map_labels[idx];
            assert!(label.width > 0, "missing {locale:?} {region:?} map label");
            assert!(
                text_in(buffer, label).contains(app.data.region_name(region, locale)),
                "truncated {locale:?} {region:?} map label"
            );
            assert!(!label.intersects(app.hits.world_map_pins[idx]));
        }
        let lunar_idx = RegionId::ALL
            .iter()
            .position(|&r| r == RegionId::Lunar)
            .unwrap();
        let lunar = text_in(buffer, app.hits.region_rows[lunar_idx]);
        for flag in ALL_RULE_FLAGS {
            assert!(
                lunar.contains(rule_flag_label(flag, locale)),
                "{locale:?}: {lunar}"
            );
        }
        let note = app.data.i18n.npc_note(NPC_QUEEN_OF_CARDS, locale).unwrap();
        if locale == Locale::ZhHans {
            assert!(!screen.contains("同数"));
            assert!(!screen.contains("加尔巴…") && !screen.contains("渔夫地…"));
            assert!(!screen.contains("加尔巴...") && !screen.contains("渔夫地..."));
            assert!(!screen.contains("Starts at Balamb Station"));
            // The note is wrapped over multiple rows of the actual dossier.
            let dossier = Rect::new(64, 0, 30, 40);
            let text = text_in(buffer, dossier);
            let compact: String = text
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '│')
                .collect();
            assert!(compact.contains(&note[..note.find('；').unwrap()]));
            assert!(compact.contains("主导五步制卡任务与交易规则。"), "{text}");
        }
    }
}

#[test]
fn world_tour_compact_renders_without_panicking() {
    let mut app = queen_world(Locale::ZhHans);
    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    term.draw(|frame| app.render(frame)).unwrap();
    assert_eq!(app.hits.region_rows.len(), 8);
}

fn sudden_death_app(round: u8) -> App {
    let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
    app.controls.anim_speed = AnimSpeed::Instant;
    app.quick_cfg.mode = MatchMode::Local2P;
    let state = MatchState::new(
        MatchConfig {
            rules: RuleFlags::from_bits(RuleFlags::OPEN | RuleFlags::SUDDEN_DEATH),
            trade_rule: TradeRule::Direct,
            ..MatchConfig::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    let mut pos = TTPos::from_match_state(&state);
    pos.sudden_death_round = round;
    app.match_state = Some(pos.into_match_state(1).unwrap());
    app.screen = ScreenMode::Tabletop;
    app
}

#[test]
fn agreed_draw_button_appears_at_round_five_and_all_inputs_settle_match() {
    let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut early = sudden_death_app(4);
    term.draw(|frame| early.render(frame)).unwrap();
    assert_eq!(early.hits.button_rects.len(), 5);
    early.dispatch_action(InputAction::AgreeDraw);
    assert_eq!(early.screen, ScreenMode::Tabletop);

    for device in 0..3 {
        let mut app = sudden_death_app(5);
        if device == 2 {
            app.active_device = ActiveInputDevice::Gamepad;
        }
        term.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.hits.button_rects.len(), 6);
        let button = app.hits.button_rects[5];
        let label = text_in(term.backend().buffer(), button);
        assert!(label.contains("协商和局"), "{label}");
        assert!(label.contains(if device == 2 { "[RB]" } else { "[D]" }));
        assert!(text_in(term.backend().buffer(), Rect::new(0, 0, 120, 3)).contains("协商和局"));
        match device {
            0 => app.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)),
            1 => app.on_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: button.x + button.width / 2,
                row: button.y + button.height / 2,
                modifiers: KeyModifiers::NONE,
            }),
            _ => app.on_gamepad_button(GamepadButtonToken::RightBumper),
        }
        assert_eq!(app.screen, ScreenMode::Trade);
        assert!(app.match_state.as_ref().unwrap().is_agreed_draw());
        let trade = app.trade_state.as_ref().unwrap();
        assert_eq!(trade.outcome, MatchOutcome::Draw);
        assert_eq!((trade.score_player, trade.score_opponent), (5, 5));
        assert!(trade.settlement.as_ref().unwrap().transfers.is_empty());
        term.draw(|frame| app.render(frame)).unwrap();
    }
}
