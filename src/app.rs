//! Command handlers shared by the one-shot CLI and the REPL.

use crate::cli::{Cmd, KindArg};
use crate::config::{self, Lock};
use crate::model::*;
use crate::server::{self, ServerRegistry};
use crate::spawn::{ChildSpawner, CurrentTerminalSpawner, SpawnCtx, SpawnOutcome, TerminalWindowSpawner};
use crate::{envgen, paths, secret, zdotdir};
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::net::Ipv4Addr;
use std::process::{Command, Stdio};

/// Keys whose values are masked in `list-env`.
const SECRET_KEYS: &[&str] = &["PASS", "HASH"];

pub struct App {
    pub servers: ServerRegistry,
    /// True when running inside the REPL (servers persist, children spawn).
    pub in_repl: bool,
}

impl App {
    pub fn new(in_repl: bool) -> Self {
        App {
            servers: ServerRegistry::default(),
            in_repl,
        }
    }

    pub fn run(&mut self, cmd: Cmd) -> Result<()> {
        match cmd {
            Cmd::CreateProject { name } => self.create_project(&name),
            Cmd::UseProject { name } => self.use_project(&name),
            Cmd::ListProject => self.list_project(),
            Cmd::RemoveProject { name } => self.remove_project(&name),

            Cmd::AddEnv { key, value } => self.add_env(&key, value),
            Cmd::ListEnv => self.list_env(),
            Cmd::RemoveEnv { key } => self.remove_env(&key),

            Cmd::CreateAccount { name } => self.create_account(&name),
            Cmd::AddPassword { name, value } => self.add_secret(&name, value, SecretKind::Password),
            Cmd::AddHash { name, value } => self.add_secret(&name, value, SecretKind::Hash),
            Cmd::AddTicket { name, ccache } => self.add_ticket(&name, &ccache),
            Cmd::ListAccount => self.list_account(),
            Cmd::RemoveAccount { name } => self.remove_account(&name),
            Cmd::UseAccount { name } => self.use_account(&name),

            Cmd::CreateList { name, kind } => self.create_list(&name, kind),
            Cmd::AddItem { list, value } => self.add_item(&list, &value),
            Cmd::ListList => self.list_list(),
            Cmd::RemoveList { name } => self.remove_list(&name),

            Cmd::CreateHost { fqdn, dc, domain } => self.create_host(&fqdn, dc, domain),
            Cmd::ListHost => self.list_host(),
            Cmd::RemoveHost { fqdn } => self.remove_host(&fqdn),
            Cmd::UseHost { fqdn } => self.use_host(&fqdn),

            Cmd::AddCommand { name, tool, template, note } => {
                self.add_command(&name, &tool, &template, &note)
            }
            Cmd::FindCommand { word, print } => self.find_command(word.as_deref(), print),
            Cmd::RemoveCommand { name } => self.remove_command(&name),

            Cmd::CreateServer { dir } => self.create_server(dir.as_deref()),
            Cmd::ListServer => self.list_server(),
            Cmd::RemoveServer { id } => self.remove_server(id),

            Cmd::CreateChild { name } => self.create_child(name),
            Cmd::ListChild => self.list_child(),
            Cmd::RemoveChild { name } => self.remove_child(&name),
        }
    }

    // ---- projects -------------------------------------------------------

    fn create_project(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.projects.contains_key(name) {
            bail!("project '{name}' already exists");
        }
        s.projects.insert(name.to_string(), Project::default());
        let auto_select = s.current_project.is_none();
        if auto_select {
            s.current_project = Some(name.to_string());
        }
        envgen::regenerate(&mut s, name)?;
        config::save_state(&s)?;
        println!("created project '{name}'");
        if auto_select {
            println!("selected '{name}' as the current project");
        }
        Ok(())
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
        println!("current project is now '{name}'");
        println!("(already-running children keep their own pinned project)");
        Ok(())
    }

