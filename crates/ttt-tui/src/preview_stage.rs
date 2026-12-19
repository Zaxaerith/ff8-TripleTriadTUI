// SPDX-License-Identifier: GPL-3.0-only
//! 110-Card Pixel Gallery (`preview_stage.rs`).
//!
//! Interactive `.px v3` asset viewer for the whole canonical catalog:
//!
//! * **110 卡像素画廊 (Pixel Gallery)** — `#000..=#109` in canonical `CardCatalog::canonical()`
//!   order, then the card back, the 8 elemental badges and the HD `ff8_world` map (120 entries).
//! * Every level / four-way rank (incl. `A` highlight) / element badge / localized card name is
//!   read from `CardCatalog::canonical()` + `I18nTable::canonical()` — zero hardcoded fake stats.
//! * The left index owns a real scrolling viewport (`scroll_offset` tracks the cursor, centred
//!   until it pins to the edges), a `n/120` position counter, a scrollbar and mouse hit testing
//!   that maps viewport rows back to absolute entry indices (no off-by-scroll mis-clicks).
//! * `↑/↓`, mouse wheel, `PgUp/PgDn`, `Home/End`, `←/→` + `1..0` level jumps all recompute the
//!   viewport immediately; `Tab` focuses the `ButtonBar` for zero-fake-button keyboard play.
//! * Entered as an in-app screen `Esc`/`Q` return to the Play Hub; a standalone `--preview`
//!   launch exits the process instead.

use crate::data::CORE_PORTRAITS;
use crate::input::{
    ActiveInputDevice, ControlConfig, GamepadButtonToken, GamepadPromptStyle, InputAction,
    PromptGlyphs,
};
use crate::renderer::halfblock::{
    CardBackdrop, CardCornerOverlay, GraphicsMode, element_name, format_rank, render_card_surface,
    render_grid_with_backdrop,
};
use crate::renderer::px3::{PxSource, PxSprite};
use crate::renderer::sprite_loader::{LoadedSprite, SpriteRegistry};
use crate::theme::{ThemeId, ThemePalette};
use crate::widgets::{
    button_bar::{
        ButtonOrientation, ButtonSpec, HitRect, hover_index, render_button_bar, step_next,
        step_prev,
    },
    draw_centered_text, render_ff8_panel, tr4, truncate_ellipsis,
    world_map::select_world_map_section,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
};
use std::path::PathBuf;
use std::time::Duration;
use ttt_core::{CARD_COUNT, CardCatalog, CardCategory, CardId, Element, I18nTable, Locale, Owner};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Kind of one gallery entry. Card entries carry their canonical `CardId` so every stat on
/// screen can be traced back to the rules catalog instead of a hand-written preview table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryEntryKind {
    /// Canonical catalog card (`#000..=#109`).
    Card(CardId),
    /// `card_back` auxiliary asset (no ranks).
    CardBack,
    /// One of the 8 elemental badges (no ranks).
    Element(Element),
    /// HD `ff8_world` map (no ranks, rendered full-width).
    WorldMap,
    Portrait(usize),
    FallbackCard(CardCategory),
    OriginalWorldMap,
}

/// One entry of the 110-card pixel gallery.
#[derive(Debug, Clone)]
pub struct PreviewCardEntry {
    /// `.px v3` asset slug as resolved by the sprite registry (may change after a hot reload).
    pub slug: String,
    /// Canonical identity of the entry.
    pub kind: GalleryEntryKind,
}

impl PreviewCardEntry {
    /// `true` for real catalog cards (only those have four-way ranks & levels).
    pub const fn is_card(&self) -> bool {
        matches!(self.kind, GalleryEntryKind::Card(_))
    }

    /// Localized display name (`#015 贝赫尔梅尔` / `#015 Belhelmel` / `卡背` / `元素 · 火`).
    pub fn title(&self, locale: Locale) -> String {
        match self.kind {
            GalleryEntryKind::Card(id) => {
                format!("#{id:03} {}", I18nTable::canonical().card_name(id, locale))
            }
            GalleryEntryKind::CardBack => I18nTable::canonical().ui
                [crate::data::card_back_ui_key(&self.slug)]
            .get(locale)
            .to_owned(),
            GalleryEntryKind::Element(el) => format!(
                "{} · {}",
                tr4(locale, "元素", "元素", "Element", "属性"),
                element_name(el, locale)
            ),
            GalleryEntryKind::WorldMap => tr4(
                locale,
                "FFVIII 世界地图",
                "FFVIII 世界地圖",
                "FFVIII World Map",
                "FFVIII ワールドマップ",
            )
            .to_string(),
            GalleryEntryKind::Portrait(index) => {
                let (_, aliases) = CORE_PORTRAITS[index];
                let table = I18nTable::canonical();
                aliases
                    .first()
                    .map_or_else(
                        || table.card_name(109, locale),
                        |id| table.npc_name(id, locale),
                    )
                    .to_owned()
            }
            GalleryEntryKind::FallbackCard(category) => I18nTable::canonical().ui[match category {
                CardCategory::Monster => "category.monster",
                CardCategory::Boss => "category.boss",
                CardCategory::Gf => "category.gf",
                CardCategory::Character => "category.character",
            }]
            .get(locale)
            .to_owned(),
            GalleryEntryKind::OriginalWorldMap => I18nTable::canonical().ui["gallery.world_map"]
                .get(locale)
                .to_owned(),
        }
    }

