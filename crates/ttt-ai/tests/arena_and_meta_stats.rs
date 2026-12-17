// SPDX-License-Identifier: GPL-3.0-only
//! Integration tests for the Wave 5 `ttt-ai` research platform:
//! arena (builtin / external TTI), deterministic 110-card meta statistics and the
//! `ttt-engine` CLI subcommands (`solve`, `analyze`, `legal`, `arena`, `meta-stats`),
//! plus TTI v1 stdio backward compatibility.

use std::collections::HashSet;
use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use ttt_ai::{
    AiDifficulty, ArenaConfig, ArenaParticipant, ENGINE_NAME, ENGINE_VERSION, MetaRulePreset,
    MetaStatsConfig, canonical_catalog, run_arena, run_meta_stats,
};
use ttt_core::RuleFlags;

/// Open, perfect-information starting position.
const OPEN_START: &str = ".,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 0,1,2,3,4 5,6,7,8,9";
/// Same position with the `Open` rule bit set.
const OPEN_START_WITH_OPEN_RULE: &str =
    ".,.,.,.,.,.,.,.,./......... B 01:ps1:one 0 0,1,2,3,4 5,6,7,8,9";
/// Closed position: opponent hand is hidden behind `?`.
const CLOSED_START: &str = ".,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 0,1,2,3,4 ?,?,?,?,?";
/// Complete-information 4-empty-cell endgame (player 3 cards, opponent 2 cards).
const OPEN_ENDGAME: &str =
    "B004,B005,R006,B007,R008,.,.,.,./......... B 00:ps1:one 0 9,10,11 12,13";

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_ttt-engine")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("ttt-engine CLI must spawn")
}

