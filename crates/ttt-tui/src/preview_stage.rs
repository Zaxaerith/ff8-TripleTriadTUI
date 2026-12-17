// SPDX-License-Identifier: GPL-3.0-only
//! Wave 1 interactive FFVIII Title, 7-Theme & `.px v3` Pilot Card Preview Stage.
//!
//! Lets reviewers and users inspect all 7 themes, 4 locales, `.px v3` (`32×40` & `16×20`)
//! dynamic PS1 `POLY_G4` Blue/Red/Dimmed gradient compositing, 4-way corner rank/element
//! overlays, `Ctrl+R` hot-reload, keyboard/mouse/gamepad dynamic prompt switching, and
//! DECSET 1004 focus isolation directly in a real terminal.

use crate::input::{
    ActiveInputDevice, ControlConfig, GamepadButtonToken, GamepadPromptStyle, InputAction,
    PromptGlyphs,
};
use crate::renderer::halfblock::{
    CardBackdrop, CardCornerOverlay, GraphicsMode, element_name, format_rank, render_card_surface,
    render_grid_with_backdrop,
};
use crate::renderer::sprite_loader::SpriteRegistry;
use crate::theme::{ThemeId, ThemePalette};
use crate::widgets::{
    button_bar::{
        ButtonOrientation, ButtonSpec, HitRect, hover_index, render_button_bar, step_next,
        step_prev,
    },
    draw_centered_text, render_ff8_panel, tr4, truncate_ellipsis,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
};
use std::path::PathBuf;
use std::time::Duration;
use ttt_core::{CardId, Element, Locale, Owner};
use unicode_width::UnicodeWidthStr;

/// Pilot metadata for showcasing canonical FFVIII four-way ranks & elements in Wave 1
/// without coupling to Wave 1 `ttt-core` card catalog work in progress.
#[derive(Debug, Clone)]
pub struct PreviewCardEntry {
    pub slug: String,
    pub id: Option<CardId>,
    pub name_zh_hans: String,
    pub name_zh_hant: String,
    pub name_en: String,
    pub name_ja: String,
    pub level: u8,
    /// Canonical Contract 6 order: `[UP, RIGHT, DOWN, LEFT]` (`1..=10`).
    pub ranks: [u8; 4],
    pub element: Element,
    pub is_card_back: bool,
}

