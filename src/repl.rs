//! The interactive parent REPL. Uses rustyline for line editing, in-session
//! history and Tab completion of verbs, nouns and existing names, so the
//! `<verb> <noun> <name>` grammar is quick to type. History is kept in memory
//! only (never written to disk), so secrets typed here do not persist.

use crate::app::App;
use crate::cli::Cli;
use crate::config;
use anyhow::Result;
use clap::Parser;
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::validate::Validator;
use rustyline::{Config, CompletionType, Context, Editor, Helper};

const VERBS: &[&str] = &[
    "create", "use", "list", "remove", "add", "set", "unset", "show", "search", "export", "import",
    "shellenv", "hook", "help", "exit", "quit",
];
/// Common option names offered when completing a `set`/`unset` key.
const KNOWN_KEYS: &[&str] = &["RHOST", "RHOSTS", "RPORT", "DOMAIN", "DC", "LHOST", "RUSER", "realm"];

pub fn run() -> Result<()> {
    config::ensure_layout()?;
    crate::zdotdir::ensure()?;
    print_banner();

    let config = Config::builder()
        .completion_type(CompletionType::List)
        .auto_add_history(true)
        .build();
    let mut rl: Editor<WarrenHelper, rustyline::history::DefaultHistory> =
        Editor::with_config(config)?;
    rl.set_helper(Some(WarrenHelper));

    let mut app = App::new(true);

    loop {
        let ctx = config::load_state()
            .ok()
            .map(|s| crate::app::context_line(&s))
            .unwrap_or_else(|| "-".to_string());
        let prompt = format!("warren {ctx} > ");

        match rl.readline(&prompt) {
            Ok(line) => {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                match line {
                    "exit" | "quit" => break,
                    "help" | "?" => {
                        print_help();
                        continue;
                    }
                    _ => {}
                }
                let tokens = match shlex::split(line) {
                    Some(t) if !t.is_empty() => t,
                    Some(_) => continue,
                    None => {
                        eprintln!("unbalanced quotes");
                        continue;
                    }
                };
                let mut argv = vec!["warren".to_string()];
                argv.extend(tokens);
                match Cli::try_parse_from(&argv) {
                    Ok(cli) => {
                        if let Some(cmd) = cli.command {
                            if let Err(e) = app.run(cmd) {
                                eprintln!("error: {e:#}");
                            }
                        }
                    }
                    Err(e) => {
                        let _ = e.print();
                    }
                }
            }
            Err(ReadlineError::Interrupted) => continue, // Ctrl-C clears the line
            Err(ReadlineError::Eof) => break,            // Ctrl-D quits
            Err(e) => {
                eprintln!("input error: {e}");
                break;
            }
        }
    }

    app.shutdown();
    println!("bye");
    Ok(())
}

// ---- completion ---------------------------------------------------------

struct WarrenHelper;

impl Completer for WarrenHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let upto = &line[..pos];
        let trailing_space = upto.ends_with(char::is_whitespace);
        let words: Vec<&str> = upto.split_whitespace().collect();
        let (idx, prefix, start) = if trailing_space {
            (words.len(), "", pos)
        } else {
            let last = words.last().copied().unwrap_or("");
            (words.len().saturating_sub(1), last, pos - last.len())
        };

        let options = options_for(&words, idx);
        let candidates = options
            .into_iter()
            .filter(|o| o.starts_with(prefix))
            .map(|o| Pair { display: o.clone(), replacement: format!("{o} ") })
            .collect();
        Ok((start, candidates))
    }
}

impl Hinter for WarrenHelper {
    type Hint = String;
}
impl Highlighter for WarrenHelper {}
impl Validator for WarrenHelper {}
impl Helper for WarrenHelper {}

/// Candidate words for the token at position `idx` (0 = verb, 1 = noun, ...).
fn options_for(words: &[&str], idx: usize) -> Vec<String> {
    let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    if idx == 0 {
        return s(VERBS);
    }
    let verb = words.first().copied().unwrap_or("");
    match idx {
        1 => match verb {
            "create" => s(&["project", "host", "account", "list", "server", "child"]),
            "use" => s(&["project", "host", "account"]),
            "list" => s(&["projects", "hosts", "accounts", "lists", "servers", "children"]),
            "remove" => s(&["project", "host", "account", "list", "server", "child", "command"]),
            "add" => s(&["password", "hash", "ticket", "item", "command"]),
            "set" | "unset" => {
                let mut v = s(&["global", "project"]);
                v.extend(key_names());
                v
            }
            _ => vec![],
        },
        2 => {
            let noun = words.get(1).copied().unwrap_or("");
            match (verb, noun) {
                ("use", "project") | ("remove", "project") => project_names(),
                ("use", "host") | ("remove", "host") => host_names(),
                ("use", "account") | ("remove", "account") => account_names(),
                ("add", "password") | ("add", "hash") | ("add", "ticket") => account_names(),
                ("add", "item") => list_names(),
                ("remove", "list") => list_names(),
                ("remove", "command") => command_names(),
                ("set", "global") | ("set", "project") | ("unset", "global") | ("unset", "project") => {
                    key_names()
                }
                _ => vec![],
            }
        }
        _ => vec![],
    }
}

