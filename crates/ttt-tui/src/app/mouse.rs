// SPDX-License-Identifier: GPL-3.0-only
//! Unified mouse click, hover, right-click, and scroll routing across all screens (`app/mouse.rs`).
//!
//! Strictly obeys Contract 5 (zero fake buttons): every interactive region registered in `UiHitMap`
//! routes cleanly into the exact same semantic actions as keyboard and gamepad input.

use super::*;
use crate::widgets::button_bar::hover_index;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

impl App {
    pub(super) fn handle_mouse_event(&mut self, mouse: MouseEvent) {
        let pos = Position::new(mouse.column, mouse.row);

        // Active modal mouse routing
        if !matches!(self.modal, ActiveModal::None) {
            match mouse.kind {
                MouseEventKind::Moved => {
                    if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                        match &mut self.modal {
                            ActiveModal::PauseMenu { cursor }
                            | ActiveModal::RuleMixPrompt { cursor, .. }
                            | ActiveModal::ConfirmResetCareer { cursor } => {
                                *cursor = idx;
                            }
                            ActiveModal::Help
                            | ActiveModal::CareerReport(_)
                            | ActiveModal::None => {}
                        }
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => match self.modal.clone() {
                    ActiveModal::Help => self.modal = ActiveModal::None,
                    ActiveModal::CareerReport(_) => {
                        self.modal = ActiveModal::None;
                        self.open_career_world();
                    }
                    ActiveModal::PauseMenu { .. } => {
                        if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                            self.activate_pause_item(idx);
                        } else {
                            self.modal = ActiveModal::None;
                        }
                    }
                    ActiveModal::RuleMixPrompt { npc_id, region, .. } => {
                        if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                            self.modal = ActiveModal::RuleMixPrompt {
                                npc_id,
                                region,
                                cursor: idx,
                            };
                            self.handle_modal_action(InputAction::Confirm);
                        }
                    }
                    ActiveModal::ConfirmResetCareer { .. } => {
                        if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                            if idx == 1 {
                                self.reset_career_now();
                            }
                            self.modal = ActiveModal::None;
                        }
                    }
                    ActiveModal::None => {}
                },
                MouseEventKind::Down(MouseButton::Right) => match self.modal {
                    ActiveModal::CareerReport(_) => {
                        self.modal = ActiveModal::None;
                        self.open_career_world();
                    }
                    _ => self.modal = ActiveModal::None,
                },
                _ => {}
            }
            return;
        }

        // Privacy curtain dismisses cleanly on left click (checked after modals so an open
        // PauseMenu stays clickable while the curtain is still up).
        if self.screen == ScreenMode::Tabletop && self.hotseat_curtain.is_some() {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.dismiss_hotseat_curtain();
            }
            return;
        }

        match self.screen {
            ScreenMode::Title => self.mouse_title(mouse.kind, pos),
            ScreenMode::Hub => self.mouse_hub(mouse.kind, pos),
            ScreenMode::CareerWorld => self.mouse_career_world(mouse.kind, pos),
            ScreenMode::CareerBinder => self.mouse_career_binder(mouse.kind, pos),
            ScreenMode::CareerDossier => self.mouse_career_dossier(mouse.kind, pos),
            ScreenMode::Tournament | ScreenMode::Chronicle => self.mouse_wave10(mouse.kind, pos),
            ScreenMode::Draft | ScreenMode::Exchange | ScreenMode::Workshop => {
                self.mouse_wave8(mouse.kind, pos)
            }
            ScreenMode::Tutorial => self.mouse_tutorial(mouse.kind, pos),
            ScreenMode::Puzzles => self.mouse_puzzles(mouse.kind, pos),
            ScreenMode::Replays => self.mouse_replays(mouse.kind, pos),
            ScreenMode::QuickSetup => self.mouse_setup(mouse.kind, pos),
            ScreenMode::DeckBuilder => self.mouse_deck_builder(mouse.kind, pos),
            ScreenMode::Tabletop => self.mouse_tabletop(mouse.kind, pos),
            ScreenMode::Trade => self.mouse_trade(mouse.kind, pos),
            ScreenMode::Settings => self.mouse_settings(mouse.kind, pos),
            ScreenMode::Gallery => {}
        }
    }

    fn mouse_wave10(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Moved | MouseEventKind::Down(MouseButton::Left) => {
                let click = matches!(kind, MouseEventKind::Down(MouseButton::Left));
                if let Some(index) = hover_index(&self.hits.list_rows, pos) {
                    if self.screen == ScreenMode::Tournament {
                        self.tournament.cursor = index;
                        if click {
                            self.dispatch_action(InputAction::Confirm);
                        }
                    } else {
                        self.chronicle_ui.cursor = index;
                    }
                } else if click {
                    if self.screen == ScreenMode::Chronicle
                        && let Some(tab) = hover_index(&self.hits.tab_rects, pos)
                    {
                        self.chronicle_tab(tab == 1);
                        return;
                    }
                    if let Some(index) = hover_index(&self.hits.button_rects, pos) {
                        match (self.screen, index) {
                            (ScreenMode::Tournament, 0) => {
                                self.dispatch_action(InputAction::Confirm)
                            }
                            (ScreenMode::Tournament, 2) => {
                                self.dispatch_action(InputAction::PrevTab)
                            }
                            (ScreenMode::Tournament, 3) => {
                                self.dispatch_action(InputAction::NextTab)
                            }
                            (ScreenMode::Tournament, 1) | (ScreenMode::Chronicle, 0) => {
                                self.dispatch_action(InputAction::Cancel)
                            }
                            (ScreenMode::Chronicle, 1) if !self.chronicle_ui.timeline => {
                                self.dispatch_action(InputAction::Confirm)
                            }
                            _ => {}
                        }
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.dispatch_action(InputAction::Cancel),
            MouseEventKind::ScrollUp => self.dispatch_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.dispatch_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_wave8(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    match self.screen {
                        ScreenMode::Draft => self.draft.cursor = idx,
                        ScreenMode::Exchange => self.exchange.cursor = idx,
                        ScreenMode::Workshop => self.workshop.cursor = idx,
                        _ => unreachable!(),
                    }
                    self.dispatch_action(InputAction::Confirm);
                } else if let Some(idx) = hover_index(&self.hits.button_rects, pos) {
                    if self.screen == ScreenMode::Workshop {
                        self.activate_workshop_footer(idx);
                    } else {
                        self.dispatch_action(if idx == 0 {
                            InputAction::Confirm
                        } else {
                            InputAction::Cancel
                        });
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.dispatch_action(InputAction::Cancel),
            MouseEventKind::ScrollUp => self.dispatch_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.dispatch_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_title(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Moved => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.title_cursor = idx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.title_cursor = idx;
                    self.activate_title_item(idx);
                } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    match bidx {
                        0 => self.activate_title_item(self.title_cursor),
                        1 => self.dispatch_action(InputAction::NextTheme),
                        2 => self.dispatch_action(InputAction::NextLocale),
                        3 => self.dispatch_action(InputAction::Help),
                        _ => self.should_quit = true,
                    }
                }
            }
            MouseEventKind::ScrollUp => self.handle_title_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.handle_title_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_hub(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Moved => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.hub_cursor = idx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(tidx) = hover_index(&self.hits.tab_rects, pos)
                    && let Some(&cat) = HubCategory::ALL.get(tidx)
                {
                    self.hub_category = cat;
                    self.hub_cursor = 0;
                    return;
                }
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.hub_cursor = idx;
                    self.activate_hub_item(idx);
                    return;
                }
                if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    match bidx {
                        0 => self.activate_hub_item(self.hub_cursor),
                        1 => self.handle_hub_action(InputAction::NextTab),
                        _ => self.screen = ScreenMode::Title,
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.screen = ScreenMode::Title,
            MouseEventKind::ScrollUp => self.handle_hub_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.handle_hub_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_setup(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Moved => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.setup_cursor = idx;
                } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    self.setup_button_cursor = bidx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.setup_cursor = idx;
                    self.adjust_setup_row(idx, true);
                } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    self.activate_setup_footer_button(bidx);
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.setup_cursor = idx;
                    self.adjust_setup_row(idx, false);
                } else {
                    self.screen = ScreenMode::Hub;
                }
            }
            MouseEventKind::ScrollUp => self.handle_setup_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.handle_setup_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_deck_builder(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Moved => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.deck_card_cursor = idx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.deck_card_cursor = idx;
                    self.handle_deck_builder_action(InputAction::Confirm);
                } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    match bidx {
                        0 => self.handle_deck_builder_action(InputAction::Confirm),
                        1 => self.handle_deck_builder_action(InputAction::InspectBoard),
                        _ => self.screen = ScreenMode::QuickSetup,
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.screen = ScreenMode::QuickSetup,
            MouseEventKind::ScrollUp => self.handle_deck_builder_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.handle_deck_builder_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_tabletop(&mut self, kind: MouseEventKind, pos: Position) {
        if matches!(kind, MouseEventKind::Down(MouseButton::Left))
            && self.can_offer_agreed_draw()
            && hover_index(&self.hits.button_rects, pos) == Some(5)
        {
            self.dispatch_action(InputAction::AgreeDraw);
            return;
        }
        if self.practice_allowed()
            && matches!(kind, MouseEventKind::Down(MouseButton::Left))
            && let Some(index) = hover_index(&self.hits.button_rects, pos)
        {
            let start = 5 + usize::from(self.can_offer_agreed_draw());
            if index == start || index == start + 1 {
                self.dispatch_action(if index == start {
                    InputAction::TogglePracticePreview
                } else {
                    InputAction::TogglePracticeEval
                });
                return;
            }
        }
        if self.presenter.is_blocking() {
            if matches!(kind, MouseEventKind::Down(MouseButton::Left))
                && let Some(cmd) = self.presenter.skip_current()
            {
                self.handle_presenter_command(cmd);
            }
            return;
        }

        match kind {
            MouseEventKind::Moved => {
                if let Some(cell) = hover_index(&self.hits.board_cells, pos)
                    && matches!(
                        self.play_state,
                        PlayInputState::PlaceCard | PlayInputState::InspectBoard
                    )
                {
                    self.board_cursor = cell as CellIdx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                // Footer ButtonBar clicks
                if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    match bidx {
                        0 => self.dispatch_action(InputAction::InspectBoard),
                        1 => self.dispatch_action(InputAction::ToggleRenderMode),
                        2 => self.toggle_multipv(),
                        3 => self.dispatch_action(InputAction::Help),
                        4 => self.modal = ActiveModal::PauseMenu { cursor: 0 },
                        _ => {}
                    }
                    return;
                }

                if !self.is_human_turn() {
                    return;
                }

                let active_side = self.active_human_side();
                let active_hand_rects = match active_side {
                    Owner::Player => &self.hits.player_hand_rects,
                    Owner::Opponent => &self.hits.opponent_hand_rects,
                };
                if let Some(slot) = hover_index(active_hand_rects, pos) {
                    self.hand_cursor = slot;
                    self.lock_selected_card();
                    return;
                }

                if let Some(cell) = hover_index(&self.hits.board_cells, pos) {
                    self.board_cursor = cell as CellIdx;
                    if self.play_state == PlayInputState::PlaceCard {
                        self.try_place_locked_card_at_cursor();
                    } else if self.play_state == PlayInputState::SelectCard {
                        // Clicking an empty tile while a card cursor is highlighted locks & places smoothly,
                        // or clicking an occupied tile inspects it!
                        let occupied = self
                            .match_state
                            .as_ref()
                            .is_some_and(|s| s.board()[cell].is_some());
                        if occupied {
                            self.play_state = PlayInputState::InspectBoard;
                        } else {
                            self.lock_selected_card();
                            self.board_cursor = cell as CellIdx;
                            self.try_place_locked_card_at_cursor();
                        }
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.handle_tabletop_action(InputAction::Cancel);
            }
            MouseEventKind::ScrollUp if self.play_state == PlayInputState::SelectCard => {
                self.handle_tabletop_action(InputAction::MoveUp);
            }
            MouseEventKind::ScrollDown if self.play_state == PlayInputState::SelectCard => {
                self.handle_tabletop_action(InputAction::MoveDown);
            }
            _ => {}
        }
    }

    fn mouse_trade(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Moved => {
                if let Some(idx) = hover_index(&self.hits.trade_candidate_rects, pos)
                    && let Some(ref mut t) = self.trade_state
                    && let Some(ref mut p) = t.manual_picker
                {
                    p.cursor = idx;
                }
                if let Some(bidx) = hover_index(&self.hits.button_rects, pos)
                    && let Some(ref mut t) = self.trade_state
                {
                    t.button_cursor = bidx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(idx) = hover_index(&self.hits.trade_candidate_rects, pos)
                    && let Some(ref mut t) = self.trade_state
                    && let Some(ref mut p) = t.manual_picker
                {
                    p.cursor = idx;
                    p.toggle_current();
                    return;
                }
                if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    self.activate_trade_button(bidx);
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.exit_trade_screen(false),
            _ => {}
        }
    }

    fn mouse_settings(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Moved => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.settings_cursor = idx;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.settings_cursor = idx;
                    self.handle_settings_action(InputAction::Confirm);
                } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    match bidx {
                        0 => self.handle_settings_action(InputAction::Confirm),
                        1 => self.dispatch_action(InputAction::HotReloadAssets),
                        _ => self.screen = self.prev_screen_before_settings,
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                    self.settings_cursor = idx;
                    self.handle_settings_action(InputAction::MoveLeft);
                } else {
                    self.screen = self.prev_screen_before_settings;
                }
            }
            MouseEventKind::ScrollUp => self.handle_settings_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.handle_settings_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_career_world(&mut self, kind: MouseEventKind, pos: Position) {
        let entries = self.current_career_entries();
        let max_rows = self.hits.list_rows.len().max(1);
        let clamped = self
            .career_entry_cursor
            .min(entries.len().saturating_sub(1));
        let scroll = if clamped >= max_rows {
            clamped + 1 - max_rows
        } else {
            0
        };

        match kind {
            MouseEventKind::Moved => {
                if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                    let real_idx = scroll + row_idx;
                    if real_idx < entries.len() {
                        self.career_entry_cursor = real_idx;
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(ridx) = hover_index(&self.hits.world_map_pins, pos)
                    .or_else(|| hover_index(&self.hits.world_map_labels, pos))
                    .or_else(|| hover_index(&self.hits.region_rows, pos))
                {
                    self.career_region_idx = ridx % ttt_core::RegionId::ALL.len();
                    self.career_subloc_idx = 0;
                    self.career_entry_cursor = 0;
                    self.clamp_career_cursors();
                    return;
                }
                if let Some(tidx) = hover_index(&self.hits.tab_rects, pos) {
                    self.career_filter = career::CareerFilter::AllNpcs;
                    self.career_subloc_idx = tidx;
                    self.career_entry_cursor = 0;
                    self.clamp_career_cursors();
                    return;
                }
                if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                    let real_idx = scroll + row_idx;
                    if let Some(entry) = entries.get(real_idx).cloned() {
                        self.career_entry_cursor = real_idx;
                        self.initiate_career_entry(entry);
                    }
                    return;
                }
                if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    self.activate_career_footer_button(bidx);
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.screen = ScreenMode::Hub,
            MouseEventKind::ScrollUp => self.handle_career_world_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.handle_career_world_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_career_binder(&mut self, kind: MouseEventKind, pos: Position) {
        let visible = self.binder.visible_cards(&self.career, &self.data);
        let max_rows = self.hits.list_rows.len().max(1);
        let clamped = self.binder.card_cursor.min(visible.len().saturating_sub(1));
        let scroll = if clamped >= max_rows {
            clamped + 1 - max_rows
        } else {
            0
        };

        match kind {
            MouseEventKind::Moved => {
                if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                    let real_idx = scroll + row_idx;
                    if real_idx < visible.len() {
                        self.binder.card_cursor = real_idx;
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(tidx) = hover_index(&self.hits.tab_rects, pos)
                    && tidx < 10
                {
                    if self.binder.filter == crate::widgets::binder::BinderFilter::RareOnly {
                        self.binder.filter = crate::widgets::binder::BinderFilter::All;
                    }
                    self.binder.level_tab = (tidx as u8) + 1;
                    self.binder.card_cursor = 0;
                    return;
                }
                if let Some(slot) = hover_index(&self.hits.deck_slot_rects, pos)
                    && slot < 5
                {
                    self.binder.deck_slot_cursor = slot;
                    return;
                }
                if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                    let real_idx = scroll + row_idx;
                    if let Some(&cid) = visible.get(real_idx) {
                        self.binder.card_cursor = real_idx;
                        self.try_equip_binder_card(cid);
                    }
                    return;
                }
                if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    match bidx {
                        0 => self.handle_binder_action(InputAction::Confirm),
                        1 => {
                            self.binder.filter = self.binder.filter.next();
                            self.binder.card_cursor = 0;
                        }
                        2 => self.binder.preview_owner = self.binder.preview_owner.flip(),
                        4 => self.dispatch_action(InputAction::OpenChronicle),
                        _ => self.screen = self.prev_screen_before_binder,
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.screen = self.prev_screen_before_binder;
            }
            MouseEventKind::ScrollUp => self.handle_binder_action(InputAction::MoveUp),
            MouseEventKind::ScrollDown => self.handle_binder_action(InputAction::MoveDown),
            _ => {}
        }
    }

    fn mouse_career_dossier(&mut self, kind: MouseEventKind, pos: Position) {
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(tidx) = hover_index(&self.hits.tab_rects, pos) {
                    self.dossier_tab = tidx;
                    return;
                }
                if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                    match bidx {
                        0 => self.handle_dossier_action(InputAction::NextTab),
                        _ => self.screen = ScreenMode::CareerWorld,
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => self.screen = ScreenMode::CareerWorld,
            _ => {}
        }
    }

    fn mouse_tutorial(&mut self, kind: MouseEventKind, pos: Position) {
        match self.tutorial.view {
            tutorial::TutorialView::Select => match kind {
                MouseEventKind::Moved => {
                    if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                        self.tutorial.lesson_cursor = idx;
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(idx) = hover_index(&self.hits.list_rows, pos) {
                        self.tutorial.lesson_cursor = idx;
                        self.start_tutorial_lesson(idx);
                    } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                        match bidx {
                            0 => {
                                let idx = self.tutorial.lesson_cursor;
                                self.start_tutorial_lesson(idx);
                            }
                            1 => self.open_career_world(),
                            _ => self.screen = self.prev_screen_before_tutorial,
                        }
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.screen = self.prev_screen_before_tutorial;
                }
                MouseEventKind::ScrollUp => self.handle_tutorial_action(InputAction::MoveUp),
                MouseEventKind::ScrollDown => self.handle_tutorial_action(InputAction::MoveDown),
                _ => {}
            },
            tutorial::TutorialView::Play => {
                let completed = self
                    .tutorial
                    .session
                    .as_ref()
                    .is_some_and(|s| s.is_completed());
                if completed && !self.tutorial.presenter.is_blocking() {
                    match kind {
                        MouseEventKind::Moved => {
                            if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                                self.tutorial.complete_cursor = idx;
                            }
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                                self.activate_tutorial_complete_button(idx);
                            }
                        }
                        MouseEventKind::Down(MouseButton::Right) => {
                            self.tutorial.view = tutorial::TutorialView::Select;
                        }
                        _ => {}
                    }
                    return;
                }
                if self.tutorial.presenter.is_blocking() {
                    if matches!(kind, MouseEventKind::Down(MouseButton::Left)) {
                        self.handle_tutorial_action(InputAction::Confirm);
                    }
                    return;
                }
                match kind {
                    MouseEventKind::Moved => {
                        if let Some(cell) = hover_index(&self.hits.board_cells, pos)
                            && matches!(
                                self.tutorial.play_state,
                                PlayInputState::PlaceCard | PlayInputState::InspectBoard
                            )
                        {
                            self.tutorial.board_cursor = cell as CellIdx;
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                            self.activate_tutorial_play_footer(bidx);
                            return;
                        }
                        if let Some(slot) = hover_index(&self.hits.player_hand_rects, pos) {
                            self.tutorial.hand_cursor = slot;
                            self.lock_tutorial_card();
                            return;
                        }
                        if let Some(cell) = hover_index(&self.hits.board_cells, pos) {
                            self.tutorial.board_cursor = cell as CellIdx;
                            if self.tutorial.play_state == PlayInputState::PlaceCard {
                                if let Some(slot) = self.tutorial.locked_hand_slot {
                                    self.submit_tutorial_move(ttt_core::MoveAction {
                                        hand_slot: slot as u8,
                                        cell: cell as CellIdx,
                                    });
                                }
                            } else {
                                self.lock_tutorial_card();
                                if self.tutorial.play_state == PlayInputState::PlaceCard
                                    && let Some(slot) = self.tutorial.locked_hand_slot
                                {
                                    self.submit_tutorial_move(ttt_core::MoveAction {
                                        hand_slot: slot as u8,
                                        cell: cell as CellIdx,
                                    });
                                }
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.handle_tutorial_action(InputAction::Cancel);
                    }
                    _ => {}
                }
            }
        }
    }

    fn mouse_puzzles(&mut self, kind: MouseEventKind, pos: Position) {
        match self.puzzles.view {
            puzzles::PuzzleView::Select => {
                let list = self.filtered_puzzles();
                let max_rows = self.hits.list_rows.len().max(1);
                let clamped = self.puzzles.list_cursor.min(list.len().saturating_sub(1));
                let scroll = if clamped >= max_rows {
                    clamped + 1 - max_rows
                } else {
                    0
                };
                match kind {
                    MouseEventKind::Moved => {
                        if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                            let real_idx = scroll + row_idx;
                            if real_idx < list.len() {
                                self.puzzles.list_cursor = real_idx;
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                            let real_idx = scroll + row_idx;
                            if let Some(&def) = list.get(real_idx) {
                                self.puzzles.list_cursor = real_idx;
                                self.start_puzzle(def);
                            }
                        } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                            match bidx {
                                0 => self.handle_puzzles_action(InputAction::Confirm),
                                1 => self.cycle_puzzle_filter(),
                                2 => self.copy_current_puzzle_ttpos(),
                                _ => self.screen = self.prev_screen_before_puzzles,
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.screen = self.prev_screen_before_puzzles;
                    }
                    MouseEventKind::ScrollUp => self.handle_puzzles_action(InputAction::MoveUp),
                    MouseEventKind::ScrollDown => self.handle_puzzles_action(InputAction::MoveDown),
                    _ => {}
                }
            }
            puzzles::PuzzleView::Play => {
                let finished = self
                    .puzzles
                    .session
                    .as_ref()
                    .is_some_and(|s| s.status() != ttt_core::PuzzleStatus::InProgress);
                if finished && !self.puzzles.presenter.is_blocking() {
                    match kind {
                        MouseEventKind::Moved => {
                            if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                                self.puzzles.result_cursor = idx;
                            }
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(idx) = hover_index(&self.hits.modal_button_rects, pos) {
                                self.activate_puzzle_result_button(idx);
                            }
                        }
                        MouseEventKind::Down(MouseButton::Right) => {
                            self.puzzles.view = puzzles::PuzzleView::Select;
                        }
                        _ => {}
                    }
                    return;
                }
                if self.puzzles.presenter.is_blocking() {
                    if matches!(kind, MouseEventKind::Down(MouseButton::Left)) {
                        self.handle_puzzles_action(InputAction::Confirm);
                    }
                    return;
                }
                match kind {
                    MouseEventKind::Moved => {
                        if let Some(cell) = hover_index(&self.hits.board_cells, pos)
                            && matches!(
                                self.puzzles.play_state,
                                PlayInputState::PlaceCard | PlayInputState::InspectBoard
                            )
                        {
                            self.puzzles.board_cursor = cell as CellIdx;
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                            self.activate_puzzle_play_footer(bidx);
                            return;
                        }
                        if let Some(slot) = hover_index(&self.hits.player_hand_rects, pos) {
                            self.puzzles.hand_cursor = slot;
                            self.lock_puzzle_card();
                            return;
                        }
                        if let Some(cell) = hover_index(&self.hits.board_cells, pos) {
                            self.puzzles.board_cursor = cell as CellIdx;
                            if self.puzzles.play_state == PlayInputState::PlaceCard {
                                if let Some(slot) = self.puzzles.locked_hand_slot {
                                    self.submit_puzzle_move(ttt_core::MoveAction {
                                        hand_slot: slot as u8,
                                        cell: cell as CellIdx,
                                    });
                                }
                            } else {
                                self.lock_puzzle_card();
                                if let Some(slot) = self.puzzles.locked_hand_slot {
                                    self.submit_puzzle_move(ttt_core::MoveAction {
                                        hand_slot: slot as u8,
                                        cell: cell as CellIdx,
                                    });
                                }
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.handle_puzzles_action(InputAction::Cancel);
                    }
                    _ => {}
                }
            }
        }
    }

    fn mouse_replays(&mut self, kind: MouseEventKind, pos: Position) {
        match self.replays.view {
            replays::ReplayView::List => {
                let total = self.replays.entries.len();
                let max_rows = self.hits.list_rows.len().max(1);
                let clamped = self.replays.list_cursor.min(total.saturating_sub(1));
                let scroll = if clamped >= max_rows {
                    clamped + 1 - max_rows
                } else {
                    0
                };
                match kind {
                    MouseEventKind::Moved => {
                        if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                            let real_idx = scroll + row_idx;
                            if real_idx < total {
                                self.replays.list_cursor = real_idx;
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(row_idx) = hover_index(&self.hits.list_rows, pos) {
                            let real_idx = scroll + row_idx;
                            if real_idx < total {
                                self.replays.list_cursor = real_idx;
                                self.open_replay_entry(real_idx);
                            }
                        } else if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                            match bidx {
                                0 => self.handle_replays_action(InputAction::Confirm),
                                1 => self.refresh_replay_entries(),
                                _ => self.screen = self.prev_screen_before_replays,
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.screen = self.prev_screen_before_replays;
                    }
                    MouseEventKind::ScrollUp => self.handle_replays_action(InputAction::MoveUp),
                    MouseEventKind::ScrollDown => self.handle_replays_action(InputAction::MoveDown),
                    _ => {}
                }
            }
            replays::ReplayView::Watch => match kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if self.replays.coach_show
                        && let Some(ply) = hover_index(&self.hits.list_rows, pos)
                        && let Some(snap) = self.replays.snapshots.get(self.replays.step_cursor)
                    {
                        self.jump_coach_ply(snap.round_index, ply);
                        return;
                    }
                    if let Some(bidx) = hover_index(&self.hits.button_rects, pos) {
                        self.activate_replay_watch_footer(bidx);
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.handle_replays_action(InputAction::Cancel);
                }
                MouseEventKind::ScrollUp => self.handle_replays_action(InputAction::MoveLeft),
                MouseEventKind::ScrollDown => self.handle_replays_action(InputAction::MoveRight),
                _ => {}
            },
        }
    }
}
