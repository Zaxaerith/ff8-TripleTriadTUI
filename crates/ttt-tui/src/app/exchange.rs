// SPDX-License-Identifier: GPL-3.0-only
//! Garden card exchange and equipped cosmetic card-back previews.

use super::*;
use crate::renderer::halfblock::{CardBackdrop, render_grid_with_backdrop};
use crate::widgets::button_bar::{
    ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev,
};
use crate::widgets::render_ff8_panel;
use ratatui::{buffer::Buffer, layout::Rect};
use ttt_core::{DEFAULT_CARD_BACK_ID, EXCHANGE_CATALOG, ExchangeItem};

pub struct ExchangeUi {
    pub cursor: usize,
    return_to: ScreenMode,
}

impl Default for ExchangeUi {
    fn default() -> Self {
        Self {
            cursor: 0,
            return_to: ScreenMode::Hub,
        }
    }
}

impl App {
    pub(super) fn open_exchange(&mut self, return_to: ScreenMode) {
        self.exchange.return_to = return_to;
        self.exchange.cursor = 0;
        self.screen = ScreenMode::Exchange;
    }

    pub(super) fn card_back_name(&self, id: &str) -> &'static str {
        self.ui(crate::data::card_back_ui_key(id))
    }

    fn exchange_name(&self, item: ExchangeItem) -> &'static str {
        match item {
            ExchangeItem::QueenRadar => self.ui("exchange.queen_radar"),
            ExchangeItem::RuleSurveyTicket => self.ui("exchange.rule_survey_ticket"),
            _ => self.card_back_name(item.id()),
        }
    }

    fn exchange_description(&self, item: Option<ExchangeItem>) -> &'static str {
        self.ui(match item {
            None => "exchange.default_description",
            Some(ExchangeItem::CardBackSeed) => "exchange.card_back_seed_description",
            Some(ExchangeItem::CardBackGriever) => "exchange.card_back_griever_description",
            Some(ExchangeItem::CardBackRagnarok) => "exchange.card_back_ragnarok_description",
            Some(ExchangeItem::CardBackChocobo) => "exchange.card_back_chocobo_description",
            Some(ExchangeItem::QueenRadar) => "exchange.queen_radar_description",
            Some(ExchangeItem::RuleSurveyTicket) => "exchange.rule_survey_ticket_description",
        })
    }

    fn equip_back(&mut self, id: &str) {
        self.career.equip_card_back(id).expect("unlocked card back");
        self.gallery_stage.set_card_back(id);
        self.save_career_quietly();
    }

    pub(super) fn cycle_equipped_back(&mut self, forward: bool) {
        let mut backs = vec![DEFAULT_CARD_BACK_ID];
        backs.extend(
            EXCHANGE_CATALOG
                .into_iter()
                .filter(|&item| item.is_card_back() && self.career.exchange.is_unlocked(item))
                .map(ExchangeItem::id),
        );
        let cursor = backs
            .iter()
            .position(|&id| id == self.career.exchange.equipped_card_back)
            .unwrap_or(0);
        let next = if forward {
            step_next(cursor, backs.len())
        } else {
            step_prev(cursor, backs.len())
        };
        self.equip_back(backs[next]);
    }

    fn selected_exchange_item(&self) -> Option<ExchangeItem> {
        self.exchange
            .cursor
            .checked_sub(1)
            .and_then(|i| EXCHANGE_CATALOG.get(i).copied())
    }

    fn exchange_action_enabled(&self) -> bool {
        match self.selected_exchange_item() {
            None => self.career.exchange.equipped_card_back != DEFAULT_CARD_BACK_ID,
            Some(item) if item.is_card_back() && self.career.exchange.is_unlocked(item) => {
                self.career.exchange.equipped_card_back != item.id()
            }
            Some(item) => self.career.can_exchange(item.id()),
        }
    }

    pub(super) fn handle_exchange_action(&mut self, action: InputAction) {
        let count = EXCHANGE_CATALOG.len() + 1;
        match action {
            InputAction::MoveUp | InputAction::MoveLeft => {
                self.exchange.cursor = step_prev(self.exchange.cursor, count)
            }
            InputAction::MoveDown | InputAction::MoveRight => {
                self.exchange.cursor = step_next(self.exchange.cursor, count)
            }
            InputAction::Confirm if self.exchange_action_enabled() => {
                match self.selected_exchange_item() {
                    None => self.equip_back(DEFAULT_CARD_BACK_ID),
                    Some(item) if item.is_card_back() && self.career.exchange.is_unlocked(item) => {
                        self.equip_back(item.id())
                    }
                    Some(item) => {
                        self.career
                            .redeem_exchange(item.id())
                            .expect("redeemable exchange item");
                        self.save_career_quietly();
                        self.push_toast(self.ui("exchange.unlocked"));
                    }
                }
            }
            InputAction::Cancel => self.screen = self.exchange.return_to,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn render_card_back(
        &self,
        buf: &mut Buffer,
        area: Rect,
        id: &str,
        theme: &ThemePalette,
    ) {
        let sprite = self.sprites.card_back(id);
        let label = if sprite.is_none() {
            format!("⚠ {}", self.card_back_name(id))
        } else {
            self.card_back_name(id).to_owned()
        };
        render_grid_with_backdrop(
            buf,
            area,
            sprite.and_then(|s| s.detail()),
            CardBackdrop::NeutralMat,
            theme,
            self.graphics_mode,
            true,
            &label,
        );
    }

    pub(super) fn render_exchange(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let footer = Rect::new(area.x, area.bottom() - 3, area.width, 3);
        let header = render_ff8_panel(
            frame.buffer_mut(),
            Rect::new(area.x, area.y, area.width, 4),
            Some(self.ui("exchange.title")),
            true,
            theme,
        );
        let st = Style::default().fg(theme.text).bg(theme.panel_bg);
        let info = format!(
            "{}: {}   ·   {}: {}",
            self.ui("exchange.surplus_total"),
            self.career.surplus_card_count(),
            self.ui("exchange.rule_survey_ticket"),
            self.career.exchange.rule_survey_tickets
        );
        frame.buffer_mut().set_string(
            header.x,
            header.y,
            truncate_ellipsis(&info, header.width as usize),
            st,
        );
        frame.buffer_mut().set_string(
            header.x,
            header.y + 1,
            truncate_ellipsis(self.ui("exchange.protection_note"), header.width as usize),
            st,
        );
        let body = Rect::new(area.x, area.y + 4, area.width, footer.y - area.y - 4);
        let left_w = body.width * 57 / 100;
        let list = render_ff8_panel(
            frame.buffer_mut(),
            Rect::new(body.x, body.y, left_w, body.height),
            None,
            true,
            theme,
        );
        let right = Rect::new(body.x + left_w, body.y, body.width - left_w, body.height);
        let mut labels = vec![format!(
            "{} · {}",
            self.card_back_name(DEFAULT_CARD_BACK_ID),
            if self.career.exchange.equipped_card_back == DEFAULT_CARD_BACK_ID {
                self.ui("exchange.equipped")
            } else {
                self.ui("exchange.unlocked")
            }
        )];
        labels.extend(EXCHANGE_CATALOG.into_iter().map(|item| {
            let status =
                if item.is_card_back() && self.career.exchange.equipped_card_back == item.id() {
                    self.ui("exchange.equipped")
                } else if (!item.is_repeatable() && self.career.exchange.is_unlocked(item))
                    || (item == ExchangeItem::RuleSurveyTicket
                        && self.career.exchange.rule_survey_tickets == u16::MAX)
                {
                    self.ui("exchange.unlocked")
                } else if self.career.can_exchange(item.id()) {
                    self.ui("exchange.redeemable")
                } else {
                    self.ui("exchange.insufficient")
                };
            format!("{} · {} · {status}", self.exchange_name(item), item.cost())
        }));
        self.render_choice_rows(
            frame.buffer_mut(),
            list,
            &labels,
            self.exchange.cursor,
            theme,
        );
        let item = self.selected_exchange_item();
        let title = item.map_or_else(
            || self.card_back_name(DEFAULT_CARD_BACK_ID),
            |i| self.exchange_name(i),
        );
        let inner = render_ff8_panel(frame.buffer_mut(), right, Some(title), true, theme);
        let lines =
            super::tutorial::wrap_text_cols(self.exchange_description(item), inner.width as usize);
        let detail_h = (lines.len() + 1).min(inner.height as usize) as u16;
        for (i, line) in lines.iter().take(detail_h as usize).enumerate() {
            frame.buffer_mut().set_string(
                inner.x,
                inner.y + i as u16,
                truncate_ellipsis(line, inner.width as usize),
                st,
            );
        }
        if let Some(item) = item {
            let badge = format!("{}: {}", self.ui("exchange.cost"), item.cost());
            let y = inner.y + detail_h.saturating_sub(1);
            frame.buffer_mut().set_string(
                inner.x,
                y,
                truncate_ellipsis(&badge, inner.width as usize),
                st,
            );
        }
        if item.is_none_or(ExchangeItem::is_card_back) {
            let id = item.map_or(DEFAULT_CARD_BACK_ID, ExchangeItem::id);
            self.render_card_back(
                frame.buffer_mut(),
                Rect::new(
                    inner.x,
                    inner.y + detail_h,
                    inner.width,
                    inner.height - detail_h,
                ),
                id,
                theme,
            );
        }
        let label = if item.is_none_or(|i| i.is_card_back() && self.career.exchange.is_unlocked(i))
        {
            self.ui("exchange.equip")
        } else {
            self.ui("exchange.redeem")
        };
        let back = format!("[Esc] {}", self.ui("action.back"));
        let specs = [
            ButtonSpec::new(label, theme.positive).enabled(self.exchange_action_enabled()),
            ButtonSpec::new(&back, theme.border),
        ];
        self.hits.button_rects = render_button_bar(
            frame,
            footer,
            &specs,
            0,
            true,
            ButtonOrientation::Horizontal,
            2,
            theme,
            &self.glyphs(),
        );
    }

    pub(super) fn render_queen_radar(&self, buf: &mut Buffer, area: Rect, theme: &ThemePalette) {
        let Some(radar) = self.career.queen_radar() else {
            return;
        };
        let inner = render_ff8_panel(
            buf,
            area,
            Some(self.ui("exchange.next_move_probability")),
            true,
            theme,
        );
        let mut lines = vec![format!(
            "{}: {} · {}: {} / {}  {}: {}",
            self.ui("world.queen_location"),
            self.data.region_name(radar.location, self.locale),
            self.ui("exchange.trade_decay_heat"),
            radar.degeneration,
            radar.trade_rating,
            self.ui("exchange.queen_radar"),
            crate::data::trade_rule_label(radar.personal_trade_rule, self.locale)
        )];
        for (region, weight) in radar.jump_weights {
            lines.push(format!(
                "{:<2} {}  {:>6.2}% ({}/{})",
                if region == radar.location { "★" } else { " " },
                self.data.region_name(region, self.locale),
                f32::from(weight) * 100.0 / f32::from(radar.jump_weight_total),
                weight,
                radar.jump_weight_total
            ));
        }
        lines.push(format!(
            "{} {}",
            if radar.high_degeneration {
                "⚠"
            } else {
                "✓"
            },
            self.ui("exchange.trade_decay_tip")
        ));
        for (i, line) in lines.iter().enumerate().take(inner.height as usize) {
            buf.set_string(
                inner.x,
                inner.y + i as u16,
                truncate_ellipsis(line, inner.width as usize),
                Style::default().fg(theme.text).bg(theme.panel_bg),
            );
        }
    }
}
