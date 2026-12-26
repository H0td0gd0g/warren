//! Command handlers shared by the one-shot CLI and the REPL.

use crate::cli::{AddCmd, Cmd, CreateCmd, KindArg, ListCmd, RemoveCmd, Scope, UseCmd};
use crate::config::{self, Lock};
use crate::model::*;
use crate::server::{self, ServerRegistry};
use crate::spawn::{
    ChildSpawner, CurrentTerminalSpawner, SpawnCtx, SpawnOutcome, TerminalWindowSpawner, TmuxSpawner,
};
use crate::{envgen, export, paths, secret, zdotdir};
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::net::Ipv4Addr;
use std::process::{Command, Stdio};

/// Keys whose values are masked in `show`.
const SECRET_KEYS: &[&str] = &["PASS", "HASH"];

pub struct App {
    pub servers: ServerRegistry,
    pub in_repl: bool,
}

impl App {
    pub fn new(in_repl: bool) -> Self {
        App { servers: ServerRegistry::default(), in_repl }
    }

    pub fn run(&mut self, cmd: Cmd) -> Result<()> {
        match cmd {
            Cmd::Create(c) => self.create(c),
            Cmd::Use(c) => self.use_(c),
            Cmd::List(c) => self.list(c),
            Cmd::Remove(c) => self.remove(c),
            Cmd::Add(c) => self.add(c),
            Cmd::Set { rest } => self.set(&rest),
            Cmd::Unset { rest } => self.unset(&rest),
            Cmd::Show => self.show(),
            Cmd::Search { word, print } => self.search(word.as_deref(), print),
            Cmd::Export { path } => self.export(path.as_deref()),
            Cmd::Import { path } => self.import(&path),
            Cmd::Shellenv { project } => self.shellenv(project.as_deref()),
            Cmd::Hook { shell } => self.hook(&shell),
        }
    }

    /// Print `export KEY=value` lines for a project's effective env, so any
    /// shell (e.g. a pre-existing tmux pane that never inherited warren's env)
    /// can load it with `eval "$(warren shellenv)"`.
    fn shellenv(&mut self, project: Option<&str>) -> Result<()> {
        let s = config::load_state()?;
        let proj = match project {
            Some(p) => p.to_string(),
            None => Self::current_project_name(&s)?,
        };
        if !s.projects.contains_key(&proj) {
            bail!("no such project '{proj}'");
        }
        for (k, v) in &envgen::compute_desired(&s, &proj) {
            println!("export {}={}", k, crate::quote::sq(v));
        }
        Ok(())
    }

    /// Print a zsh hook (for `eval "$(warren hook zsh)"` in ~/.zshrc) that
    /// re-sources the current project's snapshot at every prompt, so any shell
    /// -- a plain tmux pane included -- live-reflects whichever project is
    /// current. Skips warren's own child shells, which reflect their own project.
    fn hook(&mut self, shell: &str) -> Result<()> {
        if shell != "zsh" {
            bail!("only `zsh` is supported (got '{shell}')");
        }
        // Make sure the pointer exists so the first shell has something to read.
        let s = config::load_state()?;
        envgen::update_current_env(&s)?;
        let cur = paths::current_env_file()?;
        let path = cur.to_string_lossy();
        print!(
            r#"# warren shell hook -- live-reflect the current project's env.
# Add to ~/.zshrc:  eval "$(warren hook zsh)"
if [[ -z ${{WARREN_ENV_FILE:-}} && -z ${{__warren_hook_loaded:-}} ]]; then
  __warren_hook_loaded=1
  __warren_cur_env={path}
  typeset -g __warren_cur_mtime=""
  __warren_cur_reload() {{
    [[ -r $__warren_cur_env ]] || return 0
    zmodload -F zsh/stat b:zstat 2>/dev/null
    local -a st
    zstat -A st +mtime -- $__warren_cur_env 2>/dev/null || return 0
    if [[ $st[1] != $__warren_cur_mtime ]]; then
      source $__warren_cur_env
      __warren_cur_mtime=$st[1]
    fi
  }}
  autoload -Uz add-zsh-hook
  add-zsh-hook precmd __warren_cur_reload
  __warren_cur_reload
fi
"#,
            path = crate::quote::sq(&path)
        );
        Ok(())
    }

    // ---- create ---------------------------------------------------------

