//! Persisted data model (serialised as TOML in `state.toml`).
//!
//! Scopes, inner to outer: a host's vars override the project's vars, which
//! override the global vars. Everything a project owns (env, hosts, accounts,
//! lists, selections) lives inside the project, so a project is self-contained
//! and can be exported/imported. Only `global` vars and the command book sit
//! above projects.
//!
//! Secrets (passwords, hashes, ticket paths) are stored here in plain text; the
//! file is written 0600 inside a 0700 directory, `show`/`list` mask them, and
//! JSON export omits password/hash values.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// Project selected as the current context; new children pin to it.
    #[serde(default)]
    pub current_project: Option<String>,
    /// `set global` variables shared by every project (e.g. LHOST, DC).
    #[serde(default)]
    pub global_env: BTreeMap<String, String>,
    #[serde(default)]
    pub projects: BTreeMap<String, Project>,
    /// Child-terminal records, pinned to a project.
    #[serde(default)]
    pub children: BTreeMap<String, Child>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Project {
    /// `set project` variables, shared by every host in this project.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Target boxes, keyed by name.
    #[serde(default)]
    pub hosts: BTreeMap<String, Host>,
    #[serde(default)]
    pub accounts: BTreeMap<String, Account>,
    #[serde(default)]
    pub lists: BTreeMap<String, ListDef>,
    /// The box currently being worked (its vars are the innermost scope).
    #[serde(default)]
    pub current_host: Option<String>,
    /// The account currently used for enumeration (RUSER/PASS/HASH/KRB5CCNAME).
    #[serde(default)]
    pub current_account: Option<String>,
    /// Every env key ever exported for this project, so a late-reloading child
    /// gets stale keys unset.
    #[serde(default)]
    pub managed_keys: BTreeSet<String>,
}

/// A target box: just a bag of `set`-scope variables (RHOST, DOMAIN, DC, ...).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Host {
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
}

/// A credential bundle. Passwords and hashes are kept as history (newest last);
/// `use account` exports the most recent of each.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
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
