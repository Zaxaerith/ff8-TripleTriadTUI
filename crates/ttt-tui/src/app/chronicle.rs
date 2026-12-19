// SPDX-License-Identifier: GPL-3.0-only
//! Card statistics and chronological rare-card ownership history.

use super::*;
use crate::renderer::halfblock::{CardBackdrop, render_grid_with_backdrop};
use crate::widgets::{
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    render_ff8_panel,
};
use ratatui::{buffer::Buffer, layout::Rect};
use ttt_core::{BoardCell, ChronicleSort, MatchOutcome, MoveResolution, RareCardEventKind};
use unicode_width::UnicodeWidthStr;

pub(super) struct ChronicleUi {
    pub timeline: bool,
    pub sort: ChronicleSort,
    pub cursor: usize,
    pub return_to: ScreenMode,
}

impl Default for ChronicleUi {
    fn default() -> Self {
        Self {
            timeline: false,
            sort: ChronicleSort::TimesPlayed,
            cursor: 0,
            return_to: ScreenMode::Hub,
        }
    }
}

const SORTS: [ChronicleSort; 4] = [
    ChronicleSort::TimesPlayed,
    ChronicleSort::WinRate,
    ChronicleSort::CapturesMade,
    ChronicleSort::CardId,
];

impl App {
    fn chronicle_career_match(&self) -> bool {
        matches!(
            self.match_context,
            ActiveMatchContext::CareerNpc { .. } | ActiveMatchContext::CareerTrial { .. }
        )
    }

    pub(super) fn clear_chronicle_pending(&mut self) {
        self.chronicle.clear_pending_match();
        self.career.chronicle.clear_pending_match();
    }

    pub(super) fn record_chronicle_ply(
        &mut self,
        result: &MoveResolution,
        board: &[Option<BoardCell>; 9],
    ) {
        if self.match_context == ActiveMatchContext::WorkshopPlaytest {
            return;
        }
        self.chronicle.record_ply_resolution(result, board);
        self.save_settings_quietly();
        if self.chronicle_career_match() {
            self.career.chronicle.record_ply_resolution(result, board);
            self.save_career_quietly();
        }
    }

    pub(super) fn record_chronicle_finish(&mut self, outcome: MatchOutcome) {
        if self.match_context == ActiveMatchContext::WorkshopPlaytest {
            return;
        }
        self.chronicle.record_match_summary(outcome);
        self.save_settings_quietly();
        if self.chronicle_career_match() {
            self.career.chronicle.record_match_summary(outcome);
            self.save_career_quietly();
        }
    }

    pub(super) fn open_chronicle(&mut self, return_to: ScreenMode) {
        self.chronicle_ui.return_to = return_to;
        self.chronicle_ui.cursor = 0;
        self.screen = ScreenMode::Chronicle;
    }

    pub(super) fn chronicle_tab(&mut self, timeline: bool) {
        self.chronicle_ui.timeline = timeline;
        self.chronicle_ui.cursor = 0;
    }

    pub(super) fn handle_chronicle_action(&mut self, action: InputAction) {
        let count = if self.chronicle_ui.timeline {
            self.career.chronicle.rare_events().len()
        } else {
            ttt_core::CARD_COUNT
        };
        match action {
            InputAction::PrevTab | InputAction::NextTab => {
                self.chronicle_tab(!self.chronicle_ui.timeline)
            }
            InputAction::MoveUp => {
                self.chronicle_ui.cursor = step_prev(self.chronicle_ui.cursor, count)
            }
            InputAction::MoveDown => {
                self.chronicle_ui.cursor = step_next(self.chronicle_ui.cursor, count)
            }
            InputAction::MoveLeft | InputAction::MoveRight | InputAction::Confirm
                if !self.chronicle_ui.timeline =>
            {
                let i = SORTS
                    .iter()
                    .position(|&s| s == self.chronicle_ui.sort)
                    .unwrap();
                self.chronicle_ui.sort = SORTS[if action == InputAction::MoveLeft {
                    step_prev(i, 4)
                } else {
                    step_next(i, 4)
                }];
                self.chronicle_ui.cursor = 0;
            }
            InputAction::Cancel => self.screen = self.chronicle_ui.return_to,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    fn chronicle_sort_label(&self) -> &'static str {
        self.ui(match self.chronicle_ui.sort {
            ChronicleSort::TimesPlayed => "chronicle.sort_played",
            ChronicleSort::WinRate => "chronicle.sort_winrate",
            ChronicleSort::CapturesMade => "chronicle.sort_captures",
            ChronicleSort::CardId => "chronicle.sort_id",
        })
    }

    fn chronicle_event_label(&self, kind: RareCardEventKind) -> &'static str {
        self.ui(match kind {
            RareCardEventKind::Acquired => "chronicle.event_acquired",
            RareCardEventKind::LostToNpc => "chronicle.event_lost",
            RareCardEventKind::GivenToQueen => "chronicle.event_queen",
            RareCardEventKind::Recovered => "chronicle.event_recovered",
        })
    }

