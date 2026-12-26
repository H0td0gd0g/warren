//! End-to-end tests driving the real `warren` binary with an isolated
//! `$WARREN_HOME`, verifying the msfconsole-style grammar, the three scopes,
//! that tricky values reach a real zsh verbatim, secret masking/exclusion, and
//! JSON export/import.

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_warren"))
}

struct Env {
    home: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        Env { home: tempfile::tempdir().unwrap() }
    }
    fn path(&self) -> &Path {
        self.home.path()
    }

    fn run(&self, args: &[&str], stdin: &str) -> std::process::Output {
        use std::io::Write;
        let mut child = Command::new(bin())
            .args(args)
            .env("WARREN_HOME", self.path())
            .env("HOME", self.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str], stdin: &str) -> String {
        let out = self.run(args, stdin);
        assert!(out.status.success(), "command {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn snapshot(&self, project: &str) -> PathBuf {
        self.path().join("run").join(format!("proj-{project}.env.zsh"))
    }

    fn zsh_value(&self, project: &str, var: &str) -> String {
        let snap = self.snapshot(project);
        let script = format!("source {}; print -rn -- ${}", shq(&snap), var);
        let out = Command::new("zsh")
            .arg("-c")
            .arg(script)
            .env("WARREN_HOME", self.path())
            .env("HOME", self.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "zsh failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

fn shq(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

#[test]
fn project_host_scopes() {
    let e = Env::new();
    e.ok(&["create", "project", "lab"], "");
    assert!(e.ok(&["list", "projects"], "").contains("lab"));

    // host scope needs a current host
    let no_host = e.run(&["set", "RHOST", "10.0.0.1"], "");
    assert!(!no_host.status.success(), "set at host scope without a host must fail");

    e.ok(&["create", "host", "dc01"], "");
    e.ok(&["set", "RHOST", "10.10.10.5"], "");
    e.ok(&["set", "project", "PROJVAR", "pval"], "");
    e.ok(&["set", "global", "LHOST", "10.10.15.9"], "");

    assert_eq!(e.zsh_value("lab", "RHOST"), "10.10.10.5");
    assert_eq!(e.zsh_value("lab", "PROJVAR"), "pval");
    assert_eq!(e.zsh_value("lab", "LHOST"), "10.10.15.9");
}

#[test]
fn scope_override_order() {
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    e.ok(&["create", "host", "h"], "");
    e.ok(&["set", "global", "K", "g"], "");
    assert_eq!(e.zsh_value("p", "K"), "g");
    e.ok(&["set", "project", "K", "p"], "");
    assert_eq!(e.zsh_value("p", "K"), "p");
    e.ok(&["set", "K", "h"], ""); // host wins
    assert_eq!(e.zsh_value("p", "K"), "h");
    e.ok(&["unset", "K"], "");
    assert_eq!(e.zsh_value("p", "K"), "p"); // falls back to project
}

#[test]
fn tricky_values_reach_zsh_verbatim() {
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    let cases = [
        ("SPACES", "a b  c"),
        ("DQUOTE", "he said \"hi\""),
        ("SQUOTE", "it's a trap"),
        ("DOLLAR", "$RHOST and ${PASS} stay literal"),
        ("BACKTICK", "`id` $(whoami)"),
        ("JP", "日本語のパスワード 秘密"),
        ("MIX", "P@$$w0rd '\"` 日本語 "),
        ("SEMI", "a; rm -rf / # not run"),
        ("EQ", "=startswith-equals"),
    ];
    for (k, v) in &cases {
        e.ok(&["set", "project", k, v], "");
    }
    for (k, v) in &cases {
        assert_eq!(&e.zsh_value("p", k), v, "variable {k} did not round-trip");
    }
}

#[test]
fn equals_separator_is_optional() {
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    e.ok(&["set", "project", "DC", "=", "dc.corp.local"], "");
    assert_eq!(e.zsh_value("p", "DC"), "dc.corp.local");
}

#[test]
fn reserved_vars_refused() {
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    let out = e.run(&["set", "project", "PATH", "/evil"], "");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("system variable"));
}

#[test]
fn domain_derives_realm() {
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    e.ok(&["create", "host", "dc"], "");
    e.ok(&["set", "DOMAIN", "corp.local"], "");
    assert_eq!(e.zsh_value("p", "realm"), "CORP.LOCAL");
}

#[test]
fn account_newest_secret_and_masking() {
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    e.ok(&["create", "host", "h"], "");
    // create account prompts password then hash
    e.ok(&["create", "account", "svc"], "first\n\n");
    e.ok(&["add", "password", "svc", "second"], "");
    e.ok(&["use", "account", "svc"], "");

    assert_eq!(e.zsh_value("p", "PASS"), "second");
    assert_eq!(e.zsh_value("p", "RUSER"), "svc");

    let show = e.ok(&["show"], "");
    assert!(!show.contains("second"), "secret leaked in show: {show}");
    assert!(show.contains("********"), "show should mask PASS: {show}");
    assert!(show.contains("as") || show.contains("user"), "show should name the user: {show}");
}

#[test]
fn lists_write_per_project_file() {
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    e.ok(&["create", "list", "users", "--kind", "user"], "");
    e.ok(&["add", "item", "users", "administrator"], "");
    e.ok(&["add", "item", "users", "svc_sql"], "");
    let listing = e.ok(&["list", "lists"], "");
    assert!(listing.contains("users") && listing.contains("-U"));
    let body = std::fs::read_to_string(e.path().join("lists").join("p").join("users.txt")).unwrap();
    assert_eq!(body, "administrator\nsvc_sql\n");
}

#[test]
fn command_book_search_and_edit() {
    let e = Env::new();
    e.ok(&["add", "command", "--name", "my-nc", "--tool", "nc", "--template", "nc -lvnp 4444"], "");
    let book = std::fs::read_to_string(e.path().join("commands.toml")).unwrap();
    assert!(book.contains("my-nc"));
    assert!(book.contains("nmap-full-tcp"), "defaults missing");
    e.ok(&["remove", "command", "my-nc"], "");
    assert!(!std::fs::read_to_string(e.path().join("commands.toml")).unwrap().contains("my-nc"));
}

#[test]
fn export_excludes_secrets_and_import_recreates() {
    let a = Env::new();
    a.ok(&["create", "project", "lab"], "");
    a.ok(&["create", "host", "dc01"], "");
    a.ok(&["set", "RHOST", "10.10.10.5"], "");
    a.ok(&["set", "DOMAIN", "corp.local"], "");
    a.ok(&["create", "account", "svc"], "s3cr3t\n\n");
    a.ok(&["use", "account", "svc"], "");
    a.ok(&["create", "list", "users", "--kind", "user"], "");
    a.ok(&["add", "item", "users", "administrator"], "");

    let json_path = a.path().join("lab.json");
    a.ok(&["export", json_path.to_str().unwrap()], "");
    let json = std::fs::read_to_string(&json_path).unwrap();
    assert!(!json.contains("s3cr3t"), "secret leaked into export JSON");
    assert!(json.contains("10.10.10.5"), "host var missing from export");
    assert!(json.contains("has_password"), "presence flag missing");

    // import into a fresh environment
    let b = Env::new();
    b.ok(&["import", json_path.to_str().unwrap()], "");
    assert_eq!(b.zsh_value("lab", "RHOST"), "10.10.10.5");
    assert_eq!(b.zsh_value("lab", "realm"), "CORP.LOCAL");
    // account exists but carries no password after import
    assert_eq!(b.zsh_value("lab", "RUSER"), "svc");
    assert_eq!(b.zsh_value("lab", "PASS"), "");
    assert!(b.ok(&["list", "accounts"], "").contains("svc"));
}

#[test]
fn permissions_are_tight() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    e.ok(&["create", "project", "p"], "");
    e.ok(&["set", "project", "K", "v"], "");
    let state_mode = std::fs::metadata(e.path().join("state.toml")).unwrap().permissions().mode() & 0o777;
    let run_mode = std::fs::metadata(e.path().join("run")).unwrap().permissions().mode() & 0o777;
    assert_eq!(state_mode, 0o600);
    assert_eq!(run_mode, 0o700);
}