    /// Compact kind tag shown in the index header (`Lv7` / `卡背` / `元素` / `地图`).
    pub fn kind_tag(&self, locale: Locale) -> String {
        match self.kind {
            GalleryEntryKind::Card(id) => {
                format!("Lv{}", CardCatalog::canonical().card(id).level)
            }
            GalleryEntryKind::CardBack => tr4(locale, "卡背", "卡背", "BACK", "裏面").to_string(),
            GalleryEntryKind::Element(_) => tr4(locale, "元素", "元素", "ELEM", "属性").to_string(),
            GalleryEntryKind::WorldMap => tr4(locale, "地图", "地圖", "MAP", "地図").to_string(),
            GalleryEntryKind::Portrait(_) => I18nTable::canonical().ui["portrait.badge_core_npc"]
                .get(locale)
                .to_owned(),
            GalleryEntryKind::FallbackCard(_) | GalleryEntryKind::OriginalWorldMap => {
                I18nTable::canonical().ui["gallery.fallback_tab"]
                    .get(locale)
                    .to_owned()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageButton {
    NextTheme = 0,
    NextLocale = 1,
    FlipBackdrop = 2,
    ToggleRender = 3,
    HotReload = 4,
    ToggleHelp = 5,
    Back = 6,
}

impl StageButton {
    const ALL: [StageButton; 7] = [
        StageButton::NextTheme,
        StageButton::NextLocale,
        StageButton::FlipBackdrop,
        StageButton::ToggleRender,
        StageButton::HotReload,
        StageButton::ToggleHelp,
        StageButton::Back,
    ];
}

pub struct PreviewStageApp {
    pub locale: Locale,
    pub theme_id: ThemeId,
    pub graphics_mode: GraphicsMode,
    pub backdrop: CardBackdrop,
    pub element_mod: i8,
    pub show_overlay: bool,
    pub show_help: bool,
    pub should_quit: bool,
    /// `true` for the standalone `ttt --preview` launch: `Esc`/`Q` terminates the process.
    /// `false` when the gallery is an in-app screen: `Esc`/`Q` returns to the Play Hub.
    pub standalone: bool,

    pub controls: ControlConfig,
    pub active_device: ActiveInputDevice,
    pub detected_gamepad_style: GamepadPromptStyle,
    pub connected_gamepad_name: Option<String>,
    pub terminal_focused: bool,

    /// Kept for parity with the in-app `App` wiring; the gallery itself reads every asset
    /// through `SpriteRegistry` and never scans the data directory directly.
    #[allow(dead_code)]
    pub data_dir: Option<PathBuf>,
    pub sprites: SpriteRegistry,
    pub cards: Vec<PreviewCardEntry>,
    equipped_card_back: String,
    pub selected_card: usize,
    /// First gallery entry currently drawn in the left viewport.
    pub scroll_offset: usize,
    /// Number of index rows the last render could fit (drives page jumps & viewport maths).
    pub last_view_rows: usize,
    pub button_cursor: usize,
    /// `true` while `Tab`/LB/RB has handed directional input to the bottom `ButtonBar`.
    pub button_focus: bool,

    pub status_toast: Option<String>,
    toast_timer_ms: u64,

    // Cached hit rectangles updated every render pass (Contract 5: zero fake buttons)
    card_row_rects: Vec<HitRect>,
    /// Absolute gallery index for each entry of `card_row_rects` (viewport → catalog mapping).
    card_row_abs: Vec<usize>,
    theme_row_rects: Vec<HitRect>,
    button_rects: Vec<HitRect>,
    hero_card_rect: Option<HitRect>,
    gallery_tab_rects: Vec<HitRect>,
}

impl PreviewStageApp {
    pub fn new(
        assets_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        lang: Option<Locale>,
        theme: Option<ThemeId>,
    ) -> Self {
        let sprites = SpriteRegistry::load(assets_dir);
        let cards = build_gallery_entries(&sprites);
        Self {
            locale: lang.unwrap_or_default(),
            theme_id: theme.unwrap_or_default(),
            graphics_mode: GraphicsMode::Halfblock,
            backdrop: CardBackdrop::Blue,
            element_mod: 0,
            show_overlay: true,
            show_help: false,
            should_quit: false,
            standalone: false,
            controls: ControlConfig::default(),
            active_device: ActiveInputDevice::KeyboardMouse,
            detected_gamepad_style: GamepadPromptStyle::Xbox,
            connected_gamepad_name: None,
            terminal_focused: true,
            data_dir,
            sprites,
            cards,
            equipped_card_back: ttt_core::DEFAULT_CARD_BACK_ID.to_string(),
            selected_card: 0,
            scroll_offset: 0,
            last_view_rows: 1,
            button_cursor: 0,
            button_focus: false,
            status_toast: None,
            toast_timer_ms: 0,
            card_row_rects: Vec::new(),
            card_row_abs: Vec::new(),
            theme_row_rects: Vec::new(),
            button_rects: Vec::new(),
            hero_card_rect: None,
            gallery_tab_rects: Vec::new(),
        }
    }

    /// Mark this gallery instance as the standalone `--preview` launch (Esc/Q exits the process).
    pub fn set_standalone(&mut self, standalone: bool) {
        self.standalone = standalone;
    }

    pub fn set_original_art_only(&mut self, original: bool) {
        self.sprites.set_original_art_only(original);
        self.cards = build_gallery_entries(&self.sprites);
        let back = self.equipped_card_back.clone();
        self.set_card_back(&back);
        self.set_selected(self.selected_card);
    }

    fn gallery_group(&self) -> usize {
        if self.selected_card < CARD_COUNT + 10 {
            0
        } else if self.selected_card < CARD_COUNT + 10 + CORE_PORTRAITS.len() {
            1
        } else {
            2
        }
    }

    fn jump_gallery_group(&mut self, group: usize) {
        self.button_focus = false;
        self.set_selected(match group {
            0 => 0,
            1 => CARD_COUNT + 10,
            _ => CARD_COUNT + 10 + CORE_PORTRAITS.len(),
        });
    }

    pub fn sync_gamepad_status(&mut self, style: GamepadPromptStyle, name: Option<String>) {
        self.detected_gamepad_style = style;
        self.connected_gamepad_name = name;
    }

    pub fn set_terminal_focused(&mut self, focused: bool) {
        self.terminal_focused = focused;
    }

    pub fn tick(&mut self, dt: Duration) {
        if self.toast_timer_ms > 0 {
            let ms = dt.as_millis() as u64;
            self.toast_timer_ms = self.toast_timer_ms.saturating_sub(ms);
            if self.toast_timer_ms == 0 {
                self.status_toast = None;
            }
        }
    }

    fn push_toast(&mut self, msg: String) {
        self.status_toast = Some(msg);
        self.toast_timer_ms = 2600;
    }

    /// The entry under the cursor (if the gallery is non-empty).
    pub fn selected_entry(&self) -> Option<&PreviewCardEntry> {
        self.cards.get(self.selected_card)
    }

    /// Move the cursor, clamped to the catalog and immediately re-windowing the viewport.
    pub fn set_selected(&mut self, idx: usize) {
        if self.cards.is_empty() {
            self.selected_card = 0;
            self.scroll_offset = 0;
            return;
        }
        let last = self.cards.len() - 1;
        let idx = idx.min(last);
        self.selected_card = idx;
        self.scroll_offset = centered_scroll(idx, self.last_view_rows, self.cards.len());
    }

    fn step_selection(&mut self, delta: isize) {
        let len = self.cards.len();
        if len == 0 {
            return;
        }
        let next = if delta < 0 {
            step_prev(self.selected_card, len)
        } else {
            step_next(self.selected_card, len)
        };
        self.set_selected(next);
    }

    fn page_move(&mut self, dir: isize) {
        let len = self.cards.len();
        if len == 0 {
            return;
        }
        let page = self.last_view_rows.saturating_sub(1).max(1) as isize;
        let target = (self.selected_card as isize + dir * page).clamp(0, (len - 1) as isize);
        self.set_selected(target as usize);
    }

    /// First gallery index whose canonical card has `level` (or the first card above it).
    fn level_start_index(&self, level: u8) -> Option<usize> {
        let catalog = CardCatalog::canonical();
        let mut first_above = None;
        for (idx, entry) in self.cards.iter().enumerate() {
            let GalleryEntryKind::Card(id) = entry.kind else {
                continue;
            };
            let lv = catalog.card(id).level;
            if lv == level {
                return Some(idx);
            }
            if lv > level && first_above.is_none() {
                first_above = Some(idx);
            }
        }
        first_above
    }

    fn jump_to_level(&mut self, level: u8) {
        if let Some(idx) = self.level_start_index(level) {
            self.set_selected(idx);
        }
    }

    /// `←`/`→` fast level jump: steps to the next canonical level start, wrapping into the
    /// auxiliary tail (`card_back`/elements/map) when walking past `Lv10`.
    fn jump_level(&mut self, dir: isize) {
        let current_level = self.selected_entry().and_then(|entry| match entry.kind {
            GalleryEntryKind::Card(id) => Some(CardCatalog::canonical().card(id).level),
            _ => None,
        });
        match current_level {
            Some(level) => {
                let target = level as isize + dir;
                if target < 1 {
                    if let Some(idx) = self.level_start_index(10) {
                        self.set_selected(idx);
                    }
                } else if target > 10 {
                    if let Some(pos) = self.cards.iter().position(|entry| !entry.is_card()) {
                        self.set_selected(pos);
                    }
                } else if let Some(idx) = self.level_start_index(target as u8) {
                    self.set_selected(idx);
                }
            }
            None => match (self.gallery_group(), dir < 0) {
                (0, true) => self.jump_to_level(10),
                (0, false) => self.jump_gallery_group(1),
                (1, true) => self.set_selected(CARD_COUNT),
                (1, false) => self.jump_gallery_group(2),
                (2, true) => self.jump_gallery_group(1),
                (2, false) => self.jump_to_level(1),
                _ => unreachable!("gallery group"),
            },
        }
    }

    fn nav_left(&mut self) {
        if self.button_focus {
            self.button_cursor = step_prev(self.button_cursor, StageButton::ALL.len());
        } else {
            self.jump_level(-1);
        }
    }

    fn nav_right(&mut self) {
        if self.button_focus {
            self.button_cursor = step_next(self.button_cursor, StageButton::ALL.len());
        } else {
            self.jump_level(1);
        }
    }

    fn focus_button_step(&mut self, dir: isize) {
        if !self.button_focus {
            // First Tab/BackTab lands on a deterministic end of the bar.
            self.button_focus = true;
            self.button_cursor = if dir < 0 {
                StageButton::ALL.len() - 1
            } else {
                0
            };
            return;
        }
        self.button_focus = true;
        self.button_cursor = if dir < 0 {
            step_prev(self.button_cursor, StageButton::ALL.len())
        } else {
            step_next(self.button_cursor, StageButton::ALL.len())
        };
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        self.active_device = ActiveInputDevice::KeyboardMouse;

        if self.show_help {
            if let Some(action) = self.controls.resolve_key(key) {
                self.dispatch_action(action);
            }
            return;
        }

        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('f') | KeyCode::Char('F') => {
                    self.cycle_backdrop();
                    return;
                }
                KeyCode::Char('e') | KeyCode::Char('E') => {
                    self.cycle_element_mod();
                    return;
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    self.controls.swap_confirm_cancel = !self.controls.swap_confirm_cancel;
                    let state = if self.controls.swap_confirm_cancel {
                        tr4(self.locale, "开启", "開啟", "ON", "ON")
                    } else {
                        tr4(self.locale, "关闭", "關閉", "OFF", "OFF")
                    };
                    let label = tr4(
                        self.locale,
                        "确认/取消互换",
                        "確認/取消互換",
                        "Swap Confirm/Cancel",
                        "決定/取消 入替",
                    );
                    self.push_toast(format!("{label}: {state}"));
                    return;
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.reload_assets();
                    return;
                }
                KeyCode::PageUp => {
                    self.page_move(-1);
                    return;
                }
                KeyCode::PageDown => {
                    self.page_move(1);
                    return;
                }
                KeyCode::Home => {
                    self.set_selected(0);
                    return;
                }
                KeyCode::End => {
                    self.set_selected(self.cards.len().saturating_sub(1));
                    return;
                }
                KeyCode::Left => {
                    self.nav_left();
                    return;
                }
                KeyCode::Right => {
                    self.nav_right();
                    return;
                }
                KeyCode::Tab => {
                    self.focus_button_step(1);
                    return;
                }
                KeyCode::BackTab => {
                    self.focus_button_step(-1);
                    return;
                }
                KeyCode::Char(c @ '0'..='9') => {
                    let level = if c == '0' { 10 } else { c as u8 - b'0' };
                    self.jump_to_level(level);
                    return;
                }
                _ => {}
            }
        }

        if let Some(action) = self.controls.resolve_key(key) {
            self.dispatch_action(action);
        }
    }

    pub fn on_gamepad_button(&mut self, btn: GamepadButtonToken) {
        self.active_device = ActiveInputDevice::Gamepad;
        if let Some(action) = self.controls.resolve_gamepad_button(btn) {
            self.dispatch_action(action);
        }
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) {
        self.active_device = ActiveInputDevice::KeyboardMouse;
        let pos = Position::new(mouse.column, mouse.row);

        match mouse.kind {
            MouseEventKind::Moved => {
                if let Some(idx) = hover_index(&self.button_rects, pos) {
                    self.button_cursor = idx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.show_help {
                    self.show_help = false;
                    return;
                }
                if let Some(group) = hover_index(&self.gallery_tab_rects, pos) {
                    self.jump_gallery_group(group);
                    return;
                }
                if let Some(idx) = hover_index(&self.button_rects, pos) {
                    self.button_cursor = idx;
                    self.button_focus = true;
                    self.activate_stage_button(idx);
                    return;
                }
                if let Some(vis) = hover_index(&self.card_row_rects, pos)
                    && let Some(&abs) = self.card_row_abs.get(vis)
                {
                    self.button_focus = false;
                    self.set_selected(abs);
                    return;
                }
                if let Some(idx) = hover_index(&self.theme_row_rects, pos)
                    && idx < ThemeId::ALL.len()
                {
                    self.theme_id = ThemeId::ALL[idx];
                    self.push_toast(format!(
                        "{} {}",
                        tr4(self.locale, "主题：", "主題：", "Theme:", "テーマ："),
                        self.theme_id.label(self.locale)
                    ));
                    return;
                }
                if let Some(hero) = self.hero_card_rect
                    && hero.contains(pos)
                {
                    self.cycle_backdrop();
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if self.show_help {
                    self.show_help = false;
                } else {
                    self.cycle_backdrop();
                }
            }
            MouseEventKind::ScrollUp => {
                self.button_focus = false;
                self.step_selection(-1);
            }
            MouseEventKind::ScrollDown => {
                self.button_focus = false;
                self.step_selection(1);
            }
            _ => {}
        }
    }

    pub fn dispatch_action(&mut self, action: InputAction) {
        if self.show_help {
            match action {
                InputAction::Cancel | InputAction::Help | InputAction::Confirm => {
                    self.show_help = false;
                }
                InputAction::Quit => self.should_quit = true,
                InputAction::AgreeDraw => {}
                _ => {}
            }
            return;
        }

        match action {
            InputAction::MoveUp => {
                self.button_focus = false;
                self.step_selection(-1);
            }
            InputAction::MoveDown => {
                self.button_focus = false;
                self.step_selection(1);
            }
            InputAction::MoveLeft => self.nav_left(),
            InputAction::MoveRight => self.nav_right(),
            InputAction::Confirm => {
                if self.button_focus {
                    self.activate_stage_button(self.button_cursor);
                }
            }
            InputAction::Cancel => {
                if self.button_focus {
                    self.button_focus = false;
                } else {
                    self.should_quit = true;
                }
            }
            InputAction::Quit => self.should_quit = true,
            InputAction::AgreeDraw
            | InputAction::TogglePracticePreview
            | InputAction::TogglePracticeEval
            | InputAction::OpenChronicle
            | InputAction::WorkshopPlaytest => {}
            InputAction::InspectBoard => {
                self.show_overlay = !self.show_overlay;
                let msg = if self.show_overlay {
                    tr4(
                        self.locale,
                        "四向数值与元素角标: 开启",
                        "四向數值與元素角標: 開啟",
                        "Ranks & Element Badge: ON",
                        "数値・属性表示: ON",
                    )
                } else {
                    tr4(
                        self.locale,
                        "四向数值与元素角标: 关闭 (纯像素)",
                        "四向數值與元素角標: 關閉 (純像素)",
                        "Ranks & Element Badge: OFF (Raw Sprite)",
                        "数値・属性表示: OFF (素ドット)",
                    )
                };
                self.push_toast(msg.to_string());
            }
            InputAction::ToggleRenderMode => {
                self.graphics_mode = self.graphics_mode.toggle();
                let label = self.graphics_mode.label(self.locale);
                let prefix = tr4(
                    self.locale,
                    "渲染模式",
                    "渲染模式",
                    "Render mode",
                    "描画モード",
                );
                self.push_toast(format!("{prefix}: {label}"));
            }
            InputAction::PrevTab => self.focus_button_step(-1),
            InputAction::NextTab => self.focus_button_step(1),
            InputAction::NextTheme => {
                self.theme_id = self.theme_id.next();
                self.push_toast(format!("Theme: {}", self.theme_id.label(self.locale)));
            }
            InputAction::NextLocale => {
                self.locale = self.locale.next();
                self.push_toast(format!("Locale: {}", self.locale.display_name()));
            }
            InputAction::HotReloadAssets => self.reload_assets(),
            InputAction::Help => self.show_help = true,
            InputAction::SelectSlot(idx) => {
                let level = (idx as u8).saturating_add(1).min(10);
                self.jump_to_level(level);
            }
        }
    }

    pub fn set_card_back(&mut self, id: &str) {
        self.equipped_card_back = id.to_string();
        self.cards[CARD_COUNT].slug = crate::renderer::sprite_loader::card_back_slug(id).to_owned();
    }

    pub fn reload_assets(&mut self) {
        let sum = self.sprites.reload();
        self.cards = build_gallery_entries(&self.sprites);
        let back = self.equipped_card_back.clone();
        self.set_card_back(&back);
        if self.selected_card >= self.cards.len() {
            self.selected_card = self.cards.len().saturating_sub(1);
        }
        let sel = self.selected_card;
        self.set_selected(sel);
        let label = tr4(
            self.locale,
            "资产已重载",
            "資產已重載",
            "Assets reloaded",
            "資産を再読込",
        );
        let sprites_word = tr4(self.locale, "精灵", "精靈", "sprites", "スプライト");
        let disk_word = tr4(self.locale, "磁盘", "磁碟", "disk", "ディスク");
        self.push_toast(format!(
            "{label}: {} {sprites_word} ({disk_word} {}, +{})",
            sum.total_count, sum.disk_loaded_count, sum.override_loaded_count
        ));
    }

    fn activate_stage_button(&mut self, idx: usize) {
        let Some(&btn) = StageButton::ALL.get(idx) else {
            return;
        };
        match btn {
            StageButton::NextTheme => self.dispatch_action(InputAction::NextTheme),
            StageButton::NextLocale => self.dispatch_action(InputAction::NextLocale),
            StageButton::FlipBackdrop => self.cycle_backdrop(),
            StageButton::ToggleRender => self.dispatch_action(InputAction::ToggleRenderMode),
            StageButton::HotReload => self.reload_assets(),
            StageButton::ToggleHelp => self.dispatch_action(InputAction::Help),
            StageButton::Back => self.dispatch_action(InputAction::Quit),
        }
    }

    fn cycle_backdrop(&mut self) {
        self.backdrop = self.backdrop.next_preview();
        self.push_toast(format!(
            "{}: {}",
            tr4(self.locale, "渐变", "漸層", "Backdrop", "背景"),
            self.backdrop.label(self.locale)
        ));
    }

    fn cycle_element_mod(&mut self) {
        self.element_mod = match self.element_mod {
            0 => 1,
            1 => -1,
            _ => 0,
        };
        let label = match self.element_mod {
            1 => "+1",
            -1 => "-1",
            _ => "0",
        };
        self.push_toast(format!(
            "{}: {label}",
            tr4(
                self.locale,
                "元素修正",
                "元素修正",
                "Elemental Mod",
                "属性補正"
            )
        ));
    }

    pub fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let theme = self.theme_id.palette();
        let glyphs = PromptGlyphs::resolve(
            self.active_device,
            &self.controls,
            self.detected_gamepad_style,
            self.locale,
        );

        {
            let buf = frame.buffer_mut();
            let root_style = Style::default().fg(theme.text).bg(theme.bg);
            for y in area.y..(area.y + area.height) {
                for x in area.x..(area.x + area.width) {
                    buf[(x, y)].set_symbol(" ").set_style(root_style);
                }
            }
        }

        self.card_row_rects.clear();
        self.card_row_abs.clear();
        self.gallery_tab_rects.clear();
        self.theme_row_rects.clear();
        self.button_rects.clear();
        self.hero_card_rect = None;

        if area.width < 80 || area.height < 24 {
            let back_key = if self.standalone { "[Q]" } else { "[Esc]" };
            let msg = format!(
                "{} ({}x{} < 80x24)  {back_key} {}",
                tr4(
                    self.locale,
                    "窗口过小，请放大至至少 80×24",
                    "視窗過小，請放大至至少 80×24",
                    "Terminal too small, resize to at least 80x24",
                    "端末サイズが小さすぎます (最小 80×24)",
                ),
                area.width,
                area.height,
                tr4(self.locale, "退出", "離開", "Quit", "終了"),
            );
            draw_centered_text(
                frame.buffer_mut(),
                area,
                area.y + area.height / 2,
                &msg,
                Style::default()
                    .fg(theme.warning)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            );
            return;
        }

        let header_h = 3u16;
        let tabs_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(header_h + tabs_h + footer_h);

        let header_rect = Rect::new(area.x, area.y, area.width, header_h);
        let tabs_rect = Rect::new(area.x, area.y + header_h, area.width, tabs_h);
        let body_rect = Rect::new(area.x, tabs_rect.bottom(), area.width, body_h);
        let footer_rect = Rect::new(area.x, body_rect.bottom(), area.width, footer_h);

        self.render_header(frame, header_rect, &theme, &glyphs);
        let table = I18nTable::canonical();
        let tab_specs = [
            ButtonSpec::new(table.ui["gallery.index"].get(self.locale), theme.accent),
            ButtonSpec::new(
                table.ui["gallery.portraits_tab"].get(self.locale),
                theme.accent,
            ),
            ButtonSpec::new(
                table.ui["gallery.fallback_tab"].get(self.locale),
                theme.accent,
            ),
        ];
        self.gallery_tab_rects = render_button_bar(
            frame,
            tabs_rect,
            &tab_specs,
            self.gallery_group(),
            true,
            ButtonOrientation::Horizontal,
            1,
            &theme,
            &glyphs,
        );
        self.render_body(frame, body_rect, &theme);
        self.render_footer(frame, footer_rect, &theme, &glyphs);

        if self.show_help {
            self.render_help_modal(frame, area, &theme, &glyphs);
        }
    }

    fn render_header(
        &self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        glyphs: &PromptGlyphs,
    ) {
        let title = tr4(
            self.locale,
            "TRIPLE TRIAD TUI · 110 卡像素画廊",
            "TRIPLE TRIAD TUI · 110 卡像素畫廊",
            "TRIPLE TRIAD TUI · 110-Card Pixel Gallery",
            "TRIPLE TRIAD TUI · 110枚ピクセルギャラリー",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), area, Some(title), true, theme);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let device_tag = if glyphs.is_gamepad() {
            format!("PAD:{:?}", glyphs.style())
        } else {
            "KB/MOUSE".to_string()
        };
        let mut info = format!(
            " {} | {} | {} | {} | {}/{} ",
            self.theme_id.label(self.locale),
            self.locale.display_name(),
            self.graphics_mode.label(self.locale),
            device_tag,
            self.selected_card + 1,
            self.cards.len(),
        );
        if !self.terminal_focused {
            info.push_str("| FOCUS:OFF ");
        }
        let buf = frame.buffer_mut();
        let clipped = truncate_ellipsis(&info, inner.width as usize);
        buf.set_string(
            inner.x,
            inner.y,
            clipped,
            Style::default().fg(theme.status_fg).bg(theme.panel_bg),
        );
    }

    fn render_body(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        // Explicit integer column split (zero `Constraint::Ratio`)
        let left_w = (area.width / 4).clamp(22, 30);
        let right_w = (area.width / 4).clamp(24, 34);
        let center_w = area.width.saturating_sub(left_w + right_w);

        let left_rect = Rect::new(area.x, area.y, left_w, area.height);
        let center_rect = Rect::new(area.x + left_w, area.y, center_w, area.height);
        let right_rect = Rect::new(area.x + left_w + center_w, area.y, right_w, area.height);

        self.render_left_card_list(frame, left_rect, theme);
        self.render_center_stage(frame, center_rect, theme);
        self.render_right_inspector(frame, right_rect, theme);
    }

    fn render_left_card_list(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let title = tr4(
            self.locale,
            "110 卡索引",
            "110 卡索引",
            "110-Card Index",
            "110枚 索引",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), area, Some(title), true, theme);
        if inner.width < 10 || inner.height < 6 {
            return;
        }

        let total = self.cards.len();
        let list_rows = (inner.height as usize).saturating_sub(4).max(1);
        self.last_view_rows = list_rows;
        if total > 0 && self.selected_card >= total {
            self.selected_card = total - 1;
        }
        self.scroll_offset = centered_scroll(self.selected_card, list_rows, total);

        let x0 = inner.x;
        let w = inner.width;
        let max_y = inner.y + inner.height;
        let text_w = w.saturating_sub(2) as usize;
        let buf = frame.buffer_mut();

        // Row 0: current kind tag (left) + `n/120` position counter (right).
        for x in x0..(x0 + w) {
            buf[(x, inner.y)]
                .set_symbol(" ")
                .set_style(Style::default().bg(theme.panel_bg));
        }
        if let Some(sel) = self.cards.get(self.selected_card) {
            let tag = sel.kind_tag(self.locale);
            buf.set_string(
                x0,
                inner.y,
                truncate_ellipsis(&tag, w as usize),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
        }
        if total > 0 {
            let counter = format!(" {}/{} ", self.selected_card.min(total - 1) + 1, total);
            let cw = (counter.width() as u16).min(w);
            buf.set_string(
                x0 + w - cw,
                inner.y,
                &counter,
                Style::default()
                    .fg(theme.status_fg)
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
        }

        // Scrolling viewport rows (viewport index -> absolute gallery index).
        let list_y0 = inner.y + 1;
        for vis in 0..list_rows {
            let idx = self.scroll_offset + vis;
            if idx >= total {
                break;
            }
            let y = list_y0 + vis as u16;
            if y >= max_y {
                break;
            }
            let row_rect = Rect::new(x0, y, w, 1);
            self.card_row_rects.push(row_rect);
            self.card_row_abs.push(idx);

            let selected = idx == self.selected_card;
            let base_bg = if selected {
                theme.select_bg
            } else if vis % 2 == 0 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            let style = if selected {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(base_bg)
                    .add_modifier(Modifier::BOLD)
            } else if self.cards[idx].is_card() {
                Style::default().fg(theme.text).bg(base_bg)
            } else {
                Style::default().fg(theme.accent_alt).bg(base_bg)
            };
            for x in x0..(x0 + w) {
                buf[(x, y)].set_symbol(" ").set_style(style);
            }

            let prefix = if selected { "▸ " } else { "  " };
            let line = format!("{prefix}{}", self.cards[idx].title(self.locale));
            buf.set_string(x0, y, truncate_ellipsis(&line, text_w), style);
        }

        // Right-edge scrollbar thumb.
        if total > list_rows {
            let sb_x = x0 + w - 1;
            let track = Style::default().fg(theme.border_subtle).bg(theme.panel_bg);
            for vis in 0..list_rows {
                let y = list_y0 + vis as u16;
                if y >= max_y {
                    break;
                }
                buf[(sb_x, y)].set_symbol("│").set_style(track);
            }
            let thumb_len = (list_rows * list_rows / total.max(1)).clamp(1, list_rows);
            let max_off = total - list_rows;
            let thumb_start = self
                .scroll_offset
                .min(max_off)
                .saturating_mul(list_rows - thumb_len)
                .checked_div(max_off)
                .unwrap_or(0);
            let thumb_style = Style::default()
                .fg(theme.accent)
                .bg(theme.select_bg)
                .add_modifier(Modifier::BOLD);
            for k in 0..thumb_len {
                let y = list_y0 + (thumb_start + k) as u16;
                if y >= max_y {
                    break;
                }
                buf[(sb_x, y)].set_symbol("█").set_style(thumb_style);
            }
        }

        // Bottom 3 rows: localized name, canonical stats, viewport hint.
        let name_y = inner.y + inner.height - 3;
        let stat_y = inner.y + inner.height - 2;
        let hint_y = inner.y + inner.height - 1;
        for y in [name_y, stat_y, hint_y] {
            for x in x0..(x0 + w) {
                buf[(x, y)]
                    .set_symbol(" ")
                    .set_style(Style::default().bg(theme.panel_bg_alt));
            }
        }
        if let Some(sel) = self.cards.get(self.selected_card) {
            let name = sel.title(self.locale);
            buf.set_string(
                x0 + 1,
                name_y,
                truncate_ellipsis(&name, (w.saturating_sub(1)) as usize),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.panel_bg_alt)
                    .add_modifier(Modifier::BOLD),
            );
            match sel.kind {
                GalleryEntryKind::Card(id) => {
                    let def = CardCatalog::canonical().card(id);
                    let mut x = x0 + 1;
                    let max_x = x0 + w;
                    put_clipped(
                        buf,
                        &mut x,
                        stat_y,
                        max_x,
                        &format!("Lv{} ", def.level),
                        Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                    );
                    let ranks = [
                        def.ranks.up,
                        def.ranks.right,
                        def.ranks.down,
                        def.ranks.left,
                    ];
                    for (i, rank) in ranks.iter().enumerate() {
                        let st = if *rank >= 10 {
                            Style::default()
                                .fg(theme.rank_ace)
                                .bg(theme.panel_bg_alt)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                                .fg(theme.text)
                                .bg(theme.panel_bg_alt)
                                .add_modifier(Modifier::BOLD)
                        };
                        let mut chunk = format_rank(*rank).to_string();
                        if i + 1 < ranks.len() {
                            chunk.push('-');
                        }
                        put_clipped(buf, &mut x, stat_y, max_x, &chunk, st);
                    }
                    put_clipped(
                        buf,
                        &mut x,
                        stat_y,
                        max_x,
                        " ",
                        Style::default().bg(theme.panel_bg_alt),
                    );
                    put_clipped(
                        buf,
                        &mut x,
                        stat_y,
                        max_x,
                        element_name(def.element, self.locale),
                        Style::default().fg(theme.accent_alt).bg(theme.panel_bg_alt),
                    );
                }
                _ => {
                    let msg = tr4(
                        self.locale,
                        "辅助资产 · 无四向数值",
                        "輔助資產 · 無四向數值",
                        "Auxiliary asset · no ranks",
                        "補助素材 · 数値なし",
                    );
                    buf.set_string(
                        x0 + 1,
                        stat_y,
                        truncate_ellipsis(msg, (w.saturating_sub(1)) as usize),
                        Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                    );
                }
            }
        }
        buf.set_string(
            x0,
            hint_y,
            truncate_ellipsis("PgUp/PgDn · Home/End · 1-0", w as usize),
            Style::default().fg(theme.text_dim).bg(theme.panel_bg_alt),
        );
    }

    fn render_center_stage(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        if area.width < 18 || area.height < 12 {
            return;
        }
        let Some(entry) = self.cards.get(self.selected_card).cloned() else {
            return;
        };
        let locale = self.locale;
        let backdrop = self.backdrop;
        let graphics_mode = self.graphics_mode;
        let element_mod = self.element_mod;
        let show_overlay = self.show_overlay;
        let buf = frame.buffer_mut();

        // Warm walnut tabletop mat with antique brass border.
        for y in area.y..(area.y + area.height) {
            for x in area.x..(area.x + area.width) {
                buf[(x, y)]
                    .set_symbol(" ")
                    .set_style(Style::default().fg(theme.text).bg(theme.board_mat));
            }
        }
        let x0 = area.x;
        let x1 = area.x + area.width - 1;
        let y0 = area.y;
        let y1 = area.y + area.height - 1;
        let mat_border = Style::default().fg(theme.board_grid).bg(theme.board_mat);
        buf[(x0, y0)].set_symbol("╔").set_style(mat_border);
        buf[(x1, y0)].set_symbol("╗").set_style(mat_border);
        buf[(x0, y1)].set_symbol("╚").set_style(mat_border);
        buf[(x1, y1)].set_symbol("╝").set_style(mat_border);
        for x in (x0 + 1)..x1 {
            buf[(x, y0)].set_symbol("═").set_style(mat_border);
            buf[(x, y1)].set_symbol("═").set_style(mat_border);
        }
        for y in (y0 + 1)..y1 {
            buf[(x0, y)].set_symbol("║").set_style(mat_border);
            buf[(x1, y)].set_symbol("║").set_style(mat_border);
        }

        let inner = Rect::new(
            area.x + 2,
            area.y + 1,
            area.width.saturating_sub(4),
            area.height.saturating_sub(2),
        );
        let hint_y = inner.y + inner.height.saturating_sub(1);

        // ---- HD world map: full-width showcase (no ranks / no corner overlay) ----------------
        if matches!(
            entry.kind,
            GalleryEntryKind::WorldMap | GalleryEntryKind::OriginalWorldMap
        ) {
            let map_title = tr4(
                locale,
                "FFVIII 世界地图 · 高清宽幅",
                "FFVIII 世界地圖 · 高清寬幅",
                "FFVIII World Map · HD Wide",
                "FFVIII ワールドマップ · HD ワイド",
            );
            draw_centered_text(
                buf,
                Rect::new(area.x + 1, area.y, area.width.saturating_sub(2), 1),
                area.y,
                map_title,
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.board_mat)
                    .add_modifier(Modifier::BOLD),
            );
            let map_rect = Rect::new(
                inner.x,
                inner.y,
                inner.width,
                inner.height.saturating_sub(1),
            );
            let loaded = entry_sprite(&self.sprites, &entry);
            let grid = loaded.and_then(|sprite| {
                select_world_map_section(&sprite.sprite, map_rect.width, map_rect.height)
            });
            render_grid_with_backdrop(
                buf,
                map_rect,
                grid,
                CardBackdrop::Solid(Color::Rgb(0x16, 0x26, 0x3A)),
                theme,
                graphics_mode,
                true,
                map_title,
            );
            self.render_center_hint(buf, Rect::new(inner.x, hint_y, inner.width, 1), theme);
            return;
        }

        if matches!(entry.kind, GalleryEntryKind::Portrait(_)) {
            let title = entry.title(locale);
            draw_centered_text(
                buf,
                Rect::new(area.x + 1, area.y, area.width - 2, 1),
                area.y,
                &format!(
                    "{} · {} · 24×30",
                    I18nTable::canonical().ui["portrait.badge_core_npc"].get(locale),
                    title
                ),
                Style::default().fg(theme.accent).bg(theme.board_mat),
            );
            let art = Rect::new(
                inner.x,
                inner.y,
                inner.width,
                inner.height.saturating_sub(1),
            );
            let grid =
                entry_sprite(&self.sprites, &entry).and_then(|s| s.sprite.get_section(24, 30));
            render_grid_with_backdrop(
                buf,
                art,
                grid,
                CardBackdrop::Solid(theme.board_mat),
                theme,
                graphics_mode,
                true,
                &title,
            );
            self.render_center_hint(buf, Rect::new(inner.x, hint_y, inner.width, 1), theme);
            return;
        }

        // ---- Cards / card back / elemental badges -------------------------------------------
        let stage_title = format!(
            " {} · {} ",
            tr4(
                locale,
                "PS1 POLY_G4 渐变舞台",
                "PS1 POLY_G4 漸層舞台",
                "PS1 POLY_G4 Live Gradient Stage",
                "PS1 POLY_G4 リアルタイム舞台",
            ),
            backdrop.label(locale),
        );
        draw_centered_text(
            buf,
            Rect::new(area.x + 1, area.y, area.width.saturating_sub(2), 1),
            area.y,
            &stage_title,
            Style::default()
                .fg(theme.accent)
                .bg(theme.board_mat)
                .add_modifier(Modifier::BOLD),
        );

        let loaded = entry_sprite(&self.sprites, &entry);
        let detail_grid = loaded.and_then(|sprite| sprite.detail());
        let board_grid = loaded.and_then(|sprite| sprite.board());

        let owner_for_backdrop = match backdrop {
            CardBackdrop::Blue => Some(Owner::Player),
            CardBackdrop::Red => Some(Owner::Opponent),
            _ => None,
        };
        let overlay = match entry.kind {
            GalleryEntryKind::Card(id) if show_overlay => {
                let def = CardCatalog::canonical().card(id);
                Some(CardCornerOverlay::new(
                    [
                        def.ranks.up,
                        def.ranks.right,
                        def.ranks.down,
                        def.ranks.left,
                    ],
                    def.element,
                    element_mod,
                    owner_for_backdrop,
                ))
            }
            _ => None,
        };
        let caption = if entry.kind == GalleryEntryKind::CardBack
            && self.sprites.card_back(&self.equipped_card_back).is_none()
        {
            format!("⚠ {}", entry.title(locale))
        } else {
            entry.title(locale)
        };

        let can_show_hero_32x40 = inner.width >= 34 && inner.height >= 22;
        let can_show_side_board = inner.width >= 54 && inner.height >= 22;

        if can_show_side_board {
            let total_w = 34 + 2 + 18;
            let ox = inner.x + inner.width.saturating_sub(total_w) / 2;
            let oy = inner.y + inner.height.saturating_sub(22) / 2;

            let hero_frame = Rect::new(ox, oy, 34, 22);
            let hero_inner = draw_card_frame(buf, hero_frame, backdrop, theme, "32×40");
            self.hero_card_rect = Some(hero_frame);
            render_card_surface(
                buf,
                hero_inner,
                detail_grid,
                backdrop,
                overlay.as_ref(),
                Some(&caption),
                theme,
                graphics_mode,
            );

            let board_frame = Rect::new(ox + 36, oy, 18, 12);
            let board_inner = draw_card_frame(buf, board_frame, backdrop, theme, "16×20");
            render_card_surface(
                buf,
                board_inner,
                board_grid,
                backdrop,
                overlay.as_ref(),
                None,
                theme,
                graphics_mode,
            );

            let strip_y = oy + 13;
            if strip_y + 7 <= inner.y + inner.height {
                let swatches = [
                    (CardBackdrop::Blue, "B"),
                    (CardBackdrop::Red, "R"),
                    (CardBackdrop::Dimmed, "D"),
                ];
                for (i, (bd, tag)) in swatches.iter().enumerate() {
                    let sx = ox + 36 + (i as u16) * 6;
                    let srect = Rect::new(sx, strip_y, 6, 7);
                    render_grid_with_backdrop(
                        buf,
                        srect,
                        board_grid,
                        *bd,
                        theme,
                        graphics_mode,
                        true,
                        tag,
                    );
                    buf.set_string(
                        sx,
                        strip_y + 7,
                        format!(" [{tag}] "),
                        Style::default().fg(theme.text_muted).bg(theme.board_mat),
                    );
                }
            }
        } else if can_show_hero_32x40 {
            let ox = inner.x + inner.width.saturating_sub(34) / 2;
            let oy = inner.y + inner.height.saturating_sub(22) / 2;
            let hero_frame = Rect::new(ox, oy, 34, 22);
            let hero_inner = draw_card_frame(buf, hero_frame, backdrop, theme, "32×40");
            self.hero_card_rect = Some(hero_frame);
            render_card_surface(
                buf,
                hero_inner,
                detail_grid,
                backdrop,
                overlay.as_ref(),
                Some(&caption),
                theme,
                graphics_mode,
            );
        } else {
            // Compact terminal (e.g. 80×24): crisp 16×20 board card centred on the mat.
            let card_w = inner.width.min(18);
            let card_h = inner.height.saturating_sub(2).clamp(6, 12);
            let ox = inner.x + inner.width.saturating_sub(card_w) / 2;
            let oy = inner.y + inner.height.saturating_sub(card_h + 1) / 2;
            let frame_rect = Rect::new(ox, oy, card_w, card_h);
            let card_inner = draw_card_frame(buf, frame_rect, backdrop, theme, "16×20");
            self.hero_card_rect = Some(frame_rect);
            render_card_surface(
                buf,
                card_inner,
                board_grid,
                backdrop,
                overlay.as_ref(),
                Some(&caption),
                theme,
                graphics_mode,
            );
        }

        self.render_center_hint(buf, Rect::new(inner.x, hint_y, inner.width, 1), theme);
    }

    /// Bottom hint/toast line inside the tabletop mat (width adaptive, never truncated mid-bracket).
    fn render_center_hint(
        &self,
        buf: &mut ratatui::buffer::Buffer,
        rect: Rect,
        theme: &ThemePalette,
    ) {
        let hint = if self.status_toast.is_some() {
            ""
        } else if rect.width >= 52 {
            tr4(
                self.locale,
                "[F] 翻面  [I] 角标  [E] 元素±1  [T] 主题  [M] 模式  [R] 重载",
                "[F] 翻面  [I] 角標  [E] 元素±1  [T] 主題  [M] 模式  [R] 重載",
                "[F] Flip  [I] Overlay  [E] Elem±1  [T] Theme  [M] Mode  [R] Reload",
                "[F] 反転  [I] 数値  [E] 属性±1  [T] テーマ  [M] 表示  [R] 再読込",
            )
        } else {
            tr4(
                self.locale,
                "[F] 翻面 [I] 角标 [T] 主题",
                "[F] 翻面 [I] 角標 [T] 主題",
                "[F] Flip [I] Overlay [T] Theme",
                "[F] 反転 [I] 数値 [T] テーマ",
            )
        };
        let text = self.status_toast.as_deref().unwrap_or(hint);
        draw_centered_text(
            buf,
            rect,
            rect.y,
            text,
            Style::default()
                .fg(if self.status_toast.is_some() {
                    theme.warning
                } else {
                    theme.text_muted
                })
                .bg(theme.board_mat),
        );
    }

    fn render_right_inspector(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let title = tr4(
            self.locale,
            "主题与资产",
            "主題與資產",
            "Themes & Assets",
            "テーマと資産",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), area, Some(title), false, theme);
        if inner.width < 8 || inner.height < 8 {
            return;
        }
        let locale = self.locale;
        let max_y = inner.y + inner.height;
        let buf = frame.buffer_mut();

        // 7 clickable theme rows.
        for (idx, tid) in ThemeId::ALL.iter().enumerate() {
            let y = inner.y + idx as u16;
            if y >= max_y {
                break;
            }
            let row_rect = Rect::new(inner.x, y, inner.width, 1);
            self.theme_row_rects.push(row_rect);

            let active = *tid == self.theme_id;
            let base_bg = if active {
                theme.select_bg
            } else if idx % 2 == 0 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            let style = if active {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(base_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text).bg(base_bg)
            };
            for x in row_rect.x..(row_rect.x + row_rect.width) {
                buf[(x, y)].set_symbol(" ").set_style(style);
            }
            let mark = if active { "▸ " } else { "  " };
            let txt = format!("{mark}{}", tid.code());
            buf.set_string(
                row_rect.x,
                y,
                truncate_ellipsis(&txt, row_rect.width as usize),
                style,
            );
        }

        let mut cy = inner.y + ThemeId::ALL.len() as u16;
        if cy < max_y {
            for x in inner.x..(inner.x + inner.width) {
                buf[(x, cy)]
                    .set_symbol("─")
                    .set_style(Style::default().fg(theme.border_subtle).bg(theme.panel_bg));
            }
            cy += 1;
        }

        // Asset provenance (FFRK / PS1-original / local override) + real pixel resolutions.
        let summary = self.sprites.last_summary();
        let active = self
            .cards
            .get(self.selected_card)
            .and_then(|entry| entry_sprite(&self.sprites, entry));

        let mut rows: Vec<(String, Color)> = Vec::new();
        rows.push((
            format!(
                "{} {} · {} {}",
                tr4(locale, "资产", "資產", "Assets", "資産"),
                summary.total_count,
                tr4(locale, "磁盘", "磁碟", "disk", "ディスク"),
                summary.disk_loaded_count
            ),
            theme.text,
        ));
        if summary.override_loaded_count > 0 {
            rows.push((
                format!(
                    "{} {}",
                    tr4(locale, "覆写", "覆寫", "Override", "上書き"),
                    summary.override_loaded_count
                ),
                theme.positive,
            ));
        }
        if summary.disk_errors > 0 {
            rows.push((
                format!(
                    "{} {}",
                    tr4(
                        locale,
                        "磁盘错误",
                        "磁碟錯誤",
                        "Disk errors",
                        "ディスクエラー"
                    ),
                    summary.disk_errors
                ),
                theme.warning,
            ));
        }
        let source_label = tr4(locale, "来源", "來源", "Source", "出典");
        match active {
            Some(sprite) => {
                rows.push((
                    format!(
                        "{source_label} {}",
                        px_source_label(&sprite.sprite.source, locale)
                    ),
                    theme.accent,
                ));
                let sections = section_label(&sprite.sprite);
                if !sections.is_empty() {
                    rows.push((
                        format!(
                            "{} {sections}",
                            tr4(locale, "像素", "像素", "Pixel", "ドット")
                        ),
                        theme.text,
                    ));
                }
                let colors = sprite.sprite.palette_len();
                if colors > 0 {
                    rows.push((
                        format!(
                            "{} {colors} {}",
                            tr4(locale, "调色", "調色", "Colors", "配色"),
                            tr4(locale, "色", "色", "col", "色")
                        ),
                        theme.text_muted,
                    ));
                }
            }
            None => rows.push((
                format!(
                    "{source_label} {}",
                    tr4(locale, "缺失", "缺失", "Missing", "未検出")
                ),
                theme.warning,
            )),
        }

        let mut y = cy;
        for (line, fg) in rows {
            if y >= max_y {
                break;
            }
            for x in inner.x..(inner.x + inner.width) {
                buf[(x, y)]
                    .set_symbol(" ")
                    .set_style(Style::default().bg(theme.panel_bg));
            }
            buf.set_string(
                inner.x,
                y,
                truncate_ellipsis(&line, inner.width as usize),
                Style::default().fg(fg).bg(theme.panel_bg),
            );
            y += 1;
        }

        // PS1 `POLY_G4` gradient swatches when the panel still has room.
        if y + 3 <= max_y {
            let grads = [
                ("Blue", theme.blue_gradient),
                ("Red ", theme.red_gradient),
                ("Dim ", theme.dim_gradient),
            ];
            for (i, (label, gradient)) in grads.iter().enumerate() {
                let sw_y = y + i as u16;
                for x in inner.x..(inner.x + inner.width) {
                    buf[(x, sw_y)]
                        .set_symbol(" ")
                        .set_style(Style::default().bg(theme.panel_bg));
                }
                buf.set_string(
                    inner.x,
                    sw_y,
                    *label,
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg),
                );
                let stops = [gradient.top, gradient.mid, gradient.bottom];
                for (k, (r, g, b)) in stops.iter().enumerate() {
                    let bx = inner.x + 6 + (k as u16) * 3;
                    if bx + 2 <= inner.x + inner.width {
                        buf.set_string(
                            bx,
                            sw_y,
                            "██",
                            Style::default()
                                .fg(Color::Rgb(*r, *g, *b))
                                .bg(theme.panel_bg),
                        );
                    }
                }
            }
        }
    }

    fn render_footer(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        glyphs: &PromptGlyphs,
    ) {
        let labels = [
            tr4(
                self.locale,
                "[T] 主题",
                "[T] 主題",
                "[T] Theme",
                "[T] テーマ",
            ),
            tr4(self.locale, "[L] 语言", "[L] 語言", "[L] Lang", "[L] 言語"),
            tr4(self.locale, "[F] 翻面", "[F] 翻面", "[F] Flip", "[F] 反転"),
            tr4(self.locale, "[M] 模式", "[M] 模式", "[M] Mode", "[M] 表示"),
            tr4(
                self.locale,
                "[R] 重载",
                "[R] 重載",
                "[R] Reload",
                "[R] 再読込",
            ),
            tr4(
                self.locale,
                "[?] 帮助",
                "[?] 説明",
                "[?] Help",
                "[?] ヘルプ",
            ),
            if self.standalone {
                tr4(self.locale, "[Q] 退出", "[Q] 離開", "[Q] Quit", "[Q] 終了")
            } else {
                tr4(
                    self.locale,
                    "[Esc] 返回",
                    "[Esc] 返回",
                    "[Esc] Back",
                    "[Esc] 戻る",
                )
            },
        ];
        let specs = [
            ButtonSpec::new(labels[0], theme.accent),
            ButtonSpec::new(labels[1], theme.accent_alt),
            ButtonSpec::new(labels[2], theme.player_blue),
            ButtonSpec::new(labels[3], theme.accent),
            ButtonSpec::new(labels[4], theme.positive),
            ButtonSpec::new(labels[5], theme.border_focus),
            ButtonSpec::new(labels[6], theme.opponent_red),
        ];
        self.button_rects = render_button_bar(
            frame,
            area,
            &specs,
            self.button_cursor,
            self.button_focus && !self.show_help,
            ButtonOrientation::Horizontal,
            0,
            theme,
            glyphs,
        );
    }

    fn render_help_modal(
        &self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        glyphs: &PromptGlyphs,
    ) {
        let w = area.width.saturating_sub(8).clamp(44, 72);
        let h = area.height.saturating_sub(4).clamp(12, 18);
        let modal = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let title = tr4(
            self.locale,
            "像素画廊操作说明",
            "像素畫廊操作說明",
            "Pixel Gallery Controls",
            "ピクセルギャラリー操作一覧",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), modal, Some(title), true, theme);
        let lines = [
            format!(
                "{}  {}",
                glyphs.dir_ud(),
                tr4(
                    self.locale,
                    "选择画廊条目 (滚动自动跟随光标)",
                    "選擇畫廊條目 (捲動自動跟隨游標)",
                    "Select Entry (Viewport Follows Cursor)",
                    "項目を選択 (自動捲動)"
                )
            ),
            format!(
                "PgUp/PgDn  {}",
                tr4(
                    self.locale,
                    "按页翻动索引列表",
                    "按頁翻動索引列表",
                    "Page Up / Page Down",
                    "ページ送り"
                )
            ),
            format!(
                "Home/End  {}",
                tr4(
                    self.locale,
                    "跳到首项 / 末项 (含卡背 / 元素 / 地图)",
                    "跳到首項 / 末項 (含卡背 / 元素 / 地圖)",
                    "Jump First / Last (cards, aux assets)",
                    "先頭 / 末尾へ"
                )
            ),
            format!(
                "{} / 1-0  {}",
                glyphs.dir_lr(),
                tr4(
                    self.locale,
                    "按等级跳转 (1..9, 0=Lv10)",
                    "按等級跳轉 (1..9, 0=Lv10)",
                    "Jump by Level (1..9, 0=Lv10)",
                    "レベル別ジャンプ (1..9, 0=Lv10)"
                )
            ),
            format!(
                "[Tab]  {}",
                tr4(
                    self.locale,
                    "聚焦 / 离开底部按钮栏",
                    "聚焦 / 離開底部按鈕列",
                    "Focus / Leave the Button Bar",
                    "下部ボタン列へフォーカス"
                )
            ),
            format!(
                "{}  {}",
                glyphs.confirm(),
                tr4(
                    self.locale,
                    "触发聚焦按钮",
                    "觸發聚焦按鈕",
                    "Activate Focused Button",
                    "選択中ボタンを実行"
                )
            ),
            format!(
                "[T]  {}",
                tr4(
                    self.locale,
                    "循环 7 套 FFVIII 主题",
                    "循環 7 套 FFVIII 主題",
                    "Cycle All 7 FFVIII Themes",
                    "7 テーマ切替"
                )
            ),
            format!(
                "[L]  {}",
                tr4(
                    self.locale,
                    "切换 4 国语言 (简中/繁中/EN/JA)",
                    "切換 4 國語言 (簡中/繁中/EN/JA)",
                    "Cycle 4 Locales (zh-CN/zh-TW/EN/JA)",
                    "4 言語切替"
                )
            ),
            format!(
                "[F]  {}",
                tr4(
                    self.locale,
                    "切换蓝方 / 红方 / 暗化 渐变",
                    "切換藍方 / 紅方 / 暗化 漸層",
                    "Cycle Blue / Red / Dimmed Gradient",
                    "青 / 赤 / 暗転切替"
                )
            ),
            format!(
                "[I]  {}",
                tr4(
                    self.locale,
                    "开关四向数值与元素角标",
                    "開關四向數值與元素角標",
                    "Toggle Ranks & Element Badge",
                    "数値・属性表示切替"
                )
            ),
            format!(
                "[E]  {}",
                tr4(
                    self.locale,
                    "预览元素格修正 (0 / +1 / -1)",
                    "預覽元素格修正 (0 / +1 / -1)",
                    "Cycle Elemental Modifier (0/+1/-1)",
                    "属性補正 (0/+1/-1)"
                )
            ),
            format!(
                "{}  {}",
                glyphs.render_mode(),
                tr4(
                    self.locale,
                    "切换 Halfblock 像素 / TextOnly",
                    "切換 Halfblock 像素 / TextOnly",
                    "Toggle Halfblock / TextOnly",
                    "ピクセル / 文字切替"
                )
            ),
            format!(
                "[R]  {}",
                tr4(
                    self.locale,
                    "热重载外部 .px v3 资产",
                    "熱重載外部 .px v3 資產",
                    "Hot-Reload External .px v3 Assets",
                    "外部 .px v3 再読込"
                )
            ),
            format!(
                "{}  {}",
                glyphs.cancel_or_rclick(),
                tr4(
                    self.locale,
                    "关闭帮助 / 返回 Play Hub",
                    "關閉說明 / 返回 Play Hub",
                    "Close Help / Back to Play Hub",
                    "ヘルプを閉じる / 戻る"
                )
            ),
        ];
        let buf = frame.buffer_mut();
        for (i, line) in lines.iter().enumerate() {
            let y = inner.y + i as u16;
            if y >= inner.y + inner.height {
                break;
            }
            let bg = if i % 2 == 0 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            buf.set_string(
                inner.x,
                y,
                truncate_ellipsis(line, inner.width as usize),
                Style::default().fg(theme.text).bg(bg),
            );
        }
    }
}