#[track_caller]
fn assert_exit(out: &Output, expected: i32) {
    let actual = out.status.code().unwrap_or(-1);
    assert_eq!(
        actual,
        expected,
        "unexpected exit code (expected {expected}, got {actual})\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[track_caller]
fn json_of(out: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!(
            "stdout is not valid JSON: {err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn notation_like(token: &str) -> bool {
    let Some((slot, cell)) = token.split_once('@') else {
        return false;
    };
    slot.parse::<u8>().is_ok() && cell.parse::<u8>().is_ok()
}

#[track_caller]
fn assert_wdl(wdl: &Value) {
    let arr = wdl.as_array().expect("wdl_permille must be an array");
    assert_eq!(arr.len(), 3, "wdl_permille must have 3 entries");
    let sum: i64 = arr
        .iter()
        .map(|x| x.as_i64().expect("wdl entry must be an integer"))
        .sum();
    assert_eq!(sum, 1000, "wdl_permille must sum to 1000");
}

// ---------------------------------------------------------------------------
// Arena (library API)
// ---------------------------------------------------------------------------

#[test]
fn grandmaster_vs_novice_mirrored_arena_is_overwhelming() {
    let catalog = canonical_catalog();
    let config = ArenaConfig {
        games: 6,
        seed: 0x00C1_2025,
        rules: RuleFlags::from_bits(RuleFlags::OPEN),
        mirror_sides: true,
        ..ArenaConfig::default()
    };
    let participant_a = ArenaParticipant::Builtin(AiDifficulty::Grandmaster);
    let participant_b = ArenaParticipant::Builtin(AiDifficulty::Novice);

    let report = run_arena(catalog, &config, &participant_a, &participant_b).expect("arena run");
    assert_eq!(report.games, 6);
    assert_eq!(report.completed_games, 6);
    assert_eq!(report.timeouts_a + report.timeouts_b, 0, "no timeouts");
    assert_eq!(
        report.illegal_moves_a + report.illegal_moves_b,
        0,
        "no illegal moves"
    );
    assert_eq!(report.forfeits_a + report.forfeits_b, 0, "no forfeits");
    assert_eq!(report.wins_a + report.wins_b + report.draws, 6);
    assert!(
        report.wins_a >= 5,
        "Grandmaster must dominate Novice: {report:?}"
    );
    assert!(
        report.score_rate_a >= 0.9,
        "score rate too low: {}",
        report.score_rate_a
    );
    assert!(
        report.elo_diff > 300.0,
        "estimated Elo diff too small: {}",
        report.elo_diff
    );
    assert!(
        report.elo_ci95[0] <= report.elo_diff && report.elo_diff <= report.elo_ci95[1],
        "Elo CI must contain its point estimate: {report:?}"
    );
    assert!(report.avg_move_ms_a > 0.0);
    assert!(report.avg_game_ms > 0.0);
    assert_eq!(report.rules_hex, RuleFlags::OPEN);

    let json = serde_json::to_value(&report).expect("serialize ArenaReport");
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["participant_a"]["builtin"], "grandmaster");
    assert_eq!(json["participant_b"]["builtin"], "novice");
    assert_eq!(json["mirror_sides"], true);
    assert_eq!(json["level_range"][0], 1);
    assert_eq!(json["level_range"][1], 10);
    for key in [
        "games",
        "completed_games",
        "wins_a",
        "draws",
        "wins_b",
        "forfeits_a",
        "forfeits_b",
        "timeouts_a",
        "timeouts_b",
        "illegal_moves_a",
        "illegal_moves_b",
        "score_rate_a",
        "avg_net_score_diff",
        "avg_move_ms_a",
        "avg_move_ms_b",
        "avg_game_ms",
        "elo_diff",
        "elo_ci95",
    ] {
        assert!(json.get(key).is_some(), "arena report JSON missing {key}");
    }
    let ci = json["elo_ci95"].as_array().expect("elo_ci95 array");
    assert_eq!(ci.len(), 2);
}

#[test]
fn ttt_engine_self_mounts_as_external_tti_and_self_plays() {
    let catalog = canonical_catalog();
    // Quote the path so the commit-line parser treats a space-bearing checkout as one token.
    let external_command = format!("\"{}\"", bin());

    // Builtin Novice vs the ttt-engine binary mounted as an external TTI v1 engine.
    let report = run_arena(
        catalog,
        &ArenaConfig {
            games: 2,
            seed: 0x00E7_2025,
            ..ArenaConfig::default()
        },
        &ArenaParticipant::Builtin(AiDifficulty::Novice),
        &ArenaParticipant::ExternalTti {
            command: external_command.clone(),
            movetime_ms: 30,
        },
    )
    .expect("builtin vs external arena");
    assert_eq!(report.completed_games, 2);
    assert_eq!(report.timeouts_a + report.timeouts_b, 0);
    assert_eq!(
        report.illegal_moves_a + report.illegal_moves_b,
        0,
        "external engine must only play legal moves: {report:?}"
    );
    assert_eq!(report.forfeits_a + report.forfeits_b, 0);
    assert_eq!(report.wins_a + report.wins_b + report.draws, 2);
    assert!(report.avg_move_ms_b > 0.0, "external latency recorded");

    let json = serde_json::to_value(&report).expect("serialize external arena");
    assert_eq!(json["participant_b"]["external_tti"]["movetime_ms"], 30);
    assert!(
        json["participant_b"]["external_tti"]["command"]
            .as_str()
            .is_some_and(|c| c.contains("ttt-engine")),
        "command should be recorded: {json}"
    );

    // External vs external (ttt-engine self-mount against itself).
    let self_play = run_arena(
        catalog,
        &ArenaConfig {
            games: 2,
            seed: 0x00E8_2025,
            ..ArenaConfig::default()
        },
        &ArenaParticipant::ExternalTti {
            command: external_command.clone(),
            movetime_ms: 20,
        },
        &ArenaParticipant::ExternalTti {
            command: external_command,
            movetime_ms: 20,
        },
    )
    .expect("external vs external arena");
    assert_eq!(self_play.completed_games, 2);
    assert_eq!(self_play.timeouts_a + self_play.timeouts_b, 0);
    assert_eq!(self_play.illegal_moves_a + self_play.illegal_moves_b, 0);
    assert_eq!(self_play.forfeits_a + self_play.forfeits_b, 0);
    assert_eq!(self_play.wins_a + self_play.wins_b + self_play.draws, 2);
}

// ---------------------------------------------------------------------------
// Meta statistics (library API)
// ---------------------------------------------------------------------------

#[test]
fn meta_stats_static_profile_covers_all_cards_and_is_deterministic() {
    let catalog = canonical_catalog();
    let config = MetaStatsConfig {
        preset: MetaRulePreset::OpenBasic,
        games: 0,
        seed: 123,
        ..MetaStatsConfig::default()
    };
    let first = run_meta_stats(catalog, &config);
    let second = run_meta_stats(catalog, &config);
    assert_eq!(first, second, "meta stats must be fully deterministic");

    assert_eq!(first.schema_version, 1);
    assert_eq!(first.card_count, 110);
    assert_eq!(first.games, 0);
    assert_eq!(first.static_profiles.len(), 110);
    assert_eq!(first.sim_stats.len(), 110);
    assert_eq!(first.top_overall.len(), 10);
    assert_eq!(first.level_rankings.len(), 10);
    assert_eq!(first.recommended_deck.card_ids.len(), 5);

    for (idx, profile) in first.static_profiles.iter().enumerate() {
        assert_eq!(usize::from(profile.card_id), idx);
        let r = &profile.ranks;
        assert_eq!(profile.rank_sum, r.up + r.right + r.down + r.left);
        assert_eq!(
            profile.corner_best,
            profile
                .corner_nw
                .max(profile.corner_ne)
                .max(profile.corner_sw)
                .max(profile.corner_se)
        );
        assert_eq!(
            profile.edge_best,
            profile
                .edge_north
                .max(profile.edge_west)
                .max(profile.edge_east)
                .max(profile.edge_south)
        );
        assert_eq!(
            profile.center_anti_flip,
            r.up.min(r.right).min(r.down).min(r.left)
        );
        assert!(profile.a_count <= 4);
        assert!(profile.static_score > 0.0 && profile.static_score.is_finite());
        assert!(profile.level_efficiency > 0.0 && profile.level_efficiency.is_finite());
    }

    let unique_ids: HashSet<_> = first.recommended_deck.card_ids.iter().collect();
    assert_eq!(
        unique_ids.len(),
        5,
        "recommended deck must be five unique cards"
    );
    assert_eq!(first.recommended_deck.names.len(), 5);
    for ranking in &first.level_rankings {
        assert!((1..=10).contains(&ranking.level));
        assert_eq!(ranking.top_cards.len(), config.top_per_level);
        for (i, entry) in ranking.top_cards.iter().enumerate() {
            assert_eq!(entry.rank, i + 1);
        }
    }

    let json = serde_json::to_value(&first).expect("serialize MetaStatsReport");
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["card_count"], 110);
    assert_eq!(json["static_profiles"].as_array().unwrap().len(), 110);
    assert_eq!(json["sim_stats"].as_array().unwrap().len(), 110);
    assert_eq!(json["level_rankings"].as_array().unwrap().len(), 10);
    assert_eq!(
        json["recommended_deck"]["card_ids"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
}

#[test]
fn meta_stats_simulation_is_deterministic_across_rule_presets() {
    let catalog = canonical_catalog();
    let config = MetaStatsConfig {
        preset: MetaRulePreset::OpenSamePlus,
        games: 4,
        seed: 0x5EED,
        top_per_level: 2,
        ..MetaStatsConfig::default()
    };
    let first = run_meta_stats(catalog, &config);
    let second = run_meta_stats(catalog, &config);
    assert_eq!(first, second, "simulation must be deterministic");

    assert_eq!(first.games, 4);
    assert_eq!(first.preset, MetaRulePreset::OpenSamePlus);
    assert_eq!(
        first.rules_hex,
        RuleFlags::OPEN | RuleFlags::SAME | RuleFlags::PLUS
    );
    let appearances: u64 = first
        .sim_stats
        .iter()
        .map(|stat| u64::from(stat.appearances))
        .sum();
    assert_eq!(
        appearances,
        4 * 10,
        "every game involves all ten dealt cards"
    );
    for stat in &first.sim_stats {
        assert_eq!(
            stat.appearances,
            stat.wins + stat.draws + stat.losses,
            "per-card W/D/L must sum to appearances"
        );
        assert!((0.0..=1.0).contains(&stat.win_rate));
        assert!(stat.composite_score.is_finite());
    }
    assert!(
        first
            .level_rankings
            .iter()
            .all(|ranking| ranking.top_cards.len() == 2),
        "--top 2 per level"
    );
    assert_eq!(first.recommended_deck.card_ids.len(), 5);
    // clamp(4 / 5, 4, 22) == 4 validation games.
    assert_eq!(first.recommended_deck.validation_games, 4);
    let json = serde_json::to_value(&first).expect("serialize simulated report");
    assert_eq!(json["preset"], "open-same-plus");
    assert_eq!(json["games"], 4);
}

// ---------------------------------------------------------------------------
// CLI: solve / analyze / legal
// ---------------------------------------------------------------------------

#[test]
fn cli_solve_exact_solution_and_exit_codes() {
    // Exact solve with exit code 0.
    let out = run_cli(&["solve", OPEN_ENDGAME, "--json"]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["status"], "solved");
    assert_eq!(v["exact"], true);
    assert_eq!(v["remaining_cells"], 4);
    assert_eq!(v["legal_moves"], 12);
    let best = v["best_move"].as_str().expect("best_move string");
    assert!(notation_like(best), "best_move must be slot@cell: {best}");
    assert!(
        v["best_move_detail"]["card_name"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
    );
    assert!(v["score_diff"].is_number());
    assert_wdl(&v["wdl_permille"]);
    let pv = v["pv"].as_array().expect("pv array");
    assert_eq!(pv.len(), 4, "4 empty cells => 4-ply principal variation");
    assert!(
        pv.iter()
            .all(|m| notation_like(m.as_str().expect("pv move string")))
    );
    assert!(v["nodes"].as_u64().is_some_and(|nodes| nodes > 0));
    assert!(v["depth"].as_u64().is_some_and(|d| d >= 1));

    // Budget exhaustion via --nodes => exit code 4.
    let out = run_cli(&["solve", OPEN_ENDGAME, "--nodes", "1", "--json"]);
    assert_exit(&out, 4);
    let v = json_of(&out);
    assert_eq!(v["status"], "budget_exhausted");
    assert_eq!(v["exact"], false);
    assert_eq!(v["max_nodes"], 1);

    // Budget exhaustion via --movetime on a full 9-cell solve => exit code 4.
    let out = run_cli(&["solve", OPEN_START, "--movetime", "1", "--json"]);
    assert_exit(&out, 4);
    let v = json_of(&out);
    assert_eq!(v["status"], "budget_exhausted");
    assert_eq!(v["exact"], false);
    assert_eq!(v["movetime_ms"], 1);

    // Closed positions (hidden '?') are rejected with exit code 2.
    let out = run_cli(&["solve", CLOSED_START]);
    assert_exit(&out, 2);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("complete information") || stderr.contains("analyze"),
        "stderr should explain solve needs complete information: {stderr}"
    );

    // Invalid TTPos, zero budget and unknown flag => exit code 2.
    for args in [
        vec!["solve", "not-a-ttpos"],
        vec!["solve", OPEN_ENDGAME, "--nodes", "0"],
        vec!["solve", OPEN_ENDGAME, "--movetime", "0"],
        vec!["solve", OPEN_ENDGAME, "--bogus", "1"],
    ] {
        let out = run_cli(&args);
        assert_exit(&out, 2);
    }
}

#[test]
fn cli_analyze_multipv_open_and_closed_positions() {
    // Open / perfect-information position.
    let out = run_cli(&[
        "analyze",
        OPEN_START,
        "--multipv",
        "3",
        "--movetime",
        "80",
        "--difficulty",
        "tactician",
        "--seed",
        "7",
        "--json",
    ]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["side"], "player");
    assert_eq!(v["turn"], "player");
    assert_eq!(v["ply"], 0);
    assert_eq!(v["perfect_information"], true);
    assert_eq!(v["open_rule"], false);
    assert_eq!(v["difficulty"], "tactician");
    assert_eq!(v["goal"], "diff");
    assert_eq!(v["seed"], 7);
    assert_eq!(v["multipv_requested"], 3);
    assert!(v["nodes"].as_u64().is_some_and(|nodes| nodes > 0));

    let lines = v["lines"].as_array().expect("lines array");
    assert_eq!(lines.len(), 3, "--multipv 3 must return 3 ranked lines");
    let mut seen = HashSet::new();
    for (idx, line) in lines.iter().enumerate() {
        assert_eq!(line["rank"], (idx + 1) as u64);
        let mv = line["best_move"].as_str().expect("best_move");
        assert!(notation_like(mv));
        let (slot, cell) = mv.split_once('@').expect("slot@cell");
        assert_eq!(
            line["hand_slot"].as_u64().unwrap(),
            slot.parse::<u64>().unwrap()
        );
        assert_eq!(line["cell"].as_u64().unwrap(), cell.parse::<u64>().unwrap());
        assert!(line["card_id"].as_u64().is_some_and(|id| id < 110));
        assert!(
            line["card_name"]
                .as_str()
                .is_some_and(|name| !name.is_empty())
        );
        assert!(line["score_diff"].is_number());
        assert_wdl(&line["wdl_permille"]);
        assert!(line["depth"].as_u64().is_some_and(|d| d >= 1));
        assert!(line["exact"].is_boolean());
        let pv = line["pv"].as_array().expect("pv array");
        assert!(!pv.is_empty());
        assert!(
            pv.iter()
                .all(|m| notation_like(m.as_str().expect("pv move")))
        );
        assert!(
            seen.insert(mv.to_string()),
            "Multi-PV moves must be distinct"
        );
    }

    // Closed position: opponent hand hidden with '?'.
    let out = run_cli(&[
        "analyze",
        CLOSED_START,
        "--multipv",
        "2",
        "--movetime",
        "80",
        "--difficulty",
        "tactician",
        "--seed",
        "7",
        "--json",
    ]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["perfect_information"], false);
    assert!(
        v["closed_worlds_sampled"]
            .as_u64()
            .is_some_and(|worlds| worlds > 0),
        "closed analysis must report sampled determinizations"
    );
    assert!(
        v["ttpos"].as_str().is_some_and(|s| s.contains('?')),
        "closed TTPos echo must keep '?' masking"
    );
    let lines = v["lines"].as_array().expect("closed lines");
    assert_eq!(lines.len(), 2);
    for line in lines {
        assert_wdl(&line["wdl_permille"]);
        assert!(line["score_diff"].is_number());
        assert!(notation_like(line["best_move"].as_str().unwrap()));
    }

    // Open rule set explicitly.
    let out = run_cli(&[
        "analyze",
        OPEN_START_WITH_OPEN_RULE,
        "--multipv",
        "1",
        "--movetime",
        "40",
        "--json",
    ]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["open_rule"], true);
    assert_eq!(v["perfect_information"], true);
    assert_eq!(v["lines"].as_array().unwrap().len(), 1);

    // Invalid --multipv and invalid TTPos => exit code 2.
    for args in [
        vec!["analyze", OPEN_START, "--multipv", "0"],
        vec!["analyze", OPEN_START, "--multipv", "11"],
        vec!["analyze", "garbage", "--json"],
    ] {
        let out = run_cli(&args);
        assert_exit(&out, 2);
    }
}

#[test]
fn cli_legal_json_schema_and_exit_codes() {
    let out = run_cli(&["legal", OPEN_START, "--json"]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["side"], "player");
    assert_eq!(v["turn"], "player");
    assert_eq!(v["ply"], 0);
    assert_eq!(v["perfect_information"], true);
    assert_eq!(v["count"], 45, "5 hand cards x 9 empty cells");
    let moves = v["moves"].as_array().expect("moves array");
    assert_eq!(moves.len(), 45);
    let mut seen = HashSet::new();
    for mv in moves {
        let slot = mv["hand_slot"].as_u64().expect("hand_slot");
        let cell = mv["cell"].as_u64().expect("cell");
        assert!(slot < 5);
        assert!(cell < 9);
        let notation = mv["notation"].as_str().expect("notation");
        assert_eq!(notation, format!("{slot}@{cell}"));
        assert_eq!(mv["row"].as_u64().unwrap(), cell / 3);
        assert_eq!(mv["col"].as_u64().unwrap(), cell % 3);
        assert!(mv["card_id"].as_u64().is_some_and(|id| id < 110));
        assert!(mv["card_name"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(seen.insert(notation.to_string()), "duplicate legal move");
    }

    // Endgame: 3 hand cards x 4 empty cells.
    let out = run_cli(&["legal", OPEN_ENDGAME, "--json"]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["ply"], 5);
    assert_eq!(v["turn"], "player");
    assert_eq!(v["count"], 12);
    assert_eq!(v["moves"].as_array().unwrap().len(), 12);

    // Closed positions are supported (only the opponent hand is masked).
    let out = run_cli(&["legal", CLOSED_START, "--json"]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["perfect_information"], false);
    assert_eq!(v["count"], 45);

    // Human-readable mode mentions the move count and exits 0.
    let out = run_cli(&["legal", OPEN_START]);
    assert_exit(&out, 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("0@0"),
        "human output should list moves: {text}"
    );
    assert!(
        text.contains("45"),
        "human output should show count: {text}"
    );

    // Invalid TTPos => exit code 2.
    let out = run_cli(&["legal", "invalid-position"]);
    assert_exit(&out, 2);
}

// ---------------------------------------------------------------------------
// CLI: arena / meta-stats
// ---------------------------------------------------------------------------

#[test]
fn cli_arena_json_schema_and_invalid_arguments() {
    let out = run_cli(&[
        "arena", "--a", "novice", "--b", "novice", "--games", "2", "--seed", "4", "--json",
    ]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["participant_a"]["builtin"], "novice");
    assert_eq!(v["participant_b"]["builtin"], "novice");
    assert_eq!(v["games"], 2);
    assert_eq!(v["completed_games"], 2);
    assert_eq!(v["mirror_sides"], true);
    let wins_a = v["wins_a"].as_u64().expect("wins_a");
    let wins_b = v["wins_b"].as_u64().expect("wins_b");
    let draws = v["draws"].as_u64().expect("draws");
    assert_eq!(wins_a + wins_b + draws, 2);
    assert_eq!(v["timeouts_a"], 0);
    assert_eq!(v["timeouts_b"], 0);
    assert_eq!(v["illegal_moves_a"], 0);
    assert_eq!(v["illegal_moves_b"], 0);
    assert_eq!(v["forfeits_a"], 0);
    assert_eq!(v["forfeits_b"], 0);
    assert!(v["elo_diff"].is_number());
    let ci = v["elo_ci95"].as_array().expect("elo_ci95 array");
    assert_eq!(ci.len(), 2);
    assert!(ci[0].as_f64().unwrap() <= ci[1].as_f64().unwrap());
    assert!(v["avg_net_score_diff"].is_number());
    assert!(v["avg_move_ms_a"].is_number());
    assert!(v["avg_game_ms"].is_number());

    // Human-readable output works too and exits 0.
    let out = run_cli(&[
        "arena", "--a", "novice", "--b", "novice", "--games", "2", "--seed", "4",
    ]);
    assert_exit(&out, 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("novice"), "human arena output: {text}");

    // Invalid configurations => exit code 2.
    for args in [
        vec!["arena", "--a", "novice", "--b", "novice", "--games", "0"],
        vec!["arena", "--a", "bogus", "--b", "novice", "--games", "2"],
        vec!["arena", "--a", "novice", "--games", "2"],
        vec![
            "arena", "--a", "novice", "--b", "novice", "--games", "2", "--rules", "ff",
        ],
    ] {
        let out = run_cli(&args);
        assert_exit(&out, 2);
    }
}

#[test]
fn cli_meta_stats_json_schema_static_and_simulated() {
    // Static-only fast path.
    let out = run_cli(&["meta-stats", "--static-only", "--json"]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["card_count"], 110);
    assert_eq!(v["games"], 0);
    assert_eq!(v["preset"], "open-basic");
    assert_eq!(v["rules_hex"], 1);
    assert_eq!(v["static_profiles"].as_array().unwrap().len(), 110);
    assert_eq!(v["sim_stats"].as_array().unwrap().len(), 110);
    assert_eq!(v["top_overall"].as_array().unwrap().len(), 10);
    let rankings = v["level_rankings"].as_array().unwrap();
    assert_eq!(rankings.len(), 10);
    for (idx, ranking) in rankings.iter().enumerate() {
        assert_eq!(ranking["level"], (idx + 1) as u64);
        assert_eq!(ranking["top_cards"].as_array().unwrap().len(), 3);
    }
    let deck = &v["recommended_deck"];
    assert_eq!(deck["card_ids"].as_array().unwrap().len(), 5);
    assert_eq!(deck["names"].as_array().unwrap().len(), 5);
    assert_eq!(deck["validation_games"], 0);

    // JSON must deserialize back into the public report type.
    let parsed: ttt_ai::MetaStatsReport =
        serde_json::from_value(v.clone()).expect("MetaStatsReport roundtrip");
    assert_eq!(parsed.card_count, 110);
    assert_eq!(parsed.static_profiles.len(), 110);

    // Simulated run with non-default preset, seed and top-per-level.
    let out = run_cli(&[
        "meta-stats",
        "--preset",
        "open-same-plus",
        "--games",
        "4",
        "--seed",
        "3",
        "--top",
        "2",
        "--json",
    ]);
    assert_exit(&out, 0);
    let v = json_of(&out);
    assert_eq!(v["preset"], "open-same-plus");
    assert_eq!(v["rules_hex"], 7);
    assert_eq!(v["games"], 4);
    assert_eq!(v["seed"], 3);
    let sim_stats = v["sim_stats"].as_array().unwrap();
    assert_eq!(sim_stats.len(), 110);
    let appearances: u64 = sim_stats
        .iter()
        .map(|s| s["appearances"].as_u64().unwrap())
        .sum();
    assert_eq!(appearances, 40, "4 games x 10 cards");
    for ranking in v["level_rankings"].as_array().unwrap() {
        assert_eq!(ranking["top_cards"].as_array().unwrap().len(), 2);
    }
    assert_eq!(
        v["recommended_deck"]["card_ids"].as_array().unwrap().len(),
        5
    );
    let parsed: ttt_ai::MetaStatsReport =
        serde_json::from_value(v.clone()).expect("simulated MetaStatsReport roundtrip");
    assert_eq!(parsed.games, 4);
    assert_eq!(parsed.recommended_deck.validation_games, 4);

    // Invalid arguments => exit code 2.
    for args in [
        vec!["meta-stats", "--preset", "unknown"],
        vec!["meta-stats", "--top", "0"],
        vec!["meta-stats", "--games", "abc"],
    ] {
        let out = run_cli(&args);
        assert_exit(&out, 2);
    }
}

// ---------------------------------------------------------------------------
// CLI: help / version / backward-compatible TTI stdio mode
// ---------------------------------------------------------------------------

#[test]
fn cli_help_version_and_tti_stdio_backward_compat() {
    let out = run_cli(&["--help"]);
    assert_exit(&out, 0);
    let help = String::from_utf8_lossy(&out.stdout);
    for needle in [
        "solve",
        "analyze",
        "legal",
        "arena",
        "meta-stats",
        "tti",
        "grandmaster",
        "open-basic",
    ] {
        assert!(help.contains(needle), "--help missing '{needle}': {help}");
    }

    let out = run_cli(&["--version"]);
    assert_exit(&out, 0);
    let version = String::from_utf8_lossy(&out.stdout);
    assert!(version.contains(ENGINE_NAME), "version output: {version}");
    assert!(
        version.contains(ENGINE_VERSION),
        "version output: {version}"
    );

    // No-arg and explicit `tti` both speak TTI v1 over stdio.
    for extra_args in [Vec::<&str>::new(), vec!["tti"]] {
        let mut child = Command::new(bin())
            .args(&extra_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn ttt-engine stdio mode");
        {
            let mut stdin = child.stdin.take().expect("stdin piped");
            stdin
                .write_all(b"tti\nisready\nposition ttpos .,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 0,1,2,3,4 5,6,7,8,9\ngo movetime 20\nquit\n")
                .expect("write TTI commands");
        }
        let out = child.wait_with_output().expect("wait ttt-engine");
        assert_exit(&out, 0);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("id name ttt-engine"),
            "missing id: {stdout}"
        );
        assert!(stdout.contains("ttiok"), "missing ttiok: {stdout}");
        assert!(stdout.contains("readyok"), "missing readyok: {stdout}");
        assert!(stdout.contains("bestmove "), "missing bestmove: {stdout}");
    }
}
