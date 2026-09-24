//! End-to-end tests of the `ngt` binary, run the way an agent runs it:
//! no terminal, a clean environment, private temporary directories.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ngt-it-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("config")).unwrap();
        Self { root }
    }

    fn run(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ngt"));
        cmd.args(args)
            .env_clear()
            .env("HOME", &self.root)
            .env("NGT_CONFIG_DIR", self.root.join("config"))
            .env("NGT_CACHE_DIR", self.root.join("cache"))
            .env("NGT_STATE_DIR", self.root.join("state"))
            .stdin(Stdio::null());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    }

    fn log_text(&self) -> String {
        let dir = self.root.join("state/logs");
        std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn json_error(out: &Output) -> serde_json::Value {
    let text = String::from_utf8_lossy(&out.stderr);
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {text}"))
}

#[test]
fn no_command_without_terminal_is_a_usage_error() {
    let sb = Sandbox::new("bare");
    let out = sb.run(&[], &[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    insta::assert_json_snapshot!(json_error(&out));
}

#[test]
fn unknown_command_is_a_usage_error() {
    let sb = Sandbox::new("unknown");
    let out = sb.run(&["pr", "lst"], &[]);
    assert_eq!(out.status.code(), Some(2));
    let err = json_error(&out);
    assert_eq!(err["error"]["code"], "usage");
    assert!(err["error"]["message"].as_str().unwrap().contains("lst"));
}

#[test]
fn bad_account_is_a_usage_error() {
    let sb = Sandbox::new("account");
    let out = sb.run(&["--account", "octocat", "pr", "list"], &[]);
    assert_eq!(out.status.code(), Some(2));
    insta::assert_json_snapshot!(json_error(&out));
}

#[test]
fn unfinished_command_says_so() {
    let sb = Sandbox::new("notimpl");
    let out = sb.run(&["pr", "list"], &[]);
    assert_eq!(out.status.code(), Some(1));
    insta::assert_json_snapshot!(json_error(&out));
}

#[test]
fn help_and_version_succeed() {
    let sb = Sandbox::new("help");
    let out = sb.run(&["--help"], &[]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("pr") && text.contains("--json"), "{text}");
    assert_eq!(sb.run(&["--version"], &[]).status.code(), Some(0));
}

#[test]
fn unknown_config_keys_warn_in_the_log_only() {
    let sb = Sandbox::new("cfgwarn");
    std::fs::write(
        sb.root.join("config/config.toml"),
        "[ui]\nicons = \"ascii\"\nsparkle = true\n",
    )
    .unwrap();
    let out = sb.run(&["pr", "list"], &[]);
    // The command runs as usual; the warning is in the log, not on the terminal.
    assert_eq!(json_error(&out)["error"]["code"], "not_implemented");
    assert!(sb.log_text().contains("unknown config key `ui.sparkle`"));
}

#[test]
fn invalid_config_is_a_config_error() {
    let sb = Sandbox::new("cfgbad");
    std::fs::write(
        sb.root.join("config/config.toml"),
        "[ui]\nicons = \"emoji\"\n",
    )
    .unwrap();
    let out = sb.run(&["pr", "list"], &[]);
    assert_eq!(out.status.code(), Some(1));
    let err = json_error(&out);
    assert_eq!(err["error"]["code"], "config");
    assert!(err["error"]["message"].as_str().unwrap().contains("line 2"));
}

#[test]
fn a_crash_is_logged_and_points_to_the_log() {
    let sb = Sandbox::new("panic");
    let out = sb.run(&["pr", "list"], &[("NGT_DEBUG_PANIC", "1")]);
    assert_eq!(out.status.code(), Some(101));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let logs = sb.root.join("state/logs");
    assert!(
        stderr.contains(&format!(
            "ngt crashed. Details are in the log in {}",
            logs.display()
        )),
        "{stderr}"
    );
    let log = sb.log_text();
    assert!(
        log.contains("NGT_DEBUG_PANIC is set") && log.contains("panic"),
        "{log}"
    );
}

#[cfg(unix)]
#[test]
fn state_directory_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new("perm");
    sb.run(&["pr", "list"], &[]);
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&sb.root.join("state/logs")), 0o700);
    for entry in std::fs::read_dir(sb.root.join("state/logs")).unwrap() {
        assert_eq!(mode(&entry.unwrap().path()), 0o600);
    }
}

#[test]
fn missing_subcommand_names_the_choices() {
    let sb = Sandbox::new("missing-sub");
    let out = sb.run(&["pr"], &[]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        json_error(&out)["error"]["message"],
        "`pr` needs a subcommand: list, show"
    );
}

#[test]
fn failed_commands_are_in_the_log() {
    let sb = Sandbox::new("errlog");
    sb.run(&["pr", "list"], &[]);
    assert!(
        sb.log_text().contains("not_implemented"),
        "{}",
        sb.log_text()
    );

    // An early failure (bad config) must reach the log too.
    std::fs::write(sb.root.join("config/config.toml"), "[ui]\nicons = 7\n").unwrap();
    sb.run(&["pr", "list"], &[]);
    assert!(
        sb.log_text().contains("invalid config file"),
        "{}",
        sb.log_text()
    );
}
