// SPDX-License-Identifier: GPL-3.0-only
//! Interactive Triple Triad TUI application state machine (`app/mod.rs`),
//! split cleanly across focused submodules following QBT v2.0.1's proven architecture:
//! - `app/modes.rs`: Title Stage, 3-Category Play Hub, Quick Match Setup, 110-Card Deck Builder, System Settings
//! - `app/career.rs`: 8-Region Career World Tour (~70+ NPCs), 110-Card Binder, Career Dossier, Rule-Mix & Report
//! - `app/tutorial.rs`: Balamb Garden 5-Lesson Interactive Tutorial UI (`ttt_core::tutorial`)
//! - `app/puzzles.rs`: 32-Puzzle Official Endgame Hall & Challenge UI (`ttt_core::puzzles`)
//! - `app/replays.rs`: Match Replay Archive & Top-5 Multi-PV Fair Analysis UI (`ttt_core::replay` + `ttt_ai`)
//! - `app/tabletop.rs`: 3×3 match lifecycle, two-stage input, Presenter beats, Hotseat privacy curtain, AI/TTI, Trade
//! - `app/modals.rs`: Pause menu, Help modal, Hotseat privacy curtain, Rule-Mix, Career Report, Reset Confirmation
//! - `app/mouse.rs`: Unified mouse click/hover/wheel hit-testing (`UiHitMap`, Contract 5 zero fake buttons).

mod career;
mod chronicle;
mod exchange;
mod expedition;
mod modals;
mod modes;
mod mouse;
mod practice;
mod puzzles;
mod replays;
mod tabletop;
mod tournament;
mod tutorial;
mod workshop;

#[cfg(test)]
#[path = "../../tests/ui/w10_regressions.rs"]
mod w10_regressions;
#[cfg(test)]
#[path = "../../tests/ui/w7_regressions.rs"]
mod w7_regressions;
#[cfg(test)]
#[path = "../../tests/ui/w8_regressions.rs"]
mod w8_regressions;
#[cfg(test)]
#[path = "../../tests/ui/w9_regressions.rs"]
mod w9_regressions;

pub use career::{ActiveMatchContext, CareerFilter, CareerReportView};
use puzzles::PuzzleUiState;
use replays::ReplayUiState;
use tutorial::TutorialUiState;

