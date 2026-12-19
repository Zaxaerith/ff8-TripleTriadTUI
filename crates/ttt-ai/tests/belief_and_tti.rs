// SPDX-License-Identifier: GPL-3.0-only
//! Closed-game belief sampling (rare exclusion, Sudden Death revealed cards, NPC prior),
//! CVaR risk aversion, information isolation, TTI v1 protocol session, and standalone
//! `ttt-engine` subprocess smoke tests.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ttt_ai::belief::{
    cvar_20_loss, effective_risk_lambda, opponent_card_weights, risk_adjusted_value,
    sample_opponent_hand,
};
use ttt_ai::fast_board::FastCatalog;
use ttt_ai::tti::{TtiAction, TtiSession};
use ttt_ai::{AiDifficulty, SearchConfig, canonical_catalog, choose_move};
use ttt_core::{
    BotView, Element, FIRST_RARE_CARD_ID, MatchConfig, MatchState, MoveAction, Mulberry32,
    OpponentPoolPrior, Owner, PUPU_CARD_ID, RuleFlags, RuleProfile, TradeRule,
};

#[test]
fn closed_belief_sampling_excludes_visible_unique_rares_and_respects_sd_and_prior() {
    let catalog = canonical_catalog();
    let fast_cat = FastCatalog::from_catalog(catalog);

    // Board already has Squall (#109) and Edea (#107); my_hand holds Ifrit (#84) and Seifer (#108).
    // Opponent has 1 known card from Sudden Death (#80 MiniMog) and 2 unknown cards.
    let mut board = [None; 9];
    board[0] = Some(ttt_core::BoardCell {
        card_id: 109,
        owner: Owner::Player,
        initial_owner: Owner::Player,
    });
    board[4] = Some(ttt_core::BoardCell {
        card_id: 107,
        owner: Owner::Opponent,
        initial_owner: Owner::Opponent,
    });

    let view = BotView {
        side: Owner::Player,
        turn: Owner::Player,
        ply: 2,
        sudden_death_round: 1,
        rules: RuleFlags::from_bits(RuleFlags::SUDDEN_DEATH),
        profile: RuleProfile::Ps1Canonical,
        trade_rule: TradeRule::One,
        board,
        cell_elements: [Element::None; 9],
        my_hand: vec![84, 108, 12, 36],
        opp_hand_count: 3,
        opp_known_cards: vec![Some(80), None, None],
        opp_pool_prior: Some(OpponentPoolPrior {
            allowed_levels: vec![1, 2, 5],
            possible_rare_cards: vec![84, 109, 107, 80, 90], // 84,109,107,80 are already used! Only 90 is legal!
        }),
    };

    let mut rng = Mulberry32::new(0xBEEF_1234);
    let mut saw_90 = false;

    for _ in 0..400 {
        let sampled = sample_opponent_hand(&view, &fast_cat, &mut rng);
        assert_eq!(sampled.len(), 3);
        // Slot 0 MUST preserve revealed Sudden Death card #80!
        assert_eq!(sampled[0], 80);

        for &cid in &sampled[1..] {
            // Forbidden already-seen unique rare cards MUST NEVER be sampled!
            assert_ne!(cid, 109, "must exclude board rare #109");
            assert_ne!(cid, 107, "must exclude board rare #107");
            assert_ne!(cid, 84, "must exclude my_hand rare #84");
            assert_ne!(cid, 108, "must exclude my_hand rare #108");
            assert_ne!(cid, 80, "must exclude already-known rare #80");
            // PuPu (#47) is excluded from standard NPC tier dealing!
            assert_ne!(cid, PUPU_CARD_ID, "must exclude PuPu #47 from NPC pool");

            if cid == 90 {
                saw_90 = true;
            } else {
                let lvl = catalog.card(cid).level;
                assert!(
                    [1, 2, 5].contains(&lvl),
                    "sampled card {cid} (Lv{lvl}) violates OpponentPoolPrior allowed_levels [1,2,5]"
                );
            }
        }

        // No duplicate unique rare card within the same sampled hand.
        if sampled[1] >= FIRST_RARE_CARD_ID && sampled[2] >= FIRST_RARE_CARD_ID {
            assert_ne!(sampled[1], sampled[2]);
        }
    }

    assert!(saw_90, "candidate rare #90 should be sampled occasionally");
}

