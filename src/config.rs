//! Loading and persisting [`State`], with an advisory file lock held across the
//! whole read-modify-write and an atomic replace (write temp + rename).

use crate::model::{CommandBook, State};
use crate::paths;
use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::Path;

const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;

/// Create `dir` (and parents) if needed and tighten it to 0700.
fn ensure_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(DIR_MODE))
        .with_context(|| format!("securing {}", dir.display()))?;
    Ok(())
}

/// Make sure every warren directory exists with the right permissions.
pub fn ensure_layout() -> Result<()> {
    ensure_dir(&paths::home()?)?;
    ensure_dir(&paths::run_dir()?)?;
    ensure_dir(&paths::zdotdir()?)?;
    ensure_dir(&paths::lists_dir()?)?;
    Ok(())
}

/// Exclusive advisory lock, released on drop.
pub struct Lock {
    _file: File,
}

impl Lock {
    pub fn acquire() -> Result<Lock> {
        ensure_layout()?;
        let path = paths::lock_file()?;
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(FILE_MODE)
            .open(&path)
            .with_context(|| format!("opening lock {}", path.display()))?;
        // flock() is advisory but every warren process uses it, which is all we
        // need to serialise concurrent writers.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error()).context("flock");
        }
        Ok(Lock { _file: file })
    }
}

pub fn load_state() -> Result<State> {
    let path = paths::state_file()?;
    match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Serialise `state` and replace `state.toml` atomically.
pub fn save_state(state: &State) -> Result<()> {
    ensure_layout()?;
    let text = toml::to_string_pretty(state).context("serialising state")?;
    atomic_write(&paths::state_file()?, text.as_bytes())
}

/// Write `bytes` to `path` via a sibling temp file renamed into place, so a
/// crash mid-write never leaves a half-written config. The temp file is created
/// 0600 so secrets are never briefly world-readable.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("path has no parent")?;
    ensure_dir(dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".tmp-")
        .tempfile_in(dir)
        .with_context(|| format!("temp file in {}", dir.display()))?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(FILE_MODE))?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)
        .map_err(|e| e.error)
        .with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// Load the command book, writing the bundled defaults on first run.
pub fn load_commands() -> Result<CommandBook> {
    let path = paths::commands_file()?;
    match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let book = crate::cmdbook::defaults();
            save_commands(&book)?;
            Ok(book)
        }
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn save_commands(book: &CommandBook) -> Result<()> {
    ensure_layout()?;
    let text = toml::to_string_pretty(book).context("serialising commands")?;
    atomic_write(&paths::commands_file()?, text.as_bytes())
}
