//! warren -- a terminal environment manager for pentesters.
//!
//! Run with no arguments to start the interactive parent REPL. Run with a
//! subcommand (`warren add-env ...`) to perform one action from any shell,
//! including a warren child; both paths share the same locked config and
//! regenerate the affected env snapshots.

mod app;
mod cli;
mod cmdbook;
mod config;
mod envgen;
mod export;
mod lhost;
mod model;
mod paths;
mod quote;
mod secret;
mod server;
mod spawn;
mod zdotdir;

use anyhow::Result;
use app::App;
use clap::Parser;
use cli::Cli;

fn main() {
    if let Err(e) = real_main() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    // No subcommand -> REPL. Otherwise one-shot.
    if std::env::args_os().count() <= 1 {
        return repl::run();
    }
    let cli = Cli::parse();
    match cli.command {
        Some(cmd) => {
            config::ensure_layout()?;
            let mut app = App::new(false);
            app.run(cmd)
        }
        None => repl::run(),
    }
}

mod repl;
