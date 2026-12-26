//! Command / REPL grammar, msfconsole-flavoured: `<verb> <noun> …`, plus
//! `set` / `set global` / `set project` for options. The same grammar works as
//! `warren <cmd>` from any shell and as a bare command inside the REPL.

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(name = "warren", version, about = "Terminal environment manager for pentesters")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Cmd>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum KindArg {
    User,
    Pass,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// create <project|host|account|list|server|child>
    #[command(subcommand)]
    Create(CreateCmd),
    /// use <project|host|account>
    #[command(subcommand)]
    Use(UseCmd),
    /// list <projects|hosts|accounts|lists|servers|children>
    #[command(subcommand)]
    List(ListCmd),
    /// remove <project|host|account|list|server|child|command>
    #[command(subcommand)]
    Remove(RemoveCmd),
    /// add <password|hash|ticket|item|command>
    #[command(subcommand)]
    Add(AddCmd),

    /// set [global|project] <KEY> [=] [value]
    Set {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        rest: Vec<String>,
    },
    /// unset [global|project] <KEY>
    Unset {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        rest: Vec<String>,
    },
    /// Show the current context and its effective environment
    Show,

    /// Pick a command from the book (fzf); in a child, Ctrl-o inserts it
    Search {
        word: Option<String>,
        #[arg(long)]
        print: bool,
    },

    /// Export the current project to JSON (no secrets)
    Export { path: Option<String> },
    /// Import a project from JSON
    Import { path: String },

    /// Print `export` lines for a project's env, for any shell:
    /// `eval "$(warren shellenv)"` (defaults to the current project)
    Shellenv { project: Option<String> },

    /// Print a shell hook that live-reflects the current project's env in any
    /// shell (tmux panes included). Add to ~/.zshrc: `eval "$(warren hook zsh)"`
    Hook {
        /// Shell to emit the hook for (only `zsh` is supported)
        #[arg(default_value = "zsh")]
        shell: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum CreateCmd {
    Project { name: String },
    Host { name: String },
    Account { name: String },
    List {
        name: String,
        #[arg(long, value_enum)]
        kind: KindArg,
    },
    Server { dir: Option<String> },
    Child { name: Option<String> },
}

#[derive(Subcommand, Debug)]
pub enum UseCmd {
    Project { name: String },
    Host { name: String },
    Account { name: String },
}

#[derive(Subcommand, Debug)]
pub enum ListCmd {
    Projects,
    Hosts,
    Accounts,
    Lists,
    Servers,
    Children,
}

#[derive(Subcommand, Debug)]
pub enum RemoveCmd {
    Project { name: String },
    Host { name: String },
    Account { name: String },
    List { name: String },
    Server { id: u32 },
    Child { name: String },
    Command { name: String },
}

#[derive(Subcommand, Debug)]
pub enum AddCmd {
    Password { account: String, value: Option<String> },
    Hash { account: String, value: Option<String> },
    Ticket { account: String, ccache: String },
    Item { list: String, value: String },
    Command {
        #[arg(long)]
        name: String,
        #[arg(long)]
        tool: String,
        #[arg(long)]
        template: String,
        #[arg(long, default_value = "")]
        note: String,
    },
}

/// Where a `set`/`unset` applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project,
    Host,
}