/// First viewport offset that keeps `selected` visible while centring it until it pins to the edges.
fn centered_scroll(selected: usize, view_rows: usize, total: usize) -> usize {
    if total == 0 || view_rows == 0 || total <= view_rows {
        return 0;
    }
    let sel = selected.min(total - 1);
    let offset = sel.saturating_sub(view_rows / 2);
    offset.min(total - view_rows)
}

/// Resolve the loaded `.px v3` sprite backing one gallery entry.
fn entry_sprite<'a>(
    sprites: &'a SpriteRegistry,
    entry: &PreviewCardEntry,
) -> Option<&'a LoadedSprite> {
    match entry.kind {
        GalleryEntryKind::Card(id) => sprites.get_by_id(id),
        GalleryEntryKind::CardBack => sprites.card_back(&entry.slug),
        GalleryEntryKind::WorldMap => sprites.world_map(),
        GalleryEntryKind::Portrait(_) => sprites.get_by_slug(&entry.slug),
        GalleryEntryKind::OriginalWorldMap | GalleryEntryKind::FallbackCard(_) => {
            sprites.original_sprite(&entry.slug)
        }
        GalleryEntryKind::Element(el) => sprites
            .get_element_badge(el)
            .or_else(|| sprites.get_by_slug(&entry.slug)),
    }
}

