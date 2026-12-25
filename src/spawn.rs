//! Child-shell spawning. Abstracted behind a trait so tmux or a new terminal
//! emulator can be added later without touching the rest of warren.

use crate::paths;
use anyhow::{Context, Result};
use std::path::PathBuf;
use std::process::{Command, ExitStatus};

/// What a spawner needs to launch one child shell.
pub struct SpawnCtx {
    pub name: String,
    pub project: String,
    /// Path to the project's env snapshot the child will watch.
    pub env_file: PathBuf,
}

pub trait ChildSpawner {
    /// Launch the child and block until it exits.
    fn spawn(&self, ctx: &SpawnCtx) -> Result<ExitStatus>;
    /// Human-readable backend name.
    fn kind(&self) -> &'static str;
}

/// Spawns a zsh process directly in the current terminal (no tmux, no new
/// window). The parent REPL blocks until the child exits, then resumes.
pub struct CurrentTerminalSpawner;

impl ChildSpawner for CurrentTerminalSpawner {
    fn kind(&self) -> &'static str {
        "current-terminal"
    }

    fn spawn(&self, ctx: &SpawnCtx) -> Result<ExitStatus> {
        let zdotdir = paths::zdotdir()?;
        // The user's real ZDOTDIR (empty var means $HOME, per zsh).
        let real_zdotdir = std::env::var_os("ZDOTDIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .context("cannot determine real ZDOTDIR (HOME unset)")?;
        let warren_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("warren"));

        let mut cmd = Command::new("zsh");
        cmd.arg("-i");
        // Point zsh at our generated rc, but tell it where the real one is.
        cmd.env("ZDOTDIR", &zdotdir);
        cmd.env("WARREN_REAL_ZDOTDIR", &real_zdotdir);
        cmd.env("WARREN_ENV_FILE", &ctx.env_file);
        cmd.env("WARREN_BIN", &warren_bin);
        cmd.env("WARREN_CHILD", &ctx.name);
        cmd.env("WARREN_PROJECT", &ctx.project);
        // stdin/out/err are inherited by default -> runs in this terminal.

        let mut child = cmd.spawn().context("spawning child zsh (is zsh installed?)")?;
        let status = child.wait().context("waiting for child shell")?;
        Ok(status)
    }
}
