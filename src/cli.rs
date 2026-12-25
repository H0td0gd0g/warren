//! Command-line / REPL grammar. The same verbs work as `warren <cmd>` from any
//! shell and as bare `<cmd>` inside the warren REPL. Verbs are verb-noun; the
//! only verbs are add / create / list / remove / use / find.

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
    // ---- projects & env ----
    #[command(name = "create-project")]
    CreateProject { name: String },
    #[command(name = "use-project")]
    UseProject { name: String },
    #[command(name = "list-project")]
    ListProject,
    #[command(name = "remove-project")]
    RemoveProject { name: String },

    #[command(name = "add-env")]
    AddEnv { key: String, value: Option<String> },
    #[command(name = "list-env")]
    ListEnv,
    #[command(name = "remove-env")]
    RemoveEnv { key: String },

    // ---- accounts ----
    #[command(name = "create-account")]
    CreateAccount { name: String },
    #[command(name = "add-password")]
    AddPassword { name: String, value: Option<String> },
    #[command(name = "add-hash")]
    AddHash { name: String, value: Option<String> },
    #[command(name = "add-ticket")]
    AddTicket { name: String, ccache: String },
    #[command(name = "list-account")]
    ListAccount,
    #[command(name = "remove-account")]
    RemoveAccount { name: String },
    #[command(name = "use-account")]
    UseAccount { name: String },

    // ---- lists ----
    #[command(name = "create-list")]
    CreateList {
        name: String,
        #[arg(long, value_enum)]
        kind: KindArg,
    },
    #[command(name = "add-item")]
    AddItem { list: String, value: String },
    #[command(name = "list-list")]
    ListList,
    #[command(name = "remove-list")]
    RemoveList { name: String },

    // ---- hosts ----
    #[command(name = "create-host")]
    CreateHost {
        fqdn: String,
        #[arg(long)]
        dc: bool,
        #[arg(long)]
        domain: Option<String>,
    },
    #[command(name = "list-host")]
    ListHost,
    #[command(name = "remove-host")]
    RemoveHost { fqdn: String },
    #[command(name = "use-host")]
    UseHost { fqdn: String },

    // ---- command book ----
    #[command(name = "add-command")]
    AddCommand {
        #[arg(long)]
        name: String,
        #[arg(long)]
        tool: String,
        #[arg(long)]
        template: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    #[command(name = "find-command")]
    FindCommand {
        word: Option<String>,
        /// Run the picker and print the chosen template to stdout (used by the
        /// child-shell widget to insert it at the prompt).
        #[arg(long)]
        print: bool,
    },
    #[command(name = "remove-command")]
    RemoveCommand { name: String },

    // ---- http servers ----
    #[command(name = "create-server")]
    CreateServer { dir: Option<String> },
    #[command(name = "list-server")]
    ListServer,
    #[command(name = "remove-server")]
    RemoveServer { id: u32 },

    // ---- child terminals ----
    #[command(name = "create-child")]
    CreateChild { name: Option<String> },
    #[command(name = "list-child")]
    ListChild,
    #[command(name = "remove-child")]
    RemoveChild { name: String },
}