/// `32×40 · 16×20` / `160×90 · 96×54` / `8×8` — real resolutions from the `.px v3` sections.
fn section_label(sprite: &PxSprite) -> String {
    let mut dims: Vec<(usize, usize)> = sprite.sections.keys().copied().collect();
    dims.sort_by_key(|(w, h)| std::cmp::Reverse(w * h));
    let mut out = String::new();
    for (w, h) in dims.into_iter().take(2) {
        if !out.is_empty() {
            out.push_str(" · ");
        }
        out.push_str(&format!("{w}×{h}"));
    }
    out
}

/// Localized asset provenance (`FFRK 适配` / `原创 PS1` / `本地覆盖`).
fn px_source_label(source: &PxSource, locale: Locale) -> String {
    match source {
        PxSource::AdaptedFfrk => tr4(
            locale,
            "FFRK 适配",
            "FFRK 適配",
            "FFRK adapted",
            "FFRK 変換",
        )
        .to_string(),
        PxSource::OriginalTtt => tr4(
            locale,
            "原创 PS1",
            "原創 PS1",
            "Original PS1",
            "オリジナル PS1",
        )
        .to_string(),
        PxSource::UserLocal => tr4(
            locale,
            "本地覆盖",
            "本機覆寫",
            "Local override",
            "ローカル上書き",
        )
        .to_string(),
        PxSource::Other(name) => name.clone(),
    }
}

