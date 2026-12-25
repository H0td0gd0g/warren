//! Turning a project's state into the zsh env snapshot that child shells source
//! on every prompt.

use crate::config;
use crate::model::State;
use crate::paths;
use crate::quote::sq;
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// System/shell variables warren refuses to let `add-env` set, because
/// overriding them breaks the child shell. The target username is `RUSER`.
pub const RESERVED: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "PWD", "OLDPWD", "IFS", "HOSTNAME", "UID", "EUID",
    "GID", "PPID", "TERM", "TMPDIR", "MAIL", "ZDOTDIR",
];

pub fn is_reserved(key: &str) -> bool {
    RESERVED.contains(&key)
}

/// Validate an env key: non-empty and a valid shell identifier.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .enumerate()
            .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
}

/// Compute the full set of variables a project exports: its own env vars, then
/// the active account's newest credentials, then the active host, then LHOST.
/// Later layers override earlier ones.
pub fn compute_desired(state: &State, project: &str) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let Some(proj) = state.projects.get(project) else {
        return map;
    };

    for (k, v) in &proj.env {
        map.insert(k.clone(), v.clone());
    }

    if let Some(acc_name) = &proj.active_account {
        if let Some(acc) = state.accounts.get(acc_name) {
            map.insert("RUSER".into(), acc_name.clone());
            if let Some(p) = acc.passwords.last() {
                map.insert("PASS".into(), p.clone());
            }
            if let Some(h) = acc.hashes.last() {
                map.insert("HASH".into(), h.clone());
            }
            if let Some(t) = &acc.ticket {
                map.insert("KRB5CCNAME".into(), t.clone());
            }
        }
    }

    if let Some(host_fqdn) = &proj.active_host {
        if let Some(host) = state.hosts.get(host_fqdn) {
            map.insert("RHOST".into(), host.fqdn.clone());
            if host.dc {
                if let Some(domain) = &host.domain {
                    map.insert("DOMAIN".into(), domain.clone());
                    map.insert("DC".into(), host.fqdn.clone());
                    map.insert("realm".into(), domain.to_uppercase());
                }
            }
        }
    }

    // LHOST is read live from tun0 and never persisted.
    if let Ok(Some(ip)) = crate::lhost::detect() {
        map.insert("LHOST".into(), ip.to_string());
    }

    map
}

/// Render the snapshot script: first `unset` keys this project once managed but
/// no longer exports, then `export` the current set. Single-quoting keeps
/// spaces, `$`, quotes and multibyte values literal.
pub fn render_snapshot(
    project: &str,
    desired: &BTreeMap<String, String>,
    managed_keys: &std::collections::BTreeSet<String>,
) -> String {
    let mut out = String::new();
    out.push_str("# warren env snapshot for project ");
    out.push_str(project);
    out.push_str(" -- generated, do not edit\n");

    let to_unset: Vec<&String> = managed_keys.iter().filter(|k| !desired.contains_key(*k)).collect();
    if !to_unset.is_empty() {
        out.push_str("unset");
        for k in to_unset {
            out.push(' ');
            out.push_str(&sq(k));
        }
        out.push('\n');
    }

    for (k, v) in desired {
        // `export NAME=value`; the name is a validated identifier, the value is
        // single-quoted.
        out.push_str("export ");
        out.push_str(k);
        out.push('=');
        out.push_str(&sq(v));
        out.push('\n');
    }
    out
}

/// Recompute and rewrite the snapshot for `project`, updating its managed-keys
/// ledger. Does not persist `state`; the caller saves after.
pub fn regenerate(state: &mut State, project: &str) -> Result<()> {
    if !state.projects.contains_key(project) {
        return Ok(());
    }
    let desired = compute_desired(state, project);

    let proj = state.projects.get_mut(project).expect("checked above");
    // Grow the ledger so a late-reloading child still gets stale keys unset.
    for k in desired.keys() {
        proj.managed_keys.insert(k.clone());
    }
    let managed = proj.managed_keys.clone();

    let text = render_snapshot(project, &desired, &managed);
    let path = paths::project_env_file(project)?;
    config::atomic_write(&path, text.as_bytes())
        .with_context(|| format!("writing snapshot for {project}"))?;
    Ok(())
}

/// Remove a project's snapshot file (used by `remove-project`).
pub fn remove_snapshot(project: &str) -> Result<()> {
    let path = paths::project_env_file(project)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).context("removing snapshot"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_reserved() {
        assert!(is_reserved("PATH"));
        assert!(is_reserved("HOME"));
        assert!(!is_reserved("RHOST"));
    }

    #[test]
    fn key_validation() {
        assert!(valid_key("FOO"));
        assert!(valid_key("FOO_BAR2"));
        assert!(!valid_key("2FOO"));
        assert!(!valid_key("FO O"));
        assert!(!valid_key(""));
    }
}