    fn create(&mut self, c: CreateCmd) -> Result<()> {
        match c {
            CreateCmd::Project { name } => self.create_project(&name),
            CreateCmd::Host { name } => self.create_host(&name),
            CreateCmd::Account { name } => self.create_account(&name),
            CreateCmd::List { name, kind } => self.create_list(&name, kind),
            CreateCmd::Server { dir } => self.create_server(dir.as_deref()),
            CreateCmd::Child { name } => self.create_child(name),
        }
    }

    fn create_project(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.projects.contains_key(name) {
            bail!("project '{name}' already exists");
        }
        s.projects.insert(name.to_string(), Project::default());
        s.current_project = Some(name.to_string());
        envgen::regenerate(&mut s, name)?;
        config::save_state(&s)?;
        println!("created project '{name}' and selected it");
        Ok(())
    }

    fn create_host(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            if p.hosts.contains_key(name) {
                bail!("host '{name}' already exists in project '{proj}'");
            }
            p.hosts.insert(name.to_string(), Host::default());
            p.current_host = Some(name.to_string());
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("created host '{name}' and set it as the current target");
        println!("set its address with:  set RHOST <ip-or-fqdn>");
        Ok(())
    }

    fn create_account(&mut self, name: &str) -> Result<()> {
        let pw = secret::prompt_hidden("initial password (blank to skip): ")?;
        let hash = secret::prompt_hidden("initial NTLM hash (blank to skip): ")?;
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        let p = s.projects.get_mut(&proj).expect("exists");
        if p.accounts.contains_key(name) {
            bail!("account '{name}' already exists in project '{proj}'");
        }
        let mut acc = Account::default();
        if !pw.is_empty() {
            acc.passwords.push(pw);
        }
        if !hash.is_empty() {
            acc.hashes.push(hash);
        }
        p.accounts.insert(name.to_string(), acc);
        config::save_state(&s)?;
        println!("created account '{name}' (use it with:  use account {name})");
        Ok(())
    }