/// Write `text` char-by-char so wide CJK glyphs never get split mid-UTF-8 at a panel edge.
fn put_clipped(
    buf: &mut ratatui::buffer::Buffer,
    x: &mut u16,
    y: u16,
    max_x: u16,
    text: &str,
    style: Style,
) {
    for ch in text.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
        if cw == 0 {
            continue;
        }
        if (*x).saturating_add(cw) > max_x {
            break;
        }
        let mut tmp = [0u8; 4];
        buf.set_string(*x, y, ch.encode_utf8(&mut tmp), style);
        *x += cw;
    }
}

fn draw_card_frame(
    buf: &mut ratatui::buffer::Buffer,
    rect: Rect,
    backdrop: CardBackdrop,
    theme: &ThemePalette,
    tag: &str,
) -> Rect {
    if rect.width < 3 || rect.height < 3 {
        return rect;
    }
    let border_fg = match backdrop {
        CardBackdrop::Blue => theme.player_blue,
        CardBackdrop::Red => theme.opponent_red,
        CardBackdrop::Dimmed => theme.text_dim,
        _ => theme.border,
    };
    let st = Style::default().fg(border_fg).bg(theme.board_mat);
    let x0 = rect.x;
    let x1 = rect.x + rect.width - 1;
    let y0 = rect.y;
    let y1 = rect.y + rect.height - 1;

    buf[(x0, y0)].set_symbol("┌").set_style(st);
    buf[(x1, y0)].set_symbol("┐").set_style(st);
    buf[(x0, y1)].set_symbol("└").set_style(st);
    buf[(x1, y1)].set_symbol("┘").set_style(st);
    for x in (x0 + 1)..x1 {
        buf[(x, y0)].set_symbol("─").set_style(st);
        buf[(x, y1)].set_symbol("─").set_style(st);
    }
    for y in (y0 + 1)..y1 {
        buf[(x0, y)].set_symbol("│").set_style(st);
        buf[(x1, y)].set_symbol("│").set_style(st);
    }
    if rect.width >= 8 {
        let lbl = format!(" {tag} ");
        let clipped = truncate_ellipsis(&lbl, (rect.width - 2) as usize);
        buf.set_string(x0 + 1, y0, clipped, st.add_modifier(Modifier::BOLD));
    }
    Rect::new(rect.x + 1, rect.y + 1, rect.width - 2, rect.height - 2)
}

