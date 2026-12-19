// SPDX-License-Identifier: GPL-3.0-only
//! Wave 9 asset track, portrait rendering and localization regressions.

use super::*;
use crate::data::CORE_PORTRAITS;
use crate::renderer::{
    px3::PxSource,
    sprite_loader::{SpriteOrigin, SpriteRegistry, fallback_slug},
};
use crate::storage::PersistedSettings;
use ratatui::{Terminal, backend::TestBackend};
use ttt_core::{CardCategory, MatchConfig, MoveAction};
use unicode_width::UnicodeWidthStr;

fn app(locale: Locale) -> App {
    App::new_in_memory(Some(locale), Some(ThemeId::FF8Classic))
}

fn render(app: &mut App, w: u16, h: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..h {
        let mut x = 0;
        while x < w {
            let symbol = buffer[(x, y)].symbol();
            text.push_str(symbol);
            x += symbol.width().max(1) as u16;
        }
        text.push('\n');
    }
    text
}

#[test]
fn every_portrait_and_fallback_is_embedded_with_the_frozen_dimensions() {
    let registry = SpriteRegistry::load_builtin_only();
    for (slug, ids) in CORE_PORTRAITS {
        let loaded = registry.get_by_slug(slug).unwrap();
        assert_eq!(loaded.origin, SpriteOrigin::EmbeddedAsset);
        assert_eq!(loaded.sprite.source, PxSource::OriginalTtt);
        assert_eq!(loaded.sprite.sections.len(), 1);
        assert!(loaded.sprite.get_section(24, 30).is_some());
        for &id in ids {
            assert!(
                ttt_core::WorldCatalog::canonical().npc(id).is_some(),
                "{id}"
            );
            assert_eq!(registry.portrait(id).unwrap().slug(), slug);
        }
    }
    for category in [
        CardCategory::Monster,
        CardCategory::Boss,
        CardCategory::Gf,
        CardCategory::Character,
    ] {
        let sprite = registry.get_by_slug(fallback_slug(category)).unwrap();
        assert_eq!(sprite.origin, SpriteOrigin::EmbeddedAsset);
        assert_eq!(sprite.sprite.source, PxSource::OriginalTtt);
        assert!(sprite.sprite.get_section(32, 40).is_some());
        assert!(sprite.sprite.get_section(16, 20).is_some());
    }
    let map = registry.get_by_slug("world_map_original").unwrap();
    assert_eq!(map.sprite.source, PxSource::OriginalTtt);
    assert_eq!(map.origin, SpriteOrigin::EmbeddedAsset);
    assert!(map.sprite.get_section(160, 90).is_some());
    assert!(map.sprite.get_section(96, 54).is_some());
}

#[test]
fn core_npc_dossiers_and_mix_dialog_render_portraits_only_when_space_allows() {
    let mut app = app(Locale::En);
    app.open_career_world();
    for (id, subloc) in [
        ("queen_of_cards", "balamb_town"),
        ("cc_king", "balamb_garden"),
        ("bg_headmaster_cid", "balamb_garden"),
    ] {
        app.career_subloc_idx = app
            .sublocations_for_selected_region()
            .iter()
            .position(|(s, _)| s == subloc)
            .unwrap();
        app.career_entry_cursor = app
            .current_career_entries()
            .iter()
            .position(|entry| matches!(entry,career::CareerEntry::Npc(npc) if npc==id))
            .unwrap();
        let full = render(&mut app, 120, 40);
        assert!(
            full.contains(app.ui("portrait.badge_core_npc")),
            "{id} {full}"
        );
        let compact = render(&mut app, 80, 24);
        assert!(!compact.contains(app.ui("portrait.badge_core_npc")));
        app.modal = ActiveModal::RuleMixPrompt {
            npc_id: id.into(),
            region: RegionId::Galbadia,
            cursor: 0,
        };
        render(&mut app, 120, 40);
        render(&mut app, 80, 24);
        app.modal = ActiveModal::None;
    }
}

