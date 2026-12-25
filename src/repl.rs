//! The interactive parent REPL. Reads a line, parses it with the same grammar
//! as the CLI, and runs it. No command history is persisted, so secrets typed
//! here never land on disk.

use crate::app::App;
use crate::cli::Cli;
use crate::config;
use anyhow::Result;
use clap::Parser;
use std::io::{self, IsTerminal, Write};

// The warren (rabbit burrow) mascot.
const BUNNY: &str = r#"       (\(\
       ( -.-)
      o_(")(")"#;

// figlet "standard" font.
const TITLE: &str = r#"  __      ____ _ _ __ _ __ ___ _ __
  \ \ /\ / / _` | '__| '__/ _ \ '_ \
   \ V  V / (_| | |  | | |  __/ | | |
    \_/\_/ \__,_|_|  |_|  \___|_| |_|"#;

/// Print the startup banner, coloured only when writing to a real terminal and
/// `NO_COLOR` is unset.
fn print_banner() {
    let color = io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let (bunny_c, cyan, dim, reset) = if color {
        // Bold bright yellow -- pops against a dark terminal next to the cyan title.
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
    println!("{dim}  type 'help' for commands, 'exit' to quit{reset}");
    println!();
}

pub fn run() -> Result<()> {
    config::ensure_layout()?;
    crate::zdotdir::ensure()?;
    print_banner();

    let mut app = App::new(true);
    let stdin = io::stdin();

    loop {
        print_prompt();
        let mut line = String::new();
        let n = stdin.read_line(&mut line)?;
        if n == 0 {
            println!();
            break; // EOF (Ctrl-D)
        }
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

        // Prepend the program name so clap parses it as `warren <cmd> ...`.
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
                // Prints help/usage/errors as clap formats them.
                let _ = e.print();
            }
        }
    }

    app.shutdown();
    println!("bye");
    Ok(())
}

fn print_prompt() {
    let project = config::load_state()
        .ok()
        .and_then(|s| s.current_project)
        .unwrap_or_else(|| "-".to_string());
    print!("warren[{project}]> ");
    io::stdout().flush().ok();
}

fn print_help() {
    println!(
        r#"commands (verb-noun; verbs: add/create/list/remove/use/find)

 projects/env : create-project  use-project  list-project  remove-project
                add-env  list-env  remove-env
 accounts     : create-account  add-password  add-hash  add-ticket
                list-account  remove-account  use-account
 lists        : create-list --kind user|pass  add-item  list-list  remove-list
 hosts        : create-host [--dc --domain <d>]  list-host  remove-host  use-host
 commands     : add-command  find-command [word]  remove-command
 http servers : create-server [dir]  list-server  remove-server <id>
 children     : create-child [name]  list-child  remove-child <name>

 any command also works as `warren <cmd> ...` from a child or plain shell.
 exit / quit, help / ?"#
    );
}