    fn chronicle_stat_labels(&self) -> [&'static str; 6] {
        [
            self.ui("chronicle.col_card"),
            self.ui("chronicle.col_played"),
            self.ui("chronicle.col_winrate"),
            self.ui("chronicle.col_captured"),
            self.ui("chronicle.col_flipped"),
            self.ui("chronicle.col_specials"),
        ]
    }

    fn chronicle_line(
        &self,
        buf: &mut Buffer,
        area: Rect,
        y: u16,
        text: &str,
        theme: &ThemePalette,
    ) {
        if y < area.height {
            buf.set_string(
                area.x,
                area.y + y,
                truncate_ellipsis(text, area.width as usize),
                Style::default().fg(theme.text).bg(theme.panel_bg),
            );
        }
    }

    pub(super) fn render_chronicle(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let tab = Rect::new(area.x, area.y, area.width, 3);
        let footer = Rect::new(area.x, area.bottom() - 3, area.width, 3);
        let body = Rect::new(area.x, tab.bottom(), area.width, area.height - 6);
        let cards_label = self.ui("chronicle.tab_cards");
        let timeline_label = self.ui("chronicle.tab_timeline");
        let tabs = [
            ButtonSpec::new(cards_label, theme.accent),
            ButtonSpec::new(timeline_label, theme.accent_alt),
        ];
        self.hits.tab_rects = render_button_bar(
            frame,
            tab,
            &tabs,
            usize::from(self.chronicle_ui.timeline),
            true,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &self.glyphs(),
        );
        let left_w = body.width * 3 / 5;
        let left = render_ff8_panel(
            frame.buffer_mut(),
            Rect::new(body.x, body.y, left_w, body.height),
            Some(self.ui("chronicle.title")),
            true,
            theme,
        );
        let right = render_ff8_panel(
            frame.buffer_mut(),
            Rect::new(body.x + left_w, body.y, body.width - left_w, body.height),
            Some(if self.chronicle_ui.timeline {
                timeline_label
            } else {
                cards_label
            }),
            true,
            theme,
        );
        let mut rows = Vec::new();
        let selected = if self.chronicle_ui.timeline {
            let events = self.career.chronicle.rare_events();
            for event in events.iter().rev() {
                rows.push(format!(
                    "#{} · {} · {}",
                    event.sequence,
                    self.data.card_name(event.card_id, self.locale),
                    self.chronicle_event_label(event.kind)
                ));
            }
            if let Some(event) = events.iter().rev().nth(self.chronicle_ui.cursor) {
                let location = event
                    .region_id
                    .as_deref()
                    .map(|id| self.data.i18n.region_name(id, self.locale))
                    .unwrap_or("—");
                let npc = event
                    .npc_id
                    .as_deref()
                    .map(|id| self.data.npc_name(id, self.locale))
                    .unwrap_or("—");
                self.chronicle_line(
                    frame.buffer_mut(),
                    right,
                    0,
                    self.chronicle_event_label(event.kind),
                    theme,
                );
                self.chronicle_line(frame.buffer_mut(), right, 1, location, theme);
                for (i, line) in tutorial::wrap_text_cols(npc, right.width as usize)
                    .iter()
                    .enumerate()
                {
                    self.chronicle_line(frame.buffer_mut(), right, 2 + i as u16, line, theme);
                }
                Some(event.card_id)
            } else {
                self.chronicle_line(
                    frame.buffer_mut(),
                    left,
                    0,
                    self.ui("chronicle.empty_timeline"),
                    theme,
                );
                None
            }
        } else {
            let sorted = self.chronicle.sorted_cards(self.chronicle_ui.sort);
            let labels = self.chronicle_stat_labels();
            self.chronicle_line(
                frame.buffer_mut(),
                left,
                0,
                &format!("◀ {} ▶", self.chronicle_sort_label()),
                theme,
            );
            let widths = if left.width >= 60 {
                [7, 9, 9, 8, 14]
            } else {
                [5, 6, 6, 5, 8]
            };
            let name_w = (left.width as usize).saturating_sub(2 + widths.iter().sum::<usize>());
            let header = format!(
                "  {}{}",
                chronicle_column(labels[0], name_w, false),
                labels[1..]
                    .iter()
                    .zip(widths)
                    .map(|(label, width)| chronicle_column(label, width, true))
                    .collect::<String>()
            );
            self.chronicle_line(frame.buffer_mut(), left, 1, &header, theme);
            for (id, rec) in &sorted {
                let name = self.data.card_name(*id, self.locale);
                let win = rec
                    .win_rate_pct()
                    .map(|w| format!("{w:.0}%"))
                    .unwrap_or("—".to_owned());
                let stats = [
                    rec.times_played.to_string(),
                    win,
                    rec.captures_made.to_string(),
                    rec.times_flipped.to_string(),
                    format!("{}/{}", rec.same_triggers, rec.plus_triggers),
                ];
                rows.push(format!(
                    "{}{}",
                    chronicle_column(name, name_w, false),
                    stats
                        .iter()
                        .zip(widths)
                        .map(|(stat, width)| chronicle_column(stat, width, true))
                        .collect::<String>()
                ));
            }
            let (id, rec) = sorted[self.chronicle_ui.cursor.min(sorted.len() - 1)];
            let win = rec
                .win_rate_pct()
                .map(|w| format!("{w:.1}%"))
                .unwrap_or("—".to_owned());
            let values = [
                format!("#{id:03} {}", self.data.card_name(id, self.locale)),
                rec.times_played.to_string(),
                win,
                rec.captures_made.to_string(),
                rec.times_flipped.to_string(),
                format!(
                    "{} {} / {} {}",
                    self.ui("practice.preview_same"),
                    rec.same_triggers,
                    self.ui("practice.preview_plus"),
                    rec.plus_triggers
                ),
            ];
            for (i, (label, value)) in labels.iter().zip(values.iter()).enumerate() {
                self.chronicle_line(
                    frame.buffer_mut(),
                    right,
                    i as u16,
                    &format!("{label} · {value}"),
                    theme,
                );
            }
            if sorted.iter().all(|(_, rec)| rec.times_played == 0) {
                self.chronicle_line(
                    frame.buffer_mut(),
                    right,
                    labels.len() as u16,
                    self.ui("chronicle.empty_cards"),
                    theme,
                );
            }
            let career_matches = u64::from(self.career.wins)
                + u64::from(self.career.losses)
                + u64::from(self.career.draws);
            self.chronicle_line(
                frame.buffer_mut(),
                right,
                7,
                &format!(
                    "{} · {} {career_matches}",
                    self.ui("menu.career"),
                    self.ui("chronicle.total_matches")
                ),
                theme,
            );
            Some(id)
        };
        if !rows.is_empty() {
            let offset = if self.chronicle_ui.timeline { 0 } else { 2 };
            self.render_choice_rows(
                frame.buffer_mut(),
                Rect::new(
                    left.x,
                    left.y + offset,
                    left.width,
                    left.height.saturating_sub(offset),
                ),
                &rows,
                self.chronicle_ui.cursor.min(rows.len() - 1),
                theme,
            );
        }
        if let Some(id) = selected {
            let top = if self.chronicle_ui.timeline { 5 } else { 8 };
            let height = right.height.saturating_sub(top).min(20);
            let width = right.width.min(32);
            let art = Rect::new(
                right.x + (right.width - width) / 2,
                right.y + top,
                width,
                height,
            );
            let grid = self
                .sprites
                .get_by_id(id)
                .and_then(|sprite| sprite.detail());
            render_grid_with_backdrop(
                frame.buffer_mut(),
                art,
                grid,
                CardBackdrop::Blue,
                theme,
                self.graphics_mode,
                true,
                self.data.card_name(id, self.locale),
            );
        }
        let sort_label = format!("◀ {} ▶", self.chronicle_sort_label());
        let specs = [
            ButtonSpec::new(self.ui("action.back"), theme.border),
            ButtonSpec::new(&sort_label, theme.accent).enabled(!self.chronicle_ui.timeline),
        ];
        self.hits.button_rects = render_button_bar(
            frame,
            footer,
            &specs,
            0,
            false,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &self.glyphs(),
        );
    }
}

fn chronicle_column(text: &str, width: usize, right_aligned: bool) -> String {
    let text = truncate_ellipsis(text, width);
    let pad = " ".repeat(width.saturating_sub(text.width()));
    if right_aligned {
        format!("{pad}{text}")
    } else {
        format!("{text}{pad}")
    }
}