#[test]
fn original_track_renders_all_card_categories_world_binder_and_tabletop() {
    let mut app = app(Locale::ZhHans);
    app.set_original_art_only(true);
    for card in app.data.catalog.cards() {
        let loaded = app.sprites.get_by_id(card.id).unwrap();
        assert_eq!(loaded.slug(), fallback_slug(card.category));
        assert_eq!(loaded.sprite.source, PxSource::OriginalTtt);
    }
    assert!(app.sprites.get_by_slug("ff8_world").is_none());
    assert_eq!(
        app.sprites.world_map().unwrap().slug(),
        "world_map_original"
    );
    app.open_career_world();
    for (w, h) in [(120, 40), (80, 24)] {
        render(&mut app, w, h);
    }
    app.open_career_binder(ScreenMode::CareerWorld);
    for (w, h) in [(120, 40), (80, 24)] {
        render(&mut app, w, h);
    }
    let mut state = MatchState::new(
        MatchConfig {
            first_turn: Some(Owner::Player),
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            ..Default::default()
        },
        [0, 1, 2, 3, 4],
        [5, 6, 7, 8, 9],
    )
    .unwrap();
    state
        .apply_move(
            MoveAction {
                hand_slot: 0,
                cell: 4,
            },
            app.data.catalog,
        )
        .unwrap();
    app.match_state = Some(state);
    app.screen = ScreenMode::Tabletop;
    app.quick_cfg.mode = MatchMode::Local2P;
    assert!(render(&mut app, 120, 40).contains('▀'));
    render(&mut app, 80, 24);
    app.open_gallery();
    app.gallery_stage.set_selected(0);
    render(&mut app, 120, 40);
    app.gallery_stage
        .set_selected(110 + 10 + CORE_PORTRAITS.len() + 4);
    render(&mut app, 80, 24);
}

#[test]
fn wave9_settings_and_gallery_use_all_frozen_localizations() {
    const KEYS: [&str; 15] = [
        "draft.mode_standard",
        "draft.mode_hardcore",
        "draft.reward_honor",
        "settings.ai_threads",
        "settings.audio_enabled",
        "settings.audio_volume",
        "settings.audio_off",
        "settings.audio_on",
        "settings.audio_test",
        "settings.art_mode",
        "settings.art_mode_standard",
        "settings.art_mode_original",
        "portrait.badge_core_npc",
        "gallery.portraits_tab",
        "gallery.fallback_tab",
    ];
    let table = ttt_core::I18nTable::canonical();
    let old: PersistedSettings = serde_json::from_str("{}").unwrap();
    assert!(!old.original_art_only);
    for locale in Locale::ALL {
        let mut app = app(locale);
        for key in KEYS {
            assert!(!table.ui[key].get(locale).is_empty());
        }
        app.open_settings();
        let text = render(&mut app, 120, 40);
        for key in [
            "settings.ai_threads",
            "settings.art_mode",
            "settings.art_mode_standard",
        ] {
            assert!(text.contains(app.ui(key)), "{locale:?} {key}\n{text}");
        }
        for key in [
            "settings.audio_enabled",
            "settings.audio_volume",
            "settings.audio_test",
        ] {
            assert!(!text.contains(app.ui(key)), "{locale:?} {key}\n{text}");
        }
        app.settings_cursor = 9;
        app.dispatch_action(InputAction::Confirm);
        assert!(app.original_art_only);
        let text = render(&mut app, 120, 40);
        assert!(text.contains(app.ui("settings.art_mode_original")));
        for key in KEYS {
            assert!(!text.contains(key));
        }
        app.open_gallery();
        let text = render(&mut app, 120, 40);
        for key in ["gallery.portraits_tab", "gallery.fallback_tab"] {
            assert!(text.contains(app.ui(key)), "{locale:?} {key}\n{text}");
        }
        app.gallery_stage.set_selected(120);
        let text = render(&mut app, 120, 40);
        assert!(text.contains(app.ui("portrait.badge_core_npc")));
        for key in KEYS {
            assert!(!text.contains(key));
        }
        app.gallery_stage.set_selected(120 + CORE_PORTRAITS.len());
        render(&mut app, 80, 24);
    }
}

#[test]
fn kadowaki_dossier_localizes_the_former_king_clue() {
    for (locale, title) in [
        (Locale::ZhHans, "前任国王线索"),
        (Locale::ZhHant, "前任國王線索"),
        (Locale::En, "Former King Clue"),
        (Locale::Ja, "先代キングの手がかり"),
    ] {
        let mut app = app(locale);
        app.open_career_world();
        app.career_subloc_idx = app
            .sublocations_for_selected_region()
            .iter()
            .position(|(s, _)| s == "balamb_garden")
            .unwrap();
        app.career_entry_cursor = app
            .current_career_entries()
            .iter()
            .position(|entry| matches!(entry,career::CareerEntry::Npc(id) if id=="bg_dr_kadowaki"))
            .unwrap();
        // Read the actual text column independently of the neighboring portrait.
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..40 {
            for x in 0..120 {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(!text.contains("former_king_clue"), "{locale:?} {text}");
        let mut compact = String::new();
        for y in 3..37 {
            let mut x = 65;
            while x < 94 {
                let symbol = buffer[(x, y)].symbol();
                compact.extend(symbol.chars().filter(|c| !c.is_whitespace()));
                x += symbol.width().max(1) as u16;
            }
        }
        let expected: String = title.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(compact.contains(&expected), "{locale:?}: {text}");
    }
}
