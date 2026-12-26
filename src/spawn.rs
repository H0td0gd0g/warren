//! Child-shell spawning. Abstracted behind a trait so the current terminal, a
//! new terminal window, or (later) tmux can each be a backend.
//!
//! The child's control variables (ZDOTDIR and the WARREN_* paths/names — none of
//! them secret) are passed through a small launcher script rather than the
//! environment, so they reach the shell regardless of how a given terminal
//! emulator handles `-e` and env propagation. The secret config values stay in
//! the project snapshot the child sources.

use crate::config;
use crate::paths;
use crate::quote::sq;
use anyhow::{bail, Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus};

/// What a spawner needs to launch one child shell.
pub struct SpawnCtx {
    pub name: String,
    pub project: String,
    /// Path to the project's env snapshot the child will watch.
    pub env_file: PathBuf,
}

/// Result of launching a child.
pub enum SpawnOutcome {
    /// Child ran in this terminal and has now exited (parent blocked).
    Returned(ExitStatus),
    /// Child was launched in its own window; the parent REPL keeps running.
    Detached,
}

pub trait ChildSpawner {
    fn spawn(&self, ctx: &SpawnCtx) -> Result<SpawnOutcome>;
    fn kind(&self) -> &'static str;
}

/// Compute the real ZDOTDIR of the user (empty var means `$HOME`, per zsh).
fn real_zdotdir() -> Result<PathBuf> {
    std::env::var_os("ZDOTDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .context("cannot determine real ZDOTDIR (HOME unset)")
}

fn warren_bin() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("warren"))
}

/// Write a 0700 launcher script that exports the child's control variables and
/// execs an interactive zsh. Returns its path.
fn write_launcher(ctx: &SpawnCtx) -> Result<PathBuf> {
    let zdotdir = paths::zdotdir()?;
    let real = real_zdotdir()?;
    let bin = warren_bin();
    let script = format!(
        "#!/bin/sh\n\
         # warren child launcher -- generated, do not edit.\n\
         export ZDOTDIR={}\n\
         export WARREN_REAL_ZDOTDIR={}\n\
         export WARREN_ENV_FILE={}\n\
         export WARREN_BIN={}\n\
         export WARREN_CHILD={}\n\
         export WARREN_PROJECT={}\n\
         exec zsh -i\n",
        sq(&zdotdir.to_string_lossy()),
        sq(&real.to_string_lossy()),
        sq(&ctx.env_file.to_string_lossy()),
        sq(&bin.to_string_lossy()),
        sq(&ctx.name),
        sq(&ctx.project),
    );
    let safe: String = ctx
        .name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let path = paths::run_dir()?.join(format!("launch-{safe}.sh"));
    config::atomic_write(&path, script.as_bytes())?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

/// Spawns zsh directly in the current terminal (no new window); the parent REPL
/// blocks until the child exits, then resumes.
pub struct CurrentTerminalSpawner;

impl ChildSpawner for CurrentTerminalSpawner {
    fn kind(&self) -> &'static str {
        "current-terminal"
    }

    fn spawn(&self, ctx: &SpawnCtx) -> Result<SpawnOutcome> {
        let mut cmd = Command::new("zsh");
        cmd.arg("-i");
        cmd.env("ZDOTDIR", paths::zdotdir()?);
        cmd.env("WARREN_REAL_ZDOTDIR", real_zdotdir()?);
        cmd.env("WARREN_ENV_FILE", &ctx.env_file);
        cmd.env("WARREN_BIN", warren_bin());
        cmd.env("WARREN_CHILD", &ctx.name);
        cmd.env("WARREN_PROJECT", &ctx.project);
        let mut child = cmd.spawn().context("spawning child zsh (is zsh installed?)")?;
        let status = child.wait().context("waiting for child shell")?;
        Ok(SpawnOutcome::Returned(status))
    }
}

/// Known terminal emulators and how to pass them a single program to run.
/// `--` or `-e` differences are handled here.
fn emulator_run_args(emu: &str, script: &str) -> Vec<String> {
    let base = std::path::Path::new(emu)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| emu.to_string());
    match base.as_str() {
        "gnome-terminal" => vec!["--".into(), script.into()],
        "kitty" => vec![script.into()],
        // qterminal, x-terminal-emulator, konsole, xfce4-terminal, xterm,
        // alacritty, lxterminal, mate-terminal, ... all take `-e <program>`.
        _ => vec!["-e".into(), script.into()],
    }
}

