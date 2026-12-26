//! JSON export/import of a single project. Passwords and hashes are never
//! written out; only their presence is recorded, so an imported project knows
//! which credentials to re-enter. The command book (tools) and `global` vars are
//! not part of a project and are not exported.

use crate::config;
use crate::model::{Account, Host, ListDef, ListKindStored, Project, State};
use crate::paths;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const EXPORT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct ExportDoc {
    warren_export_version: u32,
    project: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    hosts: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    accounts: BTreeMap<String, ExportAccount>,
    #[serde(default)]
    lists: BTreeMap<String, ExportList>,
    #[serde(default)]
    current_host: Option<String>,
    #[serde(default)]
    current_account: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ExportAccount {
    /// Ticket path (a path, not a secret). The ccache file is not bundled.
    #[serde(default)]
    ticket: Option<String>,
    /// Presence flags; values are intentionally omitted.
    has_password: bool,
    has_hash: bool,
}

#[derive(Serialize, Deserialize)]
struct ExportList {
    kind: String,
    items: Vec<String>,
}

/// Write `project` to `path` as JSON, omitting password/hash values.
pub fn export_project(state: &State, project: &str, path: &Path) -> Result<()> {
    let p = state.projects.get(project).context("current project vanished")?;

    let hosts = p.hosts.iter().map(|(n, h)| (n.clone(), h.vars.clone())).collect();
    let accounts = p
        .accounts
        .iter()
        .map(|(n, a)| {
            (
                n.clone(),
                ExportAccount {
                    ticket: a.ticket.clone(),
                    has_password: !a.passwords.is_empty(),
                    has_hash: !a.hashes.is_empty(),
                },
            )
        })
        .collect();
    let lists = p
        .lists
        .iter()
        .map(|(n, l)| {
            (
                n.clone(),
                ExportList { kind: l.kind.label().to_string(), items: l.items.clone() },
            )
        })
        .collect();

    let doc = ExportDoc {
        warren_export_version: EXPORT_VERSION,
        project: project.to_string(),
        env: p.env.clone(),
        hosts,
        accounts,
        lists,
        current_host: p.current_host.clone(),
        current_account: p.current_account.clone(),
    };

    let json = serde_json::to_string_pretty(&doc).context("serialising export")?;
    // Use atomic_write for the 0600 + rename behaviour, but allow an arbitrary
    // user-chosen path (it may be outside the config dir).
    write_atomic_anywhere(path, json.as_bytes())
}

/// Read a project from `path` and insert it into `state` (selecting it).
/// Credentials are created empty (export carries no secrets); list files are
/// materialised. Returns the project name. Does not persist `state`.
pub fn import_project(state: &mut State, path: &Path) -> Result<String> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let doc: ExportDoc =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    if doc.warren_export_version != EXPORT_VERSION {
        bail!("unsupported export version {}", doc.warren_export_version);
    }
    if state.projects.contains_key(&doc.project) {
        bail!("project '{}' already exists (remove it first)", doc.project);
    }

    let mut project = Project {
        env: doc.env,
        current_host: doc.current_host,
        current_account: doc.current_account,
        ..Default::default()
    };
    for (n, vars) in doc.hosts {
        project.hosts.insert(n, Host { vars });
    }
    for (n, a) in doc.accounts {
        // Secrets were not exported; the account starts empty, ticket path kept.
        project.accounts.insert(
            n,
            Account { passwords: Vec::new(), hashes: Vec::new(), ticket: a.ticket },
        );
    }
    for (n, l) in doc.lists {
        let kind = match l.kind.as_str() {
            "pass" => ListKindStored::Pass,
            _ => ListKindStored::User,
        };
        project.lists.insert(n, ListDef { kind, items: l.items });
    }

    // Drop dangling selections.
    if let Some(h) = &project.current_host {
        if !project.hosts.contains_key(h) {
            project.current_host = None;
        }
    }
    if let Some(a) = &project.current_account {
        if !project.accounts.contains_key(a) {
            project.current_account = None;
        }
    }

    let name = doc.project.clone();
    // Materialise list files.
    let list_names: Vec<String> = project.lists.keys().cloned().collect();
    state.projects.insert(name.clone(), project);
    state.current_project = Some(name.clone());
    for ln in list_names {
        write_list_file(state, &name, &ln)?;
    }
    Ok(name)
}

fn write_list_file(s: &State, project: &str, name: &str) -> Result<()> {
    let def = &s.projects[project].lists[name];
    let mut body = String::new();
    for item in &def.items {
        body.push_str(item);
        body.push('\n');
    }
    config::atomic_write(&paths::list_file(project, name)?, body.as_bytes())
}

/// Atomic write to any path (not only inside the config dir), created 0600.
fn write_atomic_anywhere(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!(".warren-export-{}.tmp", std::process::id()));
    {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("writing {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}