impl PreviewCardEntry {
    pub fn localized_name(&self, locale: Locale) -> &str {
        match locale {
            Locale::ZhHans => &self.name_zh_hans,
            Locale::ZhHant => &self.name_zh_hant,
            Locale::En => &self.name_en,
            Locale::Ja => &self.name_ja,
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
    Quit = 6,
}

impl StageButton {
    const ALL: [StageButton; 7] = [
        StageButton::NextTheme,
        StageButton::NextLocale,
        StageButton::FlipBackdrop,
        StageButton::ToggleRender,
        StageButton::HotReload,
        StageButton::ToggleHelp,
        StageButton::Quit,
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

    pub controls: ControlConfig,
    pub active_device: ActiveInputDevice,
    pub detected_gamepad_style: GamepadPromptStyle,
    pub connected_gamepad_name: Option<String>,
    pub terminal_focused: bool,

    pub data_dir: Option<PathBuf>,
    pub sprites: SpriteRegistry,
    pub cards: Vec<PreviewCardEntry>,
    pub selected_card: usize,
    pub button_cursor: usize,

    pub status_toast: Option<String>,
    toast_timer_ms: u64,

    // Cached hit rectangles updated every render pass (Contract 5: zero fake buttons)
    card_row_rects: Vec<HitRect>,
    theme_row_rects: Vec<HitRect>,
    button_rects: Vec<HitRect>,
    hero_card_rect: Option<HitRect>,
}

impl PreviewStageApp {
    pub fn new(
        assets_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        lang: Option<Locale>,
        theme: Option<ThemeId>,
    ) -> Self {
        let sprites = SpriteRegistry::load(assets_dir);
        let cards = build_preview_card_list(&sprites);
        Self {
            locale: lang.unwrap_or_default(),
            theme_id: theme.unwrap_or_default(),
            graphics_mode: GraphicsMode::Halfblock,
            backdrop: CardBackdrop::Blue,
            element_mod: 0,
            show_overlay: true,
            show_help: false,
            should_quit: false,
            controls: ControlConfig::default(),
            active_device: ActiveInputDevice::KeyboardMouse,
            detected_gamepad_style: GamepadPromptStyle::Xbox,
            connected_gamepad_name: None,
            terminal_focused: true,
            data_dir,
            sprites,
            cards,
            selected_card: 0,
            button_cursor: 0,
            status_toast: None,
            toast_timer_ms: 0,
            card_row_rects: Vec::new(),
            theme_row_rects: Vec::new(),
            button_rects: Vec::new(),
            hero_card_rect: None,
        }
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
        self.toast_timer_ms = 3200;
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        self.active_device = ActiveInputDevice::KeyboardMouse;

        // Extra preview-stage shortcuts (faction flip, elemental mod, gamepad swap preview)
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
                        "ON"
                    } else {
                        "OFF"
                    };
                    self.push_toast(format!("Swap Confirm/Cancel: {state}"));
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
                if let Some(idx) = hover_index(&self.button_rects, pos) {
                    self.button_cursor = idx;
                    self.activate_stage_button(idx);
                    return;
                }
                if let Some(idx) = hover_index(&self.card_row_rects, pos)
                    && idx < self.cards.len()
                {
                    self.selected_card = idx;
                    return;
                }
                if let Some(idx) = hover_index(&self.theme_row_rects, pos)
                    && idx < ThemeId::ALL.len()
                {
                    self.theme_id = ThemeId::ALL[idx];
                    self.push_toast(format!("Theme: {}", self.theme_id.code()));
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
            MouseEventKind::ScrollUp if !self.cards.is_empty() => {
                self.selected_card = step_prev(self.selected_card, self.cards.len());
            }
            MouseEventKind::ScrollDown if !self.cards.is_empty() => {
                self.selected_card = step_next(self.selected_card, self.cards.len());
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
                _ => {}
            }
            return;
        }

        match action {
            InputAction::MoveUp => {
                if !self.cards.is_empty() {
                    self.selected_card = step_prev(self.selected_card, self.cards.len());
                }
            }
            InputAction::MoveDown => {
                if !self.cards.is_empty() {
                    self.selected_card = step_next(self.selected_card, self.cards.len());
                }
            }
            InputAction::MoveLeft => {
                self.button_cursor = step_prev(self.button_cursor, StageButton::ALL.len());
            }
            InputAction::MoveRight => {
                self.button_cursor = step_next(self.button_cursor, StageButton::ALL.len());
            }
            InputAction::Confirm => {
                self.activate_stage_button(self.button_cursor);
            }
            InputAction::Cancel | InputAction::Quit => {
                self.should_quit = true;
            }
            InputAction::InspectBoard => {
                self.show_overlay = !self.show_overlay;
                let msg = if self.show_overlay {
                    tr4(
                        self.locale,
                        "角标叠加: 开启",
                        "角標疊加: 開啟",
                        "Corner Overlay: ON",
                        "角数値表示: ON",
                    )
                } else {
                    tr4(
                        self.locale,
                        "角标叠加: 关闭（纯像素预览）",
                        "角標疊加: 關閉（純像素預覽）",
                        "Corner Overlay: OFF (Raw Sprite)",
                        "角数値表示: OFF（素ドット表示）",
                    )
                };
                self.push_toast(msg.to_string());
            }
            InputAction::ToggleRenderMode => {
                self.graphics_mode = self.graphics_mode.toggle();
                self.push_toast(format!("Mode: {}", self.graphics_mode.label(self.locale)));
            }
            InputAction::PrevTab => {
                self.theme_id = self.theme_id.prev();
                self.push_toast(format!("Theme: {}", self.theme_id.label(self.locale)));
            }
            InputAction::NextTab | InputAction::NextTheme => {
                self.theme_id = self.theme_id.next();
                self.push_toast(format!("Theme: {}", self.theme_id.label(self.locale)));
            }
            InputAction::NextLocale => {
                self.locale = self.locale.next();
                self.push_toast(format!("Locale: {}", self.locale.display_name()));
            }
            InputAction::HotReloadAssets => {
                let sum = self.sprites.reload();
                self.cards = build_preview_card_list(&self.sprites);
                if self.selected_card >= self.cards.len() {
                    self.selected_card = 0;
                }
                self.push_toast(format!(
                    "Reloaded {} sprites (disk:{}, ovr:{}, err:{})",
                    sum.total_count,
                    sum.disk_loaded_count,
                    sum.override_loaded_count,
                    sum.disk_errors
                ));
            }
            InputAction::Help => {
                self.show_help = !self.show_help;
            }
            InputAction::SelectSlot(idx) => {
                if idx < self.cards.len() {
                    self.selected_card = idx;
                }
            }
        }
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
            StageButton::HotReload => self.dispatch_action(InputAction::HotReloadAssets),
            StageButton::ToggleHelp => self.dispatch_action(InputAction::Help),
            StageButton::Quit => self.dispatch_action(InputAction::Quit),
        }
    }

    fn cycle_backdrop(&mut self) {
        self.backdrop = self.backdrop.next_preview();
        self.push_toast(format!("Backdrop: {}", self.backdrop.label(self.locale)));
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
        self.push_toast(format!("Elemental Mod: {label}"));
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

        // Fill root canvas background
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
        self.theme_row_rects.clear();
        self.button_rects.clear();
        self.hero_card_rect = None;

        // Minimum terminal size guard (Contract 5 / Doc 06: 80x24)
        if area.width < 80 || area.height < 24 {
            let msg = format!(
                "{} ({}x{} < 80x24)  [Q] {}",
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

        // Top HUD (3 rows) + Main Body + Bottom ButtonBar (3 rows)
        let header_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(header_h + footer_h);

        let header_rect = Rect::new(area.x, area.y, area.width, header_h);
        let body_rect = Rect::new(area.x, area.y + header_h, area.width, body_h);
        let footer_rect = Rect::new(area.x, area.y + header_h + body_h, area.width, footer_h);

        self.render_header(frame, header_rect, &theme, &glyphs);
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
            "TRIPLE TRIAD TUI · 九宫幻卡 (Wave 1 视觉与引擎底座预览)",
            "TRIPLE TRIAD TUI · 九宮幻卡 (Wave 1 視覺與引擎底座預覽)",
            "TRIPLE TRIAD TUI · FFVIII Edition (Wave 1 UI & .px v3 Preview)",
            "TRIPLE TRIAD TUI · トリプルトライアド (Wave 1 プレビュー)",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), area, Some(title), true, theme);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let focus_tag = if self.terminal_focused {
            "FOCUS:ON"
        } else {
            "FOCUS:OFF"
        };
        let device_tag = if glyphs.is_gamepad() {
            format!("PAD:{:?}", glyphs.style())
        } else {
            "KB/MOUSE".to_string()
        };
        let info = format!(
            " {} | {} | {} | {} | {} ",
            self.theme_id.label(self.locale),
            self.locale.display_name(),
            self.graphics_mode.label(self.locale),
            device_tag,
            focus_tag,
        );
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
        // Explicit integer column split (zero Constraint::Ratio)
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
            "试点卡牌 (.px v3)",
            "試點卡牌 (.px v3)",
            "Pilot Cards (.px v3)",
            "試作カード (.px v3)",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), area, Some(title), true, theme);
        if inner.width < 6 || inner.height < 3 {
            return;
        }

