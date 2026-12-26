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
    let ctx = config::load_state()
        .ok()
        .map(|s| crate::app::context_line(&s))
        .unwrap_or_else(|| "-".to_string());
    print!("warren {ctx} > ");
    io::stdout().flush().ok();
}

fn print_help() {
    println!(
        r#"commands (msfconsole-style: <verb> <noun> ...)

 projects : create project <n>   use project <n>   list projects   remove project <n>
            export [path]         import <path>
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
