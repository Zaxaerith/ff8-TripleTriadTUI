// SPDX-License-Identifier: GPL-3.0-only
//! Core deterministic rules engine, canonical card/world data, `BotView`
//! isolation, `TTPos` serialization, replay records, and i18n for Triple Triad TUI.

pub mod achievements;
pub mod bot_view;
pub mod cards;
pub mod career;
pub mod chronicle;
pub mod daily;
pub mod draft;
pub mod exchange;
pub mod i18n;
pub mod preview;
pub mod puzzles;
pub mod replay;
pub mod rng;
pub mod rules;
pub mod state;
pub mod tournament;
pub mod ttpos;
pub mod tutorial;
pub mod types;
pub mod workshop;
pub mod world;

// Frozen Wave 1 foundational exports (MUST remain backwards-compatible).
pub use i18n::{I18nError, I18nTable, Locale, LocalizedEntry, pick4};
pub use types::{CardId, CellIdx, Dir, Element, Owner, RuleFlags, RuleProfile, TradeRule};

// Wave 1 Track A (`ttt core`) public exports.
pub use bot_view::{BotView, OpponentPoolPrior};
pub use cards::{
    CARD_COUNT, CARDS_PER_LEVEL, CardCatalog, CardCatalogError, CardCategory, CardDef, CardRanks,
    FIRST_RARE_CARD_ID, LEVEL_COUNT, PUPU_CARD_ID,
};
pub use replay::{ReplayError, ReplayRecord, ReplayRound};
pub use rng::Mulberry32;
pub use rules::{
    PlacementOutcome, RuleError, TradeSettlement, TradeTransfer, ai_choose_trade_slots,
    deal_npc_hand, diff_claim_count, draw_random_owned_hand, element_modifier, generate_elements,
    resolve_placement, resolve_trade, try_resolve_placement,
};
pub use state::{
    BoardCell, CaptureCause, FlipEvent, HandEntry, MatchConfig, MatchError, MatchOutcome,
    MatchPhase, MatchState, MoveAction, MoveResolution, RoundOutcome,
    SUDDEN_DEATH_DRAW_OFFER_THRESHOLD, SpecialBanner,
};
pub use ttpos::{TTPos, TTPosError, TTPosHandCard};

// Wave 2 Track A (`W2-A1`) canonical world & career exports.
pub use career::{
    CAREER_SCHEMA_VERSION, CC_UNLOCK_BALAMB_GARDEN_WINS, COMMON_CARD_COUNT, CareerError,
    CareerMatchReport, CareerProfile, IFRIT_CARD_ID, MAX_COMMON_COPIES, NPC_BALAMB_RULE_RESETTER,
    NPC_CC_KING, NPC_DOLLET_ARTIST_SON, NPC_GENERAL_CARAWAY, NPC_MASTER_MARTINE,
    NPC_QUEEN_CRASH_SITE, NPC_QUEEN_OF_CARDS, NPC_RAGNAROK_CC_DIAMOND, NpcMatchSetup,
    QUISTIS_CARD_ID, RINOA_CARD_ID, RareHolder, STARTER_HAND_CARD_IDS,
};
pub use world::{
    AiTier, CcGroupMember, FieldRuleConfig, GfTrialDef, NpcDef, NpcRoleTag, QueenQuestStep,
    REGION_COUNT, RegionDef, RegionId, RuleMixOutcome, SublocationDef, TradeEconomyEvent,
    WorldCatalog, WorldCatalogError, WorldRulesState, rule_bit_to_name, rule_from_field_byte,
    rule_name_to_bit,
};

// Wave 3 Track A (`W3-A1`) endgame puzzles & Balamb Garden 5-lesson tutorial exports.
pub use puzzles::{
    LocalizedText, PuzzleCatalog, PuzzleDef, PuzzleDifficulty, PuzzleError, PuzzleGoal,
    PuzzleProgress, PuzzleSession, PuzzleStatus, PuzzleStepOutcome, verify_puzzle_solvable,
};
pub use tutorial::{
    CoachingFeedback, TUTORIAL_LESSON_COUNT, TutorialCatalog, TutorialError, TutorialLesson,
    TutorialProgress, TutorialSession, TutorialStep, TutorialStepResult,
};

// Wave 5 Track A (`W5-A1`) v1.1.0 advanced backend exports:
// endgame workshop, offline daily challenge, and achievements hall of honour.
pub use achievements::{
    ACHIEVEMENT_COUNT, ACHIEVEMENT_SCHEMA_VERSION, AchievementDef, AchievementId,
    AchievementProgress, AchievementTier, FULL_COLLECTION_TARGET, PlayerStats, RARE_CARD_TARGET,
    evaluate_achievements, is_satisfied, preview_achievements,
};
pub use daily::{
    DAILY_CARDS_PER_SIDE, DAILY_SCHEMA_VERSION, DAILY_THEME_COUNT, DAILY_THEMES, DailyChallenge,
    DailyGoal, DailyHistory, DailyMedal, DailyMedalTargets, DailyOutcome, DailyRecord, DailyTheme,
    compose_date, daily_seed, date_parts, day_serial, days_in_month, deck_names, is_leap_year,
    is_valid_date, next_date, previous_date, theme_for_date,
};
pub use workshop::{
    WORKSHOP_HISTORY_LIMIT, WORKSHOP_SCHEMA_VERSION, WORKSHOP_SLOT_COUNT, WorkshopDraft,
    WorkshopDraftSlot, WorkshopEditor, WorkshopError, WorkshopStorage, WorkshopText,
    WorkshopValidationIssue, validate_draft,
};

pub use draft::{
    DRAFT_ABOLISH_COST, DRAFT_HONOR_BONUS, DRAFT_OFFER_SIZE, DRAFT_REGIONS, DRAFT_ROUND_COUNT,
    DRAFT_STAGE_COUNT, DRAFT_WIN_POINTS, DraftError, DraftHistory, DraftMode, DraftPhase,
    DraftReward, DraftRewardOptions, DraftRunState, DraftStage,
};
pub use exchange::{
    DEFAULT_CARD_BACK_ID, EXCHANGE_CATALOG, ExchangeError, ExchangeItem, ExchangeReceipt,
    ExchangeState, QueenRadar, RuleSurvey,
};

pub use chronicle::{
    CardChronicle, CardStatsRecord, ChronicleError, ChronicleSort, RARE_CARD_TIMELINE_LIMIT,
    RareCardEventKind, RareCardTimelineEntry,
};
pub use preview::{MovePreview, preview_hand_slot_all_cells, simulate_move_preview};
pub use tournament::{
    SimulatedBracketMatch, TOURNAMENT_ENTRANT_COUNT, TOURNAMENT_PLAYER_ID, TOURNAMENT_ROUND_COUNT,
    TournamentBracketMatch, TournamentBracketRound, TournamentEntrant, TournamentError,
    TournamentHistory, TournamentNpc, TournamentOpponentScout, TournamentRound, TournamentRunState,
    TournamentStatus,
};
