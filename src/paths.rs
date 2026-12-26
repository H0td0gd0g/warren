//! Filesystem locations used by warren. Everything lives under
//! `~/.config/warren/` (overridable with `$WARREN_HOME`, which is used by the
//! test suite so a run never touches the real user config).

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Root config directory, created with mode 0700 on first use.
pub fn home() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("WARREN_HOME") {
        return Ok(PathBuf::from(dir));
    }
    let base = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(Path::new(&base).join(".config").join("warren"))
}

pub fn state_file() -> Result<PathBuf> {
    Ok(home()?.join("state.toml"))
}

pub fn commands_file() -> Result<PathBuf> {
    Ok(home()?.join("commands.toml"))
}

pub fn lock_file() -> Result<PathBuf> {
    Ok(home()?.join(".lock"))
}

/// Directory holding the per-project env snapshots that child shells source.
pub fn run_dir() -> Result<PathBuf> {
    Ok(home()?.join("run"))
}

/// Directory holding the generated ZDOTDIR for child shells.
pub fn zdotdir() -> Result<PathBuf> {
    Ok(home()?.join("zdotdir"))
}

/// Stable pointer to the current project's snapshot. The `warren hook zsh`
/// shell hook watches this path, so any shell (a plain tmux pane included)
/// live-reflects whichever project is current.
pub fn current_env_file() -> Result<PathBuf> {
    Ok(run_dir()?.join("current.env.zsh"))
}

/// Per-project snapshot path. The project name is sanitised so it is always a
/// single safe path component.
pub fn project_env_file(project: &str) -> Result<PathBuf> {
    let safe: String = project
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    Ok(run_dir()?.join(format!("proj-{safe}.env.zsh")))
}

/// Directory where lists are materialised for `-U`/`-P`, per project.
pub fn lists_dir() -> Result<PathBuf> {
    Ok(home()?.join("lists"))
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

/// Wordlist file for a list in a project.
pub fn list_file(project: &str, name: &str) -> Result<PathBuf> {
    Ok(lists_dir()?
        .join(sanitize(project))
        .join(format!("{}.txt", sanitize(name))))
}