        let buf = frame.buffer_mut();
        // Title emblem header inside left panel
        let subtitle = tr4(
            self.locale,
            "↑↓ 选卡 · 1-5 快选",
            "↑↓ 選卡 · 1-5 快選",
            "Up/Dn Select · 1-5",
            "↑↓ 選択 · 1-5",
        );
        buf.set_string(
            inner.x,
            inner.y,
            truncate_ellipsis(subtitle, inner.width as usize),
            Style::default().fg(theme.text_muted).bg(theme.panel_bg),
        );

        let list_y0 = inner.y + 2;
        let max_rows = inner.height.saturating_sub(3) as usize;
        for (idx, card) in self.cards.iter().enumerate().take(max_rows) {
            let y = list_y0 + idx as u16;
            let row_rect = Rect::new(inner.x, y, inner.width, 1);
            self.card_row_rects.push(row_rect);

            let selected = idx == self.selected_card;
            let row_bg = if selected {
                theme.select_bg
            } else if y < area.y + area.height / 2 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            let style = if selected {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(row_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text).bg(row_bg)
            };

            for x in row_rect.x..(row_rect.x + row_rect.width) {
                buf[(x, y)].set_symbol(" ").set_style(style);
            }

            let prefix = if selected { "▸ " } else { "  " };
            let id_tag = match card.id {
                Some(id) => format!("#{id:03}"),
                None => "BACK".to_string(),
            };
            let line = format!("{prefix}{id_tag} {}", card.localized_name(self.locale));
            buf.set_string(
                row_rect.x,
                y,
                truncate_ellipsis(&line, row_rect.width as usize),
                style,
            );
        }