#[test]
fn closed_game_strict_information_isolation_and_legal_moves() {
    let catalog = canonical_catalog();

    // Two identical non-Open matches that differ ONLY in Opponent's hidden hand.
    let cfg = MatchConfig {
        seed: 55,
        rules: RuleFlags::from_bits(RuleFlags::SAME | RuleFlags::PLUS), // OPEN is OFF!
        profile: RuleProfile::Ps1Canonical,
        trade_rule: TradeRule::All,
        first_turn: Some(Owner::Player),
        ..MatchConfig::default()
    };

    let m1 = MatchState::new(cfg.clone(), [0, 12, 36, 84, 109], [1, 2, 3, 4, 5]).unwrap();
    let m2 = MatchState::new(cfg, [0, 12, 36, 84, 109], [100, 101, 102, 103, 104]).unwrap();

    let v1 = m1.to_bot_view(Owner::Player);
    let v2 = m2.to_bot_view(Owner::Player);
    assert_eq!(v1, v2, "Closed BotView must be bitwise identical");
    assert!(!v1.is_perfect_information());
    let fast = FastCatalog::from_catalog(catalog);
    assert_eq!(
        serde_json::to_vec(&v1).unwrap(),
        serde_json::to_vec(&v2).unwrap()
    );
    assert_eq!(
        opponent_card_weights(&v1, &fast),
        opponent_card_weights(&v2, &fast)
    );
    let mut rng1 = Mulberry32::new(123);
    let mut rng2 = Mulberry32::new(123);
    for _ in 0..128 {
        assert_eq!(
            sample_opponent_hand(&v1, &fast, &mut rng1),
            sample_opponent_hand(&v2, &fast, &mut rng2)
        );
    }

    let mut scfg = SearchConfig::for_difficulty(AiDifficulty::SeeD, 999);
    scfg.determinizations = 12;
    scfg.movetime_ms = None;
    scfg.max_depth = Some(2);

    let r1 = choose_move(&v1, catalog, &scfg);
    let r2 = choose_move(&v2, catalog, &scfg);

    assert_eq!(
        r1.best_move, r2.best_move,
        "AI output must NEVER depend on hidden opponent cards"
    );
    assert!(r1.closed_worlds_sampled >= 1);
    let mv = r1.best_move.expect("must return legal move");
    assert!(v1.legal_moves().contains(&mv));
}

#[test]
fn cvar_risk_aversion_and_trade_all_awareness() {
    let catalog = canonical_catalog();
    let fast_cat = FastCatalog::from_catalog(catalog);

    // Safe steady move: +2 in all 5 worlds (mean = +2.0, CVaR20(-U) = -2.0).
    let safe_worlds = [2.0f32, 2.0, 2.0, 2.0, 2.0];
    // Risky gamble move: +6 in 4 worlds, -6 wipeout in 1 world (mean = +3.6, CVaR20(-U) = +6.0).
    let risky_worlds = [6.0f32, 6.0, 6.0, 6.0, -6.0];

    assert!((cvar_20_loss(&safe_worlds) - (-2.0)).abs() < 1e-4);
    assert!((cvar_20_loss(&risky_worlds) - 6.0).abs() < 1e-4);

    // Risk-neutral (lambda=0): prefers higher mean (risky).
    assert!(risk_adjusted_value(&risky_worlds, 0.0) > risk_adjusted_value(&safe_worlds, 0.0));
    // Risk-averse (lambda=0.5): strongly prefers steady safe move over -6 tail wipeout!
    assert!(risk_adjusted_value(&safe_worlds, 0.5) > risk_adjusted_value(&risky_worlds, 0.5));

    // Trade::All and holding Lv10 rare automatically elevate effective_risk_lambda.
    let base_view = BotView {
        side: Owner::Player,
        turn: Owner::Player,
        ply: 0,
        sudden_death_round: 0,
        rules: RuleFlags::empty(),
        profile: RuleProfile::Ps1Canonical,
        trade_rule: TradeRule::One,
        board: [None; 9],
        cell_elements: [Element::None; 9],
        my_hand: vec![0, 1, 2, 3, 4],
        opp_hand_count: 5,
        opp_known_cards: vec![None; 5],
        opp_pool_prior: None,
    };

    let mut all_view = base_view.clone();
    all_view.trade_rule = TradeRule::All;

    let mut rare_direct_view = base_view.clone();
    rare_direct_view.trade_rule = TradeRule::Direct;
    rare_direct_view.my_hand[0] = 109;

    let cfg = SearchConfig::for_difficulty(AiDifficulty::SeeD, 1);
    let lam_one = effective_risk_lambda(&base_view, &fast_cat, &cfg);
    let lam_all = effective_risk_lambda(&all_view, &fast_cat, &cfg);
    let lam_rare_dir = effective_risk_lambda(&rare_direct_view, &fast_cat, &cfg);

    assert!(lam_all > lam_one, "Trade::All must elevate risk aversion");
    assert!(
        lam_rare_dir > lam_one,
        "Direct with Lv10 rare must elevate risk aversion"
    );
}