    fn create_list(&mut self, name: &str, kind: KindArg) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        let stored: ListKindStored = match kind {
            KindArg::User => ListKind::User,
            KindArg::Pass => ListKind::Pass,
        }
        .into();
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            if p.lists.contains_key(name) {
                bail!("list '{name}' already exists in project '{proj}'");
            }
            p.lists.insert(name.to_string(), ListDef { kind: stored, items: Vec::new() });
        }
        write_list_file(&s, &proj, name)?;
        config::save_state(&s)?;
        let path = paths::list_file(&proj, name)?;
        println!("created {} list '{name}' -> {}", stored.label(), path.display());
        Ok(())
    }

    // ---- use ------------------------------------------------------------

    fn use_(&mut self, c: UseCmd) -> Result<()> {
        match c {
            UseCmd::Project { name } => self.use_project(&name),
            UseCmd::Host { name } => self.use_host(&name),
            UseCmd::Account { name } => self.use_account(&name),
        }
    }

    fn use_project(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if !s.projects.contains_key(name) {
            bail!("no such project '{name}'");
        }
        s.current_project = Some(name.to_string());
        envgen::regenerate(&mut s, name)?;
        config::save_state(&s)?;
        println!("now in: {}", context_line(&s));
        Ok(())
    }

    fn use_host(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            if !p.hosts.contains_key(name) {
                bail!("no such host '{name}' in project '{proj}'");
            }
            p.current_host = Some(name.to_string());
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("now in: {}", context_line(&s));
        Ok(())
    }

    fn use_account(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            if !p.accounts.contains_key(name) {
                bail!("no such account '{name}' in project '{proj}'");
            }
            p.current_account = Some(name.to_string());
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("now in: {}  (RUSER/PASS/HASH/KRB5CCNAME set)", context_line(&s));
        Ok(())
    }

    // ---- list -----------------------------------------------------------

    fn list(&mut self, c: ListCmd) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        match c {
            ListCmd::Projects => {
                if s.projects.is_empty() {
                    println!("(no projects)");
                }
                for name in s.projects.keys() {
                    let m = if Some(name) == s.current_project.as_ref() { "*" } else { " " };
                    println!("{m} {name}");
                }
            }
            ListCmd::Hosts => {
                let p = Self::current_project(&s)?;
                if p.hosts.is_empty() {
                    println!("(no hosts in this project)");
                }
                for (name, h) in &p.hosts {
                    let m = if Some(name) == p.current_host.as_ref() { "*" } else { " " };
                    let rhost = h.vars.get("RHOST").map(|v| v.as_str()).unwrap_or("-");
                    println!("{m} {name}  RHOST={rhost}");
                }
            }
            ListCmd::Accounts => {
                let p = Self::current_project(&s)?;
                if p.accounts.is_empty() {
                    println!("(no accounts in this project)");
                }
                for (name, a) in &p.accounts {
                    let m = if Some(name) == p.current_account.as_ref() { "*" } else { " " };
                    println!(
                        "{m} {name}  password:{} hash:{} ticket:{}",
                        yn(!a.passwords.is_empty()),
                        yn(!a.hashes.is_empty()),
                        a.ticket.as_deref().unwrap_or("-")
                    );
                }
            }
            ListCmd::Lists => {
                let p = Self::current_project(&s)?;
                if p.lists.is_empty() {
                    println!("(no lists in this project)");
                }
                let proj = s.current_project.clone().unwrap();
                for (name, def) in &p.lists {
                    let path = paths::list_file(&proj, name)?;
                    println!(
                        "{name} [{}] {} items  {}  -> {}",
                        def.kind.label(),
                        def.items.len(),
                        def.kind.flag(),
                        path.display()
                    );
                }
            }
            ListCmd::Servers => {
                if !self.in_repl {
                    println!("(servers run inside the warren REPL)");
                } else if self.servers.servers.is_empty() {
                    println!("(no running servers)");
                } else {
                    for h in &self.servers.servers {
                        println!("{}  http://{}  {}", h.id, h.addr, h.root.display());
                    }
                }
            }
            ListCmd::Children => {
                if s.children.is_empty() {
                    println!("(no children)");
                }
                for (name, ch) in &s.children {
                    println!("{name}  (project '{}')", ch.project);
                }
            }
        }
        Ok(())
    }

    // ---- remove ---------------------------------------------------------

    fn remove(&mut self, c: RemoveCmd) -> Result<()> {
        match c {
            RemoveCmd::Project { name } => self.remove_project(&name),
            RemoveCmd::Host { name } => self.remove_host(&name),
            RemoveCmd::Account { name } => self.remove_account(&name),
            RemoveCmd::List { name } => self.remove_list(&name),
            RemoveCmd::Server { id } => self.remove_server(id),
            RemoveCmd::Child { name } => self.remove_child(&name),
            RemoveCmd::Command { name } => self.remove_command(&name),
        }
    }

    fn remove_project(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.projects.remove(name).is_none() {
            bail!("no such project '{name}'");
        }
        if s.current_project.as_deref() == Some(name) {
            s.current_project = None;
        }
        let orphaned: Vec<String> = s
            .children
            .iter()
            .filter(|(_, c)| c.project == name)
            .map(|(k, _)| k.clone())
            .collect();
        for k in &orphaned {
            s.children.remove(k);
        }
        envgen::remove_snapshot(name)?;
        // Rewrite the live-hook env file so a removed current project's vars are
        // unset in shells using `warren hook zsh`, not left stale.
        envgen::update_current_env(&s)?;
        config::save_state(&s)?;
        println!("removed project '{name}'");
        Ok(())
    }

    fn remove_host(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            if p.hosts.remove(name).is_none() {
                bail!("no such host '{name}'");
            }
            if p.current_host.as_deref() == Some(name) {
                p.current_host = None;
            }
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("removed host '{name}'");
        Ok(())
    }

    fn remove_account(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            if p.accounts.remove(name).is_none() {
                bail!("no such account '{name}'");
            }
            if p.current_account.as_deref() == Some(name) {
                p.current_account = None;
            }
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("removed account '{name}'");
        Ok(())
    }

    fn remove_list(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            if p.lists.remove(name).is_none() {
                bail!("no such list '{name}'");
            }
        }
        let _ = std::fs::remove_file(paths::list_file(&proj, name)?);
        config::save_state(&s)?;
        println!("removed list '{name}'");
        Ok(())
    }

    fn remove_server(&mut self, id: u32) -> Result<()> {
        if self.servers.remove(id) {
            println!("stopped server {id}");
            Ok(())
        } else {
            bail!("no running server with id {id}")
        }
    }

    fn remove_child(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.children.remove(name).is_none() {
            bail!("no such child '{name}'");
        }
        config::save_state(&s)?;
        println!("removed child record '{name}'");
        Ok(())
    }

    fn remove_command(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut book = config::load_commands()?;
        let before = book.commands.len();
        book.commands.retain(|c| c.name != name);
        if book.commands.len() == before {
            bail!("no such command '{name}'");
        }
        config::save_commands(&book)?;
        println!("removed command '{name}'");
        Ok(())
    }

    // ---- add ------------------------------------------------------------

    fn add(&mut self, c: AddCmd) -> Result<()> {
        match c {
            AddCmd::Password { account, value } => self.add_secret(&account, value, SecretKind::Password),
            AddCmd::Hash { account, value } => self.add_secret(&account, value, SecretKind::Hash),
            AddCmd::Ticket { account, ccache } => self.add_ticket(&account, &ccache),
            AddCmd::Item { list, value } => self.add_item(&list, &value),
            AddCmd::Command { name, tool, template, note } => self.add_command(&name, &tool, &template, &note),
        }
    }

    fn add_secret(&mut self, name: &str, value: Option<String>, kind: SecretKind) -> Result<()> {
        let label = kind.label();
        let val = match value {
            Some(v) => v,
            None => secret::prompt_hidden(&format!("{label} for {name}: "))?,
        };
        if val.is_empty() {
            bail!("empty {label} not added");
        }
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            let acc = p
                .accounts
                .get_mut(name)
                .with_context(|| format!("no such account '{name}' (create account first)"))?;
            match kind {
                SecretKind::Password => acc.passwords.push(val),
                SecretKind::Hash => acc.hashes.push(val),
            }
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("added {label} to account '{name}' (kept as history)");
        Ok(())
    }

    fn add_ticket(&mut self, name: &str, ccache: &str) -> Result<()> {
        let path = std::path::Path::new(ccache);
        if !path.exists() {
            eprintln!("warning: ccache '{ccache}' does not exist yet (storing the path anyway)");
        }
        let abs = path
            .canonicalize()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| ccache.to_string());
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            p.accounts
                .get_mut(name)
                .with_context(|| format!("no such account '{name}'"))?
                .ticket = Some(abs.clone());
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("linked ticket {abs} to account '{name}'");
        if let Some(exp) = ticket_expiry(&abs) {
            println!("ticket expires: {exp}");
        }
        Ok(())
    }

    fn add_item(&mut self, list: &str, value: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        {
            let p = s.projects.get_mut(&proj).expect("exists");
            p.lists
                .get_mut(list)
                .with_context(|| format!("no such list '{list}'"))?
                .items
                .push(value.to_string());
        }
        write_list_file(&s, &proj, list)?;
        config::save_state(&s)?;
        println!("added to list '{list}' -> {}", paths::list_file(&proj, list)?.display());
        Ok(())
    }

    fn add_command(&mut self, name: &str, tool: &str, template: &str, note: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut book = config::load_commands()?;
        if book.commands.iter().any(|c| c.name == name) {
            bail!("command '{name}' already exists");
        }
        book.commands.push(CommandEntry {
            name: name.to_string(),
            tool: tool.to_string(),
            template: template.to_string(),
            note: note.to_string(),
        });
        config::save_commands(&book)?;
        println!("added command '{name}'");
        Ok(())
    }

    // ---- set / unset ----------------------------------------------------

    fn set(&mut self, rest: &[String]) -> Result<()> {
        let (scope, key, mut tail) = parse_scope_key(rest, "set")?;
        if !envgen::valid_key(&key) {
            bail!("'{key}' is not a valid variable name");
        }
        if envgen::is_reserved(&key) {
            bail!("'{key}' is a system variable and may not be set (use RUSER for the target username)");
        }
        // Optional leading '=' then the value; hidden input when omitted.
        if tail.first().map(|t| t == "=").unwrap_or(false) {
            tail.remove(0);
        }
        let value = if tail.is_empty() {
            secret::prompt_hidden(&format!("value for {key}: "))?
        } else {
            tail.join(" ")
        };

        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        match scope {
            Scope::Global => {
                s.global_env.insert(key.clone(), value);
                envgen::regenerate_all(&mut s)?;
                config::save_state(&s)?;
                println!("set global {key}");
            }
            Scope::Project => {
                let proj = Self::current_project_name(&s)?;
                s.projects.get_mut(&proj).expect("exists").env.insert(key.clone(), value);
                envgen::regenerate(&mut s, &proj)?;
                config::save_state(&s)?;
                println!("set {key} for project '{proj}'");
            }
            Scope::Host => {
                let proj = Self::current_project_name(&s)?;
                let host = Self::current_host_name(&s, &proj)?;
                s.projects
                    .get_mut(&proj)
                    .expect("exists")
                    .hosts
                    .get_mut(&host)
                    .expect("exists")
                    .vars
                    .insert(key.clone(), value);
                envgen::regenerate(&mut s, &proj)?;
                config::save_state(&s)?;
                println!("set {key} on host '{host}'");
            }
        }
        Ok(())
    }

    fn unset(&mut self, rest: &[String]) -> Result<()> {
        let (scope, key, _tail) = parse_scope_key(rest, "unset")?;
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let removed = match scope {
            Scope::Global => {
                let r = s.global_env.remove(&key).is_some();
                if r {
                    envgen::regenerate_all(&mut s)?;
                }
                r
            }
            Scope::Project => {
                let proj = Self::current_project_name(&s)?;
                let r = s.projects.get_mut(&proj).expect("exists").env.remove(&key).is_some();
                if r {
                    envgen::regenerate(&mut s, &proj)?;
                }
                r
            }
            Scope::Host => {
                let proj = Self::current_project_name(&s)?;
                let host = Self::current_host_name(&s, &proj)?;
                let r = s
                    .projects
                    .get_mut(&proj)
                    .expect("exists")
                    .hosts
                    .get_mut(&host)
                    .expect("exists")
                    .vars
                    .remove(&key)
                    .is_some();
                if r {
                    envgen::regenerate(&mut s, &proj)?;
                }
                r
            }
        };
        if !removed {
            bail!("'{key}' was not set in that scope");
        }
        config::save_state(&s)?;
        println!("unset {key} (removed from its children on the next prompt)");
        Ok(())
    }

    // ---- show -----------------------------------------------------------

    fn show(&mut self) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        let Some(proj_name) = s.current_project.clone() else {
            println!("(no current project; create one with:  create project <name>)");
            return Ok(());
        };
        let p = s.projects.get(&proj_name).expect("exists");
        let desired = envgen::compute_desired(&s, &proj_name);

        println!("project : {proj_name}");
        match &p.current_host {
            Some(h) => {
                let rhost = desired.get("RHOST").map(|v| v.as_str()).unwrap_or("-");
                println!("target  : {h}     RHOST={rhost}");
            }
            None => println!("target  : (none)   set one with:  create host <name>"),
        }
        match &p.current_account {
            Some(a) => {
                let acc = p.accounts.get(a);
                let (pw, hs, tk) = acc
                    .map(|x| (!x.passwords.is_empty(), !x.hashes.is_empty(), x.ticket.is_some()))
                    .unwrap_or((false, false, false));
                println!("user    : {a}   [password:{} hash:{} ticket:{}]", yn(pw), yn(hs), yn(tk));
            }
            None => println!("user    : (none)   set one with:  use account <name>"),
        }

        println!("-- effective environment (what children receive) --");
        if desired.is_empty() {
            println!("  (nothing set yet)");
        }
        for (k, v) in &desired {
            let shown = if SECRET_KEYS.contains(&k.as_str()) { secret::mask(v) } else { v.clone() };
            println!("  {k}={shown}");
        }
        Ok(())
    }

    // ---- search (command book) -----------------------------------------

    fn search(&mut self, word: Option<&str>, print: bool) -> Result<()> {
        let book = config::load_commands()?;
        if book.commands.is_empty() {
            if !print {
                println!("(command book is empty)");
            }
            return Ok(());
        }
        let lines: Vec<String> = book
            .commands
            .iter()
            .map(|c| format!("{}\t{}\t{}", c.name, c.tool, c.template))
            .collect();
        let Some(line) = fzf_pick(&lines, word)? else {
            return Ok(());
        };
        let name = line.split('\t').next().unwrap_or("");
        let entry = book
            .commands
            .iter()
            .find(|c| c.name == name)
            .context("selection did not match a command")?;
        if print {
            print!("{}", entry.template);
            std::io::stdout().flush().ok();
        } else {
            println!("{}", entry.template);
            match server::clipboard_copy(&entry.template) {
                Ok(()) => println!("(copied to clipboard)"),
                Err(e) => eprintln!("(not copied: {e})"),
            }
        }
        Ok(())
    }

    // ---- export / import ------------------------------------------------

    fn export(&mut self, path: Option<&str>) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        let default = format!("{proj}.warren.json");
        let path = path.unwrap_or(&default);
        export::export_project(&s, &proj, std::path::Path::new(path))?;
        println!("exported project '{proj}' to {path} (no passwords/hashes included)");
        Ok(())
    }

    fn import(&mut self, path: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let name = export::import_project(&mut s, std::path::Path::new(path))?;
        envgen::regenerate(&mut s, &name)?;
        config::save_state(&s)?;
        println!("imported project '{name}' and selected it");
        println!("re-add credentials with:  add password/hash <account>");
        Ok(())
    }

    // ---- http servers ---------------------------------------------------

    fn create_server(&mut self, dir: Option<&str>) -> Result<()> {
        let dir = dir.unwrap_or(".");
        let lhost = resolve_lhost()?;
        let handle = server::start(std::path::Path::new(dir), lhost)?;
        let addr = handle.addr;
        let root = handle.root.clone();
        println!("serving {} on http://{}  (LHOST only)", root.display(), addr);

        if let Some(file) = pick_file(&root)? {
            let cmds = server::download_commands(addr, &file);
            println!("download commands for {file}:");
            let mut joined = String::new();
            for (tool, line) in &cmds {
                println!("  [{tool}] {line}");
                joined.push_str(line);
                joined.push('\n');
            }
            match server::clipboard_copy(&joined) {
                Ok(()) => println!("(all four copied to clipboard)"),
                Err(e) => eprintln!("(not copied: {e})"),
            }
        }

        if self.in_repl {
            let id = self.servers.add(handle);
            println!("server id {id} running in the background (remove server {id} to stop)");
            Ok(())
        } else {
            let _keep_alive = handle;
            println!("serving in the foreground; press Ctrl-C to stop");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    }

    // ---- child terminals ------------------------------------------------

    fn create_child(&mut self, name: Option<String>) -> Result<()> {
        let (child_name, project, env_file) = {
            let _lock = Lock::acquire()?;
            let mut s = config::load_state()?;
            let project = Self::current_project_name(&s)?;
            let child_name = match name {
                Some(n) => n,
                None => next_child_name(&s),
            };
            s.children
                .insert(child_name.clone(), Child { name: child_name.clone(), project: project.clone() });
            envgen::regenerate(&mut s, &project)?;
            config::save_state(&s)?;
            let env_file = paths::project_env_file(&project)?;
            (child_name, project, env_file)
        };

        zdotdir::ensure()?;
        let ctx = SpawnCtx { name: child_name.clone(), project: project.clone(), env_file };

        // Prefer tmux when inside it, then a new terminal window, then this
        // terminal (e.g. plain SSH with no X).
        let (spawner, place): (Box<dyn ChildSpawner>, String) =
            if let Some(sp) = TmuxSpawner::detect() {
                (Box::new(sp), "a new tmux window".to_string())
            } else if let Some(sp) = TerminalWindowSpawner::detect() {
                let place = format!("a new {} window", sp.emulator());
                (Box::new(sp), place)
            } else {
                (Box::new(CurrentTerminalSpawner), "this terminal".to_string())
            };

        println!(
            "opening child '{child_name}' (project '{project}') in {place} [{}]",
            spawner.kind()
        );
        match spawner.spawn(&ctx)? {
            SpawnOutcome::Detached => {
                println!("the child is now its own terminal; this warren REPL stays usable");
            }
            SpawnOutcome::Returned(status) => {
                println!("returned to warren (child '{child_name}' exited: {status})");
            }
        }
        Ok(())
    }

    pub fn shutdown(&mut self) {
        let ids: Vec<u32> = self.servers.servers.iter().map(|s| s.id).collect();
        for id in ids {
            self.servers.remove(id);
        }
    }

    // ---- helpers --------------------------------------------------------

    fn current_project_name(s: &State) -> Result<String> {
        s.current_project
            .clone()
            .context("no current project; run:  create project <name>  /  use project <name>")
    }

    fn current_project(s: &State) -> Result<&Project> {
        let name = Self::current_project_name(s)?;
        Ok(s.projects.get(&name).expect("exists"))
    }

    fn current_host_name(s: &State, project: &str) -> Result<String> {
        s.projects
            .get(project)
            .and_then(|p| p.current_host.clone())
            .context("no current host; run:  create host <name>  /  use host <name>  (or use 'set project'/'set global')")
    }
}

