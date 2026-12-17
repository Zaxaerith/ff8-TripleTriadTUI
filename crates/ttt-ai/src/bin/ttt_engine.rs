// SPDX-License-Identifier: GPL-3.0-only
//! Standalone zero-TUI Triple Triad engine binary (`ttt-engine`) speaking TTI v1 over stdio.

use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use ttt_ai::canonical_catalog;
use ttt_ai::tti::{TtiAction, TtiSession};

fn main() {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let reader_stop = stop_flag.clone();
    let (tx, rx) = mpsc::channel::<String>();

    // Dedicated stdin reader thread so `stop` can interrupt an in-flight search immediately,
    // while piped sequences (`tti` -> `position` -> `go` -> `quit`) execute in strict FIFO order.
    let _reader = thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(text) => {
                    let trimmed = text.trim();
                    let is_quit = trimmed == "quit";
                    if trimmed == "stop" {
                        reader_stop.store(true, Ordering::Relaxed);
                    }
                    if tx.send(text).is_err() {
                        break;
                    }
                    if is_quit {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let catalog = canonical_catalog().clone();
    let mut session = TtiSession::new(catalog, stop_flag);
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    while let Ok(line) = rx.recv() {
        let (responses, action) = session.handle_line(&line);
        for resp in responses {
            if writeln!(out, "{resp}").is_err() {
                return;
            }
        }
        if out.flush().is_err() {
            return;
        }
        if action == TtiAction::Quit {
            break;
        }
    }
}
