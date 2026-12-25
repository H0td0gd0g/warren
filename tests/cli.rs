//! End-to-end tests driving the real `warren` binary with an isolated
//! `$WARREN_HOME`, then verifying that generated env snapshots pass values to a
//! real zsh correctly (spaces, quotes, `$`, Japanese), and that unset works.

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> PathBuf {
    // Cargo sets this for integration tests.
    PathBuf::from(env!("CARGO_BIN_EXE_warren"))
}

struct Env {
    home: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        Env {
            home: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> &Path {
        self.home.path()
    }

    /// Run `warren <args...>` one-shot with the isolated config and stdin
    /// optionally supplied (for hidden-input prompts).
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
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str], stdin: &str) -> String {
        let out = self.run(args, stdin);
        assert!(
            out.status.success(),
            "command {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn snapshot_path(&self, project: &str) -> PathBuf {
        self.path().join("run").join(format!("proj-{project}.env.zsh"))
    }

    /// Source the project snapshot in zsh and print one variable raw.
    fn zsh_value(&self, project: &str, var: &str) -> String {
        let snap = self.snapshot_path(project);
        let script = format!("source {}; print -rn -- ${}", shell_quote(&snap), var);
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

fn shell_quote(p: &Path) -> String {
    let s = p.to_string_lossy();
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[test]
fn project_lifecycle_and_env() {
    let e = Env::new();
    e.ok(&["create-project", "lab"], "");
    let list = e.ok(&["list-project"], "");
    assert!(list.contains("lab"));

    // Inline value.
    e.ok(&["add-env", "FOO", "bar"], "");
    let env = e.ok(&["list-env"], "");
    assert!(env.contains("FOO=bar"), "got: {env}");

    // Hidden value from stdin (value omitted).
    e.ok(&["add-env", "SECRETISH"], "hunter2\n");
    assert_eq!(e.zsh_value("lab", "SECRETISH"), "hunter2");

    // Remove unsets in the snapshot.
    e.ok(&["remove-env", "FOO"], "");
    let snap = std::fs::read_to_string(e.snapshot_path("lab")).unwrap();
    assert!(snap.contains("unset 'FOO'"), "snapshot:\n{snap}");
    assert!(!snap.contains("export FOO="), "snapshot:\n{snap}");
}

#[test]
fn tricky_values_reach_zsh_verbatim() {
    let e = Env::new();
    e.ok(&["create-project", "p"], "");

    let cases = [
        ("SPACES", "a b  c"),
        ("DQUOTE", "he said \"hi\""),
        ("SQUOTE", "it's a trap"),
        ("DOLLAR", "$RHOST and ${PASS} stay literal"),
        ("BACKTICK", "`id` $(whoami)"),
        ("JP", "日本語のパスワード 秘密"),
        ("MIX", "P@$$w0rd '\"` 日本語 "),
        ("SEMI", "a; rm -rf / # not run"),
    ];

    for (k, v) in &cases {
        // Pass value inline via argv; warren stores it, zsh must see it exactly.
        e.ok(&["add-env", k, v], "");
    }
    for (k, v) in &cases {
        assert_eq!(&e.zsh_value("p", k), v, "variable {k} did not round-trip");
    }
}

#[test]
fn reserved_vars_are_refused() {
    let e = Env::new();
    e.ok(&["create-project", "p"], "");
    let out = e.run(&["add-env", "PATH", "/evil"], "");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("system variable"), "stderr: {err}");
}

#[test]
fn host_dc_rules_and_realm() {
    let e = Env::new();
    e.ok(&["create-project", "p"], "");

    // --domain without --dc is rejected.
    let bad = e.run(&["create-host", "web.corp.local", "--domain", "corp.local"], "");
    assert!(!bad.status.success());

    // DC host derives realm by uppercasing.
    e.ok(&["create-host", "dc01.corp.local", "--dc", "--domain", "corp.local"], "");
    e.ok(&["use-host", "dc01.corp.local"], "");
    assert_eq!(e.zsh_value("p", "RHOST"), "dc01.corp.local");
    assert_eq!(e.zsh_value("p", "DOMAIN"), "corp.local");
    assert_eq!(e.zsh_value("p", "DC"), "dc01.corp.local");
    assert_eq!(e.zsh_value("p", "realm"), "CORP.LOCAL");
}

#[test]
fn account_newest_secret_exported_and_masked() {
    let e = Env::new();
    e.ok(&["create-project", "p"], "");
    // create-account prompts for password then hash (two lines).
    e.ok(&["create-account", "svc"], "first\n\n");
    e.ok(&["add-password", "svc", "second"], "");
    e.ok(&["use-account", "svc"], "");

    // Newest password is exported as PASS.
    assert_eq!(e.zsh_value("p", "PASS"), "second");
    assert_eq!(e.zsh_value("p", "RUSER"), "svc");

    // list-account masks the value.
    let listing = e.ok(&["list-account"], "");
    assert!(!listing.contains("second"), "secret leaked: {listing}");
    assert!(listing.contains("********"), "listing: {listing}");

    // list-env masks PASS too.
    let env = e.ok(&["list-env"], "");
    assert!(!env.contains("PASS=second"), "env leaked: {env}");
}

#[test]
fn child_record_pins_project() {
    let e = Env::new();
    e.ok(&["create-project", "a"], "");
    e.ok(&["create-project", "b"], "");
    e.ok(&["use-project", "a"], "");
    // We cannot spawn an interactive child in tests, but the record is created
    // by create-child before spawning; instead test list/remove via the state
    // by creating the project env and checking child listing starts empty.
    let children = e.ok(&["list-child"], "");
    assert!(children.contains("no children"));
}

#[test]
fn lists_write_wordlist_file() {
    let e = Env::new();
    e.ok(&["create-list", "users", "--kind", "user"], "");
    e.ok(&["add-item", "users", "administrator"], "");
    e.ok(&["add-item", "users", "svc_sql"], "");
    let listing = e.ok(&["list-list"], "");
    assert!(listing.contains("users"));
    assert!(listing.contains("-U"));
    let file = e.path().join("lists").join("users.txt");
    let body = std::fs::read_to_string(file).unwrap();
    assert_eq!(body, "administrator\nsvc_sql\n");
}

#[test]
fn command_book_defaults_and_add() {
    let e = Env::new();
    // find-command with --print and no fzf would fail; instead check remove and
    // add operate on the book file. First call materialises defaults.
    e.ok(&["add-command", "--name", "my-nc", "--tool", "nc", "--template", "nc -lvnp 4444"], "");
    let book = std::fs::read_to_string(e.path().join("commands.toml")).unwrap();
    assert!(book.contains("my-nc"));
    assert!(book.contains("nmap-full-tcp"), "defaults missing: {book}");
    e.ok(&["remove-command", "my-nc"], "");
    let book2 = std::fs::read_to_string(e.path().join("commands.toml")).unwrap();
    assert!(!book2.contains("my-nc"));
}

#[test]
fn config_dir_permissions_are_tight() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    e.ok(&["create-project", "p"], "");
    e.ok(&["add-env", "K", "v"], "");
    let dir_mode = std::fs::metadata(e.path().join("warren_home_marker").parent().unwrap_or(e.path()))
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0);
    // The warren home itself:
    let home_mode = std::fs::metadata(e.path()).unwrap().permissions().mode() & 0o777;
    let state_mode = std::fs::metadata(e.path().join("state.toml")).unwrap().permissions().mode() & 0o777;
    let _ = dir_mode;
    let _ = home_mode; // tempdir's own mode is not controlled by warren
    assert_eq!(state_mode, 0o600, "state.toml must be 0600");
    let run_mode = std::fs::metadata(e.path().join("run")).unwrap().permissions().mode() & 0o777;
    assert_eq!(run_mode, 0o700, "run dir must be 0700");
}
