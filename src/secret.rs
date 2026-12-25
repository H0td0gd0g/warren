//! Hidden password entry (echo off) and masking for display.

use anyhow::{Context, Result};
use nix::sys::termios::{self, LocalFlags, SetArg};
use std::io::{self, BufRead, IsTerminal, Write};

/// Prompt and read one line without echoing it. Falls back to a plain read when
/// stdin is not a TTY (e.g. piped input in tests). The value never appears on
/// the command line or in shell history because it is typed into this process.
pub fn prompt_hidden(prompt: &str) -> Result<String> {
    let stdin = io::stdin();
    print!("{prompt}");
    io::stdout().flush().ok();

    if !stdin.is_terminal() {
        let mut line = String::new();
        stdin.lock().read_line(&mut line)?;
        return Ok(trim_newline(line));
    }

    let orig = termios::tcgetattr(&stdin).context("reading terminal attributes")?;
    let mut raw = orig.clone();
    raw.local_flags.remove(LocalFlags::ECHO);
    termios::tcsetattr(&stdin, SetArg::TCSANOW, &raw).context("disabling echo")?;

    let mut line = String::new();
    let read = stdin.lock().read_line(&mut line);

    // Always restore the terminal, even on error.
    let _ = termios::tcsetattr(&stdin, SetArg::TCSANOW, &orig);
    println!();
    read.context("reading hidden input")?;
    Ok(trim_newline(line))
}

fn trim_newline(mut s: String) -> String {
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
    s
}

/// Render a secret for `list-*`: never the value itself, only its presence and
/// length, so nothing sensitive lands on screen or in a scrollback.
pub fn mask(value: &str) -> String {
    if value.is_empty() {
        "(empty)".to_string()
    } else {
        format!("******** ({} chars)", value.chars().count())
    }
}