    fn list_project(&mut self) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        if s.projects.is_empty() {
            println!("(no projects; create one with: create-project <name>)");
            return Ok(());
        }
        for name in s.projects.keys() {
            let marker = if Some(name) == s.current_project.as_ref() {
                "*"
            } else {
                " "
            };
            println!("{marker} {name}");
        }
        Ok(())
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
        config::save_state(&s)?;
        println!("removed project '{name}'");
        if !orphaned.is_empty() {
            println!("also removed child records pinned to it: {}", orphaned.join(", "));
        }
        Ok(())
    }

    // ---- env ------------------------------------------------------------

    fn current_project_name(s: &State) -> Result<String> {
        s.current_project
            .clone()
            .context("no current project; run: create-project <name> / use-project <name>")
    }

    fn add_env(&mut self, key: &str, value: Option<String>) -> Result<()> {
        if !envgen::valid_key(key) {
            bail!("'{key}' is not a valid variable name");
        }
        if envgen::is_reserved(key) {
            bail!("'{key}' is a system variable and may not be overridden (use RUSER for the target username)");
        }
        // Hidden entry when the value is omitted.
        let val = match value {
            Some(v) => v,
            None => secret::prompt_hidden(&format!("value for {key}: "))?,
        };
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        s.projects
            .get_mut(&proj)
            .expect("current project exists")
            .env
            .insert(key.to_string(), val);
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("set {key} in project '{proj}'");
        Ok(())
    }

    fn list_env(&mut self) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        let desired = envgen::compute_desired(&s, &proj);
        if desired.is_empty() {
            println!("(project '{proj}' exports nothing yet)");
            return Ok(());
        }
        println!("effective environment for project '{proj}' (what children receive):");
        for (k, v) in &desired {
            let shown = if SECRET_KEYS.contains(&k.as_str()) {
                secret::mask(v)
            } else {
                v.clone()
            };
            println!("  {k}={shown}");
        }
        Ok(())
    }

    fn remove_env(&mut self, key: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        let proj = Self::current_project_name(&s)?;
        let removed = s
            .projects
            .get_mut(&proj)
            .expect("current project exists")
            .env
            .remove(key)
            .is_some();
        if !removed {
            bail!("'{key}' is not set in project '{proj}'");
        }
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("removed {key} from project '{proj}' (unset in its children on the next prompt)");
        Ok(())
    }

    // ---- accounts -------------------------------------------------------

    fn create_account(&mut self, name: &str) -> Result<()> {
        // Collect secrets before taking the lock (interactive prompts).
        let pw = secret::prompt_hidden("initial password (blank to skip): ")?;
        let hash = secret::prompt_hidden("initial NTLM hash (blank to skip): ")?;
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.accounts.contains_key(name) {
            bail!("account '{name}' already exists");
        }
        let mut acc = Account::default();
        if !pw.is_empty() {
            acc.passwords.push(pw);
        }
        if !hash.is_empty() {
            acc.hashes.push(hash);
        }
        s.accounts.insert(name.to_string(), acc);
        config::save_state(&s)?;
        println!("created account '{name}'");
        Ok(())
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
        {
            let acc = s
                .accounts
                .get_mut(name)
                .with_context(|| format!("no such account '{name}' (create-account first)"))?;
            match kind {
                SecretKind::Password => acc.passwords.push(val),
                SecretKind::Hash => acc.hashes.push(val),
            }
        }
        regenerate_for_account(&mut s, name)?;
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
        s.accounts
            .get_mut(name)
            .with_context(|| format!("no such account '{name}'"))?
            .ticket = Some(abs.clone());
        regenerate_for_account(&mut s, name)?;
        config::save_state(&s)?;
        println!("linked ticket {abs} to account '{name}'");
        if let Some(exp) = ticket_expiry(&abs) {
            println!("ticket expires: {exp}");
        }
        Ok(())
    }

    fn list_account(&mut self) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        if s.accounts.is_empty() {
            println!("(no accounts)");
            return Ok(());
        }
        for (name, acc) in &s.accounts {
            println!("{name}:");
            match acc.passwords.last() {
                Some(p) => println!("  password: {} [{} in history]", secret::mask(p), acc.passwords.len()),
                None => println!("  password: -"),
            }
            match acc.hashes.last() {
                Some(h) => println!("  hash:     {} [{} in history]", secret::mask(h), acc.hashes.len()),
                None => println!("  hash:     -"),
            }
            match &acc.ticket {
                Some(t) => {
                    print!("  ticket:   {t}");
                    if let Some(exp) = ticket_expiry(t) {
                        print!("  (expires {exp})");
                    }
                    println!();
                }
                None => println!("  ticket:   -"),
            }
        }
        Ok(())
    }

    fn remove_account(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.accounts.remove(name).is_none() {
            bail!("no such account '{name}'");
        }
        let affected: Vec<String> = s
            .projects
            .iter()
            .filter(|(_, p)| p.active_account.as_deref() == Some(name))
            .map(|(k, _)| k.clone())
            .collect();
        for p in &affected {
            if let Some(proj) = s.projects.get_mut(p) {
                proj.active_account = None;
            }
            envgen::regenerate(&mut s, p)?;
        }
        config::save_state(&s)?;
        println!("removed account '{name}'");
        Ok(())
    }

    fn use_account(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if !s.accounts.contains_key(name) {
            bail!("no such account '{name}'");
        }
        let proj = Self::current_project_name(&s)?;
        s.projects.get_mut(&proj).expect("exists").active_account = Some(name.to_string());
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        println!("project '{proj}' now uses account '{name}' (RUSER/PASS/HASH/KRB5CCNAME)");
        Ok(())
    }

    // ---- lists ----------------------------------------------------------

    fn create_list(&mut self, name: &str, kind: KindArg) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.lists.contains_key(name) {
            bail!("list '{name}' already exists");
        }
        let stored: ListKindStored = match kind {
            KindArg::User => ListKind::User,
            KindArg::Pass => ListKind::Pass,
        }
        .into();
        s.lists.insert(
            name.to_string(),
            ListDef {
                kind: stored,
                items: Vec::new(),
            },
        );
        write_list_file(&s, name)?;
        config::save_state(&s)?;
        let path = paths::list_file(name)?;
        println!("created {} list '{name}' -> {}", s.lists[name].kind.label(), path.display());
        Ok(())
    }

    fn add_item(&mut self, list: &str, value: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        s.lists
            .get_mut(list)
            .with_context(|| format!("no such list '{list}'"))?
            .items
            .push(value.to_string());
        write_list_file(&s, list)?;
        config::save_state(&s)?;
        let path = paths::list_file(list)?;
        println!("added to list '{list}' -> {}", path.display());
        Ok(())
    }

    fn list_list(&mut self) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        if s.lists.is_empty() {
            println!("(no lists)");
            return Ok(());
        }
        for (name, def) in &s.lists {
            let path = paths::list_file(name)?;
            println!(
                "{name} [{}] {} items  flag {}  -> {}",
                def.kind.label(),
                def.items.len(),
                def.kind.flag(),
                path.display()
            );
        }
        Ok(())
    }

    fn remove_list(&mut self, name: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.lists.remove(name).is_none() {
            bail!("no such list '{name}'");
        }
        let path = paths::list_file(name)?;
        let _ = std::fs::remove_file(&path);
        config::save_state(&s)?;
        println!("removed list '{name}'");
        Ok(())
    }

    // ---- hosts ----------------------------------------------------------

    fn create_host(&mut self, fqdn: &str, dc: bool, domain: Option<String>) -> Result<()> {
        if domain.is_some() && !dc {
            bail!("--domain is only allowed together with --dc");
        }
        if dc && domain.is_none() {
            bail!("a --dc host needs --domain <name>");
        }
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.hosts.contains_key(fqdn) {
            bail!("host '{fqdn}' already exists");
        }
        s.hosts.insert(
            fqdn.to_string(),
            Host {
                fqdn: fqdn.to_string(),
                dc,
                domain: domain.clone(),
            },
        );
        config::save_state(&s)?;
        if let Some(d) = &domain {
            println!("created DC host '{fqdn}' (domain {d}, realm {})", d.to_uppercase());
        } else {
            println!("created host '{fqdn}'");
        }
        Ok(())
    }

    fn list_host(&mut self) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        if s.hosts.is_empty() {
            println!("(no hosts)");
            return Ok(());
        }
        for (fqdn, h) in &s.hosts {
            if h.dc {
                let d = h.domain.as_deref().unwrap_or("");
                println!("{fqdn}  [DC]  domain={d}  realm={}", d.to_uppercase());
            } else {
                println!("{fqdn}");
            }
        }
        Ok(())
    }

    fn remove_host(&mut self, fqdn: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if s.hosts.remove(fqdn).is_none() {
            bail!("no such host '{fqdn}'");
        }
        let affected: Vec<String> = s
            .projects
            .iter()
            .filter(|(_, p)| p.active_host.as_deref() == Some(fqdn))
            .map(|(k, _)| k.clone())
            .collect();
        for p in &affected {
            if let Some(proj) = s.projects.get_mut(p) {
                proj.active_host = None;
            }
            envgen::regenerate(&mut s, p)?;
        }
        config::save_state(&s)?;
        println!("removed host '{fqdn}'");
        Ok(())
    }

    fn use_host(&mut self, fqdn: &str) -> Result<()> {
        let _lock = Lock::acquire()?;
        let mut s = config::load_state()?;
        if !s.hosts.contains_key(fqdn) {
            bail!("no such host '{fqdn}'");
        }
        let proj = Self::current_project_name(&s)?;
        let is_dc = s.hosts[fqdn].dc;
        s.projects.get_mut(&proj).expect("exists").active_host = Some(fqdn.to_string());
        envgen::regenerate(&mut s, &proj)?;
        config::save_state(&s)?;
        if is_dc {
            println!("project '{proj}' now targets '{fqdn}' (RHOST, DOMAIN, DC, realm)");
            println!("hint: krb-setup can read DOMAIN / DC / realm / KRB5CCNAME to finish Kerberos setup");
        } else {
            println!("project '{proj}' now targets '{fqdn}' (RHOST)");
        }
        Ok(())
    }

    // ---- command book ---------------------------------------------------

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

    fn find_command(&mut self, word: Option<&str>, print: bool) -> Result<()> {
        let book = config::load_commands()?;
        if book.commands.is_empty() {
            if !print {
                println!("(command book is empty)");
            }
            return Ok(());
        }
        // Display lines: name <tab> tool <tab> template. fzf returns the line.
        let lines: Vec<String> = book
            .commands
            .iter()
            .map(|c| format!("{}\t{}\t{}", c.name, c.tool, c.template))
            .collect();
        let selected = fzf_pick(&lines, word)?;
        let Some(line) = selected else {
            return Ok(()); // user cancelled
        };
        let name = line.split('\t').next().unwrap_or("");
        let entry = book
            .commands
            .iter()
            .find(|c| c.name == name)
            .context("selection did not match a command")?;

        if print {
            // Raw template only, variables left literal, for the zle widget.
            print!("{}", entry.template);
            std::io::stdout().flush().ok();
        } else {
            println!("{}", entry.template);
            if let Err(e) = server::clipboard_copy(&entry.template) {
                eprintln!("(not copied to clipboard: {e})");
            } else {
                println!("(copied to clipboard)");
            }
        }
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

    // ---- http servers ---------------------------------------------------

    fn create_server(&mut self, dir: Option<&str>) -> Result<()> {
        let dir = dir.unwrap_or(".");
        let lhost = resolve_lhost()?;
        let handle = server::start(std::path::Path::new(dir), lhost)?;
        let addr = handle.addr;
        let root = handle.root.clone();
        println!("serving {} on http://{}  (LHOST only)", root.display(), addr);

        // Offer to build a download command for a chosen file.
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
            println!("server id {id} is running in the background (remove-server {id} to stop)");
            Ok(())
        } else {
            // Keep the handle (and thus the serving thread) alive and block
            // until the user interrupts with Ctrl-C, which ends the process.
            let _keep_alive = handle;
            println!("serving in the foreground; press Ctrl-C to stop");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    }

    fn list_server(&mut self) -> Result<()> {
        if !self.in_repl {
            println!("(servers run inside the warren REPL; start one there with create-server)");
            return Ok(());
        }
        if self.servers.servers.is_empty() {
            println!("(no running servers)");
            return Ok(());
        }
        for h in &self.servers.servers {
            println!("{}  http://{}  {}", h.id, h.addr, h.root.display());
        }
        Ok(())
    }

    fn remove_server(&mut self, id: u32) -> Result<()> {
        if self.servers.remove(id) {
            println!("stopped server {id}");
        } else {
            bail!("no running server with id {id}");
        }
        Ok(())
    }

    // ---- child terminals ------------------------------------------------

    fn create_child(&mut self, name: Option<String>) -> Result<()> {
        // Prepare state and release the lock before spawning (a child shell can
        // live a long time; we must not hold the config lock meanwhile).
        let (child_name, project, env_file) = {
            let _lock = Lock::acquire()?;
            let mut s = config::load_state()?;
            let project = Self::current_project_name(&s)?;

            let child_name = match name {
                Some(n) => n,
                None => next_child_name(&s),
            };
            s.children.insert(
                child_name.clone(),
                Child {
                    name: child_name.clone(),
                    project: project.clone(),
                },
            );
            // Ensure the snapshot exists and is current before the child reads it.
            envgen::regenerate(&mut s, &project)?;
            config::save_state(&s)?;
            let env_file = paths::project_env_file(&project)?;
            (child_name, project, env_file)
        };

        zdotdir::ensure()?;
        let ctx = SpawnCtx {
            name: child_name.clone(),
            project: project.clone(),
            env_file,
        };

        // Prefer a separate terminal window; fall back to the current terminal
        // when there is no X/Wayland display or no emulator (e.g. over SSH).
        match TerminalWindowSpawner::detect() {
            Some(spawner) => {
                println!(
                    "opening child '{child_name}' (project '{project}') in a new {} window [{}]",
                    spawner.emulator(),
                    spawner.kind()
                );
                spawner.spawn(&ctx)?;
                println!("the child is now its own terminal; this warren REPL stays usable");
            }
            None => {
                let spawner = CurrentTerminalSpawner;
                println!(
                    "no terminal emulator/display found; running child '{child_name}' here [{}] (type 'exit' to return)",
                    spawner.kind()
                );
                if let SpawnOutcome::Returned(status) = spawner.spawn(&ctx)? {
                    println!("returned to warren (child '{child_name}' exited: {status})");
                }
            }
        }
        Ok(())
    }

    fn list_child(&mut self) -> Result<()> {
        let _lock = Lock::acquire()?;
        let s = config::load_state()?;
        if s.children.is_empty() {
            println!("(no children)");
            return Ok(());
        }
        for (name, c) in &s.children {
            println!("{name}  (project '{}')", c.project);
        }
        Ok(())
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

    /// Stop all background servers (called when the REPL exits).
    pub fn shutdown(&mut self) {
        let ids: Vec<u32> = self.servers.servers.iter().map(|s| s.id).collect();
        for id in ids {
            self.servers.remove(id);
        }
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

/// Regenerate every project that currently uses `account`.
fn regenerate_for_account(s: &mut State, account: &str) -> Result<()> {
    let affected: Vec<String> = s
        .projects
        .iter()
        .filter(|(_, p)| p.active_account.as_deref() == Some(account))
        .map(|(k, _)| k.clone())
        .collect();
    for p in &affected {
        envgen::regenerate(s, p)?;
    }
    Ok(())
}

/// Write a list's items to its wordlist file (0600).
fn write_list_file(s: &State, name: &str) -> Result<()> {
    let def = &s.lists[name];
    let mut body = String::new();
    for item in &def.items {
        body.push_str(item);
        body.push('\n');
    }
    config::atomic_write(&paths::list_file(name)?, body.as_bytes())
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

/// Resolve LHOST for serving: tun0, else interactively pick an interface.
fn resolve_lhost() -> Result<Ipv4Addr> {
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
    let choice = ifaces.get(idx.wrapping_sub(1)).context("out of range")?;
    Ok(choice.1)
}

/// Pick a regular file under `root` with fzf (recursively). Returns the path
/// relative to `root`, suitable for a URL.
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

/// Run fzf over `lines` and return the chosen line, or `None` on cancel.
fn fzf_pick(lines: &[String], query: Option<&str>) -> Result<Option<String>> {
    let mut cmd = Command::new("fzf");
    cmd.arg("--no-sort").arg("--height=40%").arg("--reverse");
    if let Some(q) = query {
        cmd.arg("--query").arg(q);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = cmd
        .spawn()
        .context("launching fzf (install fzf: sudo apt install fzf)")?;
    {
        let mut stdin = child.stdin.take().context("fzf stdin")?;
        for line in lines {
            writeln!(stdin, "{line}")?;
        }
    }
    let output = child.wait_with_output()?;
    // fzf exits 130 on Esc/Ctrl-C.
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

/// Best-effort Kerberos ticket expiry from `klist -c`.
fn ticket_expiry(ccache: &str) -> Option<String> {
    let out = Command::new("klist").arg("-c").arg(ccache).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    // Find the table header and the column where "Expires" starts.
    let header_idx = lines.iter().position(|l| l.contains("Valid starting") && l.contains("Expires"))?;
    let col = lines[header_idx].find("Expires")?;
    // First data row after the header.
    let row = lines.get(header_idx + 1)?;
    if row.len() <= col {
        return None;
    }
    let tail = &row[col..];
    // "MM/DD/YY HH:MM:SS" -> take the first two whitespace tokens.
    let mut it = tail.split_whitespace();
    let d = it.next()?;
    let t = it.next().unwrap_or("");
    Some(format!("{d} {t}").trim().to_string())
}