enum SecretKind {
    Password,
    Hash,
}

impl SecretKind {
    fn label(&self) -> &'static str {
        match self {
            SecretKind::Password => "password",
            SecretKind::Hash => "hash",
        }
    }
}

fn yn(b: bool) -> &'static str {
    if b {
        "set"
    } else {
        "-"
    }
}

/// The context string `project/host as user` for prompts and messages.
pub fn context_line(s: &State) -> String {
    let Some(proj) = &s.current_project else {
        return "-".to_string();
    };
    let p = s.projects.get(proj);
    let mut out = proj.clone();
    if let Some(h) = p.and_then(|p| p.current_host.as_ref()) {
        out.push('/');
        out.push_str(h);
    }
    if let Some(a) = p.and_then(|p| p.current_account.as_ref()) {
        out.push_str(" as ");
        out.push_str(a);
    }
    out
}

/// Parse `[global|project] <KEY> [rest...]` from the trailing args.
fn parse_scope_key(rest: &[String], verb: &str) -> Result<(Scope, String, Vec<String>)> {
    let mut it = rest.iter().cloned();
    let first = it
        .next()
        .with_context(|| format!("usage: {verb} [global|project] <KEY> [= value]"))?;
    let (scope, key) = match first.as_str() {
        "global" => (
            Scope::Global,
            it.next().with_context(|| format!("usage: {verb} global <KEY> [= value]"))?,
        ),
        "project" => (
            Scope::Project,
            it.next().with_context(|| format!("usage: {verb} project <KEY> [= value]"))?,
        ),
        _ => (Scope::Host, first),
    };
    Ok((scope, key, it.collect()))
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

fn next_child_name(s: &State) -> String {
    let mut n = 1;
    loop {
        let candidate = format!("child-{n}");
        if !s.children.contains_key(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Resolve LHOST for serving: a `set global LHOST` wins, else tun0, else ask.
fn resolve_lhost() -> Result<Ipv4Addr> {
    if let Ok(s) = config::load_state() {
        if let Some(v) = s.global_env.get("LHOST") {
            if let Ok(ip) = v.parse() {
                return Ok(ip);
            }
        }
    }
    if let Some(ip) = crate::lhost::detect()? {
        return Ok(ip);
    }
    let ifaces = crate::lhost::ipv4_interfaces()?;
    if ifaces.is_empty() {
        bail!("no usable IPv4 interface found");
    }
    eprintln!("tun0 not found; choose an interface:");
    for (i, (name, ip)) in ifaces.iter().enumerate() {
        eprintln!("  {}) {name} {ip}", i + 1);
    }
    eprint!("> ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let idx: usize = line.trim().parse().context("not a number")?;
    Ok(ifaces.get(idx.wrapping_sub(1)).context("out of range")?.1)
}

fn pick_file(root: &std::path::Path) -> Result<Option<String>> {
    let mut rels = Vec::new();
    collect_files(root, root, &mut rels);
    if rels.is_empty() {
        println!("(directory is empty; nothing to offer as a download)");
        return Ok(None);
    }
    rels.sort();
    fzf_pick(&rels, None)
}

fn collect_files(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
}

fn fzf_pick(lines: &[String], query: Option<&str>) -> Result<Option<String>> {
    let mut cmd = Command::new("fzf");
    cmd.arg("--no-sort").arg("--height=40%").arg("--reverse");
    if let Some(q) = query {
        cmd.arg("--query").arg(q);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = cmd.spawn().context("launching fzf (install fzf: sudo apt install fzf)")?;
    {
        let mut stdin = child.stdin.take().context("fzf stdin")?;
        for line in lines {
            writeln!(stdin, "{line}")?;
        }
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let sel = String::from_utf8_lossy(&output.stdout).trim_end().to_string();
    if sel.is_empty() {
        Ok(None)
    } else {
        Ok(Some(sel))
    }
}

fn ticket_expiry(ccache: &str) -> Option<String> {
    let out = Command::new("klist").arg("-c").arg(ccache).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    let header_idx = lines.iter().position(|l| l.contains("Valid starting") && l.contains("Expires"))?;
    let col = lines[header_idx].find("Expires")?;
    let row = lines.get(header_idx + 1)?;
    if row.len() <= col {
        return None;
    }
    let mut it = row[col..].split_whitespace();
    let d = it.next()?;
    let t = it.next().unwrap_or("");
    Some(format!("{d} {t}").trim().to_string())
}
