//! Persisted data model (serialised as TOML in `state.toml`).
//!
//! Secrets (passwords, hashes, ticket paths) are stored here too. The whole
//! file is written 0600 inside a 0700 directory; `list-*` output masks them.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// Project selected by `use-project`; new children pin to it.
    #[serde(default)]
    pub current_project: Option<String>,
    #[serde(default)]
    pub projects: BTreeMap<String, Project>,
    #[serde(default)]
    pub accounts: BTreeMap<String, Account>,
    /// Keyed by FQDN.
    #[serde(default)]
    pub hosts: BTreeMap<String, Host>,
    #[serde(default)]
    pub lists: BTreeMap<String, ListDef>,
    #[serde(default)]
    pub children: BTreeMap<String, Child>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Project {
    /// User-defined variables from `add-env`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub active_account: Option<String>,
    #[serde(default)]
    pub active_host: Option<String>,
    /// Every env key warren has ever exported for this project. Used to emit
    /// `unset` for keys that have since been removed, so a child that reloads
    /// late still converges to the correct state.
    #[serde(default)]
    pub managed_keys: BTreeSet<String>,
}

/// A credential bundle. Passwords and hashes are kept as history (newest last);
/// `use-account` exports the most recent of each.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Account {
    #[serde(default)]
    pub passwords: Vec<String>,
    #[serde(default)]
    pub hashes: Vec<String>,
    /// Path to a Kerberos ccache (the file itself is never copied).
    #[serde(default)]
    pub ticket: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Host {
    pub fqdn: String,
    #[serde(default)]
    pub dc: bool,
    /// Domain name; only meaningful for a DC. `realm` is derived by uppercasing.
    #[serde(default)]
    pub domain: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListKind {
    User,
    Pass,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ListDef {
    pub kind: ListKindStored,
    #[serde(default)]
    pub items: Vec<String>,
}

/// Wrapper so `ListDef` can `#[derive(Default)]`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListKindStored {
    #[default]
    User,
    Pass,
}

impl From<ListKind> for ListKindStored {
    fn from(k: ListKind) -> Self {
        match k {
            ListKind::User => ListKindStored::User,
            ListKind::Pass => ListKindStored::Pass,
        }
    }
}

impl ListKindStored {
    pub fn label(&self) -> &'static str {
        match self {
            ListKindStored::User => "user",
            ListKindStored::Pass => "pass",
        }
    }
    /// The nmap/common flag used to pass this list.
    pub fn flag(&self) -> &'static str {
        match self {
            ListKindStored::User => "-U",
            ListKindStored::Pass => "-P",
        }
    }
}

/// A named child-terminal record. Pinned to the project active when created.
#[derive(Debug, Serialize, Deserialize)]
pub struct Child {
    pub name: String,
    pub project: String,
}

/// A command template from the hand-editable `commands.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandEntry {
    pub name: String,
    pub tool: String,
    /// The command line; variables like `$RHOST` are kept literal.
    pub template: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct CommandBook {
    #[serde(default, rename = "command")]
    pub commands: Vec<CommandEntry>,
}
