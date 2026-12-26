//! Turning a project's state into the zsh env snapshot that child shells source
//! on every prompt. Scopes merge outer-to-inner: global, then project, then the
//! current host, then the current account's newest credentials. `realm` is
//! derived from `DOMAIN`, and `LHOST` defaults to tun0 when nothing set it.

use crate::config;
use crate::model::State;
use crate::paths;
use crate::quote::sq;
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// System/shell variables warren refuses to let `set` change, because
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

/// Compute the full set of variables a project exports, merging all scopes.
pub fn compute_desired(state: &State, project: &str) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();

    // global
    for (k, v) in &state.global_env {
        map.insert(k.clone(), v.clone());
    }

    let Some(proj) = state.projects.get(project) else {
        return map;
    };

    // project
    for (k, v) in &proj.env {
        map.insert(k.clone(), v.clone());
    }

    // current host
    if let Some(h) = &proj.current_host {
        if let Some(host) = proj.hosts.get(h) {
            for (k, v) in &host.vars {
                map.insert(k.clone(), v.clone());
            }
        }
    }

    // current account (newest credentials)
    if let Some(a) = &proj.current_account {
        if let Some(acc) = proj.accounts.get(a) {
            map.insert("RUSER".into(), a.clone());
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

    // realm derived from DOMAIN unless set explicitly.
    if !map.contains_key("realm") {
        if let Some(domain) = map.get("DOMAIN") {
            let realm = domain.to_uppercase();
            map.insert("realm".into(), realm);
        }
    }

    // LHOST defaults to tun0 when nothing set it (never persisted).
    if !map.contains_key("LHOST") {
        if let Ok(Some(ip)) = crate::lhost::detect() {
            map.insert("LHOST".into(), ip.to_string());
        }
    }

    map
}

/// Render the snapshot script: first `unset` keys this project once managed but
/// no longer exports, then `export` the current set.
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
    for k in desired.keys() {
        proj.managed_keys.insert(k.clone());
    }
    let managed = proj.managed_keys.clone();

    let text = render_snapshot(project, &desired, &managed);
    let path = paths::project_env_file(project)?;
    config::atomic_write(&path, text.as_bytes())
        .with_context(|| format!("writing snapshot for {project}"))?;
    update_current_env(state)?;
    Ok(())
}

/// Regenerate every project (used when a `global` variable changes).
pub fn regenerate_all(state: &mut State) -> Result<()> {
    let names: Vec<String> = state.projects.keys().cloned().collect();
    for p in names {
        regenerate(state, &p)?;
    }
    update_current_env(state)?;
    Ok(())
}

/// Rewrite `current.env.zsh`, the file the `warren hook zsh` hook sources in any
/// shell so it tracks whichever project is current. Unlike a per-project
/// snapshot, it `unset`s the *union* of every key warren manages across all
/// projects and the global scope before exporting the current project's set, so
/// switching projects never leaks a previous project's vars (DOMAIN, RUSER,
/// PASS, ...) into a shell. With no current project it exports the global scope.
pub fn update_current_env(state: &State) -> Result<()> {
    let path = paths::current_env_file()?;

    // Every key warren manages anywhere -- so stale ones get unset on switch.
    let mut union: std::collections::BTreeSet<String> = state.global_env.keys().cloned().collect();
    for p in state.projects.values() {
        for k in &p.managed_keys {
            union.insert(k.clone());
        }
    }

    let desired = match &state.current_project {
        Some(cur) if state.projects.contains_key(cur) => compute_desired(state, cur),
        _ => {
            // No current project: just the global scope (+ derived realm/LHOST).
            let mut m: BTreeMap<String, String> = state.global_env.clone().into_iter().collect();
            if !m.contains_key("realm") {
                if let Some(d) = m.get("DOMAIN") {
                    let r = d.to_uppercase();
                    m.insert("realm".into(), r);
                }
            }
            if !m.contains_key("LHOST") {
                if let Ok(Some(ip)) = crate::lhost::detect() {
                    m.insert("LHOST".into(), ip.to_string());
                }
            }
            m
        }
    };

    let text = render_snapshot("(current)", &desired, &union);
    config::atomic_write(&path, text.as_bytes()).context("writing current.env.zsh")?;
    Ok(())
}

/// Remove a project's snapshot file (used by `remove project`).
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
        assert!(!is_reserved("RHOST"));
    }

    #[test]
    fn key_validation() {
        assert!(valid_key("FOO_BAR2"));
        assert!(!valid_key("2FOO"));
        assert!(!valid_key("FO O"));
        assert!(!valid_key(""));
    }
}