        // Selected card summary at bottom of left panel
        if let Some(card) = self.cards.get(self.selected_card)
            && inner.height >= 4
        {
            let y = inner.y + inner.height - 1;
            let summary = if card.is_card_back {
                format!("slug: {}", card.slug)
            } else {
                format!(
                    "Lv{} {}-{}-{}-{} {}",
                    card.level,
                    format_rank(card.ranks[0]),
                    format_rank(card.ranks[1]),
                    format_rank(card.ranks[2]),
                    format_rank(card.ranks[3]),
                    element_name(card.element, self.locale),
                )
            };
            buf.set_string(
                inner.x,
                y,
                truncate_ellipsis(&summary, inner.width as usize),
                Style::default().fg(theme.accent).bg(theme.panel_bg_alt),
            );
        }
    }

    fn render_center_stage(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        if area.width < 18 || area.height < 12 {
            return;
        }
        let buf = frame.buffer_mut();

        // Warm walnut tabletop mat surface with antique brass border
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

        let stage_title = format!(
            " {} · {} ",
            tr4(
                self.locale,
                "PS1 POLY_G4 实时渐变舞台",
                "PS1 POLY_G4 即時漸層舞台",
                "PS1 POLY_G4 Live Gradient Stage",
                "PS1 POLY_G4 リアルタイム舞台",
            ),
            self.backdrop.label(self.locale),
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

        let inner = Rect::new(
            area.x + 2,
            area.y + 1,
            area.width.saturating_sub(4),
            area.height.saturating_sub(2),
        );
        let Some(card) = self.cards.get(self.selected_card) else {
            return;
        };
        let loaded = self.sprites.get_by_slug(&card.slug);
        let detail_grid = loaded.and_then(|s| s.detail());
        let board_grid = loaded.and_then(|s| s.board());

        let owner_for_backdrop = match self.backdrop {
            CardBackdrop::Blue => Some(Owner::Player),
            CardBackdrop::Red => Some(Owner::Opponent),
            _ => None,
        };
        let overlay = (!card.is_card_back && self.show_overlay).then(|| {
            CardCornerOverlay::new(
                card.ranks,
                card.element,
                self.element_mod,
                owner_for_backdrop,
            )
        });
        let caption = card.localized_name(self.locale);

        // Decide hero + board side-by-side layout vs single centered card depending on terminal size
        let can_show_hero_32x40 = inner.width >= 34 && inner.height >= 22;
        let can_show_side_board = inner.width >= 54 && inner.height >= 22;

        if can_show_side_board {
            // Left: 32x40 Hero Detail (32 cols x 20 rows + 2 border = 34x22)
            // Right: 16x20 Board Card (18x12) + 3-faction mini swatch strip below
            let total_w = 34 + 2 + 18;
            let ox = inner.x + inner.width.saturating_sub(total_w) / 2;
            let oy = inner.y + inner.height.saturating_sub(22) / 2;

            let hero_frame = Rect::new(ox, oy, 34, 22);
            let hero_inner = draw_card_frame(buf, hero_frame, self.backdrop, theme, "32×40 Hero");
            self.hero_card_rect = Some(hero_frame);
            render_card_surface(
                buf,
                hero_inner,
                detail_grid,
                self.backdrop,
                overlay.as_ref(),
                Some(caption),
                theme,
                self.graphics_mode,
            );

            let board_frame = Rect::new(ox + 36, oy, 18, 12);
            let board_inner =
                draw_card_frame(buf, board_frame, self.backdrop, theme, "16×20 Board");
            render_card_surface(
                buf,
                board_inner,
                board_grid,
                self.backdrop,
                overlay.as_ref(),
                None,
                theme,
                self.graphics_mode,
            );

            // Below board card: side-by-side Blue / Red / Dimmed mini comparison tiles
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
                        self.graphics_mode,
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
            let hero_inner = draw_card_frame(buf, hero_frame, self.backdrop, theme, "32×40 Hero");
            self.hero_card_rect = Some(hero_frame);
            render_card_surface(
                buf,
                hero_inner,
                detail_grid,
                self.backdrop,
                overlay.as_ref(),
                Some(caption),
                theme,
                self.graphics_mode,
            );
        } else {
            // Compact terminal (e.g. 80x24): crisp 16x20 board card (18x12) centered
            let card_w = inner.width.min(18);
            let card_h = inner.height.saturating_sub(2).clamp(6, 12);
            let ox = inner.x + inner.width.saturating_sub(card_w) / 2;
            let oy = inner.y + inner.height.saturating_sub(card_h + 1) / 2;
            let frame_rect = Rect::new(ox, oy, card_w, card_h);
            let card_inner = draw_card_frame(buf, frame_rect, self.backdrop, theme, "16×20 Board");
            self.hero_card_rect = Some(frame_rect);
            render_card_surface(
                buf,
                card_inner,
                board_grid,
                self.backdrop,
                overlay.as_ref(),
                Some(caption),
                theme,
                self.graphics_mode,
            );
        }

        // Bottom toast or hint inside tabletop mat
        let hint_y = inner.y + inner.height.saturating_sub(1);
        let hint_text = self.status_toast.as_deref().unwrap_or_else(|| {
            tr4(
                self.locale,
                "[F] 蓝/红/暗化  [I] 开关角标  [E] 元素±1  [X] 反转确认  [Ctrl+R] 热重载",
                "[F] 藍/紅/暗化  [I] 開關角標  [E] 元素±1  [X] 反轉確認  [Ctrl+R] 熱重載",
                "[F] Flip Blue/Red/Dim  [I] Overlay  [E] Elem±1  [X] Swap Pad  [Ctrl+R] Reload",
                "[F] 青/赤/暗転  [I] 数値表示  [E] 属性±1  [X] 決定反転  [Ctrl+R] 再読込",
            )
        });
        draw_centered_text(
            buf,
            Rect::new(inner.x, hint_y, inner.width, 1),
            hint_y,
            hint_text,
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
            "7 套主题与资产状态",
            "7 套主題與資產狀態",
            "7 Themes & Telemetry",
            "7テーマ・状態",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), area, Some(title), false, theme);
        if inner.width < 8 || inner.height < 8 {
            return;
        }
        let buf = frame.buffer_mut();

        // 7 clickable theme rows
        for (idx, tid) in ThemeId::ALL.iter().enumerate() {
            let y = inner.y + idx as u16;
            if y >= inner.y + inner.height {
                break;
            }
            let row_rect = Rect::new(inner.x, y, inner.width, 1);
            self.theme_row_rects.push(row_rect);

            let active = *tid == self.theme_id;
            let row_bg = if active {
                theme.select_bg
            } else if y < area.y + area.height / 2 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            let style = if active {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(row_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text).bg(row_bg)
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

        // Gradient RGB swatches & sprite telemetry below theme list
        let mut cy = inner.y + (ThemeId::ALL.len() as u16) + 1;
        let max_y = inner.y + inner.height;

        if cy + 3 <= max_y {
            let draw_swatch = |buf: &mut ratatui::buffer::Buffer,
                               y: u16,
                               label: &str,
                               g: crate::theme::CardGradient| {
                let row_bg = if y < area.y + area.height / 2 {
                    theme.panel_bg
                } else {
                    theme.panel_bg_alt
                };
                buf.set_string(
                    inner.x,
                    y,
                    label,
                    Style::default().fg(theme.text_muted).bg(row_bg),
                );
                let sx = inner.x + label.width() as u16 + 1;
                let stops = [g.top, g.mid, g.bottom];
                for (i, (r, gr, b)) in stops.iter().enumerate() {
                    let bx = sx + (i as u16) * 3;
                    if bx + 2 <= inner.x + inner.width {
                        buf.set_string(
                            bx,
                            y,
                            "██ ",
                            Style::default().fg(Color::Rgb(*r, *gr, *b)).bg(row_bg),
                        );
                    }
                }
            };
            draw_swatch(buf, cy, "Blue", theme.blue_gradient);
            draw_swatch(buf, cy + 1, "Red ", theme.red_gradient);
            draw_swatch(buf, cy + 2, "Dim ", theme.dim_gradient);
            cy += 4;
        }

        // Sprite loader telemetry
        let sum = self.sprites.last_summary();
        let active_sprite = self
            .cards
            .get(self.selected_card)
            .and_then(|c| self.sprites.get_by_slug(&c.slug));

        let lines = [
            format!(
                "Assets: {} (disk:{}, ovr:{})",
                sum.total_count, sum.disk_loaded_count, sum.override_loaded_count
            ),
            format!(
                "Origin: {}",
                active_sprite.map(|s| s.origin.badge()).unwrap_or("none")
            ),
            format!(
                "Colors: {}/24  Err: {}",
                active_sprite.map(|s| s.sprite.palette_len()).unwrap_or(0),
                sum.disk_errors
            ),
            format!(
                "Pad: {}",
                self.connected_gamepad_name
                    .as_deref()
                    .unwrap_or("None (KB/Mouse)")
            ),
            format!(
                "DataDir: {}",
                self.data_dir
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "default".into())
            ),
        ];
        for line in lines {
            if cy >= max_y {
                break;
            }
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(&line, inner.width as usize),
                Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
            );
            cy += 1;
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
            tr4(
                self.locale,
                "[M] 像素/字",
                "[M] 像素/字",
                "[M] Mode",
                "[M] 表示",
            ),
            tr4(
                self.locale,
                "[Ctrl+R] 重载",
                "[Ctrl+R] 重載",
                "[Ctrl+R] Reload",
                "[Ctrl+R] 再読込",
            ),
            tr4(
                self.locale,
                "[?] 帮助",
                "[?] 說明",
                "[?] Help",
                "[?] ヘルプ",
            ),
            tr4(self.locale, "[Q] 退出", "[Q] 離開", "[Q] Quit", "[Q] 終了"),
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
            !self.show_help,
            ButtonOrientation::Horizontal,
            1,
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
            "Wave 1 实机预览操作说明",
            "Wave 1 實機預覽操作說明",
            "Wave 1 Preview Controls",
            "Wave 1 プレビュー操作一覧",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), modal, Some(title), true, theme);
        let lines = [
            format!(
                "{}  {}",
                glyphs.dir_ud(),
                tr4(
                    self.locale,
                    "切换试点卡牌 (或数字键 1-5)",
                    "切換試點卡牌 (或數字鍵 1-5)",
                    "Select Pilot Card (or 1-5)",
                    "試作カード切替 (1-5)"
                )
            ),
            format!(
                "{}  {}",
                glyphs.dir_lr(),
                tr4(
                    self.locale,
                    "移动底部 ButtonBar 焦点",
                    "移動底部 ButtonBar 焦點",
                    "Navigate Bottom ButtonBar",
                    "下部ボタンバー移動"
                )
            ),
            format!(
                "{}  {}",
                glyphs.confirm(),
                tr4(
                    self.locale,
                    "触发当前聚焦按钮",
                    "觸發目前聚焦按鈕",
                    "Activate Focused Button",
                    "選択中ボタンを実行"
                )
            ),
            format!(
                "[T] / {}  {}",
                glyphs.prev_next_tab(),
                tr4(
                    self.locale,
                    "循环切换 7 套 FFVIII 主题",
                    "循環切換 7 套 FFVIII 主題",
                    "Cycle All 7 FFVIII Themes",
                    "7テーマ切替"
                )
            ),
            format!(
                "[L]  {}",
                tr4(
                    self.locale,
                    "切换 4 国语言 (简中/繁中/EN/JA)",
                    "切換 4 國語言 (簡中/繁中/EN/JA)",
                    "Cycle 4 Locales (zh-CN/zh-TW/EN/JA)",
                    "4言語切替"
                )
            ),
            format!(
                "[F]  {}",
                tr4(
                    self.locale,
                    "切换蓝方 / 红方 / 暗化 / 桌垫渐变",
                    "切換藍方 / 紅方 / 暗化 / 桌墊漸層",
                    "Cycle Blue / Red / Dimmed / Mat Gradient",
                    "青/赤/暗転/マット切替"
                )
            ),
            format!(
                "{}  {}",
                glyphs.inspect(),
                tr4(
                    self.locale,
                    "开关左上四向数值与右上元素角标",
                    "開關左上四向數值與右上元素角標",
                    "Toggle 4-Way Ranks & Element Badge",
                    "四方向数値・属性表示切替"
                )
            ),
            format!(
                "[E]  {}",
                tr4(
                    self.locale,
                    "预览元素格修正 (0 / +1 / -1)",
                    "預覽元素格修正 (0 / +1 / -1)",
                    "Cycle Elemental Modifier (0 / +1 / -1)",
                    "属性補正プレビュー (0/+1/-1)"
                )
            ),
            format!(
                "{}  {}",
                glyphs.render_mode(),
                tr4(
                    self.locale,
                    "切换 Halfblock 像素 / TextOnly 字符模式",
                    "切換 Halfblock 像素 / TextOnly 字元模式",
                    "Toggle Halfblock Pixel / TextOnly Mode",
                    "ピクセル / 文字モード切替"
                )
            ),
            format!(
                "[Ctrl+R]  {}",
                tr4(
                    self.locale,
                    "热重载外部 .px v3 资产目录",
                    "熱重載外部 .px v3 資產目錄",
                    "Hot-Reload External .px v3 Assets",
                    "外部 .px v3 再読込"
                )
            ),
            format!(
                "{}  {}",
                glyphs.cancel_or_rclick(),
                tr4(
                    self.locale,
                    "关闭帮助弹窗",
                    "關閉說明視窗",
                    "Close This Help Overlay",
                    "ヘルプを閉じる"
                )
            ),
        ];
        let buf = frame.buffer_mut();
        for (i, line) in lines.iter().enumerate() {
            let y = inner.y + i as u16;
            if y >= inner.y + inner.height {
                break;
            }
            let bg = if y < modal.y + modal.height / 2 {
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

fn build_preview_card_list(sprites: &SpriteRegistry) -> Vec<PreviewCardEntry> {
    let mut entries = vec![
        PreviewCardEntry {
            slug: "109_squall".into(),
            id: Some(109),
            name_zh_hans: "斯考尔".into(),
            name_zh_hant: "史克爾".into(),
            name_en: "Squall".into(),
            name_ja: "スコール".into(),
            level: 10,
            ranks: [10, 9, 6, 4],
            element: Element::None,
            is_card_back: false,
        },
        PreviewCardEntry {
            slug: "107_edea".into(),
            id: Some(107),
            name_zh_hans: "伊迪雅".into(),
            name_zh_hant: "伊迪雅".into(),
            name_en: "Edea".into(),
            name_ja: "イデア".into(),
            level: 10,
            ranks: [10, 3, 3, 10],
            element: Element::None,
            is_card_back: false,
        },
        PreviewCardEntry {
            slug: "084_ifrit".into(),
            id: Some(84),
            name_zh_hans: "伊弗利特".into(),
            name_zh_hant: "伊弗利特".into(),
            name_en: "Ifrit".into(),
            name_ja: "イフリート".into(),
            level: 8,
            ranks: [9, 6, 2, 8],
            element: Element::Fire,
            is_card_back: false,
        },
        PreviewCardEntry {
            slug: "036_bomb".into(),
            id: Some(36),
            name_zh_hans: "爆弹怪".into(),
            name_zh_hant: "爆彈怪".into(),
            name_en: "Bomb".into(),
            name_ja: "ボム".into(),
            level: 4,
            ranks: [2, 7, 6, 3],
            element: Element::Fire,
            is_card_back: false,
        },
        PreviewCardEntry {
            slug: "000_geezard".into(),
            id: Some(0),
            name_zh_hans: "基扎德".into(),
            name_zh_hant: "基札德".into(),
            name_en: "Geezard".into(),
            name_ja: "ハウリザード".into(),
            level: 1,
            ranks: [1, 4, 1, 5],
            element: Element::None,
            is_card_back: false,
        },
        PreviewCardEntry {
            slug: "card_back".into(),
            id: None,
            name_zh_hans: "九宫卡背".into(),
            name_zh_hant: "九宮卡背".into(),
            name_en: "Card Back".into(),
            name_ja: "カード裏面".into(),
            level: 0,
            ranks: [1, 1, 1, 1],
            element: Element::None,
            is_card_back: true,
        },
    ];

    // Append any additional `.px v3` card sprites loaded dynamically from disk / override dirs
    for loaded in sprites.card_sprites() {
        if entries.iter().any(|e| e.slug == loaded.slug()) {
            continue;
        }
        let name = loaded.slug().to_string();
        entries.push(PreviewCardEntry {
            slug: loaded.slug().to_string(),
            id: loaded.id(),
            name_zh_hans: name.clone(),
            name_zh_hant: name.clone(),
            name_en: name.clone(),
            name_ja: name,
            level: 1,
            ranks: [5, 5, 5, 5],
            element: Element::None,
            is_card_back: false,
        });
    }

    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn preview_stage_renders_across_all_themes_and_breakpoints_without_panic() {
        let mut app =
            PreviewStageApp::new(None, None, Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
        for &(w, h) in &[(70, 20), (80, 24), (120, 40), (160, 50)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            for tid in ThemeId::ALL {
                app.theme_id = tid;
                terminal.draw(|f| app.render(f)).unwrap();
            }
        }
        assert!(!app.button_rects.is_empty());
        assert!(!app.theme_row_rects.is_empty());
        assert!(!app.card_row_rects.is_empty());
    }
}