/// Build the canonical gallery list: `#000..=#109` → card back → 8 elemental badges → world map.
fn build_gallery_entries(sprites: &SpriteRegistry) -> Vec<PreviewCardEntry> {
    let mut entries = Vec::with_capacity(CARD_COUNT + 10 + CORE_PORTRAITS.len() + 5);
    for id in 0..CARD_COUNT as CardId {
        let slug = sprites
            .get_by_id(id)
            .map(|sprite| sprite.slug().to_string())
            .unwrap_or_else(|| format!("{id:03}"));
        entries.push(PreviewCardEntry {
            slug,
            kind: GalleryEntryKind::Card(id),
        });
    }
    entries.push(PreviewCardEntry {
        slug: "card_back".to_string(),
        kind: GalleryEntryKind::CardBack,
    });
    for el in Element::ALL_NON_NONE {
        let slug = sprites
            .get_element_badge(el)
            .map(|sprite| sprite.slug().to_string())
            .unwrap_or_else(|| element_slug(el).to_string());
        entries.push(PreviewCardEntry {
            slug,
            kind: GalleryEntryKind::Element(el),
        });
    }
    entries.push(PreviewCardEntry {
        slug: "ff8_world".to_string(),
        kind: GalleryEntryKind::WorldMap,
    });
    entries.extend(
        CORE_PORTRAITS
            .iter()
            .enumerate()
            .map(|(index, (slug, _))| PreviewCardEntry {
                slug: (*slug).into(),
                kind: GalleryEntryKind::Portrait(index),
            }),
    );
    for category in [
        CardCategory::Monster,
        CardCategory::Boss,
        CardCategory::Gf,
        CardCategory::Character,
    ] {
        entries.push(PreviewCardEntry {
            slug: crate::renderer::sprite_loader::fallback_slug(category).into(),
            kind: GalleryEntryKind::FallbackCard(category),
        });
    }
    entries.push(PreviewCardEntry {
        slug: "world_map_original".into(),
        kind: GalleryEntryKind::OriginalWorldMap,
    });
    entries
}

