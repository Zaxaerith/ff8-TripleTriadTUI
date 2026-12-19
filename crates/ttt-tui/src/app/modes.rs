// SPDX-License-Identifier: GPL-3.0-only
//! Title Stage, 3-Category Play Hub, Quick Match Setup, 110-Card Deck Builder,
//! and System Settings screens (`app/modes.rs`).

use super::*;
use crate::data::{
    ALL_RULE_FLAGS, ALL_TRADE_RULES, REGION_PRESETS, category_label, difficulty_label,
    format_rules_summary, profile_label, rule_flag_label, trade_rule_label,
};
use crate::renderer::halfblock::{
    CardBackdrop, CardCornerOverlay, element_name, format_rank, render_card_surface,
};
use crate::widgets::{
    board::render_unicode_card_face,
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    draw_centered_text, render_ff8_panel, tr4, truncate_ellipsis,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_ai::AiDifficulty;

const SETUP_ROW_COUNT: usize = 12;
const SETTINGS_ROW_COUNT: usize = 11;

impl App {
    // -----------------------------------------------------------------------
    // 1. Title Stage
    // -----------------------------------------------------------------------

    pub(super) fn handle_title_action(&mut self, action: InputAction) {
        let count = TitleItem::ALL.len();
        match action {
            InputAction::MoveUp => self.title_cursor = step_prev(self.title_cursor, count),
            InputAction::MoveDown => self.title_cursor = step_next(self.title_cursor, count),
            InputAction::Confirm => self.activate_title_item(self.title_cursor),
            InputAction::Cancel | InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn activate_title_item(&mut self, idx: usize) {
        let Some(&item) = TitleItem::ALL.get(idx) else {
            return;
        };
        match item {
            TitleItem::Career => self.open_career_world(),
            TitleItem::Tutorial => self.open_tutorial(ScreenMode::Title),
            TitleItem::Puzzles => self.open_puzzles(ScreenMode::Title),
            TitleItem::PlayHub => {
                self.screen = ScreenMode::Hub;
                self.hub_cursor = 0;
            }
            TitleItem::QuickMatch => {
                if self.external_engine_cmd.is_some() {
                    self.quick_cfg.mode = MatchMode::VsExternalTti;
                } else if matches!(self.quick_cfg.mode, MatchMode::Local2P) {
                    self.quick_cfg.mode = MatchMode::VsAi(AiDifficulty::SeeD);
                }
                self.screen = ScreenMode::QuickSetup;
                self.setup_cursor = 0;
            }
            TitleItem::Local2P => {
                self.quick_cfg.mode = MatchMode::Local2P;
                self.screen = ScreenMode::QuickSetup;
                self.setup_cursor = 0;
            }
            TitleItem::Binder => self.open_career_binder(ScreenMode::Title),
            TitleItem::Gallery => self.open_gallery(),
            TitleItem::Settings => self.open_settings(),
            TitleItem::Quit => self.should_quit = true,
        }
    }

    pub(super) fn render_title(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let glyphs = self.glyphs();
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(footer_h);
        let body = Rect::new(area.x, area.y, area.width, body_h);
        let footer = Rect::new(area.x, area.y + body_h, area.width, footer_h);

        let left_w = (body.width * 56 / 100).clamp(40, 74).min(body.width);
        let right_w = body.width.saturating_sub(left_w);
        let left = Rect::new(body.x, body.y, left_w, body.height);
        let right = Rect::new(body.x + left_w, body.y, right_w, body.height);

        // Left: Classic FFVIII centered title crest + silver menu box
        let l_inner = render_ff8_panel(frame.buffer_mut(), left, None, true, theme);
        {
            let buf = frame.buffer_mut();
            let compact_title = l_inner.height < 18;
            let title_y = if compact_title {
                l_inner.y
            } else {
                l_inner.y + 1
            };
            draw_centered_text(
                buf,
                l_inner,
                title_y,
                "T R I P L E   T R I A D   T U I",
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
            if l_inner.height >= 4 {
                draw_centered_text(
                    buf,
                    l_inner,
                    title_y + 1,
                    tr4(
                        self.locale,
                        "───────  九 宫 幻 卡 · FFVIII  ───────",
                        "───────  九 宮 幻 卡 · FFVIII  ───────",
                        "────  Final Fantasy VIII Edition  ────",
                        "────  トリプルトライアド · FFVIII  ────",
                    ),
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg),
                );
            }

            let menu_w = l_inner.width.saturating_sub(4).clamp(28, 44);
            let menu_y = if compact_title {
                l_inner.y + 3
            } else {
                l_inner.y + 4
            };
            let avail_h = l_inner.y + l_inner.height - menu_y.min(l_inner.y + l_inner.height);
            let menu_h = (TitleItem::ALL.len() as u16 + 2).min(avail_h);
            let menu_x = l_inner.x + l_inner.width.saturating_sub(menu_w) / 2;
            let menu_rect = Rect::new(menu_x, menu_y, menu_w, menu_h);
            let m_inner = render_ff8_panel(buf, menu_rect, None, true, theme);

            let career_lbl = if self.storage.has_career_save()
                || (self.career.wins + self.career.losses + self.career.draws) > 0
            {
                format!(
                    "{} ({}/110)",
                    tr4(
                        self.locale,
                        "继续职业生涯",
                        "繼續職業生涯",
                        "Continue Career",
                        "キャリア続行"
                    ),
                    self.career.unique_owned_cards()
                )
            } else {
                tr4(
                    self.locale,
                    "职业生涯与世界巡礼",
                    "職業生涯與世界巡禮",
                    "Career & World Tour",
                    "キャリア＆世界巡礼",
                )
                .to_string()
            };
            let tut_lbl = format!(
                "{} ({}/{})",
                tr4(
                    self.locale,
                    "规则教学  Tutorial",
                    "規則教學  Tutorial",
                    "Balamb Tutorial",
                    "ルール講習"
                ),
                self.tutorial_progress.completed_count(),
                ttt_core::TUTORIAL_LESSON_COUNT,
            );
            let puz_lbl = format!(
                "{} (★{}/32)",
                tr4(
                    self.locale,
                    "残局谜题  Puzzles",
                    "殘局謎題  Puzzles",
                    "32 Endgame Puzzles",
                    "詰めパズル 32問"
                ),
                self.puzzle_progress.solved_count(),
            );
            let labels: [String; 10] = [
                career_lbl,
                tut_lbl,
                puz_lbl,
                tr4(
                    self.locale,
                    "游戏大厅  Play Hub",
                    "遊戲大廳  Play Hub",
                    "Play Hub & Replays",
                    "プレイハブ・復盤",
                )
                .into(),
                tr4(
                    self.locale,
                    "快速对局  Quick Match",
                    "快速對局  Quick Match",
                    "Quick Match (vs AI)",
                    "クイック対戦  vs AI",
                )
                .into(),
                tr4(
                    self.locale,
                    "本地双人  Local 2P",
                    "本地雙人  Local 2P",
                    "Local 2P (Hotseat)",
                    "ローカル 2P 対戦",
                )
                .into(),
                tr4(
                    self.locale,
                    "110 卡收藏册  Binder",
                    "110 卡收藏冊  Binder",
                    "110-Card Binder",
                    "110枚カード図鑑",
                )
                .into(),
                tr4(
                    self.locale,
                    "像素画廊  Sprite Gallery",
                    "像素畫廊  Sprite Gallery",
                    "Sprite Gallery (.px v3)",
                    "ドット画ギャラリー",
                )
                .into(),
                tr4(
                    self.locale,
                    "系统设置  Settings",
                    "系統設定  Settings",
                    "System Settings",
                    "システム設定",
                )
                .into(),
                tr4(
                    self.locale,
                    "退出游戏  Quit",
                    "離開遊戲  Quit",
                    "Quit",
                    "終了  Quit",
                )
                .into(),
            ];

            for (idx, lbl) in labels.iter().enumerate() {
                let y = m_inner.y + idx as u16;
                if y >= m_inner.y + m_inner.height {
                    break;
                }
                let r = Rect::new(m_inner.x, y, m_inner.width, 1);
                self.hits.list_rows.push(r);
                let sel = idx == self.title_cursor;
                let bg = if sel {
                    theme.select_bg
                } else if y < menu_rect.y + menu_rect.height / 2 {
                    theme.panel_bg
                } else {
                    theme.panel_bg_alt
                };
                let st = if sel {
                    Style::default()
                        .fg(theme.select_fg)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text).bg(bg)
                };
                for x in r.x..(r.x + r.width) {
                    buf[(x, y)].set_symbol(" ").set_style(st);
                }
                let ptr = if sel { "☞ " } else { "   " };
                buf.set_string(
                    r.x + 1,
                    y,
                    truncate_ellipsis(&format!("{ptr}{lbl}"), r.width.saturating_sub(2) as usize),
                    st,
                );
            }

            if let Some(ref cmd) = self.external_engine_cmd {
                let tag_y = menu_y + menu_h + 1;
                if tag_y < l_inner.y + l_inner.height {
                    draw_centered_text(
                        buf,
                        l_inner,
                        tag_y,
                        &truncate_ellipsis(&format!("TTI P2: {cmd}"), l_inner.width as usize),
                        Style::default().fg(theme.positive).bg(theme.panel_bg_alt),
                    );
                }
            }
        }

        // Right: Dynamic focus-responsive showcase card (real 110-card catalog + live PS1 Blue/Red gradient)
        if right.width >= 20 {
            let showcase_ids: [CardId; 10] = [109, 100, 105, 84, 107, 108, 106, 36, 103, 0];
            let cid = showcase_ids[self.title_cursor % showcase_ids.len()];
            let card = self.data.card(cid);
            let name = self.data.card_name(cid, self.locale);
            let backdrop = if self.title_cursor.is_multiple_of(2) {
                CardBackdrop::Blue
            } else {
                CardBackdrop::Red
            };
            let owner = if self.title_cursor.is_multiple_of(2) {
                Owner::Player
            } else {
                Owner::Opponent
            };
            let r_title = format!("#{:03} {} (Lv{})", card.id, name, card.level);
            let r_inner = render_ff8_panel(frame.buffer_mut(), right, Some(&r_title), false, theme);
            let buf = frame.buffer_mut();

            let (cw, ch) = if r_inner.width >= 32 && r_inner.height >= 22 {
                (32u16, 20u16)
            } else {
                (
                    r_inner.width.min(18),
                    r_inner.height.saturating_sub(3).clamp(6, 10),
                )
            };
            let cx = r_inner.x + r_inner.width.saturating_sub(cw) / 2;
            let cy = r_inner.y + r_inner.height.saturating_sub(ch + 2) / 2;
            let card_rect = Rect::new(cx, cy, cw, ch);
            let overlay = CardCornerOverlay::new(
                [
                    card.ranks.up,
                    card.ranks.right,
                    card.ranks.down,
                    card.ranks.left,
                ],
                card.element,
                0,
                Some(owner),
            );
            let grid = self
                .sprites
                .get_by_id(cid)
                .or_else(|| self.sprites.get_by_slug(&card.slug))
                .and_then(|s| if ch >= 16 { s.detail() } else { s.board() });

            if self.graphics_mode == GraphicsMode::Halfblock && grid.is_some() {
                render_card_surface(
                    buf,
                    card_rect,
                    grid,
                    backdrop,
                    Some(&overlay),
                    Some(name),
                    theme,
                    GraphicsMode::Halfblock,
                );
            } else {
                render_unicode_card_face(buf, card_rect, name, backdrop, &overlay, theme);
            }

            let info_y = cy + ch + 1;
            if info_y < r_inner.y + r_inner.height {
                let stats = format!(
                    "{} · {}-{}-{}-{} · {}",
                    category_label(card.category, self.locale),
                    format_rank(card.ranks.up),
                    format_rank(card.ranks.right),
                    format_rank(card.ranks.down),
                    format_rank(card.ranks.left),
                    element_name(card.element, self.locale),
                );
                draw_centered_text(
                    buf,
                    r_inner,
                    info_y,
                    &stats,
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                );
            }
        }

        // Bottom ButtonBar
        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 确认",
                    "[Enter] 確認",
                    "[Enter] Select",
                    "[Enter] 決定",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[T] 主题",
                    "[T] 主題",
                    "[T] Theme",
                    "[T] テーマ",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(self.locale, "[L] 语言", "[L] 語言", "[L] Lang", "[L] 言語"),
                theme.player_blue,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[?] 帮助",
                    "[?] 說明",
                    "[?] Help",
                    "[?] ヘルプ",
                ),
                theme.border_focus,
            ),
            ButtonSpec::new(
                tr4(self.locale, "[Q] 退出", "[Q] 離開", "[Q] Quit", "[Q] 終了"),
                theme.opponent_red,
            ),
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
            &glyphs,
        );
    }

    // -----------------------------------------------------------------------
    // 2. 3-Category Play Hub (QBT left list + right 3-section briefing)
    // -----------------------------------------------------------------------

    pub(super) fn hub_items_count(&self) -> usize {
        match self.hub_category {
            HubCategory::CareerWorld => 9,
            HubCategory::FreeAndQuick => 6,
            HubCategory::GalleryAndSettings => 2,
        }
    }

    pub(super) fn handle_hub_action(&mut self, action: InputAction) {
        let count = self.hub_items_count();
        match action {
            InputAction::PrevTab | InputAction::MoveLeft => {
                self.hub_category = self.hub_category.prev();
                self.hub_cursor = 0;
            }
            InputAction::NextTab | InputAction::MoveRight => {
                self.hub_category = self.hub_category.next();
                self.hub_cursor = 0;
            }
            InputAction::MoveUp => self.hub_cursor = step_prev(self.hub_cursor, count),
            InputAction::MoveDown => self.hub_cursor = step_next(self.hub_cursor, count),
            InputAction::Confirm => self.activate_hub_item(self.hub_cursor),
            InputAction::Cancel => self.screen = ScreenMode::Title,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn activate_hub_item(&mut self, idx: usize) {
        match (self.hub_category, idx) {
            (HubCategory::CareerWorld, 0) => self.open_career_world(),
            (HubCategory::CareerWorld, 1) => self.open_tutorial(ScreenMode::Hub),
            (HubCategory::CareerWorld, 2) => self.open_career_binder(ScreenMode::Hub),
            (HubCategory::CareerWorld, 3) => self.open_career_dossier(),
            (HubCategory::CareerWorld, 5) => self.open_draft(),
            (HubCategory::CareerWorld, 6) => self.open_exchange(ScreenMode::Hub),
            (HubCategory::CareerWorld, 7) => self.open_tournament(),
            (HubCategory::CareerWorld, 8) => self.open_chronicle(ScreenMode::Hub),
            (HubCategory::CareerWorld, _) => {
                if self.storage.has_career_save()
                    || (self.career.wins + self.career.losses + self.career.draws) > 0
                {
                    self.modal = ActiveModal::ConfirmResetCareer { cursor: 0 };
                } else {
                    self.reset_career_now();
                    self.open_career_world();
                }
            }
            (HubCategory::FreeAndQuick, 0) => {
                self.quick_cfg.mode = if self.external_engine_cmd.is_some() {
                    MatchMode::VsExternalTti
                } else {
                    MatchMode::VsAi(AiDifficulty::SeeD)
                };
                self.screen = ScreenMode::QuickSetup;
                self.setup_cursor = 0;
            }
            (HubCategory::FreeAndQuick, 1) => {
                self.quick_cfg.mode = MatchMode::Local2P;
                self.screen = ScreenMode::QuickSetup;
                self.setup_cursor = 0;
            }
            (HubCategory::FreeAndQuick, 2) => self.open_puzzles(ScreenMode::Hub),
            (HubCategory::FreeAndQuick, 3) => self.open_replays(ScreenMode::Hub),
            (HubCategory::FreeAndQuick, 5) => self.open_workshop(),
            (HubCategory::FreeAndQuick, _) => {
                self.deck_target_owner = Owner::Player;
                self.screen = ScreenMode::DeckBuilder;
            }
            (HubCategory::GalleryAndSettings, 0) => self.open_gallery(),
            (HubCategory::GalleryAndSettings, _) => self.open_settings(),
        }
    }

    pub(super) fn render_hub(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let glyphs = self.glyphs();
        let tab_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(tab_h + footer_h);

        let tab_rect = Rect::new(area.x, area.y, area.width, tab_h);
        let body = Rect::new(area.x, area.y + tab_h, area.width, body_h);
        let footer = Rect::new(area.x, area.y + tab_h + body_h, area.width, footer_h);

        // Top 3-category tab bar
        let tab_specs = [
            ButtonSpec::new(HubCategory::CareerWorld.label(self.locale), theme.accent),
            ButtonSpec::new(
                HubCategory::FreeAndQuick.label(self.locale),
                theme.player_blue,
            ),
            ButtonSpec::new(
                HubCategory::GalleryAndSettings.label(self.locale),
                theme.accent_alt,
            ),
        ];
        let active_tab = HubCategory::ALL
            .iter()
            .position(|&c| c == self.hub_category)
            .unwrap_or(0);
        self.hits.tab_rects = render_button_bar(
            frame,
            tab_rect,
            &tab_specs,
            active_tab,
            true,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        );

        // Left list + Right 3-part briefing
        let left_w = (body.width * 42 / 100).clamp(28, 48).min(body.width);
        let left = Rect::new(body.x, body.y, left_w, body.height);
        let right = Rect::new(
            body.x + left_w,
            body.y,
            body.width.saturating_sub(left_w),
            body.height,
        );

        let l_inner = render_ff8_panel(
            frame.buffer_mut(),
            left,
            Some(self.hub_category.label(self.locale)),
            true,
            theme,
        );
        let items: Vec<(String, &str)> = match self.hub_category {
            HubCategory::CareerWorld => vec![
                (
                    if self.storage.has_career_save()
                        || (self.career.wins + self.career.losses + self.career.draws) > 0
                    {
                        tr4(
                            self.locale,
                            "继续职业生涯 · 8 地区世界巡礼",
                            "繼續職業生涯 · 8 地區世界巡禮",
                            "Continue Career · 8-Region World Tour",
                            "キャリア続行 · 8地域世界巡礼",
                        )
                        .to_string()
                    } else {
                        tr4(
                            self.locale,
                            "开启职业生涯 · 8 地区世界巡礼",
                            "開啟職業生涯 · 8 地區世界巡禮",
                            "Start Career · 8-Region World Tour",
                            "キャリア開始 · 8地域世界巡礼",
                        )
                        .to_string()
                    },
                    tr4(
                        self.locale,
                        "从 7 张新手卡出发，挑战 8 大地区 70+ 原版 NPC、处理规则传播/废除、追踪卡牌女王与 CC Group，直至收齐 110 张卡！",
                        "從 7 張新手卡出發，挑戰 8 大地區 70+ 原版 NPC、處理規則傳播/廢除、追蹤卡牌女王與 CC Group，直至收齊 110 張卡！",
                        "Start from 7 starter cards, tour 8 regions & 70+ canonical NPCs, master rule spread/abolish, Queen of Cards & CC Group to collect all 110 cards!",
                        "初期7枚から8地域・70名以上のNPC・ルール伝播/廃除・カードクイーン＆CC団を制覇し全110枚コンプを目指せ！",
                    ),
                ),
                (
                    format!(
                        "{} ({}/{})",
                        tr4(
                            self.locale,
                            "巴拉姆学园 · 5 课规则教学",
                            "巴拉姆學園 · 5 課規則教學",
                            "Balamb Garden · 5-Lesson Tutorial",
                            "バラムガーデン · 全5課ルール講習"
                        ),
                        self.tutorial_progress.completed_count(),
                        ttt_core::TUTORIAL_LESSON_COUNT,
                    ),
                    tr4(
                        self.locale,
                        "手把手交互演练基本翻面、特殊规则、连锁与交易规则，毕业后一键直通职业生涯！",
                        "手把手互動演練基本翻面、特殊規則、連鎖與交易規則，畢業後一鍵直通職業生涯！",
                        "Hands-on guided lessons covering capture, special rules, combos & Trade with gentle coaching and graduation into Career.",
                        "基本翻し・特殊ルール・コンボ・トレードを実戦演習し、卒業後そのままキャリアへ！",
                    ),
                ),
                (
                    tr4(
                        self.locale,
                        "110 卡收藏册与生涯卡组展柜",
                        "110 卡收藏冊與生涯卡組展櫃",
                        "110-Card Collection Binder & Deck",
                        "110枚カード図鑑＆キャリア編成",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "Lv1–Lv10 十页签查看库存与稀有卡世界实时归属，32×40 原尺寸像素展柜，一键编入职业生涯 5 张出战卡组。",
                        "Lv1–Lv10 十頁籤查看庫存與稀有卡世界即時歸屬，32×40 原尺寸像素展櫃，一鍵編入職業生涯 5 張出戰卡組。",
                        "Browse Lv1-Lv10 tabs with live inventory & rare-card world locations, 32x40 Hero showcase, and direct 5-card Career deck editing.",
                        "Lv1〜10タブで所持数・レアカード所在・32×40高精細展示を確認し、キャリア出撃5枚を直接編成。",
                    ),
                ),
                (
                    tr4(
                        self.locale,
                        "生涯情报总览 (SeeD/女王/CC/试炼)",
                        "生涯情報總覽 (SeeD/女王/CC/試煉)",
                        "Career Dossier (SeeD/Queen/CC/Trials)",
                        "キャリア情報一覧 (SeeD/女王/CC/試練)",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "总览 SeeD 牌手等级与胜率、8 大地区实时规则总表、卡牌女王 5 卡创作任务、CC Group 8 人进度与 GF/Boss 试炼清单。",
                        "總覽 SeeD 牌手等級與勝率、8 大地區即時規則總表、卡牌女王 5 卡創作任務、CC Group 8 人進度與 GF/Boss 試煉清單。",
                        "Inspect SeeD rank, win rate, 8-region live rule matrix, Queen 5-card quest, CC Group 8-member chain & GF/Boss trials.",
                        "SeeDランク・勝率・8地域ルール表・クイーン5枚創作・CC団8人進捗・GF試練を一覧確認。",
                    ),
                ),
                (
                    tr4(
                        self.locale,
                        "新建职业生涯 (重置存档)",
                        "新建職業生涯 (重設存檔)",
                        "New Career (Reset Progress)",
                        "新規キャリア開始 (セーブ初期化)",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "将职业生涯重置为初始 7 张 Lv1 新手卡与原版 8 地区初始规则（已有存档时需二次确认）。",
                        "將職業生涯重設為初始 7 張 Lv1 新手卡與原版 8 地區初始規則（已有存檔時需二次確認）。",
                        "Reset Career to the canonical 7 Lv1 starter cards and initial 8-region rules (asks confirmation if a save exists).",
                        "初期7枚と原作初期8地域ルールへリセットします（既存データがある場合は確認表示）。",
                    ),
                ),
                (self.ui("menu.draft").to_string(), self.ui("draft.subtitle")),
                (
                    self.ui("menu.exchange").to_string(),
                    self.ui("exchange.protection_note"),
                ),
                (
                    self.ui("menu.tournament").to_owned(),
                    self.ui("tournament.subtitle"),
                ),
                (
                    self.ui("menu.chronicle").to_owned(),
                    self.ui("chronicle.tab_timeline"),
                ),
            ],
            HubCategory::FreeAndQuick => vec![
                (
                    tr4(
                        self.locale,
                        "人机快速对局 (AI / TTI)",
                        "人機快速對局 (AI / TTI)",
                        "Quick Match (AI / TTI)",
                        "クイック対戦 (AI / TTI)",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "自由定制 7 规则、8 地区预设、5 档 AI 或外部 TTI 引擎",
                        "自由自訂 7 規則、8 地區預設、5 檔 AI 或外部 TTI 引擎",
                        "Configure all 7 FFVIII rules, 8 regional presets, 5 AI tiers, or external TTI.",
                        "7ルール・8地域プリセット・5段階AI・外部TTI対応。",
                    ),
                ),
                (
                    tr4(
                        self.locale,
                        "本地热座双人 (Local 2P)",
                        "本地熱座雙人 (Local 2P)",
                        "Local 2P Hotseat",
                        "ローカル 2P 対戦",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "同机双人对战；暗牌局换手自动弹出防窥隐私幕布！",
                        "同機雙人對戰；暗牌局換手自動彈出防窺隱私幕布！",
                        "Pass-and-play 2P with automatic closed-hand privacy curtain on turn handoff.",
                        "1台で2人対戦。非オープン時は自動で手札隠し幕を表示。",
                    ),
                ),
                (
                    format!(
                        "{} (★{}/32)",
                        tr4(
                            self.locale,
                            "32 关官方残局谜题 (Puzzles)",
                            "32 關官方殘局謎題 (Puzzles)",
                            "32-Puzzle Endgame Hall",
                            "全32問 詰めパズル道場"
                        ),
                        self.puzzle_progress.solved_count(),
                    ),
                    tr4(
                        self.locale,
                        "32 关经确定性验证的 特殊规则、连锁及保卡 残局；内置分级提示、[R] 重置与 [C] 复制 TTPos！",
                        "32 關經確定性驗證的 特殊規則、連鎖及保卡 殘局；內建分級提示、[R] 重置與 [C] 複製 TTPos！",
                        "32 verified endgame puzzles covering special rules, combos and card preservation with tiered hints, reset & TTPos copy.",
                        "確定検証済の全32問！段階ヒント・即リセット・TTPosコピー対応。",
                    ),
                ),
                (
                    format!(
                        "{} ({})",
                        tr4(
                            self.locale,
                            "录像复盘与 Top-5 Multi-PV",
                            "錄像復盤與 Top-5 Multi-PV",
                            "Replay Archive & Multi-PV",
                            "リプレイ復盤・Multi-PV"
                        ),
                        self.storage.replay_count(),
                    ),
                    tr4(
                        self.locale,
                        "回放本地保存的对局录像（含多轮加赛 与交易明细），按 [T] 实时开启公平 Top-5 Multi-PV 分析与 WDL 胜率条！",
                        "回放本地保存的對局錄像（含多輪加賽 與交易明細），按 [T] 即時開啟公平 Top-5 Multi-PV 分析與 WDL 勝率條！",
                        "Step through archived replays (with extra rounds & Trade) and toggle [T] Top-5 fair Multi-PV analysis with WDL bars!",
                        "保存済リプレイをコマ送り再生（延長戦・トレード対応）。[T]で公平Top-5 Multi-PV＆WDL解析！",
                    ),
                ),
                (
                    tr4(
                        self.locale,
                        "110 卡自由构筑 (Free Deck)",
                        "110 卡自由構築 (Free Deck)",
                        "110-Card Free Deck Builder",
                        "110枚フリーデッキ編成",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "按 Lv1–Lv10 自由选用全部 110 张权威 FFVIII 卡牌用于快速对局与双人对战",
                        "按 Lv1–Lv10 自由選用全部 110 張權威 FFVIII 卡牌用於快速對局與雙人對戰",
                        "Browse all 110 canonical PS1 FFVIII cards by Lv1–10 for Quick Match / Local 2P.",
                        "全110枚の原作カードをLv1〜10で自由に編成。",
                    ),
                ),
                (
                    self.ui("menu.workshop").to_string(),
                    self.ui("workshop.subtitle"),
                ),
            ],
            HubCategory::GalleryAndSettings => vec![
                (
                    tr4(
                        self.locale,
                        "像素画廊与主题预览舞台",
                        "像素畫廊與主題預覽舞台",
                        "Sprite Gallery & Theme Preview",
                        "ドット画ギャラリー＆テーマ確認",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "检视 `.px v3` 32×40 / 16×20 资产、蓝红渐变实时合成与 Ctrl+R 热重载",
                        "檢視 `.px v3` 32×40 / 16×20 資產、藍紅漸層即時合成與 Ctrl+R 熱重載",
                        "Inspect .px v3 32x40/16x20 art, PS1 POLY_G4 Blue/Red gradients & Ctrl+R reload.",
                        ".px v3 アセット、PS1赤青グラデーション合成、Ctrl+R再読込を確認。",
                    ),
                ),
                (
                    tr4(
                        self.locale,
                        "系统设置 (主题/语言/动画/手柄)",
                        "系統設定 (主題/語言/動畫/手把)",
                        "System Settings",
                        "システム設定",
                    )
                    .to_string(),
                    tr4(
                        self.locale,
                        "切换 7 套主题、4 种语言、动画速度、规则档案、手柄图标与重置职业生涯",
                        "切換 7 套主題、4 種語言、動畫速度、規則檔案、手把圖示與重設職業生涯",
                        "Configure 7 themes, 4 locales, animation speed, rule profile, gamepad & Career reset.",
                        "7テーマ・4言語・演出速度・ルール準拠・コントローラ・初期化設定。",
                    ),
                ),
            ],
        };

        let buf = frame.buffer_mut();
        let hub_row_step: u16 = if l_inner.height > (items.len() as u16) * 2 {
            2
        } else {
            1
        };
        for (idx, (title, _)) in items.iter().enumerate() {
            let y = l_inner.y + u16::from(hub_row_step > 1) + (idx as u16) * hub_row_step;
            if y >= l_inner.y + l_inner.height {
                break;
            }
            let r = Rect::new(l_inner.x, y, l_inner.width, 1);
            self.hits.list_rows.push(r);
            let sel = idx == self.hub_cursor;
            let bg = if sel { theme.select_bg } else { theme.panel_bg };
            let st = if sel {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text).bg(bg)
            };
            for x in r.x..(r.x + r.width) {
                buf[(x, y)].set_symbol(" ").set_style(st);
            }
            let ptr = if sel { "☞ " } else { "   " };
            buf.set_string(
                r.x,
                y,
                truncate_ellipsis(&format!("{ptr}{title}"), r.width as usize),
                st,
            );
        }

        // Right 3-section briefing panel
        let r_inner = render_ff8_panel(
            buf,
            right,
            Some(tr4(
                self.locale,
                "模式简报",
                "模式簡報",
                "Mode Briefing",
                "モード概要",
            )),
            false,
            theme,
        );
        if let Some((title, desc)) = items.get(self.hub_cursor) {
            let mut cy = r_inner.y + 1;
            buf.set_string(
                r_inner.x + 1,
                cy,
                truncate_ellipsis(title, r_inner.width.saturating_sub(2) as usize),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
            cy += 2;
            for chunk in wrap_text(desc, r_inner.width.saturating_sub(2) as usize) {
                if cy >= r_inner.y + r_inner.height {
                    break;
                }
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    chunk,
                    Style::default().fg(theme.text).bg(theme.panel_bg),
                );
                cy += 1;
            }
            cy += 2;
            if cy + 3 < r_inner.y + r_inner.height {
                let cur_rules = format!(
                    "{}: {}",
                    tr4(
                        self.locale,
                        "当前预设规则",
                        "目前預設規則",
                        "Active Rules",
                        "現在ルール"
                    ),
                    format_rules_summary(self.quick_cfg.rules, self.locale),
                );
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(&cur_rules, r_inner.width.saturating_sub(2) as usize),
                    Style::default().fg(theme.accent_alt).bg(theme.panel_bg_alt),
                );
                let cur_prof = format!(
                    "{}: {} · {}",
                    tr4(
                        self.locale,
                        "档案与交易",
                        "檔案與交易",
                        "Profile & Trade",
                        "準拠＆トレード"
                    ),
                    profile_label(self.quick_cfg.profile, self.locale),
                    trade_rule_label(self.quick_cfg.trade_rule, self.locale),
                );
                buf.set_string(
                    r_inner.x + 1,
                    cy + 1,
                    truncate_ellipsis(&cur_prof, r_inner.width.saturating_sub(2) as usize),
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                );
            }
        }
        if let Some(ref toast) = self.status_toast
            && r_inner.height >= 2
        {
            let ty = r_inner.y + r_inner.height - 1;
            buf.set_string(
                r_inner.x + 1,
                ty,
                truncate_ellipsis(toast, r_inner.width.saturating_sub(2) as usize),
                Style::default().fg(theme.warning).bg(theme.panel_bg_alt),
            );
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 进入",
                    "[Enter] 進入",
                    "[Enter] Open",
                    "[Enter] 決定",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[←/→] 切页签",
                    "[←/→] 切頁籤",
                    "[←/→] Category",
                    "[←/→] タブ切替",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 返回标题",
                    "[Esc] 返回標題",
                    "[Esc] Title",
                    "[Esc] タイトルへ",
                ),
                theme.border,
            ),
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
            &glyphs,
        );
    }

    // -----------------------------------------------------------------------
    // 3. Quick Match & Local 2P Setup (Left Config List + Right Briefing)
    // -----------------------------------------------------------------------

    pub(super) fn handle_setup_action(&mut self, action: InputAction) {
        match action {
            InputAction::MoveUp => {
                self.setup_cursor = step_prev(self.setup_cursor, SETUP_ROW_COUNT)
            }
            InputAction::MoveDown => {
                self.setup_cursor = step_next(self.setup_cursor, SETUP_ROW_COUNT)
            }
            InputAction::MoveLeft => self.adjust_setup_row(self.setup_cursor, false),
            InputAction::MoveRight => self.adjust_setup_row(self.setup_cursor, true),
            InputAction::Confirm => {
                if self.setup_cursor == SETUP_ROW_COUNT - 1 {
                    self.start_quick_match();
                } else {
                    self.adjust_setup_row(self.setup_cursor, true);
                }
            }
            InputAction::InspectBoard => {
                self.deck_target_owner = Owner::Player;
                self.screen = ScreenMode::DeckBuilder;
            }
            InputAction::Cancel => self.screen = ScreenMode::Hub,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn adjust_setup_row(&mut self, row: usize, forward: bool) {
        match row {
            // Row 0: Opponent / Mode (5 AI tiers, External TTI if configured, Local 2P)
            0 => {
                let mut modes: Vec<MatchMode> =
                    AiDifficulty::ALL.into_iter().map(MatchMode::VsAi).collect();
                if self.external_engine_cmd.is_some() {
                    modes.push(MatchMode::VsExternalTti);
                }
                modes.push(MatchMode::Local2P);
                let cur = modes
                    .iter()
                    .position(|&m| m == self.quick_cfg.mode)
                    .unwrap_or(0);
                let next = if forward {
                    step_next(cur, modes.len())
                } else {
                    step_prev(cur, modes.len())
                };
                self.quick_cfg.mode = modes[next];
            }
            // Row 1: 8-Region Rule Preset
            1 => {
                let cur = self.quick_cfg.region_preset_idx.unwrap_or(0);
                let next = if forward {
                    step_next(cur, REGION_PRESETS.len())
                } else {
                    step_prev(cur, REGION_PRESETS.len())
                };
                let Some(preset) = REGION_PRESETS.get(next) else {
                    return;
                };
                self.quick_cfg.region_preset_idx = Some(next);
                self.quick_cfg.rules = preset.rules;
                self.quick_cfg.trade_rule = preset.trade_rule;
            }
            // Rows 2..=8: Toggle all 7 rules individually
            2..=8 => {
                let flag = ALL_RULE_FLAGS[row - 2];
                if self.quick_cfg.rules.has(flag) {
                    self.quick_cfg.rules = self.quick_cfg.rules.without(flag);
                } else {
                    self.quick_cfg.rules = self.quick_cfg.rules.with(flag);
                }
                self.quick_cfg.region_preset_idx = None;
            }
            // Row 9: Trade Rule
            9 => {
                let cur = ALL_TRADE_RULES
                    .iter()
                    .position(|&r| r == self.quick_cfg.trade_rule)
                    .unwrap_or(1);
                let next = if forward {
                    step_next(cur, ALL_TRADE_RULES.len())
                } else {
                    step_prev(cur, ALL_TRADE_RULES.len())
                };
                self.quick_cfg.trade_rule = ALL_TRADE_RULES[next];
            }
            // Row 10: Rule Profile (Ps1Canonical / ModernStrict) & Deck Mode
            10 => {
                self.quick_cfg.profile = match self.quick_cfg.profile {
                    RuleProfile::Ps1Canonical => RuleProfile::ModernStrict,
                    RuleProfile::ModernStrict => RuleProfile::Ps1Canonical,
                };
            }
            // Row 11: Start Match!
            _ => {
                self.start_quick_match();
            }
        }
    }

    pub(super) fn render_quick_setup(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let footer_h = 3u16;
        let body = Rect::new(
            area.x,
            area.y,
            area.width,
            area.height.saturating_sub(footer_h),
        );
        let footer = Rect::new(area.x, area.y + body.height, area.width, footer_h);

        let left_w = (body.width * 54 / 100).clamp(40, 62).min(body.width);
        let left = Rect::new(body.x, body.y, left_w, body.height);
        let right = Rect::new(
            body.x + left_w,
            body.y,
            body.width.saturating_sub(left_w),
            body.height,
        );

        let l_inner = render_ff8_panel(
            frame.buffer_mut(),
            left,
            Some(tr4(
                self.locale,
                "对局配置 (↑↓选择 · ←→/Enter调整)",
                "對局配置 (↑↓選擇 · ←→/Enter調整)",
                "Match Setup (Up/Dn · Lt/Rt/Enter)",
                "対戦設定 (↑↓選択 · ←→/Enter変更)",
            )),
            true,
            theme,
        );

        let mode_val = match self.quick_cfg.mode {
            MatchMode::VsAi(diff) => difficulty_label(diff, self.locale).to_string(),
            MatchMode::VsExternalTti => format!(
                "TTI External ({})",
                self.external_engine_cmd.as_deref().unwrap_or("none")
            ),
            MatchMode::Local2P => tr4(
                self.locale,
                "本地热座双人 (Local 2P)",
                "本地熱座雙人 (Local 2P)",
                "Local 2P Hotseat",
                "ローカル 2P 対戦",
            )
            .to_string(),
        };
        let preset_val = match self.quick_cfg.region_preset_idx {
            Some(idx) => match REGION_PRESETS.get(idx) {
                Some(preset) => self.data.region_name(preset.id, self.locale).to_string(),
                None => tr4(self.locale, "自定义", "自訂", "Custom", "カスタム").to_string(),
            },
            None => tr4(
                self.locale,
                "自定义 Custom",
                "自訂 Custom",
                "Custom",
                "カスタム",
            )
            .to_string(),
        };

        let mut rows: Vec<(String, String, bool)> = Vec::with_capacity(SETUP_ROW_COUNT);
        rows.push((
            tr4(
                self.locale,
                "对战模式",
                "對戰模式",
                "Match Mode",
                "対戦モード",
            )
            .into(),
            mode_val,
            false,
        ));
        rows.push((
            tr4(
                self.locale,
                "地区规则预设",
                "地區規則預設",
                "Region Preset",
                "地域プリセット",
            )
            .into(),
            preset_val,
            false,
        ));
        for flag in ALL_RULE_FLAGS {
            let on = self.quick_cfg.rules.has(flag);
            rows.push((
                rule_flag_label(flag, self.locale).into(),
                if on { "[ON]".into() } else { "[OFF]".into() },
                on,
            ));
        }
        rows.push((
            tr4(
                self.locale,
                "交易规则",
                "交易規則",
                "Trade Rule",
                "トレード規約",
            )
            .into(),
            trade_rule_label(self.quick_cfg.trade_rule, self.locale).into(),
            false,
        ));
        rows.push((
            tr4(
                self.locale,
                "规则档案",
                "規則檔案",
                "Rule Profile",
                "ルール準拠",
            )
            .into(),
            profile_label(self.quick_cfg.profile, self.locale).into(),
            false,
        ));
        rows.push((
            tr4(
                self.locale,
                "★ 立即开始对局！",
                "★ 立即開始對局！",
                "★ START MATCH!",
                "★ 対戦開始！",
            )
            .into(),
            if self.quick_cfg.rules.has(RuleFlags::RANDOM) {
                tr4(
                    self.locale,
                    "(随机发牌)",
                    "(隨機發牌)",
                    "(Random Deal)",
                    "(ランダム)",
                )
                .into()
            } else {
                tr4(
                    self.locale,
                    "(按 Enter 出战)",
                    "(按 Enter 出戰)",
                    "(Press Enter)",
                    "(Enterで開始)",
                )
                .into()
            },
            true,
        ));

        let buf = frame.buffer_mut();
        for (idx, (k, v, highlight_on)) in rows.iter().enumerate() {
            let y = l_inner.y + idx as u16;
            if y >= l_inner.y + l_inner.height {
                break;
            }
            let r = Rect::new(l_inner.x, y, l_inner.width, 1);
            self.hits.list_rows.push(r);
            let sel = idx == self.setup_cursor;
            let bg = if sel {
                theme.select_bg
            } else if y < left.y + left.height / 2 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            let st = if sel {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            } else if *highlight_on {
                Style::default().fg(theme.accent).bg(bg)
            } else {
                Style::default().fg(theme.text).bg(bg)
            };
            for x in r.x..(r.x + r.width) {
                buf[(x, y)].set_symbol(" ").set_style(st);
            }
            let ptr = if sel { "☞ " } else { "  " };
            let line = format!("{ptr}{k}: {v}");
            buf.set_string(r.x, y, truncate_ellipsis(&line, r.width as usize), st);
        }

        // Right briefing: Active Player 5-card hand + Deal mode + Rules summary
        let r_inner = render_ff8_panel(
            buf,
            right,
            Some(tr4(
                self.locale,
                "当前卡组与说明",
                "目前卡組與說明",
                "Active Deck & Summary",
                "使用デッキ・概要",
            )),
            false,
            theme,
        );
        let mut cy = r_inner.y;
        let deck_hdr = match self.quick_cfg.deck_mode {
            DeckDealMode::Custom5 => tr4(
                self.locale,
                "发牌方式: 自选 5 张卡 ([Tab/I] 编组)",
                "發牌方式: 自選 5 張卡 ([Tab/I] 編組)",
                "Deck: Custom 5 ([Tab/I] Edit Deck)",
                "デッキ: 任意5枚 ([Tab/I] 編成)",
            ),
            DeckDealMode::BalancedRandom => tr4(
                self.locale,
                "发牌方式: 均衡随机 5 张",
                "發牌方式: 均衡隨機 5 張",
                "Deck: Balanced Random 5",
                "デッキ: バランスランダム",
            ),
        };
        buf.set_string(
            r_inner.x,
            cy,
            truncate_ellipsis(deck_hdr, r_inner.width as usize),
            Style::default()
                .fg(theme.accent)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
        cy += 2;

        if self.quick_cfg.rules.has(RuleFlags::RANDOM) {
            let note = tr4(
                self.locale,
                "※ {rule} 规则已开启：开局将自动随机抽牌并跳过手动选卡。",
                "※ {rule} 規則已開啟：開局將自動隨機抽牌並跳過手動選卡。",
                "* {rule} rule active: hands will be dealt automatically.",
                "※ {rule}有効：開始時に自動配牌されます。",
            );
            let note = note.replace("{rule}", rule_flag_label(RuleFlags::RANDOM, self.locale));
            for line in wrap_text(&note, r_inner.width as usize) {
                if cy >= r_inner.y + r_inner.height {
                    break;
                }
                buf.set_string(
                    r_inner.x,
                    cy,
                    line,
                    Style::default().fg(theme.warning).bg(theme.panel_bg),
                );
                cy += 1;
            }
        } else {
            for (slot, &cid) in self.quick_cfg.player_deck.iter().enumerate() {
                if cy >= r_inner.y + r_inner.height {
                    break;
                }
                let c = self.data.card(cid);
                let line = format!(
                    " {}. #{:03} {} (Lv{} {}-{}-{}-{})",
                    slot + 1,
                    c.id,
                    self.data.card_name(cid, self.locale),
                    c.level,
                    format_rank(c.ranks.up),
                    format_rank(c.ranks.right),
                    format_rank(c.ranks.down),
                    format_rank(c.ranks.left),
                );
                buf.set_string(
                    r_inner.x,
                    cy,
                    truncate_ellipsis(&line, r_inner.width as usize),
                    Style::default().fg(theme.text).bg(theme.panel_bg),
                );
                cy += 1;
            }
        }

        if self.quick_cfg.mode == MatchMode::Local2P && cy + 2 < r_inner.y + r_inner.height {
            cy += 1;
            let p2_note = tr4(
                self.locale,
                "热座双人提示：若关闭 {rule}，每回合换手自动弹出防窥隐私幕布。",
                "熱座雙人提示：若關閉 {rule}，每回合換手自動彈出防窺隱私幕布。",
                "Local 2P: When {rule} is OFF, a privacy curtain hides hands between turns.",
                "ローカル2P：{rule}OFF時、ターン交代で自動目隠し幕を表示。",
            );
            let p2_note = p2_note.replace("{rule}", rule_flag_label(RuleFlags::OPEN, self.locale));
            for line in wrap_text(&p2_note, r_inner.width as usize) {
                if cy >= r_inner.y + r_inner.height {
                    break;
                }
                buf.set_string(
                    r_inner.x,
                    cy,
                    line,
                    Style::default().fg(theme.accent_alt).bg(theme.panel_bg_alt),
                );
                cy += 1;
            }
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 开始对局",
                    "[Enter] 開始對局",
                    "[Enter] Start Match",
                    "[Enter] 対戦開始",
                ),
                theme.positive,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[I] 编组卡组",
                    "[I] 編組卡組",
                    "[I] Edit Deck",
                    "[I] デッキ編成",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "随机重抽卡组",
                    "隨機重抽卡組",
                    "Randomize Hand",
                    "ランダム編成",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 返回大厅",
                    "[Esc] 返回大廳",
                    "[Esc] Back to Hub",
                    "[Esc] 戻る",
                ),
                theme.border,
            ),
        ];
        self.hits.button_rects = render_button_bar(
            frame,
            footer,
            &specs,
            self.setup_button_cursor,
            false,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        );
    }

    pub(super) fn activate_setup_footer_button(&mut self, idx: usize) {
        match idx {
            0 => self.start_quick_match(),
            1 => {
                self.deck_target_owner = Owner::Player;
                self.screen = ScreenMode::DeckBuilder;
            }
            2 => {
                self.match_seed_counter = self.match_seed_counter.wrapping_add(17);
                self.quick_cfg.player_deck =
                    self.data.draw_tier_hand(1, 10, self.match_seed_counter);
                self.push_toast(tr4(
                    self.locale,
                    "已从 110 张卡池随机抽取 5 张新卡组",
                    "已從 110 張卡池隨機抽取 5 張新卡組",
                    "Randomized 5-card hand from 110-card catalog",
                    "全110枚から5枚をランダム編成しました",
                ));
            }
            _ => self.screen = ScreenMode::Hub,
        }
    }

    // -----------------------------------------------------------------------
    // 4. 110-Card Deck Builder (Lv1..=10 Filter + Hero Preview + 5-Slot Hand)
    // -----------------------------------------------------------------------

    pub(super) fn cards_in_current_level(&self) -> Vec<CardId> {
        self.data
            .catalog
            .cards()
            .iter()
            .filter(|c| c.level == self.deck_level_tab)
            .map(|c| c.id)
            .collect()
    }

    pub(super) fn handle_deck_builder_action(&mut self, action: InputAction) {
        let level_cards = self.cards_in_current_level();
        let count = level_cards.len().max(1);
        match action {
            InputAction::PrevTab | InputAction::MoveLeft => {
                self.deck_level_tab = if self.deck_level_tab <= 1 {
                    10
                } else {
                    self.deck_level_tab - 1
                };
                self.deck_card_cursor = 0;
            }
            InputAction::NextTab | InputAction::MoveRight => {
                self.deck_level_tab = if self.deck_level_tab >= 10 {
                    1
                } else {
                    self.deck_level_tab + 1
                };
                self.deck_card_cursor = 0;
            }
            InputAction::MoveUp => self.deck_card_cursor = step_prev(self.deck_card_cursor, count),
            InputAction::MoveDown => {
                self.deck_card_cursor = step_next(self.deck_card_cursor, count)
            }
            InputAction::SelectSlot(slot) if slot < 5 => {
                self.deck_slot_cursor = slot;
            }
            InputAction::Confirm => {
                if let Some(&cid) = level_cards.get(self.deck_card_cursor) {
                    let slot = self.deck_slot_cursor % 5;
                    let deck = match self.deck_target_owner {
                        Owner::Player => &mut self.quick_cfg.player_deck,
                        Owner::Opponent => &mut self.quick_cfg.opponent_deck,
                    };
                    deck[slot] = cid;
                    self.deck_slot_cursor = (self.deck_slot_cursor + 1) % 5;
                    self.push_toast(format!(
                        "{} #{} {}",
                        tr4(
                            self.locale,
                            &format!("槽位 {} ←", slot + 1),
                            &format!("槽位 {} ←", slot + 1),
                            &format!("Slot {} ←", slot + 1),
                            &format!("スロット {} ←", slot + 1),
                        ),
                        cid,
                        self.data.card_name(cid, self.locale)
                    ));
                }
            }
            InputAction::InspectBoard => {
                self.deck_target_owner = self.deck_target_owner.flip();
            }
            InputAction::Cancel => self.screen = ScreenMode::QuickSetup,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn render_deck_builder(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let header_h = 3u16;
        let footer_h = 3u16;
        let body = Rect::new(
            area.x,
            area.y + header_h,
            area.width,
            area.height.saturating_sub(header_h + footer_h),
        );
        let header = Rect::new(area.x, area.y, area.width, header_h);
        let footer = Rect::new(
            area.x,
            area.y + header_h + body.height,
            area.width,
            footer_h,
        );

        let who = match self.deck_target_owner {
            Owner::Player => tr4(
                self.locale,
                "蓝方 (Player)",
                "藍方 (Player)",
                "Blue (Player)",
                "青 (プレイヤー)",
            ),
            Owner::Opponent => tr4(
                self.locale,
                "红方 (P2/对手)",
                "紅方 (P2/對手)",
                "Red (P2/Opp)",
                "赤 (2P/相手)",
            ),
        };
        let level_cards = self.cards_in_current_level();
        let total_cards = self.data.catalog.cards().len();
        let card_pos = if level_cards.is_empty() {
            0
        } else {
            (self.deck_card_cursor % level_cards.len()) + 1
        };
        let hdr_title = format!(
            "{} · {} · Lv {} ({}/{})",
            tr4(
                self.locale,
                "110 卡组构筑",
                "110 卡組構築",
                "110-Card Deck Builder",
                "110枚デッキ編成"
            ),
            who,
            self.deck_level_tab,
            card_pos,
            total_cards
        );
        let h_inner = render_ff8_panel(frame.buffer_mut(), header, Some(&hdr_title), true, theme);
        {
            let buf = frame.buffer_mut();
            let mut tabs_line = String::new();
            for lv in 1..=10u8 {
                if lv == self.deck_level_tab {
                    tabs_line.push_str(&format!(" [[Lv{lv}]] "));
                } else {
                    tabs_line.push_str(&format!(" Lv{lv} "));
                }
            }
            draw_centered_text(
                buf,
                h_inner,
                h_inner.y,
                &tabs_line,
                Style::default().fg(theme.accent).bg(theme.panel_bg),
            );
        }

        let left_w = (body.width * 52 / 100).clamp(36, 56).min(body.width);
        let left = Rect::new(body.x, body.y, left_w, body.height);
        let right = Rect::new(
            body.x + left_w,
            body.y,
            body.width.saturating_sub(left_w),
            body.height,
        );

        let l_inner = render_ff8_panel(
            frame.buffer_mut(),
            left,
            Some(tr4(
                self.locale,
                "←→ 切换等级 · ↑↓ 选卡 · Enter 编入槽位",
                "←→ 切換等級 · ↑↓ 選卡 · Enter 編入槽位",
                "Lt/Rt Level · Up/Dn Card · Enter Equip",
                "←→ Lv切替 · ↑↓ 選択 · Enter 編成",
            )),
            true,
            theme,
        );
        let buf = frame.buffer_mut();
        for (idx, &cid) in level_cards.iter().enumerate() {
            let y = l_inner.y + idx as u16;
            if y >= l_inner.y + l_inner.height {
                break;
            }
            let r = Rect::new(l_inner.x, y, l_inner.width, 1);
            self.hits.list_rows.push(r);
            let sel = idx == self.deck_card_cursor;
            let bg = if sel { theme.select_bg } else { theme.panel_bg };
            let st = if sel {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text).bg(bg)
            };
            for x in r.x..(r.x + r.width) {
                buf[(x, y)].set_symbol(" ").set_style(st);
            }
            let card = self.data.card(cid);
            let ptr = if sel { "☞" } else { " " };
            let rare = if card.is_rare_singleton { "★" } else { " " };
            let line = format!(
                "{ptr}{rare}#{:03} {:<16} {}-{}-{}-{} {}",
                card.id,
                self.data.card_name(cid, self.locale),
                format_rank(card.ranks.up),
                format_rank(card.ranks.right),
                format_rank(card.ranks.down),
                format_rank(card.ranks.left),
                element_name(card.element, self.locale),
            );
            buf.set_string(r.x, y, truncate_ellipsis(&line, r.width as usize), st);
        }

        // Right: Active card portrait + 5-slot active hand preview
        let r_inner = render_ff8_panel(
            buf,
            right,
            Some(tr4(
                self.locale,
                "卡面预览与 5 槽手牌",
                "卡面預覽與 5 槽手牌",
                "Preview & 5-Slot Hand",
                "プレビュー＆5枚手札",
            )),
            false,
            theme,
        );
        if let Some(&cid) = level_cards.get(self.deck_card_cursor) {
            let card = self.data.card(cid);
            let name = self.data.card_name(cid, self.locale);
            let backdrop = CardBackdrop::from_owner(self.deck_target_owner);
            let overlay = CardCornerOverlay::new(
                [
                    card.ranks.up,
                    card.ranks.right,
                    card.ranks.down,
                    card.ranks.left,
                ],
                card.element,
                0,
                Some(self.deck_target_owner),
            );
            let ph = r_inner.height.saturating_sub(8).clamp(6, 20);
            let pw = if ph >= 18 && r_inner.width >= 32 {
                32
            } else {
                r_inner.width.min(18)
            };
            let px = r_inner.x + r_inner.width.saturating_sub(pw) / 2;
            let prect = Rect::new(px, r_inner.y, pw, ph);
            let grid = self
                .sprites
                .get_by_id(cid)
                .or_else(|| self.sprites.get_by_slug(&card.slug))
                .and_then(|s| if ph >= 16 { s.detail() } else { s.board() });
            if self.graphics_mode == GraphicsMode::Halfblock && grid.is_some() {
                render_card_surface(
                    buf,
                    prect,
                    grid,
                    backdrop,
                    Some(&overlay),
                    Some(name),
                    theme,
                    GraphicsMode::Halfblock,
                );
            } else {
                render_unicode_card_face(buf, prect, name, backdrop, &overlay, theme);
            }

            // 5 active slots below portrait
            let slots_y = r_inner.y + ph + 1;
            let deck = match self.deck_target_owner {
                Owner::Player => self.quick_cfg.player_deck,
                Owner::Opponent => self.quick_cfg.opponent_deck,
            };
            for (s, &scid) in deck.iter().enumerate() {
                let y = slots_y + s as u16;
                if y >= r_inner.y + r_inner.height {
                    break;
                }
                let is_cur = s == self.deck_slot_cursor;
                let line = format!(
                    "{} [{}] #{:03} {} (Lv{})",
                    if is_cur { "▸" } else { " " },
                    s + 1,
                    scid,
                    self.data.card_name(scid, self.locale),
                    self.data.card(scid).level,
                );
                buf.set_string(
                    r_inner.x,
                    y,
                    truncate_ellipsis(&line, r_inner.width as usize),
                    Style::default()
                        .fg(if is_cur {
                            theme.accent
                        } else {
                            theme.text_muted
                        })
                        .bg(theme.panel_bg_alt),
                );
            }
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 编入槽位",
                    "[Enter] 編入槽位",
                    "[Enter] Equip Card",
                    "[Enter] 編成",
                ),
                theme.positive,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[I] 切换蓝/红方",
                    "[I] 切換藍/紅方",
                    "[I] Switch Side",
                    "[I] 青/赤切替",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 完成返回",
                    "[Esc] 完成返回",
                    "[Esc] Done",
                    "[Esc] 完了",
                ),
                theme.accent,
            ),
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
            &glyphs,
        );
    }

    // -----------------------------------------------------------------------
    // 5. System Settings (7 Themes, 4 Locales, Anim Speed, RuleProfile, Gamepad)
    // -----------------------------------------------------------------------

    pub(super) fn handle_settings_action(&mut self, action: InputAction) {
        match action {
            InputAction::MoveUp => {
                self.settings_cursor = step_prev(self.settings_cursor, SETTINGS_ROW_COUNT)
            }
            InputAction::MoveDown => {
                self.settings_cursor = step_next(self.settings_cursor, SETTINGS_ROW_COUNT)
            }
            InputAction::MoveLeft => self.adjust_settings_row(self.settings_cursor, false),
            InputAction::MoveRight | InputAction::Confirm => {
                self.adjust_settings_row(self.settings_cursor, true)
            }
            InputAction::Cancel => self.screen = self.prev_screen_before_settings,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn adjust_settings_row(&mut self, row: usize, forward: bool) {
        match row {
            0 => {
                self.theme_id = if forward {
                    self.theme_id.next()
                } else {
                    self.theme_id.prev()
                };
                self.gallery_stage.theme_id = self.theme_id;
                self.save_settings_quietly();
            }
            1 => {
                self.locale = if forward {
                    self.locale.next()
                } else {
                    self.locale.next().next().next()
                };
                self.gallery_stage.locale = self.locale;
                self.save_settings_quietly();
            }
            2 => {
                self.controls.anim_speed = if forward {
                    self.controls.anim_speed.next()
                } else {
                    self.controls.anim_speed.prev()
                };
                self.save_settings_quietly();
            }
            3 => {
                self.graphics_mode = self.graphics_mode.toggle();
                self.gallery_stage.graphics_mode = self.graphics_mode;
                self.save_settings_quietly();
            }
            4 => {
                self.default_profile = match self.default_profile {
                    RuleProfile::Ps1Canonical => RuleProfile::ModernStrict,
                    RuleProfile::ModernStrict => RuleProfile::Ps1Canonical,
                };
                self.quick_cfg.profile = self.default_profile;
                self.save_settings_quietly();
            }
            5 => {
                self.controls.prompt_style = self.controls.prompt_style.next();
                self.save_settings_quietly();
            }
            6 => {
                self.controls.swap_confirm_cancel = !self.controls.swap_confirm_cancel;
                self.save_settings_quietly();
            }
            7 => {
                self.ai_threads = self.ai_threads.step(forward);
                self.save_settings_quietly();
            }
            8 => self.cycle_equipped_back(forward),
            9 => {
                self.set_original_art_only(!self.original_art_only);
                self.save_settings_quietly();
            }
            _ => {
                self.modal = ActiveModal::ConfirmResetCareer { cursor: 0 };
            }
        }
    }

    pub(super) fn render_settings(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let glyphs = self.glyphs();
        let footer_h = 3u16;
        let body = Rect::new(
            area.x,
            area.y,
            area.width,
            area.height.saturating_sub(footer_h),
        );
        let footer = Rect::new(area.x, area.y + body.height, area.width, footer_h);

        let inner = render_ff8_panel(
            frame.buffer_mut(),
            body,
            Some(tr4(
                self.locale,
                "系统设置 · System Settings (↑↓选择 · ←→/Enter切换)",
                "系統設定 · System Settings (↑↓選擇 · ←→/Enter切換)",
                "System Settings (Up/Dn · Lt/Rt/Enter)",
                "システム設定 (↑↓選択 · ←→/Enter変更)",
            )),
            true,
            theme,
        );

        let rows = [
            (
                tr4(
                    self.locale,
                    "终端视觉主题 (7 套)",
                    "終端視覺主題 (7 套)",
                    "Terminal Theme (7)",
                    "テーマ (全7種)",
                ),
                self.theme_id.label(self.locale).to_string(),
            ),
            (
                tr4(
                    self.locale,
                    "界面语言 (4 语)",
                    "介面語言 (4 語)",
                    "Language (4)",
                    "表示言語 (4言語)",
                ),
                self.locale.display_name().to_string(),
            ),
            (
                tr4(
                    self.locale,
                    "翻面与演出速度",
                    "翻面與演出速度",
                    "Animation Speed",
                    "アニメーション速度",
                ),
                self.controls.anim_speed.label(self.locale).to_string(),
            ),
            (
                tr4(
                    self.locale,
                    "卡面渲染模式",
                    "卡面渲染模式",
                    "Graphics Mode",
                    "描画モード",
                ),
                self.graphics_mode.label(self.locale).to_string(),
            ),
            (
                tr4(
                    self.locale,
                    "默认规则档案",
                    "預設規則檔案",
                    "Default Rule Profile",
                    "標準ルール準拠",
                ),
                profile_label(self.default_profile, self.locale).to_string(),
            ),
            (
                tr4(
                    self.locale,
                    "手柄提示风格",
                    "手把提示風格",
                    "Gamepad Prompt Style",
                    "パッド表記スタイル",
                ),
                self.controls.prompt_style.label(self.locale).to_string(),
            ),
            (
                tr4(
                    self.locale,
                    "手柄确认/取消反转",
                    "手把確認/取消反轉",
                    "Swap Gamepad Confirm/Cancel",
                    "決定/キャンセル反転",
                ),
                if self.controls.swap_confirm_cancel {
                    "ON".to_string()
                } else {
                    "OFF".to_string()
                },
            ),
            (
                self.ui("settings.ai_threads"),
                self.ai_threads.label().to_owned(),
            ),
            (
                self.ui("gallery.card_back"),
                self.card_back_name(&self.career.exchange.equipped_card_back)
                    .to_string(),
            ),
            (
                self.ui("settings.art_mode"),
                self.ui(if self.sprites.original_art_active() {
                    "settings.art_mode_original"
                } else {
                    "settings.art_mode_standard"
                })
                .to_owned(),
            ),
            (
                tr4(
                    self.locale,
                    "重置职业生涯存档",
                    "重設職業生涯存檔",
                    "Reset Career Save",
                    "キャリアデータ初期化",
                ),
                format!(
                    "{} ({}/110)",
                    tr4(
                        self.locale,
                        "按 Enter 确认重置",
                        "按 Enter 確認重設",
                        "Press Enter to Reset",
                        "Enterで初期化"
                    ),
                    self.career.unique_owned_cards()
                ),
            ),
        ];

        let buf = frame.buffer_mut();
        let row_step: u16 = if inner.height >= SETTINGS_ROW_COUNT as u16 * 2 + 2 {
            2
        } else {
            1
        };
        let start_y = if row_step == 2 { inner.y + 1 } else { inner.y };
        for (idx, (k, v)) in rows.iter().enumerate() {
            let y = start_y + (idx as u16) * row_step;
            if y >= inner.y + inner.height {
                break;
            }
            let r = Rect::new(
                inner.x + 2,
                y,
                inner
                    .width
                    .saturating_sub(if y < inner.y + 11 { 23 } else { 4 }),
                1,
            );
            self.hits.list_rows.push(r);
            let sel = idx == self.settings_cursor;
            let bg = if sel { theme.select_bg } else { theme.panel_bg };
            let st = if sel {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            } else if idx == SETTINGS_ROW_COUNT - 1 {
                Style::default().fg(theme.warning).bg(bg)
            } else {
                Style::default().fg(theme.text).bg(bg)
            };
            for x in r.x..(r.x + r.width) {
                buf[(x, y)].set_symbol(" ").set_style(st);
            }
            let ptr = if sel { "☞ " } else { "  " };
            let line = if idx == SETTINGS_ROW_COUNT - 1 {
                format!("{ptr}{k} :  [ {v} ]")
            } else {
                format!("{ptr}{k} :  ◀ {v} ▶")
            };
            buf.set_string(r.x, y, truncate_ellipsis(&line, r.width as usize), st);
        }

        let preview = Rect::new(
            inner.right().saturating_sub(19),
            inner.y,
            18,
            inner.height.min(11),
        );
        self.render_card_back(
            buf,
            preview,
            &self.career.exchange.equipped_card_back,
            theme,
        );

        // Focus isolation & WT_SESSION telemetry block
        let info_y = start_y + (rows.len() as u16) * row_step + 1;
        if info_y + 2 < inner.y + inner.height {
            let wt_msg = if self.wt_session_detected {
                tr4(
                    self.locale,
                    "检测到 Windows Terminal (WT_SESSION)：已启用 DECSET 1004 失焦隔离，切窗时自动屏蔽后台手柄误触。",
                    "偵測到 Windows Terminal (WT_SESSION)：已啟用 DECSET 1004 失焦隔離，切窗時自動屏蔽背景手把誤觸。",
                    "Windows Terminal (WT_SESSION) detected: DECSET 1004 focus isolation active (blocks background pad input).",
                    "Windows Terminal 検出済：DECSET 1004 フォーカス保護有効（裏操作防止）。",
                )
            } else {
                tr4(
                    self.locale,
                    "DECSET 1004 终端失焦保护已启用；支持键鼠、Xbox (XInput) 与 Windows winmm.dll PS/Switch 手柄。",
                    "DECSET 1004 終端失焦保護已啟用；支援鍵鼠、Xbox (XInput) 與 Windows winmm.dll PS/Switch 手把。",
                    "DECSET 1004 focus guard enabled; Keyboard/Mouse, Xbox XInput, and PS/Switch HID ready.",
                    "DECSET 1004 保護有効；キーボード・マウス・Xbox/PS/Switch パッド対応。",
                )
            };
            buf.set_string(
                inner.x + 2,
                info_y,
                truncate_ellipsis(wt_msg, inner.width.saturating_sub(4) as usize),
                Style::default().fg(theme.accent_alt).bg(theme.panel_bg_alt),
            );
            let pad_none = tr4(self.locale, "未连接", "未連接", "None", "未接続");
            let save_where = if self.storage.root_dir().is_some() || self.data_dir.is_some() {
                tr4(self.locale, "本地", "本機", "Local", "ローカル")
            } else {
                tr4(self.locale, "内存", "記憶體", "Memory", "メモリ")
            };
            let pad_info = format!(
                "{}: {}  |  {}: {}  {}: {}  |  {}: {}",
                tr4(self.locale, "手柄", "手把", "Gamepad", "パッド"),
                self.connected_gamepad_name.as_deref().unwrap_or(pad_none),
                tr4(self.locale, "确认", "確認", "Confirm", "決定"),
                glyphs.confirm(),
                tr4(self.locale, "取消", "取消", "Cancel", "取消"),
                glyphs.cancel(),
                tr4(self.locale, "存档", "存檔", "Saves", "セーブ"),
                save_where,
            );
            buf.set_string(
                inner.x + 2,
                info_y + 1,
                truncate_ellipsis(&pad_info, inner.width.saturating_sub(4) as usize),
                Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
            );
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[←/→] 调整选项",
                    "[←/→] 調整選項",
                    "[←/→] Change Value",
                    "[←/→] 変更",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Ctrl+R] 重载像素资产",
                    "[Ctrl+R] 重載像素資產",
                    "[Ctrl+R] Reload .px3",
                    "[Ctrl+R] 再読込",
                ),
                theme.positive,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 返回",
                    "[Esc] 返回",
                    "[Esc] Back",
                    "[Esc] 戻る",
                ),
                theme.border,
            ),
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
            &glyphs,
        );
    }
}

fn wrap_text(text: &str, max_cols: usize) -> Vec<String> {
    if max_cols < 4 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    for ch in text.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if cur_w + cw > max_cols {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur.push(ch);
        cur_w += cw;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}