/// Find a usable terminal emulator: an explicit override first, then the
/// Debian default, then a priority list.
fn find_emulator() -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    for var in ["WARREN_TERMINAL", "TERMINAL"] {
        if let Some(v) = std::env::var_os(var) {
            let v = v.to_string_lossy().into_owned();
            if !v.is_empty() {
                candidates.push(v);
            }
        }
    }
    candidates.extend(
        [
            "x-terminal-emulator",
            "qterminal",
            "gnome-terminal",
            "konsole",
            "xfce4-terminal",
            "alacritty",
            "kitty",
            "xterm",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    candidates.into_iter().find(|c| which(c).is_some())
}

/// Resolve a command name/path to an executable path.
fn which(cmd: &str) -> Option<PathBuf> {
    let p = std::path::Path::new(cmd);
    if p.is_absolute() {
        return if p.is_file() { Some(p.to_path_buf()) } else { None };
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(cmd))
        .find(|c| c.is_file())
}

/// Launches the child as a new window in the current tmux session. Used when
/// warren is running inside tmux (`$TMUX` set), so the child stays inside tmux
/// instead of opening a detached X window that a full-screen tmux hides.
pub struct TmuxSpawner;

impl TmuxSpawner {
    pub fn detect() -> Option<TmuxSpawner> {
        if std::env::var_os("TMUX").is_some() && which("tmux").is_some() {
            Some(TmuxSpawner)
        } else {
            None
        }
    }
}

impl ChildSpawner for TmuxSpawner {
    fn kind(&self) -> &'static str {
        "tmux-window"
    }

    fn spawn(&self, ctx: &SpawnCtx) -> Result<SpawnOutcome> {
        let script = write_launcher(ctx)?;
        // WARREN_TMUX=pane splits the current window instead of a new window.
        let pane = std::env::var("WARREN_TMUX").map(|v| v == "pane").unwrap_or(false);
        let window_name = format!("warren-{}", ctx.name);
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

        let mut cmd = Command::new("tmux");
        if pane {
            cmd.args(["split-window", "-c"]);
            cmd.arg(&cwd);
        } else {
            cmd.args(["new-window", "-n", &window_name, "-c"]);
            cmd.arg(&cwd);
        }
        cmd.arg(&script);
        let status = cmd.status().context("running tmux new-window")?;
        if !status.success() {
            bail!("tmux refused to create the window ({status})");
        }
        Ok(SpawnOutcome::Detached)
    }
}

/// Launches the child in a new terminal-emulator window and returns at once,
/// leaving the parent REPL usable. The window's shell is a clean interactive
/// zsh (completions, prompt, plugins all behave as in a normal terminal).
pub struct TerminalWindowSpawner {
    emulator: String,
}

impl TerminalWindowSpawner {
    /// Build one if an emulator is available and X is reachable.
    pub fn detect() -> Option<TerminalWindowSpawner> {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return None;
        }
        find_emulator().map(|emulator| TerminalWindowSpawner { emulator })
    }

    pub fn emulator(&self) -> &str {
        &self.emulator
    }
}

impl ChildSpawner for TerminalWindowSpawner {
    fn kind(&self) -> &'static str {
        "new-window"
    }

    fn spawn(&self, ctx: &SpawnCtx) -> Result<SpawnOutcome> {
        let script = write_launcher(ctx)?;
        let args = emulator_run_args(&self.emulator, &script.to_string_lossy());
        let mut cmd = Command::new(&self.emulator);
        cmd.args(&args);
        // Detach stdio so the window is independent of this REPL.
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = cmd
            .spawn()
            .with_context(|| format!("launching terminal '{}'", self.emulator))?;
        // Reap the launcher in the background so it never becomes a zombie,
        // without blocking the REPL.
        std::thread::spawn(move || {
            let mut child = child;
            let _ = child.wait();
        });
        if !script.exists() {
            bail!("launcher script vanished");
        }
        Ok(SpawnOutcome::Detached)
    }
}