use crate::data::GameData;
use crate::input::{
    ActiveInputDevice, ControlConfig, GamepadButtonToken, GamepadPromptStyle, InputAction,
    PromptGlyphs,
};
use crate::presenter::MatchPresenter;
use crate::preview_stage::PreviewStageApp;
use crate::renderer::halfblock::GraphicsMode;
use crate::renderer::sprite_loader::SpriteRegistry;
use crate::storage::{PersistedSettings, Storage};
use crate::theme::{ThemeId, ThemePalette};
use crate::tti_client::{AiMoveJob, MultiPvJob};
use crate::widgets::{
    binder::BinderState, board::LayoutBreakpoint, button_bar::HitRect, draw_centered_text,
    format_osc52_clipboard, tr4, trade::TradeViewState, truncate_ellipsis,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use ratatui::{
    Frame,
    style::{Modifier, Style},
};
use std::path::PathBuf;
use std::time::Duration;
use ttt_ai::{AiDifficulty, SearchResult};
use ttt_core::{
    CardId, CareerProfile, CellIdx, Locale, MatchState, Owner, PuzzleProgress, RegionId, RuleFlags,
    RuleProfile, TradeRule, TutorialProgress,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenMode {
    Title,
    Hub,
    CareerWorld,
    CareerBinder,
    CareerDossier,
    Draft,
    Tournament,
    Chronicle,
    Exchange,
    Workshop,
    Tutorial,
    Puzzles,
    Replays,
    QuickSetup,
    DeckBuilder,
    Tabletop,
    Trade,
    Gallery,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleItem {
    Career,
    Tutorial,
    Puzzles,
    PlayHub,
    QuickMatch,
    Local2P,
    Binder,
    Gallery,
    Settings,
    Quit,
}

impl TitleItem {
    pub const ALL: [Self; 10] = [
        Self::Career,
        Self::Tutorial,
        Self::Puzzles,
        Self::PlayHub,
        Self::QuickMatch,
        Self::Local2P,
        Self::Binder,
        Self::Gallery,
        Self::Settings,
        Self::Quit,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubCategory {
    CareerWorld,
    FreeAndQuick,
    GalleryAndSettings,
}

impl HubCategory {
    pub const ALL: [Self; 3] = [
        Self::CareerWorld,
        Self::FreeAndQuick,
        Self::GalleryAndSettings,
    ];

    pub const fn next(self) -> Self {
        match self {
            Self::CareerWorld => Self::FreeAndQuick,
            Self::FreeAndQuick => Self::GalleryAndSettings,
            Self::GalleryAndSettings => Self::CareerWorld,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::CareerWorld => Self::GalleryAndSettings,
            Self::FreeAndQuick => Self::CareerWorld,
            Self::GalleryAndSettings => Self::FreeAndQuick,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::CareerWorld => tr4(
                locale,
                "职业生涯与世界",
                "職業生涯與世界",
                "Career & World",
                "キャリア・世界",
            ),
            Self::FreeAndQuick => tr4(
                locale,
                "自由与快速对局",
                "自由與快速對局",
                "Free & Quick Match",
                "フリー・クイック対戦",
            ),
            Self::GalleryAndSettings => tr4(
                locale,
                "画廊与系统设置",
                "畫廊與系統設定",
                "Gallery & Settings",
                "ギャラリー・設定",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    VsAi(AiDifficulty),
    VsExternalTti,
    Local2P,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeckDealMode {
    Custom5,
    BalancedRandom,
}

#[derive(Debug, Clone)]
pub struct QuickMatchConfig {
    pub mode: MatchMode,
    pub region_preset_idx: Option<usize>,
    pub rules: RuleFlags,
    pub trade_rule: TradeRule,
    pub profile: RuleProfile,
    pub deck_mode: DeckDealMode,
    pub player_deck: [CardId; 5],
    pub opponent_deck: [CardId; 5],
}

impl Default for QuickMatchConfig {
    fn default() -> Self {
        Self {
            mode: MatchMode::VsAi(AiDifficulty::SeeD),
            region_preset_idx: Some(0),
            rules: RuleFlags(RuleFlags::OPEN),
            trade_rule: TradeRule::One,
            profile: RuleProfile::Ps1Canonical,
            deck_mode: DeckDealMode::Custom5,
            player_deck: GameData::default_player_hand(),
            opponent_deck: GameData::default_opponent_hand(),
        }
    }
}

/// Two-stage tabletop interaction state machine (inherited from QBT v2.0.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayInputState {
    SelectCard,
    PlaceCard,
    InspectBoard,
}

/// Local 2P closed-hand privacy curtain shown between turns when `!Open`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotseatCurtain {
    pub next_side: Owner,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    None,
    PauseMenu {
        cursor: usize,
    },
    Help,
    RuleMixPrompt {
        npc_id: String,
        region: RegionId,
        cursor: usize,
    },
    CareerReport(Box<CareerReportView>),
    ConfirmResetCareer {
        cursor: usize,
    },
}

/// Clickable hit-map refreshed on every frame render (Contract 5 zero fake buttons).
#[derive(Debug, Clone, Default)]
pub struct UiHitMap {
    pub list_rows: Vec<HitRect>,
    pub tab_rects: Vec<HitRect>,
    pub button_rects: Vec<HitRect>,
    pub region_rows: Vec<HitRect>,
    pub world_map_pins: [HitRect; 8],
    pub world_map_labels: [HitRect; 8],
    pub deck_slot_rects: Vec<HitRect>,
    pub board_cells: [HitRect; 9],
    pub player_hand_rects: Vec<HitRect>,
    pub opponent_hand_rects: Vec<HitRect>,
    pub trade_candidate_rects: Vec<HitRect>,
    pub modal_button_rects: Vec<HitRect>,
}

pub struct App {
    pub screen: ScreenMode,
    pub prev_screen_before_settings: ScreenMode,
    pub prev_screen_before_binder: ScreenMode,
    pub prev_screen_before_tutorial: ScreenMode,
    pub prev_screen_before_puzzles: ScreenMode,
    pub prev_screen_before_replays: ScreenMode,
    pub modal: ActiveModal,
    pub should_quit: bool,
    pub pending_osc52: Option<String>,

    pub locale: Locale,
    pub theme_id: ThemeId,
    pub graphics_mode: GraphicsMode,
    pub default_profile: RuleProfile,
    pub controls: ControlConfig,
    pub ai_threads: crate::storage::AiThreads,
    pub original_art_only: bool,
    pub active_device: ActiveInputDevice,
    pub detected_gamepad_style: GamepadPromptStyle,
    pub connected_gamepad_name: Option<String>,
    pub terminal_focused: bool,
    pub wt_session_detected: bool,

    pub storage: Storage,
    pub data_dir: Option<PathBuf>,
    pub external_engine_cmd: Option<String>,
    pub data: GameData,
    pub sprites: SpriteRegistry,
    pub gallery_stage: PreviewStageApp,

    // Standalone Career & Collection Binder state
    pub career: CareerProfile,
    pub career_region_idx: usize,
    pub career_subloc_idx: usize,
    pub career_entry_cursor: usize,
    pub career_filter: CareerFilter,
    pub binder: BinderState,
    pub dossier_tab: usize,
    pub draft: expedition::DraftUi,
    tournament: tournament::TournamentUi,
    chronicle_ui: chronicle::ChronicleUi,
    chronicle: ttt_core::CardChronicle,
    practice: practice::PracticeUi,
    pub exchange: exchange::ExchangeUi,
    pub workshop: workshop::WorkshopUi,
    pub rule_survey: Option<ttt_core::RuleSurvey>,

    // Wave 4 flagship modes: Tutorial (5 lessons), Puzzles (32), Replays (Multi-PV)
    pub tutorial_progress: TutorialProgress,
    pub puzzle_progress: PuzzleProgress,
    pub tutorial: TutorialUiState,
    pub puzzles: PuzzleUiState,
    pub replays: ReplayUiState,

    // Navigation cursors
    pub title_cursor: usize,
    pub hub_category: HubCategory,
    pub hub_cursor: usize,
    pub setup_cursor: usize,
    pub setup_button_cursor: usize,
    pub deck_target_owner: Owner,
    pub deck_level_tab: u8,
    pub deck_card_cursor: usize,
    pub deck_slot_cursor: usize,
    pub settings_cursor: usize,

    // Match & Tabletop state
    pub quick_cfg: QuickMatchConfig,
    pub match_context: ActiveMatchContext,
    pub match_state: Option<MatchState>,
    pub presenter: MatchPresenter,
    pub play_state: PlayInputState,
    pub hand_cursor: usize,
    pub locked_hand_slot: Option<usize>,
    pub board_cursor: CellIdx,
    pub hotseat_curtain: Option<HotseatCurtain>,
    pub trade_state: Option<TradeViewState>,
    pub trade_career_finalized: bool,
    pub match_log: Vec<String>,
    pub match_seed_counter: u32,

    // Async non-blocking AI & Multi-PV
    pub ai_job: Option<AiMoveJob>,
    pub multipv_enabled: bool,
    pub multipv_job: Option<MultiPvJob>,
    pub multipv_result: Option<SearchResult>,
    pub anim_clock_ms: u64,

    // Toast feedback
    pub status_toast: Option<String>,
    toast_timer_ms: u64,
    pub hits: UiHitMap,
}

impl App {
    pub fn new(
        assets_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        lang: Option<Locale>,
        theme: Option<ThemeId>,
        external_engine_cmd: Option<String>,
    ) -> Self {
        let storage = Storage::open(data_dir.clone());
        Self::new_with_storage(
            assets_dir,
            data_dir,
            storage,
            lang,
            theme,
            external_engine_cmd,
        )
    }

    #[cfg(test)]
    pub fn new_in_memory(lang: Option<Locale>, theme: Option<ThemeId>) -> Self {
        Self::new_with_storage(None, None, Storage::in_memory(), lang, theme, None)
    }

    fn new_with_storage(
        assets_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        storage: Storage,
        cli_lang: Option<Locale>,
        cli_theme: Option<ThemeId>,
        external_engine_cmd: Option<String>,
    ) -> Self {
        let data = GameData::load_embedded();
        let mut sprites = SpriteRegistry::load(assets_dir.clone());

        let loaded_settings = storage.load_settings();
        let loaded_career = storage.load_career(data.world);

        // CLI --lang / --theme strictly override persisted settings
        let locale = cli_lang.unwrap_or(loaded_settings.value.locale);
        let theme_id = cli_theme.unwrap_or(loaded_settings.value.theme);
        let graphics_mode = loaded_settings.value.graphics_mode;
        let default_profile = loaded_settings.value.default_profile;
        let controls = loaded_settings.value.controls;
        let ai_threads = loaded_settings.value.ai_threads;
        let original_art_only = loaded_settings.value.original_art_only;
        sprites.set_original_art_only(original_art_only);
        let draft = expedition::DraftUi::new(loaded_settings.value.draft);
        let tournament = tournament::TournamentUi::new(loaded_settings.value.tournament);
        let mut chronicle = loaded_settings.value.chronicle;
        chronicle.clear_pending_match();
        let mut career = loaded_career.value;
        career.chronicle.clear_pending_match();
        let tutorial_progress = loaded_settings.value.tutorial_progress;
        let puzzle_progress = loaded_settings.value.puzzle_progress;

        let mut gallery_stage =
            PreviewStageApp::new(assets_dir, data_dir.clone(), Some(locale), Some(theme_id));
        gallery_stage.graphics_mode = graphics_mode;
        gallery_stage.set_original_art_only(original_art_only);

        let mut quick_cfg = QuickMatchConfig {
            profile: default_profile,
            ..QuickMatchConfig::default()
        };
        if external_engine_cmd.is_some() {
            quick_cfg.mode = MatchMode::VsExternalTti;
        }
        let wt_session_detected = std::env::var_os("WT_SESSION").is_some();

        let mut app = Self {
            screen: ScreenMode::Title,
            prev_screen_before_settings: ScreenMode::Title,
            prev_screen_before_binder: ScreenMode::CareerWorld,
            prev_screen_before_tutorial: ScreenMode::Hub,
            prev_screen_before_puzzles: ScreenMode::Hub,
            prev_screen_before_replays: ScreenMode::Hub,
            modal: ActiveModal::None,
            should_quit: false,
            pending_osc52: None,
            locale,
            theme_id,
            graphics_mode,
            default_profile,
            controls,
            ai_threads,
            original_art_only,
            active_device: ActiveInputDevice::KeyboardMouse,
            detected_gamepad_style: GamepadPromptStyle::Xbox,
            connected_gamepad_name: None,
            terminal_focused: true,
            wt_session_detected,
            storage,
            data_dir,
            external_engine_cmd,
            data,
            sprites,
            gallery_stage,
            career,
            career_region_idx: 0,
            career_subloc_idx: 0,
            career_entry_cursor: 0,
            career_filter: CareerFilter::AllNpcs,
            binder: BinderState::default(),
            dossier_tab: 0,
            draft,
            tournament,
            chronicle_ui: chronicle::ChronicleUi::default(),
            chronicle,
            practice: practice::PracticeUi::default(),
            exchange: exchange::ExchangeUi::default(),
            workshop: workshop::WorkshopUi::default(),
            rule_survey: None,
            tutorial_progress,
            puzzle_progress,
            tutorial: TutorialUiState::default(),
            puzzles: PuzzleUiState::default(),
            replays: ReplayUiState::default(),
            title_cursor: 0,
            hub_category: HubCategory::CareerWorld,
            hub_cursor: 0,
            setup_cursor: 0,
            setup_button_cursor: 0,
            deck_target_owner: Owner::Player,
            deck_level_tab: 10,
            deck_card_cursor: 0,
            deck_slot_cursor: 0,
            settings_cursor: 0,
            quick_cfg,
            match_context: ActiveMatchContext::QuickMatch,
            match_state: None,
            presenter: MatchPresenter::new(),
            play_state: PlayInputState::SelectCard,
            hand_cursor: 0,
            locked_hand_slot: None,
            board_cursor: 4,
            hotseat_curtain: None,
            trade_state: None,
            trade_career_finalized: false,
            match_log: Vec::new(),
            match_seed_counter: 1001,
            ai_job: None,
            multipv_enabled: false,
            multipv_job: None,
            multipv_result: None,
            anim_clock_ms: 0,
            status_toast: None,
            toast_timer_ms: 0,
            hits: UiHitMap::default(),
        };

        if loaded_career.recovered_from_corruption.is_some()
            || loaded_settings.recovered_from_corruption.is_some()
        {
            app.push_toast(tr4(
                locale,
                "检测到损坏存档，已自动备份并恢复默认状态。",
                "偵測到損壞存檔，已自動備份並恢復預設狀態。",
                "Corrupt save detected — backed up and recovered cleanly.",
                "破損セーブを検出し、バックアップして初期復旧しました。",
            ));
        }

        app
    }

    pub fn save_settings_quietly(&self) {
        let persisted = PersistedSettings {
            schema_version: crate::storage::SETTINGS_SCHEMA_VERSION,
            theme: self.theme_id,
            locale: self.locale,
            graphics_mode: self.graphics_mode,
            default_profile: self.default_profile,
            controls: self.controls.clone(),
            tutorial_progress: self.tutorial_progress.clone(),
            puzzle_progress: self.puzzle_progress.clone(),
            ai_threads: self.ai_threads,
            draft: self.draft.save.clone(),
            tournament: self.tournament.save.clone(),
            chronicle: self.chronicle.clone(),
            original_art_only: self.original_art_only,
        };
        let _ = self.storage.save_settings(&persisted);
    }

    /// Queue an OSC 52 terminal clipboard copy sequence (flushed cleanly by `main.rs`) and notify via toast.
    pub fn copy_to_clipboard(&mut self, text: &str) {
        self.pending_osc52 = Some(format_osc52_clipboard(text));
        self.push_toast(format!(
            "{}: {}",
            tr4(
                self.locale,
                "已复制 TTPos",
                "已複製 TTPos",
                "Copied TTPos",
                "TTPosコピー済"
            ),
            truncate_ellipsis(text, 36),
        ));
    }

    pub fn save_career_quietly(&self) {
        let _ = self.storage.save_career(&self.career);
    }

    pub fn reset_career_now(&mut self) {
        self.career = CareerProfile::new("Squall", self.data.world);
        self.gallery_stage
            .set_card_back(ttt_core::DEFAULT_CARD_BACK_ID);
        self.dossier_tab = 0;
        self.career_region_idx = 0;
        self.career_subloc_idx = 0;
        self.career_entry_cursor = 0;
        self.save_career_quietly();
        self.push_toast(tr4(
            self.locale,
            "职业生涯已重置：已重新发放 7 张巴拉姆初始卡！",
            "職業生涯已重置：已重新發放 7 張巴拉姆初始卡！",
            "Career reset: restarted with the 7 canonical Balamb starter cards!",
            "キャリアを初期化しました（初期カード7枚から再出発）！",
        ));
    }

    pub fn glyphs(&self) -> PromptGlyphs {
        PromptGlyphs::resolve(
            self.active_device,
            &self.controls,
            self.detected_gamepad_style,
            self.locale,
        )
    }

    pub fn sync_gamepad_status(&mut self, style: GamepadPromptStyle, name: Option<String>) {
        self.detected_gamepad_style = style;
        self.connected_gamepad_name = name.clone();
        self.gallery_stage.sync_gamepad_status(style, name);
    }

    pub fn set_terminal_focused(&mut self, focused: bool) {
        self.terminal_focused = focused;
        self.gallery_stage.set_terminal_focused(focused);
    }

    pub fn push_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some(msg.into());
        self.toast_timer_ms = 3400;
    }

    pub fn set_original_art_only(&mut self, original: bool) {
        self.original_art_only = original;
        self.sprites.set_original_art_only(original);
        self.gallery_stage.set_original_art_only(original);
    }

    pub fn tick(&mut self, dt: Duration) {
        self.anim_clock_ms = self.anim_clock_ms.wrapping_add(dt.as_millis() as u64);
        if self.toast_timer_ms > 0 {
            self.toast_timer_ms = self.toast_timer_ms.saturating_sub(dt.as_millis() as u64);
            if self.toast_timer_ms == 0 {
                self.status_toast = None;
            }
        }
        if self.screen == ScreenMode::Gallery {
            self.gallery_stage.tick(dt);
            return;
        }
        match self.screen {
            ScreenMode::Tabletop => self.tick_tabletop(dt),
            ScreenMode::Tutorial => self.tick_tutorial(dt),
            ScreenMode::Puzzles => self.tick_puzzles(dt),
            ScreenMode::Replays => self.tick_replays(dt),
            ScreenMode::Workshop => self.tick_workshop(),
            _ => {}
        }
        self.tick_practice();
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        self.active_device = ActiveInputDevice::KeyboardMouse;

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    self.should_quit = true;
                    return;
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.hot_reload_assets();
                    return;
                }
                _ => {}
            }
        }

        if self.screen == ScreenMode::Gallery {
            if matches!(
                key.code,
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q')
            ) && !self.gallery_stage.show_help
            {
                self.locale = self.gallery_stage.locale;
                self.theme_id = self.gallery_stage.theme_id;
                self.graphics_mode = self.gallery_stage.graphics_mode;
                self.save_settings_quietly();
                self.screen = ScreenMode::Hub;
                return;
            }
            self.gallery_stage.on_key(key);
            if self.gallery_stage.should_quit {
                self.gallery_stage.should_quit = false;
                self.screen = ScreenMode::Hub;
            }
            return;
        }

        if !matches!(self.modal, ActiveModal::None) {
            self.handle_modal_key(key);
            return;
        }

        if matches!(
            self.screen,
            ScreenMode::Tabletop | ScreenMode::Tutorial | ScreenMode::Puzzles
        ) {
            let practice_action = match key.code {
                KeyCode::Char('p' | 'P') => Some(InputAction::TogglePracticePreview),
                KeyCode::Char('e' | 'E') => Some(InputAction::TogglePracticeEval),
                _ => None,
            };
            if let Some(action) = practice_action {
                self.dispatch_action(action);
                return;
            }
        }
        if self.screen == ScreenMode::Tabletop && self.hotseat_curtain.is_some() {
            match key.code {
                KeyCode::Enter | KeyCode::Char(' ') => self.dismiss_hotseat_curtain(),
                KeyCode::Esc => self.modal = ActiveModal::PauseMenu { cursor: 0 },
                _ => {}
            }
            return;
        }

        // Screen-specific hotkeys before generic InputAction resolution
        match self.screen {
            ScreenMode::Tournament => {
                if self.handle_tournament_seed_key(key) {
                    return;
                }
            }
            ScreenMode::Draft => {
                if self.handle_draft_seed_key(key) {
                    return;
                }
            }
            ScreenMode::Workshop => {
                if self.handle_workshop_key(key) {
                    return;
                }
            }
            ScreenMode::CareerWorld => match key.code {
                KeyCode::Char('f') | KeyCode::Char('F') => {
                    self.cycle_career_filter();
                    return;
                }
                KeyCode::Char('b') | KeyCode::Char('B') => {
                    self.open_career_binder(ScreenMode::CareerWorld);
                    return;
                }
                KeyCode::Char('d') | KeyCode::Char('D') => {
                    self.open_career_dossier();
                    return;
                }
                KeyCode::Char('r') | KeyCode::Char('R')
                    if self.selected_career_region() == RegionId::Balamb =>
                {
                    self.reset_balamb_rules_now();
                    return;
                }
                _ => {}
            },
            ScreenMode::CareerBinder => match key.code {
                KeyCode::Char('c' | 'C') => {
                    self.dispatch_action(InputAction::OpenChronicle);
                    return;
                }
                KeyCode::Char('f') | KeyCode::Char('F') => {
                    self.binder.filter = self.binder.filter.next();
                    self.binder.card_cursor = 0;
                    return;
                }
                KeyCode::Char('b') | KeyCode::Char('B') => {
                    self.binder.preview_owner = self.binder.preview_owner.flip();
                    return;
                }
                _ => {}
            },
            ScreenMode::Tutorial => match self.tutorial.view {
                tutorial::TutorialView::Select => match key.code {
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        self.open_career_world();
                        return;
                    }
                    _ => {}
                },
                tutorial::TutorialView::Play => match key.code {
                    KeyCode::Char('h') | KeyCode::Char('H') => {
                        self.activate_tutorial_play_footer(0);
                        return;
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.activate_tutorial_play_footer(1);
                        return;
                    }
                    _ => {}
                },
            },
            ScreenMode::Puzzles => match self.puzzles.view {
                puzzles::PuzzleView::Select => match key.code {
                    KeyCode::Char('f') | KeyCode::Char('F') => {
                        self.cycle_puzzle_filter();
                        return;
                    }
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        self.copy_current_puzzle_ttpos();
                        return;
                    }
                    _ => {}
                },
                puzzles::PuzzleView::Play => match key.code {
                    KeyCode::Char('h') | KeyCode::Char('H') => {
                        self.reveal_puzzle_hint();
                        return;
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.reset_current_puzzle();
                        return;
                    }
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        self.copy_current_puzzle_ttpos();
                        return;
                    }
                    _ => {}
                },
            },
            ScreenMode::Replays => match self.replays.view {
                replays::ReplayView::List => match key.code {
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.refresh_replay_entries();
                        return;
                    }
                    _ => {}
                },
                replays::ReplayView::Watch => match key.code {
                    KeyCode::Char('t') | KeyCode::Char('T') => {
                        self.toggle_replay_multipv();
                        return;
                    }
                    KeyCode::Char(' ') => {
                        self.toggle_replay_autoplay();
                        return;
                    }
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        self.copy_current_replay_ttpos();
                        return;
                    }
                    KeyCode::Home => {
                        self.replays.autoplay = false;
                        self.replay_step_to(0);
                        return;
                    }
                    KeyCode::End => {
                        self.replays.autoplay = false;
                        let last = self.replays.snapshots.len().saturating_sub(1);
                        self.replay_step_to(last);
                        return;
                    }
                    _ => {}
                },
            },
            ScreenMode::Tabletop => match key.code {
                KeyCode::Char('d') | KeyCode::Char('D') if self.can_offer_agreed_draw() => {
                    self.dispatch_action(InputAction::AgreeDraw);
                    return;
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    self.toggle_multipv();
                    return;
                }
                KeyCode::Char('h') => {
                    self.dispatch_action(InputAction::MoveLeft);
                    return;
                }
                KeyCode::Char('j') => {
                    self.dispatch_action(InputAction::MoveDown);
                    return;
                }
                KeyCode::Char('k') => {
                    self.dispatch_action(InputAction::MoveUp);
                    return;
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    if self.match_context == ActiveMatchContext::QuickMatch {
                        // Never destroy an in-progress match on a stray keypress: open the
                        // pause menu with "Restart Match" pre-selected so Confirm is required.
                        self.modal = ActiveModal::PauseMenu { cursor: 3 };
                    }
                    return;
                }
                _ => {}
            },
            ScreenMode::Trade => match key.code {
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    // Never abandon a trade/picker on a stray keypress: open the pause menu
                    // with "Restart Match" pre-selected (Confirm is required), and never while
                    // the manual trade picker is still open.
                    if self
                        .trade_state
                        .as_ref()
                        .is_some_and(|t| t.manual_picker.is_none())
                    {
                        self.modal = ActiveModal::PauseMenu { cursor: 3 };
                    }
                    return;
                }
                _ => {}
            },
            _ => {}
        }

        if let Some(action) = self.controls.resolve_key(key) {
            self.dispatch_action(action);
        }
    }

    pub fn on_gamepad_button(&mut self, btn: GamepadButtonToken) {
        self.active_device = ActiveInputDevice::Gamepad;
        if self.screen == ScreenMode::Gallery {
            self.gallery_stage.on_gamepad_button(btn);
            if self.gallery_stage.should_quit {
                self.gallery_stage.should_quit = false;
                self.screen = ScreenMode::Hub;
            }
            return;
        }
        if btn == GamepadButtonToken::RightBumper && self.can_offer_agreed_draw() {
            self.dispatch_action(InputAction::AgreeDraw);
            return;
        }
        if matches!(self.modal, ActiveModal::None)
            && (self.screen == ScreenMode::Tabletop || self.practice_allowed())
        {
            let action = match btn {
                GamepadButtonToken::LeftBumper => Some(InputAction::TogglePracticePreview),
                GamepadButtonToken::RightBumper => Some(InputAction::TogglePracticeEval),
                _ => None,
            };
            if let Some(action) = action {
                self.dispatch_action(action);
                return;
            }
        }
        if let Some(action) = self.controls.resolve_gamepad_button(btn) {
            if !matches!(self.modal, ActiveModal::None) {
                self.handle_modal_action(action);
            } else if self.screen == ScreenMode::Tabletop && self.hotseat_curtain.is_some() {
                match action {
                    InputAction::Confirm => self.dismiss_hotseat_curtain(),
                    InputAction::Cancel => self.modal = ActiveModal::PauseMenu { cursor: 0 },
                    InputAction::Help => self.dispatch_action(action),
                    _ => {}
                }
            } else {
                self.dispatch_action(action);
            }
        }
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) {
        self.active_device = ActiveInputDevice::KeyboardMouse;
        if self.screen == ScreenMode::Gallery {
            self.gallery_stage.on_mouse(mouse);
            if self.gallery_stage.should_quit {
                self.gallery_stage.should_quit = false;
                self.screen = ScreenMode::Hub;
            }
            return;
        }
        self.handle_mouse_event(mouse);
    }

    pub fn dispatch_action(&mut self, action: InputAction) {
        match action {
            InputAction::TogglePracticePreview | InputAction::TogglePracticeEval => {
                self.toggle_practice(action);
                return;
            }
            InputAction::HotReloadAssets => {
                self.hot_reload_assets();
                return;
            }
            InputAction::NextTheme => {
                self.theme_id = self.theme_id.next();
                self.gallery_stage.theme_id = self.theme_id;
                self.save_settings_quietly();
                self.push_toast(format!(
                    "{}: {}",
                    tr4(self.locale, "主题", "主題", "Theme", "テーマ"),
                    self.theme_id.label(self.locale)
                ));
                return;
            }
            InputAction::NextLocale => {
                self.locale = self.locale.next();
                self.gallery_stage.locale = self.locale;
                self.save_settings_quietly();
                self.push_toast(format!(
                    "{}: {}",
                    tr4(self.locale, "语言", "語言", "Language", "言語"),
                    self.locale.display_name()
                ));
                return;
            }
            InputAction::ToggleRenderMode => {
                self.graphics_mode = self.graphics_mode.toggle();
                self.gallery_stage.graphics_mode = self.graphics_mode;
                self.save_settings_quietly();
                self.push_toast(format!(
                    "{}: {}",
                    tr4(self.locale, "渲染模式", "渲染模式", "Graphics", "描画"),
                    self.graphics_mode.label(self.locale)
                ));
                return;
            }
            InputAction::Help => {
                self.modal = ActiveModal::Help;
                return;
            }
            _ => {}
        }

        match self.screen {
            ScreenMode::Title => self.handle_title_action(action),
            ScreenMode::Hub => self.handle_hub_action(action),
            ScreenMode::CareerWorld => self.handle_career_world_action(action),
            ScreenMode::CareerBinder => self.handle_binder_action(action),
            ScreenMode::CareerDossier => self.handle_dossier_action(action),
            ScreenMode::Draft => self.handle_draft_action(action),
            ScreenMode::Tournament => self.handle_tournament_action(action),
            ScreenMode::Chronicle => self.handle_chronicle_action(action),
            ScreenMode::Exchange => self.handle_exchange_action(action),
            ScreenMode::Workshop => self.handle_workshop_action(action),
            ScreenMode::Tutorial => self.handle_tutorial_action(action),
            ScreenMode::Puzzles => self.handle_puzzles_action(action),
            ScreenMode::Replays => self.handle_replays_action(action),
            ScreenMode::QuickSetup => self.handle_setup_action(action),
            ScreenMode::DeckBuilder => self.handle_deck_builder_action(action),
            ScreenMode::Tabletop => self.handle_tabletop_action(action),
            ScreenMode::Trade => self.handle_trade_action(action),
            ScreenMode::Settings => self.handle_settings_action(action),
            ScreenMode::Gallery => {}
        }
    }

    pub fn hot_reload_assets(&mut self) {
        let sum = self.sprites.reload();
        self.gallery_stage.reload_assets();
        self.push_toast(format!(
            "{} {} · disk {} / ovr {} / err {}",
            tr4(
                self.locale,
                "已热重载资产",
                "已熱重載資產",
                "Hot-reloaded assets",
                "アセット再読込"
            ),
            sum.total_count,
            sum.disk_loaded_count,
            sum.override_loaded_count,
            sum.disk_errors
        ));
    }

    pub fn open_gallery(&mut self) {
        self.gallery_stage
            .set_card_back(&self.career.exchange.equipped_card_back);
        self.gallery_stage.locale = self.locale;
        self.gallery_stage.theme_id = self.theme_id;
        self.gallery_stage.graphics_mode = self.graphics_mode;
        self.gallery_stage.should_quit = false;
        self.screen = ScreenMode::Gallery;
    }

    pub fn open_settings(&mut self) {
        self.prev_screen_before_settings = self.screen;
        self.screen = ScreenMode::Settings;
    }

    pub fn render(&mut self, frame: &mut Frame) {
        // Clear stale hit rects from whatever screen rendered last: the Gallery owns its own
        // hit registry inside `PreviewStageApp`, so `UiHitMap` must not keep the previous
        // screen's clickable regions alive while the gallery is on screen.
        self.hits = UiHitMap::default();
        if self.screen == ScreenMode::Gallery {
            self.gallery_stage.render(frame);
            return;
        }

        let area = frame.area();
        let theme = self.theme_id.palette();
        let bp = LayoutBreakpoint::classify(area.width, area.height);

        {
            let buf = frame.buffer_mut();
            let root_style = Style::default().fg(theme.text).bg(theme.bg);
            for y in area.y..(area.y + area.height) {
                for x in area.x..(area.x + area.width) {
                    buf[(x, y)].set_symbol(" ").set_style(root_style);
                }
            }
        }

        if bp == LayoutBreakpoint::TooSmall {
            let msg = format!(
                "{} ({}x{} < 80x24)  [Q] {}",
                tr4(
                    self.locale,
                    "窗口过小，请调整至至少 80×24",
                    "視窗過小，請調整至至少 80×24",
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

        match self.screen {
            ScreenMode::Title => self.render_title(frame, area, &theme),
            ScreenMode::Hub => self.render_hub(frame, area, &theme),
            ScreenMode::CareerWorld => self.render_career_world(frame, area, &theme),
            ScreenMode::CareerBinder => self.render_career_binder(frame, area, &theme),
            ScreenMode::CareerDossier => self.render_career_dossier(frame, area, &theme),
            ScreenMode::Draft => self.render_draft(frame, area, &theme),
            ScreenMode::Tournament => self.render_tournament(frame, area, &theme),
            ScreenMode::Chronicle => self.render_chronicle(frame, area, &theme),
            ScreenMode::Exchange => self.render_exchange(frame, area, &theme),
            ScreenMode::Workshop => self.render_workshop(frame, area, &theme),
            ScreenMode::Tutorial => self.render_tutorial(frame, area, &theme),
            ScreenMode::Puzzles => self.render_puzzles(frame, area, &theme),
            ScreenMode::Replays => self.render_replays(frame, area, &theme),
            ScreenMode::QuickSetup => self.render_quick_setup(frame, area, &theme),
            ScreenMode::DeckBuilder => self.render_deck_builder(frame, area, &theme),
            ScreenMode::Tabletop => self.render_tabletop(frame, area, bp, &theme),
            ScreenMode::Trade => self.render_trade(frame, area, &theme),
            ScreenMode::Settings => self.render_settings(frame, area, &theme),
            ScreenMode::Gallery => {}
        }

        if self.screen == ScreenMode::Tabletop
            && let Some(curtain) = self.hotseat_curtain
        {
            self.render_hotseat_curtain_modal(frame, area, curtain, &theme);
        }

        if !matches!(self.modal, ActiveModal::None) {
            self.render_active_modal(frame, area, &theme);
        }
    }
}

pub(super) fn move_board_cursor(cell: CellIdx, dx: i8, dy: i8) -> CellIdx {
    let row = (cell / 3) as i8;
    let col = (cell % 3) as i8;
    let nr = (row + dy).rem_euclid(3) as u8;
    let nc = (col + dx).rem_euclid(3) as u8;
    nr * 3 + nc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::career::CareerEntry;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn app_renders_all_wave3_screens_across_l0_l1_l2_l3_without_panic() {
        let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
        for &(w, h) in &[(72, 20), (80, 24), (100, 30), (120, 40), (160, 50)] {
            let backend = TestBackend::new(w, h);
            let mut term = Terminal::new(backend).unwrap();

            for screen in [
                ScreenMode::Title,
                ScreenMode::Hub,
                ScreenMode::CareerWorld,
                ScreenMode::CareerBinder,
                ScreenMode::CareerDossier,
                ScreenMode::QuickSetup,
                ScreenMode::DeckBuilder,
                ScreenMode::Settings,
            ] {
                app.screen = screen;
                term.draw(|f| app.render(f)).unwrap();
            }

            app.start_quick_match();
            term.draw(|f| app.render(f)).unwrap();
        }
    }

    #[test]
    fn hotseat_2p_closed_hand_triggers_privacy_curtain_on_turn_handoff() {
        let mut app = App::new_in_memory(Some(Locale::En), Some(ThemeId::FF8Classic));
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.quick_cfg.mode = MatchMode::Local2P;
        app.quick_cfg.rules = RuleFlags::empty();
        app.start_quick_match();

        assert!(app.hotseat_curtain.is_some());
        let first_side = app.hotseat_curtain.unwrap().next_side;
        app.dismiss_hotseat_curtain();
        assert!(app.hotseat_curtain.is_none());

        app.play_state = PlayInputState::PlaceCard;
        app.locked_hand_slot = Some(0);
        app.board_cursor = 4;
        app.dispatch_action(InputAction::Confirm);
        app.tick(Duration::from_millis(50));

        assert_eq!(
            app.hotseat_curtain,
            Some(HotseatCurtain {
                next_side: first_side.flip()
            })
        );
    }

    #[test]
    fn status_bar_and_footer_fit_cleanly_on_80x24_without_overflow() {
        let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
        app.start_quick_match();
        let backend = TestBackend::new(80, 24);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        assert!(!app.hits.button_rects.is_empty());
        for rect in &app.hits.button_rects {
            assert!(rect.x + rect.width <= 80);
            assert!(rect.y + rect.height <= 24);
        }
    }

    #[test]
    fn full_nine_ply_match_reaches_trade_screen_and_resolves_one_trade() {
        let mut app = App::new_in_memory(Some(Locale::En), Some(ThemeId::FF8Classic));
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.quick_cfg.mode = MatchMode::Local2P;
        app.quick_cfg.rules = RuleFlags(RuleFlags::OPEN);
        app.quick_cfg.trade_rule = TradeRule::One;
        app.quick_cfg.player_deck = [109, 108, 107, 106, 105];
        app.quick_cfg.opponent_deck = [0, 1, 2, 3, 4];
        app.start_quick_match();

        for cell in 0..9u8 {
            assert_eq!(app.screen, ScreenMode::Tabletop);
            app.hand_cursor = 0;
            app.lock_selected_card();
            app.board_cursor = cell;
            app.try_place_locked_card_at_cursor();
        }

        assert_eq!(app.screen, ScreenMode::Trade);
        let trade = app.trade_state.as_ref().expect("trade state must exist");
        assert_eq!(trade.outcome, ttt_core::MatchOutcome::Win(Owner::Player));
        assert!(trade.manual_picker.is_some());

        let backend = TestBackend::new(120, 40);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        app.dispatch_action(InputAction::MoveRight);
        app.dispatch_action(InputAction::Confirm);
        let settled = app
            .trade_state
            .as_ref()
            .unwrap()
            .settlement
            .as_ref()
            .unwrap();
        assert_eq!(settled.transfers.len(), 1);
        assert_eq!(settled.transfers[0].card_id, 1);
        assert_eq!(settled.transfers[0].to, Owner::Player);
    }

    #[test]
    fn trade_hotkeys_never_escape_the_picker_or_bypass_finalize() {
        let mut app = App::new_in_memory(Some(Locale::En), Some(ThemeId::FF8Classic));
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.quick_cfg.mode = MatchMode::Local2P;
        app.quick_cfg.rules = RuleFlags(RuleFlags::OPEN);
        app.quick_cfg.trade_rule = TradeRule::One;
        app.quick_cfg.player_deck = [109, 108, 107, 106, 105];
        app.quick_cfg.opponent_deck = [0, 1, 2, 3, 4];
        app.start_quick_match();

        for cell in 0..9u8 {
            app.hand_cursor = 0;
            app.lock_selected_card();
            app.board_cursor = cell;
            app.try_place_locked_card_at_cursor();
        }
        assert_eq!(app.screen, ScreenMode::Trade);
        assert!(app.trade_state.as_ref().unwrap().manual_picker.is_some());
        let _ = Terminal::new(TestBackend::new(120, 40))
            .unwrap()
            .draw(|f| app.render(f));

        // `S` (WASD MoveDown) must not quit the trade screen; `R` must not rematch mid-pick.
        app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(app.screen, ScreenMode::Trade);
        app.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert_eq!(app.screen, ScreenMode::Trade);
        assert!(matches!(app.modal, ActiveModal::None));
        assert!(app.trade_state.as_ref().unwrap().manual_picker.is_some());

        // Finish the pick, then `R` opens the Pause Menu instead of instant rematch.
        app.dispatch_action(InputAction::Confirm);
        assert!(app.trade_state.as_ref().unwrap().manual_picker.is_none());
        app.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(matches!(app.modal, ActiveModal::PauseMenu { cursor: 3 }));
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, ActiveModal::None));
        assert_eq!(app.screen, ScreenMode::Trade);

        // `Esc` exits through the canonical path (quick match -> Hub).
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.screen, ScreenMode::Hub);
    }

    #[test]
    fn hotseat_curtain_pause_menu_keeps_working_and_esc_returns_to_curtain() {
        let mut app = App::new_in_memory(Some(Locale::En), Some(ThemeId::FF8Classic));
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.quick_cfg.mode = MatchMode::Local2P;
        app.quick_cfg.rules = RuleFlags::empty();
        app.start_quick_match();
        assert!(app.hotseat_curtain.is_some());

        // Esc opens the Pause Menu; keys must then reach the modal (not the curtain).
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, ActiveModal::PauseMenu { cursor: 0 }));
        app.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(matches!(app.modal, ActiveModal::PauseMenu { cursor: 1 }));
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, ActiveModal::None));
        assert!(app.hotseat_curtain.is_some());

        // Mouse clicks on the modal must not fall through to the curtain.
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let _ = Terminal::new(TestBackend::new(120, 40))
            .unwrap()
            .draw(|f| app.render(f));
        assert!(!app.hits.modal_button_rects.is_empty());
        let resume = app.hits.modal_button_rects[0];
        app.on_mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: resume.x,
            row: resume.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, ActiveModal::None));
        assert!(app.hotseat_curtain.is_some());

        // Confirm finally dismisses the curtain.
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.hotseat_curtain.is_none());
    }

    #[test]
    fn career_world_navigation_filtering_and_rule_mix_refusal_flow() {
        let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
        app.open_career_world();
        assert_eq!(app.selected_career_region(), RegionId::Balamb);

        // Balamb carries Open; Galbadia has Same only -> challenging Galbadia NPC must pop RuleMixPrompt
        app.career_region_idx = RegionId::Galbadia.index();
        let galbadia_npcs = app.current_career_entries();
        assert!(!galbadia_npcs.is_empty());

        let CareerEntry::Npc(first_galbadia_npc) = galbadia_npcs[0].clone() else {
            panic!("expected Galbadia NPC");
        };
        app.initiate_career_npc_challenge(first_galbadia_npc.clone());
        assert!(matches!(app.modal, ActiveModal::RuleMixPrompt { .. }));

        // Refuse mixing 3 times -> NPC drops mixing and match begins with Galbadia's local rules (Same only)
        for _ in 0..3 {
            if let ActiveModal::RuleMixPrompt { npc_id, region, .. } = app.modal.clone() {
                app.activate_rule_mix_choice(npc_id, region, 1);
            }
        }
        assert!(matches!(app.modal, ActiveModal::None));
        assert_eq!(app.screen, ScreenMode::Tabletop);
        assert!(!app.quick_cfg.rules.has(RuleFlags::OPEN));
        assert!(app.quick_cfg.rules.has(RuleFlags::SAME));

        // Filter cycling across AllNpcs / RareAndQuests / TrialsOnly never panics
        app.open_career_world();
        for _ in 0..4 {
            app.cycle_career_filter();
            let _ = app.current_career_entries();
        }
    }

    #[test]
    fn career_binder_validates_ownership_and_updates_active_deck() {
        let mut app = App::new_in_memory(Some(Locale::En), Some(ThemeId::FF8Classic));
        app.open_career_binder(ScreenMode::CareerWorld);

        // Player starts with 7 starter cards [0, 1, 3, 5, 6, 7, 9], active_deck [0, 1, 3, 5, 6]
        // Equip owned card #7 into slot 0 -> succeeds!
        app.binder.deck_slot_cursor = 0;
        app.try_equip_binder_card(7);
        assert_eq!(app.career.active_deck[0], 7);

        // Trying to equip unowned Squall (#109) must be rejected cleanly without modifying deck
        let before = app.career.active_deck;
        app.try_equip_binder_card(109);
        assert_eq!(app.career.active_deck, before);

        // Trying to equip duplicate copy of #7 when player only owns 1 copy must be rejected
        app.binder.deck_slot_cursor = 1;
        app.try_equip_binder_card(7);
        assert_eq!(app.career.active_deck, before);

        // Ten level tabs cycle cleanly 1..=10
        app.binder.level_tab = 1;
        app.handle_binder_action(InputAction::PrevTab);
        assert_eq!(app.binder.level_tab, 10);
        app.handle_binder_action(InputAction::NextTab);
        assert_eq!(app.binder.level_tab, 1);
    }

    #[test]
    fn career_npc_match_completes_through_trade_to_report_and_persists_save_and_replay() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("ttt_career_e2e_{nanos}"));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let mut app = App::new(
            None,
            Some(temp_dir.clone()),
            Some(Locale::ZhHans),
            Some(ThemeId::FF8Classic),
            None,
        );
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.open_career_world();
        let balamb_entries = app.current_career_entries();
        let CareerEntry::Npc(balamb_npc) = balamb_entries[0].clone() else {
            panic!("expected Balamb NPC");
        };
        app.start_career_npc_match(&balamb_npc, false);
        assert_eq!(app.screen, ScreenMode::Tabletop);

        // Drive all 9 plies deterministically
        for cell in 0..9u8 {
            if app.screen != ScreenMode::Tabletop {
                break;
            }
            app.commit_move_and_animate(ttt_core::MoveAction { hand_slot: 0, cell }, Some("Test"));
        }
        assert_eq!(app.screen, ScreenMode::Trade);

        // If manual trade picker is active (Player won under TradeRule::One), pick slot 0 & confirm
        if let Some(ref ts) = app.trade_state
            && ts.manual_picker.is_some()
        {
            app.dispatch_action(InputAction::Confirm);
        }
        assert!(matches!(app.modal, ActiveModal::CareerReport(_)));
        assert_eq!(app.career.wins + app.career.losses + app.career.draws, 1);
        assert!(app.storage.has_career_save());
        assert_eq!(app.storage.replay_count(), 1);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn career_trade_cancel_still_settles_pending_picker_and_applies_result() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("ttt_career_trade_cancel_{nanos}"));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let mut app = App::new(
            None,
            Some(temp_dir.clone()),
            Some(Locale::En),
            Some(ThemeId::FF8Classic),
            None,
        );
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.open_career_world();
        let entries = app.current_career_entries();
        let CareerEntry::Npc(npc) = entries[0].clone() else {
            panic!("expected Balamb NPC");
        };
        app.start_career_npc_match(&npc, false);
        for cell in 0..9u8 {
            if app.screen != ScreenMode::Tabletop {
                break;
            }
            app.commit_move_and_animate(ttt_core::MoveAction { hand_slot: 0, cell }, Some("Test"));
        }
        assert_eq!(app.screen, ScreenMode::Trade);
        let _ = Terminal::new(TestBackend::new(120, 40))
            .unwrap()
            .draw(|f| app.render(f));

        // Leaving the picker with Esc must still settle the hand and record the career result.
        app.dispatch_action(InputAction::Cancel);
        assert_eq!(app.career.wins + app.career.losses + app.career.draws, 1);
        assert!(app.storage.has_career_save());
        assert_eq!(app.storage.replay_count(), 1);
        assert!(matches!(app.modal, ActiveModal::CareerReport(_)));
        assert_eq!(app.screen, ScreenMode::CareerWorld);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn all_seven_themes_and_four_locales_render_career_screens_and_modals_cleanly() {
        let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
        let backend = TestBackend::new(120, 40);
        let mut term = Terminal::new(backend).unwrap();

        for locale in [Locale::ZhHans, Locale::ZhHant, Locale::En, Locale::Ja] {
            app.locale = locale;
            for theme in ThemeId::ALL {
                app.theme_id = theme;
                for screen in [
                    ScreenMode::CareerWorld,
                    ScreenMode::CareerBinder,
                    ScreenMode::CareerDossier,
                    ScreenMode::Settings,
                ] {
                    app.screen = screen;
                    app.modal = ActiveModal::None;
                    term.draw(|f| app.render(f)).unwrap();
                }
                app.screen = ScreenMode::CareerWorld;
                app.modal = ActiveModal::RuleMixPrompt {
                    npc_id: "galbadia_del_hotel_receptionist".into(),
                    region: RegionId::Galbadia,
                    cursor: 0,
                };
                term.draw(|f| app.render(f)).unwrap();
                app.modal = ActiveModal::ConfirmResetCareer { cursor: 1 };
                term.draw(|f| app.render(f)).unwrap();
            }
        }
    }

    #[test]
    fn balamb_five_lesson_tutorial_coaching_completion_persistence_and_graduation_to_career() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("ttt_tutorial_e2e_{nanos}"));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let mut app = App::new(
            None,
            Some(temp_dir.clone()),
            Some(Locale::ZhHans),
            Some(ThemeId::FF8Classic),
            None,
        );
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.open_tutorial(ScreenMode::Hub);
        assert_eq!(app.screen, ScreenMode::Tutorial);

        // Lesson 0: test gentle coaching on wrong slot and wrong cell without crashing
        app.start_tutorial_lesson(0);
        let expected0 = app
            .tutorial
            .session
            .as_ref()
            .unwrap()
            .expected_move()
            .unwrap();
        let wrong_slot = if expected0.hand_slot == 0 { 1 } else { 0 };
        app.submit_tutorial_move(ttt_core::MoveAction {
            hand_slot: wrong_slot,
            cell: expected0.cell,
        });
        assert!(matches!(
            app.tutorial.coaching,
            Some(ttt_core::CoachingFeedback::WrongHandSlot { .. })
        ));
        let wrong_cell = (0..9u8).find(|&c| c != expected0.cell).unwrap();
        app.submit_tutorial_move(ttt_core::MoveAction {
            hand_slot: expected0.hand_slot,
            cell: wrong_cell,
        });
        assert!(matches!(
            app.tutorial.coaching,
            Some(ttt_core::CoachingFeedback::WrongCell { .. })
        ));

        // Complete all 5 lessons deterministically
        for lesson_idx in 0..ttt_core::TUTORIAL_LESSON_COUNT {
            app.start_tutorial_lesson(lesson_idx);
            while let Some(expected) = app.tutorial.session.as_ref().unwrap().expected_move() {
                app.submit_tutorial_move(expected);
            }
            assert!(app.tutorial.session.as_ref().unwrap().is_completed());
            assert!(app.tutorial_progress.is_lesson_completed(lesson_idx));
        }
        assert!(app.tutorial_progress.is_all_completed());

        // Primary graduation button on lesson 5 jumps straight into Career World Tour
        app.activate_tutorial_complete_button(0);
        assert_eq!(app.screen, ScreenMode::CareerWorld);

        // Verify TutorialProgress persisted across reload
        let reloaded = App::new(None, Some(temp_dir.clone()), None, None, None);
        assert!(reloaded.tutorial_progress.is_all_completed());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn thirty_two_puzzles_load_filter_hint_copy_ttpos_solve_and_persist() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("ttt_puzzles_e2e_{nanos}"));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let mut app = App::new(
            None,
            Some(temp_dir.clone()),
            Some(Locale::En),
            Some(ThemeId::FF8Classic),
            None,
        );
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;
        app.open_puzzles(ScreenMode::Hub);
        assert_eq!(app.filtered_puzzles().len(), 32);

        app.cycle_puzzle_filter();
        assert!(!app.filtered_puzzles().is_empty());
        assert!(app.filtered_puzzles().len() < 32);

        // Reset filter to All and solve puzzle #1
        app.puzzles.filter = puzzles::PuzzleDifficultyFilter::All;
        let first = app.filtered_puzzles()[0];
        app.start_puzzle(first);
        app.reveal_puzzle_hint();
        assert_eq!(app.puzzles.session.as_ref().unwrap().hints_revealed(), 1);
        app.copy_current_puzzle_ttpos();
        assert!(
            app.pending_osc52
                .as_deref()
                .is_some_and(|s| s.starts_with("\x1b]52;c;"))
        );

        app.reset_current_puzzle();
        assert_eq!(app.puzzles.session.as_ref().unwrap().hints_revealed(), 0);
        for &mv in first.reference_solution {
            app.submit_puzzle_move(mv);
        }
        assert_eq!(
            app.puzzles.session.as_ref().unwrap().status(),
            ttt_core::PuzzleStatus::Solved
        );
        assert!(app.puzzle_progress.is_solved(first.id));

        // Verify PuzzleProgress persisted across reload
        let reloaded = App::new(None, Some(temp_dir.clone()), None, None, None);
        assert!(reloaded.puzzle_progress.is_solved(first.id));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn replay_viewer_steps_autoplay_copies_ttpos_and_computes_top5_multipv() {
        let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;

        // Play a deterministic 9-ply match to produce a valid ReplayRecord
        let mut ms = MatchState::new(
            ttt_core::MatchConfig::default(),
            [0, 1, 2, 3, 4],
            [5, 6, 7, 8, 9],
        )
        .unwrap();
        for cell in 0..9u8 {
            ms.apply_move(
                ttt_core::MoveAction { hand_slot: 0, cell },
                app.data.catalog,
            )
            .unwrap();
        }
        let rec = ms.export_replay(None);
        app.storage.save_replay("Replay Unit Test", rec).unwrap();

        app.open_replays(ScreenMode::Hub);
        assert_eq!(app.replays.entries.len(), 1);
        app.open_replay_entry(0);
        assert_eq!(app.replays.snapshots.len(), 10); // initial + 9 plies
        assert_eq!(app.replays.step_cursor, 0);

        // Step forward & backward
        app.handle_replays_action(InputAction::MoveRight);
        assert_eq!(app.replays.step_cursor, 1);
        app.handle_replays_action(InputAction::MoveLeft);
        assert_eq!(app.replays.step_cursor, 0);

        // Autoplay advances via frame tick without sleep
        app.toggle_replay_autoplay();
        app.tick(Duration::from_millis(1000));
        assert_eq!(app.replays.step_cursor, 1);
        app.toggle_replay_autoplay();

        // Copy TTPos via OSC 52
        app.copy_current_replay_ttpos();
        assert!(
            app.pending_osc52
                .as_deref()
                .is_some_and(|s| s.starts_with("\x1b]52;c;"))
        );

        // Toggle Top-5 Multi-PV fair analysis & wait briefly for background thread result
        app.toggle_replay_multipv();
        for _ in 0..40 {
            app.tick(Duration::from_millis(25));
            if app.replays.multipv_result.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let pv = app
            .replays
            .multipv_result
            .as_ref()
            .expect("Top-5 Multi-PV result should arrive cleanly");
        assert!(!pv.lines.is_empty());
        assert!(pv.lines.len() <= 5);
    }

    #[test]
    fn all_wave4_screens_render_across_all_themes_locales_and_breakpoints_without_panic() {
        let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
        app.controls.anim_speed = crate::input::AnimSpeed::Instant;

        // Seed a replay so Replay Watch also renders live state
        let mut ms = MatchState::new(
            ttt_core::MatchConfig::default(),
            [0, 1, 2, 3, 4],
            [5, 6, 7, 8, 9],
        )
        .unwrap();
        for cell in 0..9u8 {
            ms.apply_move(
                ttt_core::MoveAction { hand_slot: 0, cell },
                app.data.catalog,
            )
            .unwrap();
        }
        app.storage
            .save_replay("Smoke Replay", ms.export_replay(None))
            .unwrap();

        for &(w, h) in &[(80, 24), (100, 30), (120, 40), (160, 50)] {
            let backend = TestBackend::new(w, h);
            let mut term = Terminal::new(backend).unwrap();
            for locale in [Locale::ZhHans, Locale::ZhHant, Locale::En, Locale::Ja] {
                app.locale = locale;
                for theme in ThemeId::ALL {
                    app.theme_id = theme;

                    app.open_tutorial(ScreenMode::Hub);
                    term.draw(|f| app.render(f)).unwrap();
                    app.start_tutorial_lesson(0);
                    term.draw(|f| app.render(f)).unwrap();

                    app.open_puzzles(ScreenMode::Hub);
                    term.draw(|f| app.render(f)).unwrap();
                    let p0 = app.filtered_puzzles()[0];
                    app.start_puzzle(p0);
                    term.draw(|f| app.render(f)).unwrap();

                    app.open_replays(ScreenMode::Hub);
                    term.draw(|f| app.render(f)).unwrap();
                    app.open_replay_entry(0);
                    term.draw(|f| app.render(f)).unwrap();
                }
            }
        }
    }
}
