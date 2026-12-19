// SPDX-License-Identifier: GPL-3.0-only
//! Standalone FFVIII Career World Tour (`8 Regions -> Sublocations -> ~70+ Canonical NPCs`),
//! 110-Card Collection Binder controller, Career Dossier (SeeD Rank / 8-Region Rules /
//! Queen 5-Card Quest / CC Group 8-Member Chain / GF Trials), Rule-Mixing prompt, and
//! post-match `CareerMatchReport` settlement (`app/career.rs`).

use super::*;
use crate::data::{
    ai_tier_to_difficulty, difficulty_label, format_rules_summary, format_seed_rank,
    rule_flag_label, trade_rule_label, trial_display_name,
};
use crate::renderer::halfblock::{CardBackdrop, GraphicsMode, render_grid_with_backdrop};
use crate::widgets::{
    binder::{BinderFilter, render_binder_screen},
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    draw_centered_text, render_ff8_panel, tr4, truncate_ellipsis, truncate_width,
    world_map::render_world_map,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_core::{
    CC_UNLOCK_BALAMB_GARDEN_WINS, CardId, CareerMatchReport, FIRST_RARE_CARD_ID, MatchConfig,
    MatchOutcome, MatchState, Mulberry32, NPC_BALAMB_RULE_RESETTER, NPC_QUEEN_CRASH_SITE,
    NPC_QUEEN_OF_CARDS, NpcRoleTag, Owner, RareHolder, RegionId, RuleFlags, RuleMixOutcome,
    TradeRule, TradeSettlement,
};
use unicode_width::UnicodeWidthStr;

fn cc_rank_label(rank: &str, locale: Locale) -> &'static str {
    match rank {
        "jack" => tr4(locale, "杰克", "傑克", "Jack", "ジャック"),
        "joker" => tr4(locale, "小丑", "小丑", "Joker", "ジョーカー"),
        "club" => tr4(locale, "梅花", "梅花", "Club", "クラブ"),
        "diamond" => tr4(locale, "方块", "方塊", "Diamond", "ダイヤ"),
        "spade" => tr4(locale, "黑桃", "黑桃", "Spade", "スペード"),
        "heart" => tr4(locale, "红心", "紅心", "Heart", "ハート"),
        "former_king_clue" => tr4(
            locale,
            "前任国王线索",
            "前任國王線索",
            "Former King Clue",
            "先代キングの手がかり",
        ),
        "king" => tr4(locale, "国王", "國王", "King", "キング"),
        _ => unreachable!("unknown CC Group rank: {rank}"),
    }
}