#[test]
fn tti_v1_session_full_protocol_and_anti_cheat_rejection() {
    let catalog = canonical_catalog().clone();
    let stop = Arc::new(AtomicBool::new(false));
    let mut sess = TtiSession::with_hash_mb(catalog, 2, stop);

    // 1. Handshake
    let (lines, act) = sess.handle_line("tti");
    assert_eq!(act, TtiAction::Continue);
    assert!(lines.iter().any(|l| l.starts_with("id name ttt-engine")));
    assert!(lines.iter().any(|l| l.contains("option name Hash")));
    assert!(lines.iter().any(|l| l.contains("option name GoalMode")));
    assert_eq!(lines.last().map(String::as_str), Some("ttiok"));

    // 2. Options & ready
    let (out, _) = sess.handle_line("setoption name Threads value 4");
    assert!(out.is_empty());
    let (out, _) = sess.handle_line("setoption name MultiPV value 2");
    assert!(out.is_empty());
    let (out, _) = sess.handle_line("setoption name Determinizations value 12");
    assert!(out.is_empty());
    let (out, _) = sess.handle_line("setoption name GoalMode value diff");
    assert!(out.is_empty());
    let (out, _) = sess.handle_line("isready");
    assert_eq!(out, vec!["readyok"]);

    // 3. Protocol anti-cheat: non-Open Round 0 with KNOWN opponent cards MUST be rejected!
    let (err_lines, _) = sess.handle_line(
        "position ttpos .,.,.,.,.,.,.,.,. / ......... B 00:ps1:one 0 0,1,2,3,4 10,11,12,13,14",
    );
    assert!(
        err_lines.iter().any(|l| l.contains("error")),
        "non-Open round 0 revealing opponent hand must be rejected"
    );
    assert!(sess.current_view().is_none());

    // 4. Valid Closed position (with docs/07 spaced '/' and pool prior)
    let (ok_lines, _) = sess.handle_line(
        "position ttpos .,B109,.,R084,.,.,.,.,. / ..F..I... B 86:ps1:one 0 0,12,45,88 ?,?,?,?",
    );
    assert!(
        ok_lines.is_empty(),
        "valid Closed ttpos failed: {ok_lines:?}"
    );

    let (ok_pool, _) = sess.handle_line(
        "position ttpos .,B109,.,R084,.,.,.,.,. / ..F..I... B 86:ps1:one 0 0,12,45,88 ?,?,?,? pool 1,2,3",
    );
    assert!(ok_pool.is_empty());
    assert!(sess.current_view().unwrap().opp_pool_prior.is_some());

    let (legal_lines, _) = sess.handle_line("legal");
    assert!(legal_lines[0].starts_with("legal 0@0"));

    let (eval_lines, _) = sess.handle_line("eval");
    assert!(eval_lines[0].starts_with("info eval diff "));
    assert!(eval_lines[0].contains("sd_carryover "));
    assert!(eval_lines[0].contains("closed_worlds "));

    let (go_closed, _) = sess.handle_line("go movetime 80 multipv 2");
    assert!(go_closed.iter().any(|l| l.starts_with("info depth ")));
    assert!(go_closed.last().unwrap().starts_with("bestmove "));

    // 5. Open endgame exact solve via `position ttpos ... moves ...` + `go solve`
    let (ok_open, _) = sess.handle_line(
        "position ttpos B109,R084,B036,R045,.,B012,R001,.,./......... B 07:ps1:diff 0 108,80 107,77 moves 0@4",
    );
    assert!(
        ok_open.is_empty(),
        "Open ttpos with moves failed: {ok_open:?}"
    );

    let (go_solve, _) = sess.handle_line("go solve");
    assert!(
        go_solve
            .iter()
            .any(|l| l.contains(" exact ") && l.contains(" wdl ")),
        "go solve must report exact info line: {go_solve:?}"
    );
    assert!(go_solve.last().unwrap().starts_with("bestmove "));

    // 6. Newgame & quit
    let _ = sess.handle_line("tti_newgame");
    assert!(sess.current_view().is_none());
    let (_, quit_act) = sess.handle_line("quit");
    assert_eq!(quit_act, TtiAction::Quit);
}

#[test]
fn ttt_engine_binary_subprocess_tti_smoke() {
    let bin = env!("CARGO_BIN_EXE_ttt-engine");
    let mut child = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn ttt-engine binary");

    {
        let stdin = child.stdin.as_mut().expect("stdin piped");
        writeln!(stdin, "tti").unwrap();
        writeln!(stdin, "setoption name Hash value 4").unwrap();
        writeln!(stdin, "isready").unwrap();
        writeln!(
            stdin,
            "position ttpos B109,R084,B036,R045,B012,.,.,.,. / ......... R 01:ps1:diff 0 108,80 107,77,50"
        )
        .unwrap();
        writeln!(stdin, "legal").unwrap();
        writeln!(stdin, "go solve").unwrap();
        writeln!(stdin, "eval").unwrap();
        writeln!(stdin, "quit").unwrap();
    }

    let output = child.wait_with_output().expect("wait ttt-engine");
    assert!(
        output.status.success(),
        "ttt-engine exited non-zero: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("valid UTF-8 stdout");
    assert!(stdout.contains("id name ttt-engine"));
    assert!(stdout.contains("ttiok"));
    assert!(stdout.contains("readyok"));
    assert!(stdout.contains("legal 0@5"));
    assert!(stdout.contains(" exact "));
    assert!(stdout.contains("bestmove "));
    assert!(stdout.contains("info eval diff "));

    // Ensure bestmove parses as valid MoveAction.
    let best_line = stdout
        .lines()
        .find(|l| l.starts_with("bestmove "))
        .expect("bestmove line present");
    let mv_tok = best_line.strip_prefix("bestmove ").unwrap();
    let parsed: MoveAction = ttt_ai::tti::parse_move(mv_tok).expect("valid move token");
    assert!(parsed.hand_slot < 3);
    assert!(parsed.cell >= 5 && parsed.cell < 9);
}