fn element_slug(el: Element) -> &'static str {
    match el {
        Element::None => "element_none",
        Element::Earth => "earth",
        Element::Fire => "fire",
        Element::Water => "water",
        Element::Poison => "poison",
        Element::Holy => "holy",
        Element::Thunder => "thunder",
        Element::Wind => "wind",
        Element::Ice => "ice",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn render_at(app: &mut PreviewStageApp, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("test terminal");
        terminal.draw(|f| app.render(f)).expect("frame render");
        terminal.backend().buffer().clone()
    }

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        let area = buf.area;
        for y in area.y..(area.y + area.height) {
            for x in area.x..(area.x + area.width) {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// Wide CJK glyphs occupy two buffer cells (the second one is a blank). Strip all
    /// whitespace from both haystack and needle when asserting on rendered text.
    fn squash(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn click(column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn new_app(locale: Locale) -> PreviewStageApp {
        PreviewStageApp::new(None, None, Some(locale), Some(ThemeId::FF8Classic))
    }

    #[test]
    fn gallery_lists_canonical_cards_then_aux_assets_in_id_order() {
        let app = new_app(Locale::ZhHans);
        assert_eq!(app.cards.len(), CARD_COUNT + 10 + CORE_PORTRAITS.len() + 5);
        let catalog = CardCatalog::canonical();
        let i18n = I18nTable::canonical();

        for (idx, entry) in app.cards.iter().enumerate().take(CARD_COUNT) {
            match entry.kind {
                GalleryEntryKind::Card(id) => assert_eq!(id as usize, idx),
                other => panic!("entry {idx} is not a canonical card: {other:?}"),
            }
            let def = catalog.card(idx as CardId);
            assert_eq!(entry.kind_tag(Locale::ZhHans), format!("Lv{}", def.level));
            let title_zh = entry.title(Locale::ZhHans);
            assert!(title_zh.starts_with(&format!("#{idx:03} ")), "{title_zh}");
            assert!(
                title_zh.contains(i18n.card_name(idx as CardId, Locale::ZhHans)),
                "{title_zh}"
            );
            let title_en = entry.title(Locale::En);
            assert!(title_en.starts_with(&format!("#{idx:03} ")), "{title_en}");
            assert!(
                title_en.contains(i18n.card_name(idx as CardId, Locale::En)),
                "{title_en}"
            );
        }

        assert_eq!(app.cards[CARD_COUNT].kind, GalleryEntryKind::CardBack);
        for (i, el) in Element::ALL_NON_NONE.iter().enumerate() {
            assert_eq!(
                app.cards[CARD_COUNT + 1 + i].kind,
                GalleryEntryKind::Element(*el)
            );
        }
        assert_eq!(app.cards[CARD_COUNT + 9].kind, GalleryEntryKind::WorldMap);
    }

    #[test]
    fn gallery_render_shows_real_catalog_stats_not_fake_ranks() {
        let mut app = new_app(Locale::ZhHans);
        app.set_selected(15);
        let text = buffer_text(&render_at(&mut app, 120, 40));

        let def = CardCatalog::canonical().card(15);
        let name = I18nTable::canonical().card_name(15, Locale::ZhHans);
        let flat = squash(&text);
        assert!(flat.contains(&squash(name)), "#015 name missing:\n{text}");
        let stats = format!(
            "Lv{} {}-{}-{}-{}",
            def.level,
            format_rank(def.ranks.up),
            format_rank(def.ranks.right),
            format_rank(def.ranks.down),
            format_rank(def.ranks.left)
        );
        assert!(
            flat.contains(&squash(&stats)),
            "real ranks '{stats}' missing:\n{text}"
        );
        assert!(
            flat.contains(&squash(element_name(def.element, Locale::ZhHans))),
            "real element missing:\n{text}"
        );

        // A-highlight: a `10` rank must render as `A`, never as a hardcoded `5`.
        let ace = (0..CARD_COUNT)
            .map(|id| CardCatalog::canonical().card(id as CardId))
            .find(|card| card.ranks.up >= 10 || card.ranks.right >= 10)
            .expect("catalog must contain at least one A rank");
        app.set_selected(ace.id as usize);
        let text = buffer_text(&render_at(&mut app, 120, 40));
        assert!(text.contains('A'), "A rank highlight missing:\n{text}");
    }

    #[test]
    fn gallery_scroll_keeps_cursor_visible_and_mouse_hits_map_to_absolute_rows() {
        let mut app = new_app(Locale::ZhHans);
        for _ in 0..15 {
            app.on_key(key(KeyCode::Down));
        }
        assert_eq!(app.selected_card, 15);

        let text = buffer_text(&render_at(&mut app, 80, 24));
        assert!(
            app.scroll_offset > 0,
            "viewport must scroll once the cursor leaves the first page"
        );
        assert!(app.scroll_offset <= 15);
        assert!(
            text.contains(&format!("16/{}", app.cards.len())),
            "position counter missing:\n{text}"
        );

        // Selected row must be on screen, and viewport rows must map to absolute indices.
        let sel_vis = app
            .card_row_abs
            .iter()
            .position(|&abs| abs == 15)
            .expect("selected entry must stay visible");
        assert_eq!(app.card_row_abs.first().copied(), Some(app.scroll_offset));
        assert_eq!(app.card_row_abs.len(), app.card_row_rects.len());
        let row_rect = app.card_row_rects[sel_vis];
        assert!(row_rect.y >= 3 && row_rect.y + row_rect.height <= 21);

        // Clicking a scrolled row hits its real absolute index (no off-by-scroll miss).
        let first_abs = app.card_row_abs[0];
        let first_rect = app.card_row_rects[0];
        app.on_mouse(click(first_rect.x + 2, first_rect.y));
        assert_eq!(app.selected_card, first_abs);

        let _ = render_at(&mut app, 80, 24);
        let vis = app.card_row_abs.len() / 2;
        let expected = app.card_row_abs[vis];
        let rect = app.card_row_rects[vis];
        app.on_mouse(click(rect.x + 1, rect.y));
        assert_eq!(app.selected_card, expected);

        // Wheel scrolling moves the cursor and re-windows the viewport.
        let before = app.selected_card;
        app.on_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.selected_card, before + 1);
        let _ = render_at(&mut app, 80, 24);
        assert!(app.scroll_offset <= app.selected_card);
    }

    #[test]
    fn gallery_keyboard_pages_home_end_and_level_jumps() {
        let mut app = new_app(Locale::ZhHans);
        let last = app.cards.len() - 1;

        app.on_key(key(KeyCode::End));
        assert_eq!(app.selected_card, last);
        app.on_key(key(KeyCode::Home));
        assert_eq!(app.selected_card, 0);

        let _ = render_at(&mut app, 80, 24);
        let page = app.last_view_rows.saturating_sub(1).max(1);
        app.on_key(key(KeyCode::PageDown));
        assert_eq!(app.selected_card, page);
        app.on_key(key(KeyCode::PageDown));
        assert_eq!(app.selected_card, page * 2);
        app.on_key(key(KeyCode::PageUp));
        assert_eq!(app.selected_card, page);

        for level in 1u8..=10 {
            let ch = if level == 10 {
                '0'
            } else {
                (b'0' + level) as char
            };
            app.on_key(key(KeyCode::Char(ch)));
            assert!(
                app.selected_card < CARD_COUNT,
                "level {level} must land on a real card"
            );
            assert_eq!(
                CardCatalog::canonical()
                    .card(app.selected_card as CardId)
                    .level,
                level
            );
        }

        app.on_key(key(KeyCode::Char('5')));
        let lv5 = app.selected_card;
        assert_eq!(CardCatalog::canonical().card(lv5 as CardId).level, 5);
        app.on_key(key(KeyCode::Right));
        assert_eq!(
            CardCatalog::canonical()
                .card(app.selected_card as CardId)
                .level,
            6
        );
        app.on_key(key(KeyCode::Left));
        assert_eq!(app.selected_card, lv5);

        // Walking right past Lv10 enters the auxiliary tail; walking left returns to Lv10.
        app.on_key(key(KeyCode::Char('0')));
        assert_eq!(
            CardCatalog::canonical()
                .card(app.selected_card as CardId)
                .level,
            10
        );
        app.on_key(key(KeyCode::Right));
        assert!(!app.cards[app.selected_card].is_card());
        app.on_key(key(KeyCode::Left));
        assert_eq!(
            CardCatalog::canonical()
                .card(app.selected_card as CardId)
                .level,
            10
        );
    }

    #[test]
    fn gallery_button_bar_focus_help_and_back_are_consistent() {
        let mut app = new_app(Locale::ZhHans);
        let _ = render_at(&mut app, 80, 24);
        assert_eq!(app.button_rects.len(), StageButton::ALL.len());

        app.on_key(key(KeyCode::Tab));
        assert!(app.button_focus);
        app.on_key(key(KeyCode::Left));
        assert_eq!(app.button_cursor, StageButton::Back as usize);
        app.on_key(key(KeyCode::Right));
        assert_eq!(app.button_cursor, StageButton::NextTheme as usize);

        let theme_before = app.theme_id;
        app.on_key(key(KeyCode::Enter));
        assert_ne!(app.theme_id, theme_before);

        // Esc drops ButtonBar focus first, a second Esc requests the back/quit action.
        app.on_key(key(KeyCode::Esc));
        assert!(!app.button_focus);
        assert!(!app.should_quit);
        app.on_key(key(KeyCode::Esc));
        assert!(app.should_quit);
        app.should_quit = false;

        app.on_key(key(KeyCode::Char('?')));
        assert!(app.show_help);
        app.on_key(key(KeyCode::Esc));
        assert!(!app.show_help);
        assert!(!app.should_quit);

        // Mouse click on a footer button must route through the real hit rect.
        let _ = render_at(&mut app, 120, 40);
        let rect = app.button_rects[StageButton::ToggleHelp as usize];
        app.on_mouse(click(rect.x + 1, rect.y + 1));
        assert!(app.show_help);
        app.on_mouse(click(rect.x + 1, rect.y + 1));
        assert!(!app.show_help);

        // Theme row click selects that theme.
        let theme_rect = app.theme_row_rects[3];
        app.on_mouse(click(theme_rect.x + 1, theme_rect.y));
        assert_eq!(app.theme_id, ThemeId::ALL[3]);
    }

    #[test]
    fn gallery_standalone_back_label_switches_between_esc_and_quit() {
        let mut app = new_app(Locale::ZhHans);
        assert!(!app.standalone);
        let text = buffer_text(&render_at(&mut app, 160, 40));
        assert!(
            text.contains("[Esc]"),
            "in-app footer must hint Esc:\n{text}"
        );

        app.set_standalone(true);
        let text = buffer_text(&render_at(&mut app, 160, 40));
        assert!(
            text.contains("[Q]"),
            "standalone footer must hint Q:\n{text}"
        );
    }

    #[test]
    fn gallery_tiny_terminal_and_hot_reload_do_not_panic() {
        let mut app = new_app(Locale::ZhHans);
        let text = buffer_text(&render_at(&mut app, 30, 8));
        assert!(text.contains("80"), "size hint missing:\n{text}");

        app.on_key(key(KeyCode::Char('r')));
        assert!(app.status_toast.is_some());
        assert_eq!(app.cards.len(), CARD_COUNT + 10 + CORE_PORTRAITS.len() + 5);
        assert!(app.selected_card < app.cards.len());

        app.set_selected(9_999);
        assert_eq!(app.selected_card, app.cards.len() - 1);
        app.set_selected(0);
        assert_eq!(app.selected_card, 0);
    }

    #[test]
    fn gallery_renders_every_locale_theme_and_breakpoint_without_placeholder_text() {
        for &(w, h) in &[(40u16, 12u16), (80, 24), (120, 40), (160, 50)] {
            for locale in [Locale::ZhHans, Locale::ZhHant, Locale::En, Locale::Ja] {
                let mut app = new_app(locale);
                for theme in ThemeId::ALL {
                    app.theme_id = theme;
                    for sel in [0usize, 15, CARD_COUNT, CARD_COUNT + 1, CARD_COUNT + 9] {
                        app.set_selected(sel);
                        app.show_help = false;
                        let text = buffer_text(&render_at(&mut app, w, h));
                        assert!(
                            !text.contains("Wave") && !text.contains("wave"),
                            "dev-wave text leaked ({locale:?} {w}x{h}):\n{text}"
                        );
                        assert!(
                            !text.contains("试点") && !text.contains("試點"),
                            "pilot wording leaked ({locale:?}):\n{text}"
                        );
                        assert!(
                            !text.contains("DataDir") && !text.contains("slug:"),
                            "debug telemetry leaked ({locale:?}):\n{text}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn gallery_help_modal_and_world_map_render_on_every_mode() {
        for mode in [GraphicsMode::Halfblock, GraphicsMode::TextOnly] {
            for &(w, h) in &[(80u16, 24u16), (160, 50)] {
                let mut app = new_app(Locale::En);
                app.graphics_mode = mode;
                app.set_selected(CARD_COUNT + 9);
                app.show_help = true;
                let text = buffer_text(&render_at(&mut app, w, h));
                assert!(
                    !text.contains("Wave"),
                    "help modal must not mention dev waves:\n{text}"
                );
                app.show_help = false;
                let text = buffer_text(&render_at(&mut app, w, h));
                assert!(
                    text.contains("World Map"),
                    "world map showcase missing:\n{text}"
                );
            }
        }
    }
}