/// Known option names plus those already set in any in-scope store.
fn key_names() -> Vec<String> {
    let mut keys: std::collections::BTreeSet<String> =
        KNOWN_KEYS.iter().map(|k| k.to_string()).collect();
    if let Ok(s) = config::load_state() {
        keys.extend(s.global_env.keys().cloned());
        if let Some(p) = s.current_project.as_ref().and_then(|n| s.projects.get(n)) {
            keys.extend(p.env.keys().cloned());
            if let Some(h) = p.current_host.as_ref().and_then(|h| p.hosts.get(h)) {
                keys.extend(h.vars.keys().cloned());
            }
        }
    }
    keys.into_iter().collect()
}

fn project_names() -> Vec<String> {
    config::load_state().map(|s| s.projects.keys().cloned().collect()).unwrap_or_default()
}

fn in_current_project<T>(f: impl Fn(&crate::model::Project) -> Vec<T>) -> Vec<T> {
    if let Ok(s) = config::load_state() {
        if let Some(p) = s.current_project.as_ref().and_then(|n| s.projects.get(n)) {
            return f(p);
        }
    }
    vec![]
}

fn host_names() -> Vec<String> {
    in_current_project(|p| p.hosts.keys().cloned().collect())
}
fn account_names() -> Vec<String> {
    in_current_project(|p| p.accounts.keys().cloned().collect())
}
fn list_names() -> Vec<String> {
    in_current_project(|p| p.lists.keys().cloned().collect())
}
fn command_names() -> Vec<String> {
    config::load_commands()
        .map(|b| b.commands.iter().map(|c| c.name.clone()).collect())
        .unwrap_or_default()
}

// ---- banner / help ------------------------------------------------------

const BUNNY: &str = r#"       (\(\
       ( -.-)
      o_(")(")"#;

const TITLE: &str = r#"  __      ____ _ _ __ _ __ ___ _ __
  \ \ /\ / / _` | '__| '__/ _ \ '_ \
   \ V  V / (_| | |  | | |  __/ | | |
    \_/\_/ \__,_|_|  |_|  \___|_| |_|"#;

fn print_banner() {
    use std::io::IsTerminal;
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (bunny_c, cyan, dim, reset) = if color {
        ("\x1b[1;93m", "\x1b[1;36m", "\x1b[2m", "\x1b[0m")
    } else {
        ("", "", "", "")
    };
    println!();
    println!("{bunny_c}{BUNNY}{reset}");
    println!("{cyan}{TITLE}{reset}");
    println!();
    println!(
        "{dim}  a cozy burrow for your pentest terminals  ·  v{}{reset}",
        env!("CARGO_PKG_VERSION")
    );
    println!("{dim}  type 'help' for commands, 'exit' to quit  (Tab completes){reset}");
    println!();
}

fn print_help() {
    println!(
        r#"commands (msfconsole-style: <verb> <noun> ...)   -- press Tab to complete

 projects : create project <n>   use project <n>   list projects   remove project <n>
            export [path]         import <path>
            shellenv [project]    # eval "$(warren shellenv)" : load env once in any shell/tmux
            hook [zsh]            # eval "$(warren hook zsh)" in ~/.zshrc : live env in every shell
 hosts    : create host <n>      use host <n>      list hosts      remove host <n>
 options  : set [global|project] <KEY> [= value]     unset [global|project] <KEY>     show
            (set with no scope targets the current host; DOMAIN -> realm auto; LHOST defaults to tun0)
 accounts : create account <n>   add password|hash <acct> [v]   add ticket <acct> <ccache>
            use account <n>       list accounts     remove account <n>
 lists    : create list <n> --kind user|pass        add item <list> <v>
            list lists            remove list <n>
 tools    : add command --name <n> --tool <t> --template '<cmd>'
            search [word]         remove command <n>        (in a child: Ctrl-o to insert)
 servers  : create server [dir]  list servers      remove server <id>
 children : create child [name]  list children     remove child <n>

 any command also works as `warren <cmd> ...` from a child or plain shell.
 exit / quit, help / ?"#
    );
}