/// Wrap at spaces when possible and split long CJK runs by terminal display width.
fn wrap_briefing(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let mut line = String::new();
    if width < 2 {
        return rows;
    }
    for word in text.split_whitespace() {
        if !line.is_empty() && line.width() + 1 + word.width() > width {
            if word.width() <= width {
                rows.push(std::mem::take(&mut line));
            } else {
                line.push(' ');
            }
        } else if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        while line.width() > width {
            let chunk = truncate_width(&line, width);
            let rest = line[chunk.len()..].trim_start().to_owned();
            rows.push(chunk.trim_end().to_owned());
            line = rest;
        }
    }
    if !line.is_empty() {
        rows.push(line);
    }
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CareerFilter {
    #[default]
    AllNpcs,
    RareAndQuests,
    TrialsOnly,
}

impl CareerFilter {
    pub const fn next(self) -> Self {
        match self {
            Self::AllNpcs => Self::RareAndQuests,
            Self::RareAndQuests => Self::TrialsOnly,
            Self::TrialsOnly => Self::AllNpcs,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::AllNpcs => tr4(locale, "全部 NPC", "全部 NPC", "All NPCs", "全NPC"),
            Self::RareAndQuests => tr4(
                locale,
                "稀有卡与支线",
                "稀有卡與支線",
                "Rares & Quests",
                "レア・支線",
            ),
            Self::TrialsOnly => tr4(
                locale,
                "GF/Boss 试炼",
                "GF/Boss 試煉",
                "GF/Boss Trials",
                "GF/Boss 試練",
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CareerEntry {
    Npc(String),
    Trial(String),
}

/// Which mode a live Tabletop match belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveMatchContext {
    QuickMatch,
    WorkshopPlaytest,
    Tournament {
        region_id: RegionId,
    },
    Draft {
        region_id: RegionId,
    },
    CareerNpc {
        npc_id: String,
        region_id: RegionId,
        mixed_rules_accepted: bool,
    },
    CareerTrial {
        trial_id: String,
        region_id: RegionId,
    },
}

/// Summary displayed inside the post-match Career Report modal.
#[derive(Debug, Clone)]
pub struct CareerReportView {
    pub title: String,
    pub report: Option<CareerMatchReport>,
    pub trial_rewards: Vec<CardId>,
    pub trial_won: bool,
}

// The world state stores a region, so map the Queen's canonical residence to its
// corresponding sublocation in WorldCatalog. The locked crash-site NPC is separate.
fn queen_sublocation(region: RegionId) -> &'static str {
    match region {
        RegionId::Balamb => "balamb_town",
        RegionId::Galbadia => "deling_city",
        RegionId::Dollet => "dollet_pub",
        RegionId::Fh => "fh_town",
        RegionId::Trabia => "shumi_village",
        RegionId::Centra => "winhill",
        RegionId::Esthar => "esthar_city",
        RegionId::Lunar => "lunar_gate",
    }
}

impl App {
    pub fn open_career_world(&mut self) {
        self.screen = ScreenMode::CareerWorld;
        self.clamp_career_cursors();
    }

    pub fn open_career_binder(&mut self, return_to: ScreenMode) {
        self.prev_screen_before_binder = return_to;
        self.screen = ScreenMode::CareerBinder;
    }

    pub fn open_career_dossier(&mut self) {
        self.screen = ScreenMode::CareerDossier;
    }

    pub(super) fn selected_career_region(&self) -> RegionId {
        RegionId::ALL[self.career_region_idx % RegionId::ALL.len()]
    }

    pub(super) fn sublocations_for_selected_region(&self) -> Vec<(String, String)> {
        let region = self.selected_career_region();
        let Some(def) = self.data.world.region(region) else {
            return Vec::new();
        };
        def.sublocations
            .iter()
            .map(|s| {
                (
                    s.id.clone(),
                    self.data.sublocation_name(&s.id, self.locale).to_string(),
                )
            })
            .collect()
    }

    /// Build the filtered list of NPCs / Trials visible for the active region, sublocation, and `[F]` filter.
    pub fn current_career_entries(&self) -> Vec<CareerEntry> {
        let region = self.selected_career_region();
        let queen_here = !self.career.world_rules.queen_locked_at_crash_site
            && self.career.world_rules.queen_location == region;

        match self.career_filter {
            CareerFilter::TrialsOnly => {
                let mut trials: Vec<CareerEntry> = self
                    .data
                    .world
                    .gf_trials
                    .iter()
                    .filter(|t| t.region_id == region)
                    .map(|t| CareerEntry::Trial(t.id.clone()))
                    .collect();
                // If selected region has no local trials (e.g., Dollet/FH/Lunar), show all 11 trials cleanly
                if trials.is_empty() {
                    trials = self
                        .data
                        .world
                        .gf_trials
                        .iter()
                        .map(|t| CareerEntry::Trial(t.id.clone()))
                        .collect();
                }
                trials
            }
            CareerFilter::RareAndQuests => {
                let mut entries: Vec<CareerEntry> = Vec::new();
                if queen_here {
                    entries.push(CareerEntry::Npc(NPC_QUEEN_OF_CARDS.to_string()));
                }
                for npc in self.data.world.npcs_in_region(region) {
                    if npc.id == NPC_QUEEN_OF_CARDS
                        || (npc.id == NPC_QUEEN_CRASH_SITE
                            && !self.career.world_rules.queen_locked_at_crash_site)
                    {
                        continue;
                    }
                    let holds_live_rare = self.npc_holds_any_live_rare(&npc.id);
                    let is_key = !matches!(npc.role_tag, NpcRoleTag::Standard) || holds_live_rare;
                    if is_key {
                        entries.push(CareerEntry::Npc(npc.id.clone()));
                    }
                }
                for trial in self
                    .data
                    .world
                    .gf_trials
                    .iter()
                    .filter(|t| t.region_id == region)
                {
                    entries.push(CareerEntry::Trial(trial.id.clone()));
                }
                entries
            }
            CareerFilter::AllNpcs => {
                let sublocs = self.sublocations_for_selected_region();
                let sub_idx = self.career_subloc_idx.min(sublocs.len().saturating_sub(1));
                let mut entries: Vec<CareerEntry> = Vec::new();
                if let Some((sub_id, _)) = sublocs.get(sub_idx) {
                    if queen_here && sub_id == queen_sublocation(region) {
                        entries.push(CareerEntry::Npc(NPC_QUEEN_OF_CARDS.to_string()));
                    }
                    for npc in self.data.world.npcs_in_sublocation(region, sub_id) {
                        if npc.id == NPC_QUEEN_OF_CARDS
                            || (npc.id == NPC_QUEEN_CRASH_SITE
                                && !self.career.world_rules.queen_locked_at_crash_site)
                        {
                            continue;
                        }
                        entries.push(CareerEntry::Npc(npc.id.clone()));
                    }
                }
                // Append any regional trials at the bottom of the last sublocation for seamless discovery
                if sub_idx + 1 >= sublocs.len() {
                    for trial in self
                        .data
                        .world
                        .gf_trials
                        .iter()
                        .filter(|t| t.region_id == region)
                    {
                        entries.push(CareerEntry::Trial(trial.id.clone()));
                    }
                }
                entries
            }
        }
    }

    pub(super) fn npc_holds_any_live_rare(&self, npc_id: &str) -> bool {
        self.career.rare_holders.values().any(|h| {
            matches!(h, RareHolder::Npc(id) | RareHolder::LostToNpc(id) if id == npc_id)
                || (npc_id == "dollet_artist_son" && matches!(h, RareHolder::DolletArtistSon))
                || (npc_id == NPC_QUEEN_OF_CARDS && matches!(h, RareHolder::QueenOfCards))
        })
    }

    pub(super) fn npc_live_rares(&self, npc_id: &str) -> Vec<CardId> {
        self.career
            .rare_holders
            .iter()
            .filter_map(|(&cid, h)| match h {
                RareHolder::Npc(id) | RareHolder::LostToNpc(id) if id == npc_id => Some(cid),
                RareHolder::DolletArtistSon if npc_id == "dollet_artist_son" => Some(cid),
                RareHolder::QueenOfCards
                    if npc_id == NPC_QUEEN_OF_CARDS
                        && !self.career.is_uncreated_queen_card(cid, self.data.world) =>
                {
                    Some(cid)
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn clamp_career_cursors(&mut self) {
        let sub_len = self.sublocations_for_selected_region().len();
        if sub_len == 0 || self.career_subloc_idx >= sub_len {
            self.career_subloc_idx = 0;
        }
        let ent_len = self.current_career_entries().len();
        if ent_len == 0 {
            self.career_entry_cursor = 0;
        } else if self.career_entry_cursor >= ent_len {
            self.career_entry_cursor = ent_len - 1;
        }
    }

    // -----------------------------------------------------------------------
    // Career World Tour Input & Challenge Flow
    // -----------------------------------------------------------------------

    pub(super) fn handle_career_world_action(&mut self, action: InputAction) {
        let entries = self.current_career_entries();
        let ent_len = entries.len();
        let sub_len = self.sublocations_for_selected_region().len().max(1);

        match action {
            InputAction::PrevTab => {
                self.career_region_idx = step_prev(self.career_region_idx, RegionId::ALL.len());
                self.career_subloc_idx = 0;
                self.career_entry_cursor = 0;
            }
            InputAction::NextTab => {
                self.career_region_idx = step_next(self.career_region_idx, RegionId::ALL.len());
                self.career_subloc_idx = 0;
                self.career_entry_cursor = 0;
            }
            InputAction::MoveLeft => {
                if self.career_filter == CareerFilter::AllNpcs && sub_len > 1 {
                    self.career_subloc_idx = step_prev(self.career_subloc_idx, sub_len);
                    self.career_entry_cursor = 0;
                } else {
                    self.career_region_idx = step_prev(self.career_region_idx, RegionId::ALL.len());
                    self.career_subloc_idx = 0;
                    self.career_entry_cursor = 0;
                }
            }
            InputAction::MoveRight => {
                if self.career_filter == CareerFilter::AllNpcs && sub_len > 1 {
                    self.career_subloc_idx = step_next(self.career_subloc_idx, sub_len);
                    self.career_entry_cursor = 0;
                } else {
                    self.career_region_idx = step_next(self.career_region_idx, RegionId::ALL.len());
                    self.career_subloc_idx = 0;
                    self.career_entry_cursor = 0;
                }
            }
            InputAction::MoveUp => {
                if ent_len > 0 {
                    self.career_entry_cursor = step_prev(self.career_entry_cursor, ent_len);
                }
            }
            InputAction::MoveDown => {
                if ent_len > 0 {
                    self.career_entry_cursor = step_next(self.career_entry_cursor, ent_len);
                }
            }
            InputAction::Confirm => {
                if let Some(entry) = entries.get(self.career_entry_cursor).cloned() {
                    self.initiate_career_entry(entry);
                }
            }
            InputAction::InspectBoard => self.open_career_binder(ScreenMode::CareerWorld),
            InputAction::Cancel => self.screen = ScreenMode::Hub,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn cycle_career_filter(&mut self) {
        self.career_filter = self.career_filter.next();
        self.career_entry_cursor = 0;
        self.push_toast(format!(
            "{}: {}",
            tr4(self.locale, "NPC 筛选", "NPC 篩選", "NPC Filter", "絞込"),
            self.career_filter.label(self.locale)
        ));
    }

    pub(super) fn reset_balamb_rules_now(&mut self) {
        self.career.world_rules.reset_balamb_rules();
        self.save_career_quietly();
        self.push_toast(tr4(
            self.locale,
            "巴拉姆港口学生已清空巴拉姆全部特殊规则！",
            "巴拉姆港口學生已清空巴拉姆全部特殊規則！",
            "Balamb Harbor student cleared all special rules in Balamb!",
            "バラム港の学生がバラムの特殊ルールを全消去しました！",
        ));
    }

    pub fn initiate_career_entry(&mut self, entry: CareerEntry) {
        match entry {
            CareerEntry::Npc(npc_id) => self.initiate_career_npc_challenge(npc_id),
            CareerEntry::Trial(trial_id) => self.start_career_trial_match(&trial_id),
        }
    }

    pub fn initiate_career_npc_challenge(&mut self, npc_id: String) {
        // Check CC Group & Ragnarok unlock gating upfront for friendly feedback
        if self.data.world.cc_member_by_npc(&npc_id).is_some()
            && !self.career.is_cc_member_unlocked(&npc_id, self.data.world)
        {
            let msg = if !self.career.is_cc_group_unlocked() {
                format!(
                    "{} ({}/{})",
                    tr4(
                        self.locale,
                        "需在巴拉姆学园赢得 15 场对局解锁 CC Group",
                        "需在巴拉姆學園贏得 15 場對局解鎖 CC Group",
                        "Win 15 matches in Balamb Garden to unlock CC Group",
                        "バラムガーデン15勝でCC団解放",
                    ),
                    self.career.balamb_garden_wins,
                    CC_UNLOCK_BALAMB_GARDEN_WINS
                )
            } else {
                tr4(
                    self.locale,
                    "请先按顺位击败前一位 CC Group 成员！",
                    "請先按順位擊敗前一位 CC Group 成員！",
                    "Defeat the previous CC Group rank first!",
                    "前のCC団メンバーを先に倒してください！",
                )
                .to_string()
            };
            self.push_toast(msg);
            return;
        }
        if npc_id.starts_with("ragnarok_cc_") && !self.career.is_ragnarok_cc_unlocked() {
            self.push_toast(tr4(
                self.locale,
                "击败 CC Group King 后解锁 Ragnarok 飞空艇终局追回！",
                "擊敗 CC Group King 後解鎖 Ragnarok 飛空艇終局追回！",
                "Defeat CC Group King to unlock Ragnarok endgame recovery!",
                "CC団キング撃破でラグナロク飛空艇が解放されます！",
            ));
            return;
        }

        // Determine active region & check whether foreign carried rules trigger a Rule Mix prompt
        let target_region = if npc_id == NPC_QUEEN_OF_CARDS {
            self.career.world_rules.queen_location
        } else if let Some(def) = self.data.world.npc(&npc_id) {
            def.region_id
        } else {
            return;
        };

        let bypass_mix = npc_id == NPC_BALAMB_RULE_RESETTER || npc_id == NPC_QUEEN_CRASH_SITE;
        if !bypass_mix && self.career.world_rules.would_offer_rule_mix(target_region) {
            self.rule_survey = None;
            self.modal = ActiveModal::RuleMixPrompt {
                npc_id,
                region: target_region,
                cursor: 0,
            };
            return;
        }

        self.start_career_npc_match(&npc_id, false);
    }

    pub fn start_career_npc_match(&mut self, npc_id: &str, accept_rule_mix: bool) {
        self.match_seed_counter = self.match_seed_counter.wrapping_add(1);
        let seed = self.match_seed_counter;
        let mut rng = Mulberry32::new(seed);

        let target_region = if npc_id == NPC_QUEEN_OF_CARDS {
            self.career.world_rules.queen_location
        } else if let Some(def) = self.data.world.npc(npc_id) {
            def.region_id
        } else {
            RegionId::Balamb
        };
        let is_queen = npc_id == NPC_QUEEN_OF_CARDS;
        let _trade_pre_ev =
            self.career
                .world_rules
                .on_challenge_trade_check(target_region, is_queen, &mut rng);

        let setup = match self.career.build_npc_match_setup(
            npc_id,
            accept_rule_mix,
            self.data.catalog,
            self.data.world,
            &mut rng,
        ) {
            Ok(s) => s,
            Err(err) => {
                self.push_toast(format!(
                    "{}: {err}",
                    tr4(
                        self.locale,
                        "生涯对局错误",
                        "生涯對局錯誤",
                        "Career match error",
                        "キャリア対戦エラー"
                    )
                ));
                return;
            }
        };

        let ai_diff = ai_tier_to_difficulty(setup.ai_tier);
        self.quick_cfg.mode = MatchMode::VsAi(ai_diff);
        self.quick_cfg.rules = setup.rules;
        self.quick_cfg.trade_rule = setup.trade_rule;
        self.quick_cfg.profile = self.default_profile;
        self.quick_cfg.region_preset_idx = Some(setup.region_id.index());

        let cfg = MatchConfig {
            seed,
            rules: setup.rules,
            profile: self.default_profile,
            trade_rule: setup.trade_rule,
            opponent_pool_prior: Some(setup.opponent_pool_prior),
            ..MatchConfig::default()
        };

        let state = match MatchState::new(cfg, setup.player_hand, setup.opponent_hand) {
            Ok(state) => state,
            Err(err) => {
                self.push_toast(format!(
                    "{}: {err}",
                    tr4(
                        self.locale,
                        "对局初始化失败",
                        "對局初始化失敗",
                        "Match setup failed",
                        "対戦初期化失敗"
                    )
                ));
                return;
            }
        };
        let npc_label = self.data.npc_name(npc_id, self.locale).to_string();
        let region_label = self
            .data
            .region_name(setup.region_id, self.locale)
            .to_string();

        self.launch_match_state(
            state,
            ActiveMatchContext::CareerNpc {
                npc_id: npc_id.to_string(),
                region_id: setup.region_id,
                mixed_rules_accepted: accept_rule_mix && setup.offered_rule_mix,
            },
            format!("{region_label} · {npc_label}"),
        );
    }

    pub fn start_career_trial_match(&mut self, trial_id: &str) {
        let Some(trial) = self.data.world.trial(trial_id) else {
            return;
        };
        if !self.career.is_trial_unlocked(trial_id, self.data.world) {
            self.push_toast(format!(
                "{} SeeD {} ({}: {})",
                tr4(
                    self.locale,
                    "试炼需达到",
                    "試煉需達到",
                    "Trial requires",
                    "必要SeeDランク:"
                ),
                format_seed_rank(trial.min_seed_rank),
                tr4(self.locale, "当前", "目前", "current", "現在"),
                format_seed_rank(self.career.seed_rank),
            ));
            return;
        }

        self.match_seed_counter = self.match_seed_counter.wrapping_add(1);
        let seed = self.match_seed_counter;
        let rules = self
            .career
            .world_rules
            .rules_for(trial.region_id)
            .without(RuleFlags::RANDOM);
        let player_hand = self.career.active_deck;

        // Build themed trial deck containing the trial's reward card(s) + tier-appropriate support cards
        let mut opp_cards: Vec<CardId> = trial.reward_card_ids.clone();
        let filler = self.data.draw_tier_hand(
            trial.min_seed_rank.clamp(1, 7),
            (trial.min_seed_rank + 2).clamp(3, 8),
            seed.wrapping_add(41),
        );
        for cid in filler {
            if opp_cards.len() >= 5 {
                break;
            }
            if !opp_cards.contains(&cid) {
                opp_cards.push(cid);
            }
        }
        while opp_cards.len() < 5 {
            opp_cards.push(0);
        }
        let opponent_hand = [
            opp_cards[0],
            opp_cards[1],
            opp_cards[2],
            opp_cards[3],
            opp_cards[4],
        ];

        let ai_diff = ai_tier_to_difficulty(trial.ai_tier);
        self.quick_cfg.mode = MatchMode::VsAi(ai_diff);
        self.quick_cfg.rules = rules;
        self.quick_cfg.trade_rule = TradeRule::None;
        self.quick_cfg.profile = self.default_profile;
        self.quick_cfg.region_preset_idx = Some(trial.region_id.index());

        let cfg = MatchConfig {
            seed,
            rules,
            profile: self.default_profile,
            trade_rule: TradeRule::None,
            no_claim: true,
            ..MatchConfig::default()
        };

        let state = match MatchState::new(cfg, player_hand, opponent_hand) {
            Ok(state) => state,
            Err(err) => {
                self.push_toast(format!(
                    "{}: {err}",
                    tr4(
                        self.locale,
                        "试炼初始化失败",
                        "試煉初始化失敗",
                        "Trial setup failed",
                        "試練初期化失敗"
                    )
                ));
                return;
            }
        };
        let label = trial_display_name(trial_id, self.locale).to_string();
        self.launch_match_state(
            state,
            ActiveMatchContext::CareerTrial {
                trial_id: trial_id.to_string(),
                region_id: trial.region_id,
            },
            label,
        );
    }

    /// Finalize career progression, auto-save `career.v1.json` + replay, and display `CareerReport`.
    pub(super) fn finalize_career_after_trade(
        &mut self,
        outcome: MatchOutcome,
        settlement: &TradeSettlement,
    ) {
        let ctx = self.match_context.clone();
        match ctx {
            ActiveMatchContext::Draft { .. }
            | ActiveMatchContext::Tournament { .. }
            | ActiveMatchContext::WorkshopPlaytest
            | ActiveMatchContext::QuickMatch => {
                if let Some(ref st) = self.match_state {
                    let _ = self
                        .storage
                        .save_replay("QuickMatch", st.export_replay(Some(settlement.clone())));
                }
            }
            ActiveMatchContext::CareerNpc {
                npc_id,
                mixed_rules_accepted,
                ..
            } => {
                if let Some(ref st) = self.match_state {
                    let lbl = format!("Career:{}", npc_id);
                    let _ = self
                        .storage
                        .save_replay(lbl, st.export_replay(Some(settlement.clone())));
                }
                let mut rng =
                    Mulberry32::new(self.match_seed_counter.wrapping_mul(31).wrapping_add(7));
                match self.career.apply_match_result(
                    &npc_id,
                    outcome,
                    settlement,
                    mixed_rules_accepted,
                    self.data.world,
                    &mut rng,
                ) {
                    Ok(report) => {
                        self.save_career_quietly();
                        let title = format!(
                            "{} · {}",
                            tr4(
                                self.locale,
                                "职业生涯战报",
                                "職業生涯戰報",
                                "Career Match Report",
                                "キャリア戦績報告"
                            ),
                            self.data.npc_name(&npc_id, self.locale),
                        );
                        self.modal = ActiveModal::CareerReport(Box::new(CareerReportView {
                            title,
                            report: Some(report),
                            trial_rewards: Vec::new(),
                            trial_won: outcome == MatchOutcome::Win(Owner::Player),
                        }));
                    }
                    Err(err) => {
                        self.save_career_quietly();
                        self.push_toast(format!(
                            "{} · {}: {err}",
                            tr4(
                                self.locale,
                                "生涯战报结算失败",
                                "生涯戰報結算失敗",
                                "Career report failed",
                                "戦績報告に失敗"
                            ),
                            self.data.npc_name(&npc_id, self.locale),
                        ));
                    }
                }
            }
            ActiveMatchContext::CareerTrial { trial_id, .. } => {
                if let Some(ref st) = self.match_state {
                    let lbl = format!("Trial:{}", trial_id);
                    let _ = self
                        .storage
                        .save_replay(lbl, st.export_replay(Some(settlement.clone())));
                }
                let won = outcome == MatchOutcome::Win(Owner::Player);
                let mut rewards = Vec::new();
                let mut trial_error = None;
                if won {
                    match self.career.complete_trial(&trial_id, self.data.world) {
                        Ok(granted) => rewards = granted,
                        Err(err) => trial_error = Some(err),
                    }
                }
                self.save_career_quietly();
                if let Some(err) = trial_error {
                    self.push_toast(format!(
                        "{}: {err}",
                        tr4(
                            self.locale,
                            "试炼奖励发放失败",
                            "試煉獎勵發放失敗",
                            "Trial reward failed",
                            "試練報酬の付与に失敗"
                        )
                    ));
                }
                let title = format!(
                    "{} · {}",
                    tr4(
                        self.locale,
                        "试炼结算报告",
                        "試煉結算報告",
                        "Trial Result Report",
                        "試練結果報告"
                    ),
                    trial_display_name(&trial_id, self.locale),
                );
                self.modal = ActiveModal::CareerReport(Box::new(CareerReportView {
                    title,
                    report: None,
                    trial_rewards: rewards,
                    trial_won: won,
                }));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Career World Tour Rendering
    // -----------------------------------------------------------------------

    pub(super) fn render_career_world(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let header_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(header_h + footer_h);
        let header = Rect::new(area.x, area.y, area.width, header_h);
        let body = Rect::new(area.x, area.y + header_h, area.width, body_h);
        let footer = Rect::new(area.x, area.y + header_h + body_h, area.width, footer_h);

        let region = self.selected_career_region();
        let local_rules = self.career.world_rules.rules_for(region);
        let local_trade = self.career.world_rules.trade_rule_for(region);
        let carried_rules = self.career.world_rules.carried_rules;
        let will_mix = self.career.world_rules.would_offer_rule_mix(region);
        let queen_region_name = self
            .data
            .region_name(self.career.world_rules.queen_location, self.locale);

        // 1. Top Career Header
        {
            let buf = frame.buffer_mut();
            let title = format!(
                "{} · SeeD {} · {}/110 · {}W/{}L/{}D · ♛ {}",
                tr4(
                    self.locale,
                    "职业生涯 · 世界巡礼",
                    "職業生涯 · 世界巡禮",
                    "Career World Tour",
                    "キャリア・世界巡礼"
                ),
                format_seed_rank(self.career.seed_rank),
                self.career.unique_owned_cards(),
                self.career.wins,
                self.career.losses,
                self.career.draws,
                queen_region_name,
            );
            let h_inner = render_ff8_panel(buf, header, Some(&title), true, theme);
            if h_inner.height >= 1 {
                let info = if let Some(ref toast) = self.status_toast {
                    toast.clone()
                } else {
                    format!(
                        " {} [{}] ({})  │  {}: {} ({}) ",
                        self.data.region_name(region, self.locale),
                        format_rules_summary(local_rules, self.locale),
                        trade_rule_label(local_trade, self.locale),
                        tr4(
                            self.locale,
                            "随身携带规则",
                            "隨身攜帶規則",
                            "Carried",
                            "持込ルール"
                        ),
                        format_rules_summary(carried_rules, self.locale),
                        self.data
                            .region_name(self.career.world_rules.carried_region, self.locale),
                    )
                };
                buf.set_string(
                    h_inner.x,
                    h_inner.y,
                    truncate_ellipsis(&info, h_inner.width as usize),
                    Style::default()
                        .fg(if self.status_toast.is_some() {
                            theme.warning
                        } else {
                            theme.status_fg
                        })
                        .bg(theme.panel_bg),
                );
            }
        }

        // 2. Main Split: Generous Left HD World Map (`160×90` / `96×54`) + Compact 8-Region Strip;
        //    Right Sublocation Tabs + NPC List + Briefing
        let left_w = if body.width >= 132 {
            (body.width * 58 / 100).clamp(64, 94)
        } else if body.width >= 100 {
            (body.width * 54 / 100).clamp(50, 74)
        } else {
            (body.width * 50 / 100).clamp(38, 52)
        }
        .min(body.width.saturating_sub(28).max(body.width / 2));
        let right_w = body.width.saturating_sub(left_w);
        let left_col = Rect::new(body.x, body.y, left_w, body.height);
        let right_col = Rect::new(body.x + left_w, body.y, right_w, body.height);

        let use_two_col_regions = left_col.width >= 36 && left_col.height >= 12;
        let rows_per_col = if use_two_col_regions { 4 } else { 8 };
        let col_width = if use_two_col_regions {
            (left_col.width.saturating_sub(2) / 2).saturating_sub(1)
        } else {
            left_col.width.saturating_sub(2)
        };
        let full_rules = left_col.height >= 27;
        let region_lines: Vec<Vec<String>> = RegionId::ALL
            .into_iter()
            .map(|r_id| {
                let ptr = if r_id == region { "☞" } else { " " };
                let queen = if self.career.world_rules.queen_location == r_id {
                    "♛"
                } else {
                    " "
                };
                let mix = if self.career.world_rules.would_offer_rule_mix(r_id) {
                    "⚠"
                } else {
                    " "
                };
                let name = format!(
                    "{ptr}{queen}{mix}{}",
                    self.data.region_name(r_id, self.locale)
                );
                let mut lines = vec![name];
                if full_rules {
                    let rules =
                        format_rules_summary(self.career.world_rules.rules_for(r_id), self.locale);
                    for rule in rules.split('·') {
                        let last = lines.last_mut().unwrap();
                        if last.width() + 3 + rule.width() <= usize::from(col_width) {
                            last.push_str(" · ");
                            last.push_str(rule);
                        } else {
                            lines.push(format!("  {rule}"));
                        }
                    }
                }
                lines
            })
            .collect();
        let reg_list_h = region_lines
            .chunks(rows_per_col)
            .map(|col| col.iter().map(|lines| lines.len() as u16).sum::<u16>())
            .max()
            .unwrap_or(0)
            .saturating_add(2)
            .min(left_col.height.saturating_sub(4));
        let map_rect = Rect::new(
            left_col.x,
            left_col.y,
            left_col.width,
            left_col.height.saturating_sub(reg_list_h),
        );
        let reg_list_rect = Rect::new(
            left_col.x,
            left_col.y + map_rect.height,
            left_col.width,
            reg_list_h,
        );

        let sublocs = self.sublocations_for_selected_region();
        let entries = self.current_career_entries();
        let selected_entry = entries.get(
            self.career_entry_cursor
                .min(entries.len().saturating_sub(1)),
        );
        let portrait = match selected_entry {
            Some(CareerEntry::Npc(id))
                if area.width >= 116
                    && area.height >= 38
                    && right_col.width >= 46
                    && self.graphics_mode == GraphicsMode::Halfblock =>
            {
                self.sprites
                    .portrait(id)
                    .and_then(|s| s.sprite.get_section(24, 30))
            }
            _ => None,
        };
        let portrait_w = if portrait.is_some() { 25 } else { 0 };
        let briefing_w = usize::from(right_col.width.saturating_sub(2 + portrait_w));
        let briefing_lines: Vec<String> = selected_entry
            .map(|entry| self.format_career_entry_briefing(entry))
            .unwrap_or_default()
            .iter()
            .flat_map(|line| wrap_briefing(line, briefing_w))
            .collect();
        let warning = tr4(
            self.locale,
            "⚠ 携带异地规则：挑战将触发规则混合！(可在弹窗拒绝以尝试洗掉)",
            "⚠ 攜帶異地規則：挑戰將觸發規則混合！(可在視窗拒絕以嘗試洗掉)",
            "⚠ Foreign carried rules: Challenging will offer Rule Mixing!",
            "⚠ 他地域ルール持込中：対戦時にルール混合が発生します！",
        );
        let warning_lines = if will_mix {
            if portrait.is_some() {
                wrap_briefing(warning, briefing_w)
            } else {
                vec![truncate_ellipsis(warning, briefing_w)]
            }
        } else {
            Vec::new()
        };
        let portrait_height = if portrait.is_some() { 18 } else { 0 };
        let briefing_h = (briefing_lines.len() as u16 + warning_lines.len() as u16 + 2)
            .max(6)
            .max(portrait_height)
            .min(right_col.height.saturating_sub(6));
        let sub_tab_h = 3u16;
        let npc_list_h = right_col.height.saturating_sub(sub_tab_h + briefing_h);
        let sub_tab_rect = Rect::new(right_col.x, right_col.y, right_col.width, sub_tab_h);
        let npc_list_rect = Rect::new(
            right_col.x,
            right_col.y + sub_tab_h,
            right_col.width,
            npc_list_h,
        );
        let briefing_rect = Rect::new(
            right_col.x,
            right_col.y + sub_tab_h + npc_list_h,
            right_col.width,
            briefing_h,
        );

        {
            let buf = frame.buffer_mut();

            // Left Top: HD Halfblock World Map (`160×90` / `96×54` dynamic)
            (self.hits.world_map_pins, self.hits.world_map_labels) = render_world_map(
                buf,
                map_rect,
                region,
                &self.career,
                &self.data,
                &self.sprites,
                theme,
                self.locale,
                self.graphics_mode,
            );

            // Left Bottom: 8 Regions Selector List (2×4 compact grid on desktop, 1×8 on narrow)
            let rl_inner = render_ff8_panel(
                buf,
                reg_list_rect,
                Some(tr4(
                    self.locale,
                    "8 大地区 ([ / ] 或点击切换)",
                    "8 大地區 ([ / ] 或點擊切換)",
                    "8 Regions ([ / ] or Click)",
                    "8地域 ([ / ]・クリック切替)",
                )),
                false,
                theme,
            );
            let col_w = if use_two_col_regions {
                rl_inner.width / 2
            } else {
                rl_inner.width
            };
            let mut ry = rl_inner.y;
            for (idx, (r_id, lines)) in RegionId::ALL.into_iter().zip(&region_lines).enumerate() {
                let col = idx / rows_per_col;
                if idx % rows_per_col == 0 {
                    ry = rl_inner.y;
                }
                let rx = rl_inner.x + col as u16 * col_w;
                let rw = if use_two_col_regions && col == 0 {
                    col_w.saturating_sub(1)
                } else {
                    rl_inner.right().saturating_sub(rx)
                };
                let height = (lines.len() as u16).min(rl_inner.bottom().saturating_sub(ry));
                let row_r = Rect::new(rx, ry, rw, height);
                self.hits.region_rows.push(row_r);
                let st = if r_id == region {
                    Style::default()
                        .fg(theme.select_fg)
                        .bg(theme.select_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text).bg(theme.panel_bg_alt)
                };
                for (offset, line) in lines.iter().take(height as usize).enumerate() {
                    let y = ry + offset as u16;
                    for x in rx..row_r.right() {
                        buf[(x, y)].set_symbol(" ").set_style(st);
                    }
                    buf.set_string(rx, y, truncate_width(line, rw as usize), st);
                }
                ry += height;
            }

            // Right Top: Sublocation Tabs + Filter Badge
            let st_title = format!(
                "{} · [F] {}",
                self.data.region_name(region, self.locale),
                self.career_filter.label(self.locale),
            );
            let st_inner = render_ff8_panel(buf, sub_tab_rect, Some(&st_title), false, theme);
            if st_inner.height >= 1 && !sublocs.is_empty() {
                let n = sublocs.len() as u16;
                let tab_w = (st_inner.width / n).max(6);
                for (i, (_, sname)) in sublocs.iter().enumerate() {
                    let x = st_inner.x + (i as u16) * tab_w;
                    if x >= st_inner.x + st_inner.width {
                        break;
                    }
                    let w = tab_w.min(st_inner.x + st_inner.width - x);
                    let tr = Rect::new(x, st_inner.y, w, 1);
                    self.hits.tab_rects.push(tr);
                    let active =
                        self.career_filter == CareerFilter::AllNpcs && i == self.career_subloc_idx;
                    let st = if active {
                        Style::default()
                            .fg(theme.select_fg)
                            .bg(theme.select_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_muted).bg(theme.panel_bg)
                    };
                    for cx in tr.x..(tr.x + tr.width) {
                        buf[(cx, tr.y)].set_symbol(" ").set_style(st);
                    }
                    let lbl = if active {
                        format!(
                            "[{}]",
                            truncate_ellipsis(sname, w.saturating_sub(2) as usize)
                        )
                    } else {
                        format!(
                            " {}",
                            truncate_ellipsis(sname, w.saturating_sub(1) as usize)
                        )
                    };
                    buf.set_string(tr.x, tr.y, lbl, st);
                }
            }

            // Right Middle: NPC / Trial List
            let clamped = self
                .career_entry_cursor
                .min(entries.len().saturating_sub(1));
            let list_title = format!(
                "{} ({}/{})",
                tr4(
                    self.locale,
                    "可挑战牌手与试炼",
                    "可挑戰牌手與試煉",
                    "Challengers & Trials",
                    "対戦相手・試練"
                ),
                if entries.is_empty() { 0 } else { clamped + 1 },
                entries.len()
            );
            let nl_inner = render_ff8_panel(buf, npc_list_rect, Some(&list_title), true, theme);
            let max_rows = nl_inner.height as usize;
            let scroll = if clamped >= max_rows {
                clamped + 1 - max_rows
            } else {
                0
            };

            for (row_idx, entry) in entries.iter().skip(scroll).take(max_rows).enumerate() {
                let y = nl_inner.y + row_idx as u16;
                let row_r = Rect::new(nl_inner.x, y, nl_inner.width, 1);
                self.hits.list_rows.push(row_r);
                let real_idx = scroll + row_idx;
                let sel = real_idx == clamped;
                let bg = if sel {
                    theme.select_bg
                } else if y < npc_list_rect.y + npc_list_rect.height / 2 {
                    theme.panel_bg
                } else {
                    theme.panel_bg_alt
                };
                let (text, fg) = self.format_career_entry_row(entry, sel, theme);
                let st = if sel {
                    Style::default()
                        .fg(theme.select_fg)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(fg).bg(bg)
                };
                for x in row_r.x..(row_r.x + row_r.width) {
                    buf[(x, y)].set_symbol(" ").set_style(st);
                }
                buf.set_string(
                    row_r.x,
                    y,
                    truncate_ellipsis(&text, row_r.width as usize),
                    st,
                );
            }

            // Right Bottom: Briefing Card (Rule Mix Warning + Selected NPC / Trial Details)
            let br_inner = render_ff8_panel(
                buf,
                briefing_rect,
                Some(tr4(
                    self.locale,
                    "地区规则与对手档案",
                    "地區規則與對手檔案",
                    "Region Rules & Opponent Dossier",
                    "地域ルール・対戦相手詳細",
                )),
                false,
                theme,
            );
            let mut cy = br_inner.y;
            let max_y = br_inner.bottom();
            if let Some(grid) = portrait {
                let badge = Rect::new(br_inner.right() - 24, br_inner.y, 24, 1);
                let label = self.ui("portrait.badge_core_npc");
                draw_centered_text(
                    buf,
                    badge,
                    badge.y,
                    label,
                    Style::default().fg(theme.accent).bg(theme.panel_bg_alt),
                );
                let art = Rect::new(
                    badge.x,
                    badge.bottom(),
                    badge.width,
                    br_inner.height.saturating_sub(1).min(15),
                );
                render_grid_with_backdrop(
                    buf,
                    art,
                    Some(grid),
                    CardBackdrop::Solid(theme.panel_bg_alt),
                    theme,
                    self.graphics_mode,
                    true,
                    label,
                );
            }
            for line in warning_lines.iter().take(max_y.saturating_sub(cy) as usize) {
                buf.set_string(
                    br_inner.x,
                    cy,
                    line,
                    Style::default()
                        .fg(theme.warning)
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }
            for line in briefing_lines
                .iter()
                .take(max_y.saturating_sub(cy) as usize)
            {
                buf.set_string(
                    br_inner.x,
                    cy,
                    line,
                    Style::default().fg(theme.text).bg(theme.panel_bg_alt),
                );
                cy += 1;
            }
        }

        // 3. Bottom ButtonBar (zero fake buttons!)
        let reset_enabled = region == RegionId::Balamb;
        // Device-aware footer labels: the binder shortcut is the rebindable `InspectBoard`
        // action (Tab / gamepad West), while B/D/F/R are keyboard-only hotkeys — gamepad legends
        // must not advertise keys the pad cannot press.
        let kb_only = |key: &str, label: String| -> String {
            if glyphs.is_gamepad() {
                label
            } else {
                format!("{label} [{key}]")
            }
        };
        let binder_tok = glyphs.inspect().to_string();
        let binder_label = format!(
            "{} {}",
            tr4(
                self.locale,
                "110卡收藏册",
                "110卡收藏冊",
                "110 Binder",
                "コレクション"
            ),
            if glyphs.is_gamepad() {
                binder_tok
            } else {
                "[Tab]".to_string()
            }
        );
        let dossier_label = kb_only(
            "D",
            tr4(self.locale, "生涯情报", "生涯情報", "Dossier", "戦績情報").to_string(),
        );
        let filter_label = kb_only(
            "F",
            tr4(self.locale, "切换筛选", "切換篩選", "Filter", "絞込").to_string(),
        );
        let reset_label = kb_only(
            "R",
            tr4(
                self.locale,
                "巴拉姆洗牌",
                "巴拉姆洗牌",
                "Reset Balamb",
                "バラム初期化",
            )
            .to_string(),
        );
        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 发起挑战",
                    "[Enter] 發起挑戰",
                    "[Enter] Challenge",
                    "[Enter] 対戦",
                ),
                theme.positive,
            ),
            ButtonSpec::new(&binder_label, theme.accent),
            ButtonSpec::new(&dossier_label, theme.accent_alt),
            ButtonSpec::new(&filter_label, theme.warning),
            ButtonSpec::new(&reset_label, theme.player_blue).enabled(reset_enabled),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 返回大厅",
                    "[Esc] 返回大廳",
                    "[Esc] Hub",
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

    pub(super) fn activate_career_footer_button(&mut self, idx: usize) {
        match idx {
            0 => self.handle_career_world_action(InputAction::Confirm),
            1 => self.open_career_binder(ScreenMode::CareerWorld),
            2 => self.open_career_dossier(),
            3 => self.cycle_career_filter(),
            4 => {
                if self.selected_career_region() == RegionId::Balamb {
                    self.reset_balamb_rules_now();
                }
            }
            _ => self.screen = ScreenMode::Hub,
        }
    }

    fn format_career_entry_row(
        &self,
        entry: &CareerEntry,
        selected: bool,
        theme: &ThemePalette,
    ) -> (String, ratatui::style::Color) {
        let ptr = if selected { "☞ " } else { "  " };
        match entry {
            CareerEntry::Npc(npc_id) => {
                let name = self.data.npc_name(npc_id, self.locale);
                let live_rares = self.npc_live_rares(npc_id);
                let Some(def) = self.data.world.npc(npc_id) else {
                    return (format!("{ptr}{name}"), theme.text);
                };
                let is_cc_locked = self.data.world.cc_member_by_npc(npc_id).is_some()
                    && !self.career.is_cc_member_unlocked(npc_id, self.data.world);
                let is_rag_locked =
                    npc_id.starts_with("ragnarok_cc_") && !self.career.is_ragnarok_cc_unlocked();
                let tag = if is_cc_locked || is_rag_locked {
                    "🔒"
                } else if npc_id == NPC_QUEEN_OF_CARDS {
                    "♛"
                } else if npc_id == NPC_BALAMB_RULE_RESETTER {
                    "↺"
                } else if !live_rares.is_empty() {
                    "★"
                } else if self.career.cc_defeated.contains(npc_id) {
                    "✓"
                } else {
                    "·"
                };
                let rare_hint = if let Some(&cid) = live_rares.first() {
                    format!(" [★{}]", self.data.card_name(cid, self.locale))
                } else {
                    String::new()
                };
                let fg = if is_cc_locked || is_rag_locked {
                    theme.text_dim
                } else if !live_rares.is_empty() || npc_id == NPC_QUEEN_OF_CARDS {
                    theme.warning
                } else if matches!(def.role_tag, NpcRoleTag::CcGroup) {
                    theme.accent_alt
                } else {
                    theme.text
                };
                (format!("{ptr}{tag} {name}{rare_hint}"), fg)
            }
            CareerEntry::Trial(trial_id) => {
                let name = trial_display_name(trial_id, self.locale);
                let unlocked = self.career.is_trial_unlocked(trial_id, self.data.world);
                let done = self.career.completed_trials.contains(trial_id);
                let tag = if done {
                    "✓"
                } else if unlocked {
                    "⚔"
                } else {
                    "🔒"
                };
                let fg = if done {
                    theme.positive
                } else if unlocked {
                    theme.accent
                } else {
                    theme.text_dim
                };
                (format!("{ptr}{tag} {name}"), fg)
            }
        }
    }

    fn format_career_entry_briefing(&self, entry: &CareerEntry) -> Vec<String> {
        match entry {
            CareerEntry::Npc(npc_id) => {
                let Some(def) = self.data.world.npc(npc_id) else {
                    return Vec::new();
                };
                let lvls: Vec<String> = def.card_levels.iter().map(|l| format!("Lv{l}")).collect();
                let mut lines = vec![format!(
                    "{}  │  AI: {}  │  {}",
                    self.data.npc_name(npc_id, self.locale),
                    difficulty_label(ai_tier_to_difficulty(def.ai_tier), self.locale),
                    lvls.join("/"),
                )];
                let note = self
                    .data
                    .i18n
                    .npc_note(npc_id, self.locale)
                    .unwrap_or(&def.notes);
                if !note.is_empty() {
                    lines.push(format!("· {note}"));
                }
                let live_rares = self.npc_live_rares(npc_id);
                if !live_rares.is_empty() {
                    let names: Vec<&str> = live_rares
                        .iter()
                        .map(|&cid| self.data.card_name(cid, self.locale))
                        .collect();
                    lines.push(format!(
                        "★ {}: {}",
                        tr4(
                            self.locale,
                            "当前持有稀有卡",
                            "目前持有稀有卡",
                            "Live Rare Card(s)",
                            "所持レアカード"
                        ),
                        names.join(", "),
                    ));
                }
                if npc_id == NPC_BALAMB_RULE_RESETTER {
                    lines.push(
                        tr4(
                            self.locale,
                            "↺ 巴拉姆洗牌水手：按 [R] 立即清空巴拉姆全部特殊规则，或直接对局！",
                            "↺ 巴拉姆洗牌水手：按 [R] 立即清空巴拉姆全部特殊規則，或直接對局！",
                            "↺ Balamb Rule Resetter: Press [R] to clear all Balamb rules, or play!",
                            "↺ バラム初期化学生：[R]でバラムの特殊ルールを即座にリセット！",
                        )
                        .to_string(),
                    );
                } else if npc_id == NPC_QUEEN_OF_CARDS {
                    lines.push(format!(
                        "♛ {}: {}",
                        tr4(
                            self.locale,
                            "女王当前交易规则",
                            "女王目前交易規則",
                            "Queen's Trade Rule",
                            "クイーンのトレード規約"
                        ),
                        trade_rule_label(
                            self.career.world_rules.queen_personal_trade_rule,
                            self.locale
                        ),
                    ));
                } else if let Some(cc) = self.data.world.cc_member_by_npc(npc_id) {
                    let status = if self.career.cc_defeated.contains(npc_id) {
                        tr4(self.locale, "已击败", "已擊敗", "Defeated", "撃破済")
                    } else if self.career.is_cc_member_unlocked(npc_id, self.data.world) {
                        tr4(self.locale, "可挑战", "可挑戰", "Challengeable", "挑戦可能")
                    } else {
                        tr4(self.locale, "未解锁", "未解鎖", "Locked", "未解放")
                    };
                    lines.push(format!(
                        "CC Group #{} ({}) · {status}  ({}: {}/{})",
                        cc.order,
                        cc_rank_label(&cc.rank, self.locale),
                        tr4(
                            self.locale,
                            "学园胜场",
                            "學園勝場",
                            "Garden Wins",
                            "ガーデン勝数"
                        ),
                        self.career.balamb_garden_wins,
                        CC_UNLOCK_BALAMB_GARDEN_WINS
                    ));
                }

                lines
            }
            CareerEntry::Trial(trial_id) => {
                let Some(t) = self.data.world.trial(trial_id) else {
                    return Vec::new();
                };
                let rewards: Vec<&str> = t
                    .reward_card_ids
                    .iter()
                    .map(|&cid| self.data.card_name(cid, self.locale))
                    .collect();
                let status = if self.career.completed_trials.contains(trial_id) {
                    tr4(self.locale, "已通关", "已通關", "Cleared", "クリア済")
                } else if self.career.is_trial_unlocked(trial_id, self.data.world) {
                    tr4(self.locale, "可挑战", "可挑戰", "Ready", "挑戦可能")
                } else {
                    tr4(
                        self.locale,
                        "SeeD 等级不足",
                        "SeeD 等級不足",
                        "Rank Locked",
                        "ランク不足",
                    )
                };
                vec![
                    format!(
                        "⚔ {}  │  AI: {}",
                        trial_display_name(trial_id, self.locale),
                        difficulty_label(ai_tier_to_difficulty(t.ai_tier), self.locale),
                    ),
                    format!(
                        "{}: {}  │  {}: SeeD {}  │  {}",
                        tr4(self.locale, "通关奖励", "通關獎勵", "Reward", "報酬"),
                        rewards.join(", "),
                        tr4(
                            self.locale,
                            "需求等级",
                            "需求等級",
                            "Min Rank",
                            "必要ランク"
                        ),
                        format_seed_rank(t.min_seed_rank),
                        status,
                    ),
                ]
            }
        }
    }

    // -----------------------------------------------------------------------
    // 110-Card Collection Binder & Career Deck Controller
    // -----------------------------------------------------------------------

    pub(super) fn handle_binder_action(&mut self, action: InputAction) {
        if matches!(
            action,
            InputAction::OpenChronicle | InputAction::InspectBoard
        ) {
            self.open_chronicle(ScreenMode::CareerBinder);
            return;
        }
        let visible = self.binder.visible_cards(&self.career, &self.data);
        let count = visible.len();

        match action {
            InputAction::PrevTab | InputAction::MoveLeft => {
                // Level tabs are level-scoped: stepping them leaves the level-agnostic
                // `RareOnly` filter instead of silently doing nothing.
                if self.binder.filter == BinderFilter::RareOnly {
                    self.binder.filter = BinderFilter::All;
                }
                self.binder.level_tab = if self.binder.level_tab <= 1 {
                    10
                } else {
                    self.binder.level_tab - 1
                };
                self.binder.card_cursor = 0;
            }
            InputAction::NextTab | InputAction::MoveRight => {
                if self.binder.filter == BinderFilter::RareOnly {
                    self.binder.filter = BinderFilter::All;
                }
                self.binder.level_tab = if self.binder.level_tab >= 10 {
                    1
                } else {
                    self.binder.level_tab + 1
                };
                self.binder.card_cursor = 0;
            }
            InputAction::MoveUp => {
                if count > 0 {
                    self.binder.card_cursor = step_prev(self.binder.card_cursor, count);
                }
            }
            InputAction::MoveDown => {
                if count > 0 {
                    self.binder.card_cursor = step_next(self.binder.card_cursor, count);
                }
            }
            InputAction::SelectSlot(slot) if slot < 5 => {
                self.binder.deck_slot_cursor = slot;
            }
            InputAction::Confirm => {
                let idx = self.binder.card_cursor.min(count.saturating_sub(1));
                if let Some(&cid) = visible.get(idx) {
                    self.try_equip_binder_card(cid);
                }
            }
            InputAction::Cancel => self.screen = self.prev_screen_before_binder,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub fn try_equip_binder_card(&mut self, cid: CardId) {
        let owned = self.career.owned_count(cid);
        if owned == 0 {
            let clue = if let Some(h) = self.career.rare_holder(cid) {
                self.data.format_rare_holder(h, self.locale)
            } else {
                tr4(
                    self.locale,
                    "尚未收集",
                    "尚未收集",
                    "Not collected yet",
                    "未所持",
                )
                .to_string()
            };
            self.push_toast(format!(
                "{}: {} ({clue})",
                tr4(
                    self.locale,
                    "未拥有该卡",
                    "未擁有該卡",
                    "Card not owned",
                    "未所持カード"
                ),
                self.data.card_name(cid, self.locale),
            ));
            return;
        }
        let mut next_deck = self.career.active_deck;
        let slot = self.binder.deck_slot_cursor % 5;
        next_deck[slot] = cid;
        match self.career.set_active_deck(next_deck) {
            Ok(()) => {
                self.save_career_quietly();
                self.binder.deck_slot_cursor = (slot + 1) % 5;
                self.push_toast(format!(
                    "{} [{}] ← {}",
                    tr4(
                        self.locale,
                        "已编入生涯卡组槽位",
                        "已編入生涯卡組槽位",
                        "Equipped to Career Slot",
                        "キャリア枠に編成"
                    ),
                    slot + 1,
                    self.data.card_name(cid, self.locale),
                ));
            }
            Err(_) => {
                self.push_toast(format!(
                    "{} ({} ×{owned})",
                    tr4(
                        self.locale,
                        "库存张数不足以在卡组中重复编入该卡",
                        "庫存張數不足以在卡組中重複編入該卡",
                        "Not enough copies owned to equip another copy",
                        "所持枚数が不足しているため重複編成できません",
                    ),
                    self.data.card_name(cid, self.locale),
                ));
            }
        }
    }

    pub(super) fn render_career_binder(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let out = render_binder_screen(
            frame,
            area,
            &self.binder,
            &self.career,
            &self.data,
            &self.sprites,
            theme,
            self.locale,
            self.graphics_mode,
            &glyphs,
            self.status_toast.as_deref(),
        );
        self.hits.tab_rects = out.level_tab_rects;
        self.hits.list_rows = out.card_row_rects;
        self.hits.deck_slot_rects = out.deck_slot_rects;
        self.hits.button_rects = out.button_rects;
    }

    // -----------------------------------------------------------------------
    // Career Dossier (SeeD Rank, 8-Region Rules, Queen 5-Card Quest, CC Group, Trials)
    // -----------------------------------------------------------------------

    pub(super) fn handle_dossier_action(&mut self, action: InputAction) {
        match action {
            InputAction::PrevTab
            | InputAction::NextTab
            | InputAction::MoveLeft
            | InputAction::MoveRight => {
                self.dossier_tab = (self.dossier_tab + 1)
                    % if self.career.exchange.queen_radar_unlocked {
                        3
                    } else {
                        2
                    };
            }
            InputAction::Cancel => self.screen = ScreenMode::CareerWorld,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn render_career_dossier(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let tab_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(tab_h + footer_h);
        let tab_rect = Rect::new(area.x, area.y, area.width, tab_h);
        let body = Rect::new(area.x, area.y + tab_h, area.width, body_h);
        let footer = Rect::new(area.x, area.y + tab_h + body_h, area.width, footer_h);

        let mut tab_specs = vec![
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "牌手档案与 8 大地区规则总表",
                    "牌手檔案與 8 大地區規則總表",
                    "Profile & 8-Region Rules Matrix",
                    "戦績＆8地域ルール一覧",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "卡牌女王 / CC Group / GF 试炼",
                    "卡牌女王 / CC Group / GF 試煉",
                    "Queen Quest / CC Group / GF Trials",
                    "クイーン・CC団・GF試練",
                ),
                theme.warning,
            ),
        ];
        if self.career.exchange.queen_radar_unlocked {
            tab_specs.push(ButtonSpec::new(
                self.ui("exchange.queen_radar"),
                theme.positive,
            ));
        }
        self.dossier_tab = self.dossier_tab.min(tab_specs.len() - 1);
        self.hits.tab_rects = render_button_bar(
            frame,
            tab_rect,
            &tab_specs,
            self.dossier_tab,
            true,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        );

        let buf = frame.buffer_mut();
        let inner = render_ff8_panel(buf, body, None, true, theme);
        let mut cy = inner.y;
        let max_y = inner.y + inner.height;

        if self.dossier_tab == 2 {
            self.render_queen_radar(buf, inner, theme);
        } else if self.dossier_tab == 0 {
            let total_games = self.career.wins + self.career.losses + self.career.draws;
            let win_pct = (self.career.wins * 100)
                .checked_div(total_games)
                .unwrap_or(0);
            let rares_owned = (FIRST_RARE_CARD_ID..110u8)
                .filter(|&c| self.career.owned_count(c) > 0)
                .count();
            let cc_unlocked_lbl = if self.career.is_cc_group_unlocked() {
                tr4(self.locale, "已解锁", "已解鎖", "Unlocked", "解放済")
            } else {
                tr4(self.locale, "未解锁", "未解鎖", "Locked", "未解放")
            };
            let header_lines = [
                format!(
                    "SeeD {}: {}  │  {}: {}/{}/{} ({win_pct}%)  │  {}: {}/110 ({} {}/33)",
                    tr4(self.locale, "等级", "等級", "Rank", "ランク"),
                    format_seed_rank(self.career.seed_rank),
                    tr4(self.locale, "胜/负/平", "勝/負/平", "W/L/D", "勝/負/分"),
                    self.career.wins,
                    self.career.losses,
                    self.career.draws,
                    tr4(self.locale, "收集", "收集", "Collection", "収集"),
                    self.career.unique_owned_cards(),
                    tr4(self.locale, "稀有", "稀有", "Rares", "レア"),
                    rares_owned,
                ),
                format!(
                    "{}: {}/{} (CC Group {cc_unlocked_lbl})  │  ♛ {}: {}  │  {}: {}",
                    tr4(
                        self.locale,
                        "巴拉姆学园胜场",
                        "巴拉姆學園勝場",
                        "Balamb Garden Wins",
                        "バラムガーデン勝数"
                    ),
                    self.career.balamb_garden_wins,
                    CC_UNLOCK_BALAMB_GARDEN_WINS,
                    tr4(self.locale, "女王位置", "女王位置", "Queen", "クイーン"),
                    self.data
                        .region_name(self.career.world_rules.queen_location, self.locale),
                    tr4(
                        self.locale,
                        "本地录像数",
                        "本地錄像數",
                        "Saved Replays",
                        "保存リプレイ"
                    ),
                    self.storage.replay_count(),
                ),
                String::new(),
            ];
            for line in header_lines {
                if cy >= max_y {
                    break;
                }
                buf.set_string(
                    inner.x + 1,
                    cy,
                    truncate_ellipsis(&line, inner.width.saturating_sub(2) as usize),
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }

            // 8 Regions Matrix
            for region in RegionId::ALL {
                if cy >= max_y {
                    break;
                }
                let q = if self.career.world_rules.queen_location == region {
                    "♛"
                } else {
                    " "
                };
                let c = if self.career.world_rules.carried_region == region {
                    "●"
                } else {
                    " "
                };
                let line = format!(
                    "{q}{c} {:<10} │ {:<26} │ {}",
                    truncate_ellipsis(self.data.region_name(region, self.locale), 10),
                    truncate_ellipsis(
                        &format_rules_summary(
                            self.career.world_rules.rules_for(region),
                            self.locale
                        ),
                        26
                    ),
                    trade_rule_label(self.career.world_rules.trade_rule_for(region), self.locale),
                );
                buf.set_string(
                    inner.x + 1,
                    cy,
                    truncate_ellipsis(&line, inner.width.saturating_sub(2) as usize),
                    Style::default().fg(theme.text).bg(theme.panel_bg_alt),
                );
                cy += 1;
            }
        } else {
            // Tab 1: Queen 5-Card Quest + CC Group 8-Member Chain + GF Trials
            let q_hdr = tr4(
                self.locale,
                "── ♛ 卡牌女王 5 卡创作任务链 ──",
                "── ♛ 卡牌女王 5 卡創作任務鏈 ──",
                "── ♛ Queen of Cards 5-Card Quest ──",
                "── ♛ カードクイーン 5枚創作クエスト ──",
            );
            if cy < max_y {
                buf.set_string(
                    inner.x + 1,
                    cy,
                    q_hdr,
                    Style::default()
                        .fg(theme.warning)
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }
            for step in &self.data.world.queen_quest {
                if cy >= max_y {
                    break;
                }
                let done = self
                    .career
                    .queen_quest_completed
                    .get(usize::from(step.step.saturating_sub(1)))
                    .copied()
                    .unwrap_or(false);
                let mark = if done { "✓" } else { "○" };
                let line = format!(
                    " {mark} #{}: {} → {} ({})",
                    step.step,
                    self.data.card_name(step.lose_card_id, self.locale),
                    self.data.card_name(step.created_card_id, self.locale),
                    self.data.npc_name(&step.target_npc_id, self.locale),
                );
                buf.set_string(
                    inner.x + 1,
                    cy,
                    truncate_ellipsis(&line, inner.width.saturating_sub(2) as usize),
                    Style::default()
                        .fg(if done { theme.positive } else { theme.text })
                        .bg(theme.panel_bg),
                );
                cy += 1;
            }

            cy += 1;
            if cy < max_y {
                let rag_lbl = if self.career.is_ragnarok_cc_unlocked() {
                    tr4(self.locale, "已解锁", "已解鎖", "Unlocked", "解放済")
                } else {
                    tr4(self.locale, "未解锁", "未解鎖", "Locked", "未解放")
                };
                let cc_hdr = format!("── CC Group (8) · Ragnarok: {rag_lbl} ──");
                buf.set_string(
                    inner.x + 1,
                    cy,
                    &cc_hdr,
                    Style::default()
                        .fg(theme.accent_alt)
                        .bg(theme.panel_bg_alt)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }
            let cc_summary: Vec<String> = self
                .data
                .world
                .cc_group
                .iter()
                .map(|m| {
                    let mark = if self.career.cc_defeated.contains(&m.npc_id) {
                        "✓"
                    } else if self
                        .career
                        .is_cc_member_unlocked(&m.npc_id, self.data.world)
                    {
                        "▸"
                    } else {
                        "🔒"
                    };
                    format!("{mark}{}", cc_rank_label(&m.rank, self.locale))
                })
                .collect();
            if cy < max_y {
                buf.set_string(
                    inner.x + 1,
                    cy,
                    truncate_ellipsis(
                        &cc_summary.join("  "),
                        inner.width.saturating_sub(2) as usize,
                    ),
                    Style::default().fg(theme.text).bg(theme.panel_bg_alt),
                );
                cy += 2;
            }

            if cy < max_y {
                let t_hdr = tr4(
                    self.locale,
                    "── ⚔ GF / 遗迹 / UFO 试炼清单 ──",
                    "── ⚔ GF / 遺跡 / UFO 試煉清單 ──",
                    "── ⚔ GF / Relic / UFO Trials ──",
                    "── ⚔ GF・遺跡・UFO 試練一覧 ──",
                );
                buf.set_string(
                    inner.x + 1,
                    cy,
                    t_hdr,
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.panel_bg_alt)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }
            for t in &self.data.world.gf_trials {
                if cy >= max_y {
                    break;
                }
                let done = self.career.completed_trials.contains(&t.id);
                let mark = if done {
                    "✓"
                } else if self.career.is_trial_unlocked(&t.id, self.data.world) {
                    "⚔"
                } else {
                    "🔒"
                };
                let line = format!(
                    " {mark} {} [SeeD {}]",
                    trial_display_name(&t.id, self.locale),
                    format_seed_rank(t.min_seed_rank)
                );
                buf.set_string(
                    inner.x + 1,
                    cy,
                    truncate_ellipsis(&line, inner.width.saturating_sub(2) as usize),
                    Style::default()
                        .fg(if done {
                            theme.positive
                        } else {
                            theme.text_muted
                        })
                        .bg(theme.panel_bg_alt),
                );
                cy += 1;
            }
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[←/→] 切换页签",
                    "[←/→] 切換頁籤",
                    "[←/→] Switch Tab",
                    "[←/→] タブ切替",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 返回世界地图",
                    "[Esc] 返回世界地圖",
                    "[Esc] Back to World",
                    "[Esc] マップへ戻る",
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
    // Career Rule-Mix Prompt & Career Match Report Modals
    // -----------------------------------------------------------------------

    pub(super) fn render_rule_mix_modal(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        npc_id: &str,
        region: RegionId,
        cursor: usize,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let portrait = if area.width >= 96
            && area.height >= 28
            && self.graphics_mode == GraphicsMode::Halfblock
        {
            self.sprites
                .portrait(npc_id)
                .and_then(|s| s.sprite.get_section(24, 30))
        } else {
            None
        };
        let portrait_w = if portrait.is_some() { 25 } else { 0 };
        let w = (if portrait.is_some() { 96u16 } else { 76u16 }).min(area.width.saturating_sub(4));
        let show_survey =
            self.career.exchange.rule_survey_tickets > 0 && self.rule_survey.is_none();
        let base_h = if self.rule_survey.is_some() {
            20u16
        } else if show_survey {
            16
        } else {
            13
        };
        let h = base_h
            .max(if portrait.is_some() {
                if show_survey { 24 } else { 21 }
            } else {
                0
            })
            .min(area.height.saturating_sub(2));
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let title = tr4(
            self.locale,
            "⚠ 异地规则混合提议 · Rule Mixing",
            "⚠ 異地規則混合提議 · Rule Mixing",
            "⚠ Foreign Rules Detected · Rule Mixing",
            "⚠ ルール混合の提案 · Rule Mixing",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(title), true, theme);
        {
            let buf = frame.buffer_mut();
            let mut lines = vec![
                format!(
                    "{}: {}",
                    self.data.npc_name(npc_id, self.locale),
                    tr4(
                        self.locale,
                        "「你携带了外地规则，要混合两地规则进行对局吗？」",
                        "「你攜帶了外地規則，要混合兩地規則進行對局嗎？」",
                        "\"You carry foreign rules. Mix them with local rules?\"",
                        "「他地域のルールをお持ちですね。混ぜて遊びませんか？」",
                    )
                ),
                format!(
                    "{}: {}",
                    tr4(
                        self.locale,
                        "本地区规则",
                        "本地區規則",
                        "Local Rules",
                        "地域ルール"
                    ),
                    format_rules_summary(self.career.world_rules.rules_for(region), self.locale),
                ),
                format!(
                    "{}: {}",
                    tr4(
                        self.locale,
                        "随身携带规则",
                        "隨身攜帶規則",
                        "Carried Rules",
                        "持込ルール"
                    ),
                    format_rules_summary(self.career.world_rules.carried_rules, self.locale),
                ),
                format!(
                    "{}: {}/{}",
                    tr4(
                        self.locale,
                        "已连续拒绝次数",
                        "已連續拒絕次數",
                        "Refusals so far",
                        "拒否回数"
                    ),
                    self.career.world_rules.consecutive_mix_refusals,
                    self.career.world_rules.config.max_mix_refusals.max(1),
                ),
            ];
            if let Some(survey) = &self.rule_survey {
                let candidates = |rules: RuleFlags| {
                    if rules.0 == 0 {
                        "—".into()
                    } else {
                        format_rules_summary(rules, self.locale)
                    }
                };
                lines.extend([
                    format!(
                        "{}: {}",
                        self.ui("daily.rules"),
                        format_rules_summary(survey.mixed_rules, self.locale)
                    ),
                    format!(
                        "+ {:.2}% · {}",
                        f32::from(survey.spread_chance_bps) / 100.0,
                        self.ui("world.rule_spread")
                    ),
                    format!("  {}", candidates(survey.spreadable_rules)),
                    format!(
                        "− {:.2}% · {}",
                        f32::from(survey.abolish_chance_bps) / 100.0,
                        self.ui("world.rule_abolished")
                    ),
                    format!("  {}", candidates(survey.abolishable_rules)),
                    format!("= {:.2}%", f32::from(survey.no_change_chance_bps) / 100.0),
                ]);
            }
            if let Some(grid) = portrait {
                let badge = Rect::new(inner.right() - 24, inner.y, 24, 1);
                let label = self.ui("portrait.badge_core_npc");
                draw_centered_text(
                    buf,
                    badge,
                    badge.y,
                    label,
                    Style::default().fg(theme.accent).bg(theme.panel_bg_alt),
                );
                let art = Rect::new(badge.x, badge.bottom(), badge.width, 15);
                render_grid_with_backdrop(
                    buf,
                    art,
                    Some(grid),
                    CardBackdrop::Solid(theme.panel_bg_alt),
                    theme,
                    self.graphics_mode,
                    true,
                    label,
                );
            }
            let available = inner.height.saturating_sub(if show_survey { 6 } else { 3 });
            let mut y = inner.y;
            for (i, line) in lines.iter().enumerate() {
                for row in wrap_briefing(line, inner.width.saturating_sub(2 + portrait_w) as usize)
                {
                    if y >= inner.y + available {
                        break;
                    }
                    buf.set_string(
                        inner.x + 1,
                        y,
                        row,
                        Style::default()
                            .fg(if i == 0 { theme.warning } else { theme.text })
                            .bg(theme.panel_bg),
                    );
                    y += 1;
                }
            }
        }

        let btn_area = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(3),
            inner.width,
            3u16.min(inner.height),
        );
        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "接受混合",
                    "接受混合",
                    "Accept Mix",
                    "混合して対戦",
                ),
                theme.warning,
            ),
            ButtonSpec::new(
                tr4(self.locale, "拒绝混合", "拒絕混合", "Refuse", "断る"),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(self.locale, "取消", "取消", "Cancel", "キャンセル"),
                theme.border,
            ),
        ];
        self.hits.modal_button_rects = render_button_bar(
            frame,
            btn_area,
            &specs,
            cursor,
            cursor < 3,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        );
        if show_survey {
            let label = format!(
                "{} ({}: 1)",
                self.ui("exchange.rule_survey_ticket"),
                self.ui("exchange.cost")
            );
            let ticket = [ButtonSpec::new(&label, theme.positive)];
            let rect = Rect::new(btn_area.x, btn_area.y.saturating_sub(3), btn_area.width, 3);
            self.hits.modal_button_rects.extend(render_button_bar(
                frame,
                rect,
                &ticket,
                0,
                cursor == 3,
                ButtonOrientation::Horizontal,
                1,
                theme,
                &glyphs,
            ));
        }
    }

    pub(super) fn activate_rule_mix_choice(
        &mut self,
        npc_id: String,
        region: RegionId,
        choice: usize,
    ) {
        if choice == 3 && self.rule_survey.is_none() && self.career.exchange.rule_survey_tickets > 0
        {
            match self.career.use_rule_survey_ticket(region) {
                Ok(survey) => {
                    self.rule_survey = Some(survey);
                    self.save_career_quietly();
                    self.modal = ActiveModal::RuleMixPrompt {
                        npc_id,
                        region,
                        cursor: 0,
                    };
                }
                Err(ttt_core::ExchangeError::NoSurveyTicket) => {
                    self.push_toast(self.ui("exchange.insufficient"))
                }
                Err(_) => self.push_toast(format!("⚠ {}", self.ui("exchange.rule_survey_ticket"))),
            }
            return;
        }
        self.rule_survey = None;
        match choice {
            0 => {
                self.modal = ActiveModal::None;
                self.start_career_npc_match(&npc_id, true);
            }
            1 => {
                let dropped = self.career.world_rules.refuse_rule_mix(region);
                self.save_career_quietly();
                if dropped {
                    self.modal = ActiveModal::None;
                    self.push_toast(tr4(
                        self.locale,
                        "对方放弃了混合提议，将仅按本地区规则开赛！",
                        "對方放棄了混合提議，將僅按本地區規則開賽！",
                        "Opponent dropped mixing — playing with local rules only!",
                        "相手は混合を諦め、地域ルールのみで開始します！",
                    ));
                    self.start_career_npc_match(&npc_id, false);
                } else {
                    self.modal = ActiveModal::RuleMixPrompt {
                        npc_id,
                        region,
                        cursor: 1,
                    };
                }
            }
            _ => {
                self.modal = ActiveModal::None;
            }
        }
    }

    pub(super) fn render_career_report_modal(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        view: &CareerReportView,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let w = 62u16.min(area.width.saturating_sub(4));
        let h = 16u16.min(area.height.saturating_sub(2));
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(&view.title), true, theme);

        let mut lines: Vec<String> = Vec::new();
        if let Some(ref rep) = view.report {
            if !rep.cards_gained.is_empty() {
                let names: Vec<&str> = rep
                    .cards_gained
                    .iter()
                    .map(|&c| self.data.card_name(c, self.locale))
                    .collect();
                lines.push(format!(
                    "+ {}: {}",
                    tr4(self.locale, "获得卡牌", "獲得卡牌", "Gained", "獲得カード"),
                    names.join(", ")
                ));
            }
            if !rep.cards_lost.is_empty() {
                let names: Vec<&str> = rep
                    .cards_lost
                    .iter()
                    .map(|&c| self.data.card_name(c, self.locale))
                    .collect();
                lines.push(format!(
                    "- {}: {}",
                    tr4(self.locale, "失去卡牌", "失去卡牌", "Lost", "喪失カード"),
                    names.join(", ")
                ));
            }
            if rep.balamb_rules_reset {
                lines.push(
                    tr4(
                        self.locale,
                        "↺ 巴拉姆地区全部特殊规则已重置！",
                        "↺ 巴拉姆地區全部特殊規則已重置！",
                        "↺ All special rules in Balamb were cleared!",
                        "↺ バラム地域の特殊ルールが初期化されました！",
                    )
                    .to_string(),
                );
            }
            match rep.rule_mix_outcome {
                RuleMixOutcome::Spread { region, rule_bit } => {
                    lines.push(format!(
                        "★ {}: {} ← {}",
                        tr4(
                            self.locale,
                            "规则传播",
                            "規則傳播",
                            "Rule Spread",
                            "ルール伝播"
                        ),
                        self.data.region_name(region, self.locale),
                        rule_flag_label(rule_bit, self.locale),
                    ));
                }
                RuleMixOutcome::Abolished { region, rule_bit } => {
                    lines.push(format!(
                        "★ {}: {} ✕ {}",
                        tr4(
                            self.locale,
                            "规则废除",
                            "規則廢除",
                            "Rule Abolished",
                            "ルール廃除"
                        ),
                        self.data.region_name(region, self.locale),
                        rule_flag_label(rule_bit, self.locale),
                    ));
                }
                RuleMixOutcome::Nothing | RuleMixOutcome::NotApplicable => {}
            }
            if let Some((reg, tr)) = rep.trade_economy_event.spread_to {
                lines.push(format!(
                    "◆ {}: {} → {}",
                    tr4(
                        self.locale,
                        "交易规则变化",
                        "交易規則變化",
                        "Trade Rule Spread",
                        "トレード規約変化"
                    ),
                    self.data.region_name(reg, self.locale),
                    trade_rule_label(tr, self.locale),
                ));
            }
            if let Some(reg) = rep.trade_economy_event.degenerated_region {
                lines.push(format!(
                    "◆ {}: {} → {}",
                    tr4(
                        self.locale,
                        "交易规则退化",
                        "交易規則退化",
                        "Trade Degenerated",
                        "トレード規約退化"
                    ),
                    self.data.region_name(reg, self.locale),
                    trade_rule_label(TradeRule::One, self.locale),
                ));
            }
            if let Some(dest) = rep.queen_moved_to {
                lines.push(format!(
                    "♛ {}: {}",
                    tr4(
                        self.locale,
                        "卡牌女王已前往",
                        "卡牌女王已前往",
                        "Queen of Cards moved to",
                        "カードクイーン移動先"
                    ),
                    self.data.region_name(dest, self.locale),
                ));
            }
            for &(_, created_id, ref holder_npc) in &rep.queen_quest_created {
                lines.push(format!(
                    "♛ {}: {} ({})",
                    tr4(
                        self.locale,
                        "女王创作新稀有卡",
                        "女王創作新稀有卡",
                        "Queen created new Rare",
                        "新レアカード誕生"
                    ),
                    self.data.card_name(created_id, self.locale),
                    self.data.npc_name(holder_npc, self.locale),
                ));
            }
            if rep.caraway_ifrit_triggered {
                lines.push(
                    tr4(
                        self.locale,
                        "★ 卡威上校事件触发：Ifrit 移至 FH 马蒂内，卡威开始使用 Rinoa！",
                        "★ 卡威上校事件觸發：Ifrit 移至 FH 馬蒂內，卡威開始使用 Rinoa！",
                        "★ Caraway event: Ifrit moved to Martine (FH), Caraway now plays Rinoa!",
                        "★ カーウェイ大佐イベント：イフリートがFHへ移動、リノア解禁！",
                    )
                    .to_string(),
                );
            }
            if let Some(ref cc_id) = rep.cc_defeated_now {
                lines.push(format!(
                    "★ CC Group {}: {}",
                    tr4(self.locale, "击败成员", "擊敗成員", "Defeated", "撃破"),
                    self.data.npc_name(cc_id, self.locale),
                ));
            }
            if rep.ragnarok_unlocked {
                lines.push(
                    tr4(
                        self.locale,
                        "★ 终局解锁：Ragnarok 飞空艇 CC Group 稀有卡追回现已开放！",
                        "★ 終局解鎖：Ragnarok 飛空艇 CC Group 稀有卡追回現已開放！",
                        "★ ENDGAME UNLOCKED: Ragnarok CC Group rare recovery is open!",
                        "★ ラグナロク飛空艇 CC団レア回収が解放されました！",
                    )
                    .to_string(),
                );
            }
            if rep.seed_rank_after > rep.seed_rank_before {
                lines.push(format!(
                    "★ {}: {} → {}!",
                    tr4(
                        self.locale,
                        "SeeD 牌手晋升",
                        "SeeD 牌手晉升",
                        "SeeD Rank Up",
                        "SeeDランク昇格"
                    ),
                    format_seed_rank(rep.seed_rank_before),
                    format_seed_rank(rep.seed_rank_after),
                ));
            }
        } else if view.trial_won {
            if view.trial_rewards.is_empty() {
                lines.push(
                    tr4(
                        self.locale,
                        "★ 试炼通关！（奖励卡牌已收录于收藏册）",
                        "★ 試煉通關！（獎勵卡牌已收錄於收藏冊）",
                        "★ Trial Cleared! (Reward card already collected)",
                        "★ 試練クリア！（報酬カードは既に所持済）",
                    )
                    .to_string(),
                );
            } else {
                let names: Vec<&str> = view
                    .trial_rewards
                    .iter()
                    .map(|&c| self.data.card_name(c, self.locale))
                    .collect();
                lines.push(format!(
                    "★ {}: {}",
                    tr4(
                        self.locale,
                        "试炼通关！获得稀有卡",
                        "試煉通關！獲得稀有卡",
                        "Trial Cleared! Reward",
                        "試練突破！獲得"
                    ),
                    names.join(", "),
                ));
            }
        } else {
            lines.push(
                tr4(
                    self.locale,
                    "试炼未通过，可调整卡组后再次挑战！",
                    "試煉未通過，可調整卡組後再次挑戰！",
                    "Trial failed — adjust your deck and try again!",
                    "試練失敗 — デッキを調整して再挑戦してください！",
                )
                .to_string(),
            );
        }

        if lines.is_empty() {
            lines.push(
                tr4(
                    self.locale,
                    "职业生涯存档已自动保存。",
                    "職業生涯存檔已自動保存。",
                    "Career progress saved automatically.",
                    "キャリアセーブを自動保存しました。",
                )
                .to_string(),
            );
        }

        {
            let buf = frame.buffer_mut();
            for (i, line) in lines.iter().enumerate() {
                let y = inner.y + i as u16;
                if y + 3 >= inner.y + inner.height {
                    break;
                }
                buf.set_string(
                    inner.x + 1,
                    y,
                    truncate_ellipsis(line, inner.width.saturating_sub(2) as usize),
                    Style::default().fg(theme.text).bg(theme.panel_bg),
                );
            }
        }

        let btn_area = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(3),
            inner.width,
            3u16.min(inner.height),
        );
        let specs = [ButtonSpec::new(
            tr4(
                self.locale,
                "[Enter] 返回世界地图",
                "[Enter] 返回世界地圖",
                "[Enter] Return to World Map",
                "[Enter] ワールドマップへ",
            ),
            theme.accent,
        )];
        self.hits.modal_button_rects = render_button_bar(
            frame,
            btn_area,
            &specs,
            0,
            true,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        );
    }

    pub(super) fn render_confirm_reset_career_modal(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        cursor: usize,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let w = 54u16.min(area.width.saturating_sub(4));
        let h = 10u16.min(area.height.saturating_sub(2));
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let title = tr4(
            self.locale,
            "⚠ 二次确认：重置职业生涯",
            "⚠ 二次確認：重置職業生涯",
            "⚠ Confirm Career Reset",
            "⚠ キャリア初期化の確認",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(title), true, theme);
        draw_centered_text(
            frame.buffer_mut(),
            inner,
            inner.y + 1,
            tr4(
                self.locale,
                "确定清空全部收集、世界规则与任务进度并从 7 张新手卡重新开始？",
                "確定清空全部收集、世界規則與任務進度並從 7 張新手卡重新開始？",
                "Erase all collection, world rules & quest progress and restart with 7 starter cards?",
                "全コレクション・地域ルール・進行を初期化し、初期7枚からやり直しますか？",
            ),
            Style::default()
                .fg(theme.warning)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
        let btn_area = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(3),
            inner.width,
            3u16.min(inner.height),
        );
        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "取消保留",
                    "取消保留",
                    "Cancel (Keep Save)",
                    "キャンセル",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "确认重置",
                    "確認重置",
                    "Confirm Reset",
                    "初期化を実行",
                ),
                theme.opponent_red,
            ),
        ];
        self.hits.modal_button_rects = render_button_bar(
            frame,
            btn_area,
            &specs,
            cursor,
            true,
            ButtonOrientation::Horizontal,
            2,
            theme,
            &glyphs,
        );
    }
}
