// SPDX-License-Identifier: GPL-3.0-only
//! Binary CLI smoke tests for `ttt` (`--version`, `--help`, `--engine-p2`, `--preview`,
//! and error exit codes).

use std::process::Command;

#[test]
fn ttt_version_and_help_succeed_and_list_all_seven_themes_and_engine_flag() {
    let bin = env!("CARGO_BIN_EXE_ttt");

    let ver = Command::new(bin)
        .arg("--version")
        .output()
        .expect("failed to execute ttt --version");
    assert!(ver.status.success());
    let ver_stdout = String::from_utf8_lossy(&ver.stdout);
    assert!(ver_stdout.contains("Triple Triad TUI"));
    assert!(ver_stdout.contains("GPLv3"));

    let help = Command::new(bin)
        .arg("--help")
        .output()
        .expect("failed to execute ttt --help");
    assert!(help.status.success());
    let help_stdout = String::from_utf8_lossy(&help.stdout);
    for token in [
        "ff8-classic",
        "balamb-garden",
        "deling-night",
        "esthar-crystal",
        "lunar-cry",
        "amber",
        "mono",
        "--engine-p2",
        "--preview",
    ] {
        assert!(
            help_stdout.contains(token),
            "--help output missing '{token}'"
        );
    }
}

#[test]
fn ttt_rejects_invalid_theme_lang_and_empty_engine_p2_with_exit_code_2() {
    let bin = env!("CARGO_BIN_EXE_ttt");

    let bad_theme = Command::new(bin)
        .args(["--theme", "neon-cyberpunk"])
        .output()
        .expect("failed to execute ttt with invalid theme");
    assert_eq!(bad_theme.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bad_theme.stderr).contains("Unsupported --theme"),
        "expected helpful stderr message for invalid --theme"
    );

    let bad_lang = Command::new(bin)
        .args(["--lang", "de"])
        .output()
        .expect("failed to execute ttt with invalid lang");
    assert_eq!(bad_lang.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bad_lang.stderr).contains("Unsupported --lang"),
        "expected helpful stderr message for invalid --lang"
    );

    let bad_engine = Command::new(bin)
        .args(["--engine-p2="])
        .output()
        .expect("failed to execute ttt with empty --engine-p2");
    assert_eq!(bad_engine.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bad_engine.stderr).contains("Missing command for --engine-p2"),
        "expected helpful stderr message for empty --engine-p2"
    );
}
