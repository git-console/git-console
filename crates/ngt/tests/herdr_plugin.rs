//! The herdr plugin (`integrations/herdr`, NEX-195): its script run with
//! a stand-in `herdr` and `ngt` that print recorded output and log how
//! they were called. herdr itself is not run.
//!
//! The ngt output was recorded from the demo world of the agent
//! benchmark (`tests/agent_bench.rs`): demo data only. The `herdr agent
//! list` output follows herdr's docs; it is not a recording.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn plugin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/herdr")
}

fn on_path(tool: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The script needs jq and git. CI has both; a machine without them
/// skips, and says so.
#[allow(clippy::print_stderr)]
fn tools() -> bool {
    let ok = on_path("jq") && on_path("git");
    assert!(
        ok || std::env::var_os("CI").is_none(),
        "CI needs jq and git for the herdr plugin tests"
    );
    if !ok {
        eprintln!("skipped: the herdr plugin tests need jq and git");
    }
    ok
}

/// What the stand-in `ngt` answers.
#[derive(Clone, Copy, PartialEq)]
enum Ngt {
    /// The recorded output.
    Recorded,
    /// Every read fails (no cache).
    Fails,
    /// The recorded output of a cache that never synced the review
    /// queue or my PRs.
    Unsynced,
}

/// A folder with three agent panes: a repo whose branch has a PR of
/// mine, a repo on `main`, and a folder with no repo.
struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str, ngt_mode: Ngt) -> Self {
        let root = std::env::temp_dir().join(format!("ngt-herdr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["bin", "state", "plain"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let git = |args: &[&str]| {
            let out = Command::new("git").args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        let r1 = root.join("r1");
        let r2 = root.join("r2");
        for (dir, branch, url) in [
            (
                &r1,
                "ana-oc/add-request-ids",
                "git@github.com:Ochre-Labs/api-gateway.git",
            ),
            (&r2, "main", "https://github.com/ochre-labs/billing/"),
        ] {
            let dir = dir.to_str().unwrap();
            git(&["init", "-q", dir]);
            git(&[
                "-C",
                dir,
                "symbolic-ref",
                "HEAD",
                &format!("refs/heads/{branch}"),
            ]);
            git(&["-C", dir, "remote", "add", "origin", url]);
        }
        let agents = std::fs::read_to_string(plugin().join("tests/herdr-agent-list.json"))
            .unwrap()
            .replace("@R1@", r1.to_str().unwrap())
            .replace("@R2@", r2.to_str().unwrap())
            .replace("@PLAIN@", root.join("plain").to_str().unwrap());
        std::fs::write(root.join("agents.json"), agents).unwrap();
        let q = |p: &Path| format!("'{}'", p.display());
        let herdr = format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n\"agent list\") cat {agents} ;;\n\"pane report-metadata\") cat >/dev/null; shift 2; for a in \"$@\"; do printf '%s\\n' \"$a\"; done >> {log}; echo -- >> {log} ;;\n*) exit 2 ;;\nesac\n",
            agents = q(&root.join("agents.json")),
            log = q(&root.join("report.log")),
        );
        let mut tests = plugin().join("tests");
        if ngt_mode == Ngt::Unsynced {
            let unsynced = root.join("unsynced");
            std::fs::create_dir_all(&unsynced).unwrap();
            let read = |f: &str| -> serde_json::Value {
                serde_json::from_str(&std::fs::read_to_string(tests.join(f)).unwrap()).unwrap()
            };
            let mut next = read("ngt-next.json");
            for s in next["meta"]["sources"].as_array_mut().unwrap() {
                s["synced_at_ms"] = serde_json::Value::Null;
            }
            let mut mine = read("ngt-mine.json");
            mine["meta"]["synced_at_ms"] = serde_json::Value::Null;
            std::fs::write(unsynced.join("ngt-next.json"), next.to_string()).unwrap();
            std::fs::write(unsynced.join("ngt-mine.json"), mine.to_string()).unwrap();
            tests = unsynced;
        }
        let ngt = if ngt_mode == Ngt::Fails {
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {log}\nexit 3\n",
                log = q(&root.join("ngt.log"))
            )
        } else {
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {log}\ncase \"$*\" in\n\"next --json\") cat {next} ;;\n\"pr list --mine --json\") cat {mine} ;;\n*) exit 2 ;;\nesac\n",
                log = q(&root.join("ngt.log")),
                next = q(&tests.join("ngt-next.json")),
                mine = q(&tests.join("ngt-mine.json")),
            )
        };
        for (name, text) in [("herdr", herdr), ("ngt", ngt)] {
            let path = root.join("bin").join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { root }
    }

    /// `ngt-herdr.sh <arg>` under `shell`, four minutes after ngt's
    /// recorded sync, with the plugin's state folder.
    fn run(&self, shell: &str, arg: &str) -> Output {
        self.run_with(shell, arg, true)
    }

    /// The same; without `state`, herdr gives no state folder and the
    /// user has no runtime folder: the lock goes into TMPDIR.
    fn run_with(&self, shell: &str, arg: &str, state: bool) -> Output {
        let mine: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(plugin().join("tests/ngt-mine.json")).unwrap(),
        )
        .unwrap();
        let now = mine["meta"]["synced_at_ms"].as_i64().unwrap() + 4 * 60_000;
        let mut cmd = Command::new(shell);
        cmd.arg(plugin().join("ngt-herdr.sh"))
            .arg(arg)
            .env("HERDR_BIN_PATH", self.root.join("bin/herdr"))
            .env("NGT_BIN", self.root.join("bin/ngt"))
            .env("HERDR_PLUGIN_ID", "ngt.counts")
            .env("NGT_HERDR_NOW_MS", now.to_string())
            .env_remove("XDG_RUNTIME_DIR");
        if state {
            cmd.env("HERDR_PLUGIN_STATE_DIR", self.root.join("state"));
        } else {
            std::fs::create_dir_all(self.root.join("tmp")).unwrap();
            cmd.env_remove("HERDR_PLUGIN_STATE_DIR")
                .env("TMPDIR", self.root.join("tmp"));
        }
        cmd.output().unwrap()
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(name)).unwrap_or_default()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Each report as one line: its arguments joined by `|`.
fn reports(log: &str) -> Vec<String> {
    log.split("--\n")
        .filter(|r| !r.is_empty())
        .map(|r| r.lines().collect::<Vec<_>>().join("|"))
        .collect()
}

/// Every string a title, body or login could be in the recorded ngt
/// output: none may reach herdr.
fn host_text() -> Vec<String> {
    let mut out = Vec::new();
    for file in ["ngt-next.json", "ngt-mine.json"] {
        let v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(plugin().join("tests").join(file)).unwrap(),
        )
        .unwrap();
        for row in v["items"].as_array().unwrap() {
            for key in ["title", "author", "head_ref", "repo"] {
                if let Some(s) = row[key].as_str() {
                    out.push(s.to_owned());
                }
            }
        }
    }
    assert!(out.len() > 20, "{out:?}");
    out
}

#[test]
fn each_agent_pane_gets_counts_and_nothing_else() {
    if !tools() {
        return;
    }
    // `sh` is dash on CI's Ubuntu; also dash here when it is installed.
    let mut shells = vec!["sh"];
    if on_path("dash") {
        shells.push("dash");
    }
    for shell in shells {
        let w = World::new(&format!("counts-{shell}"), Ngt::Recorded);
        let out = w.run(shell, "refresh");
        assert_eq!(out.status.code(), Some(0), "{shell}: {out:?}");
        let log = w.log("report.log");
        assert_eq!(
            reports(&log),
            [
                "w1:p1|--source|plugin:ngt.counts|--token|ngt=#4815 ci pending · 2 to review · 4m old|--token|ngt_ci=pending|--ttl-ms|1800000",
                "w1:p2|--source|plugin:ngt.counts|--token|ngt=1 to review · 4m old|--token|ngt_ci=none|--ttl-ms|1800000",
                "w2:p1|--source|plugin:ngt.counts|--clear-token|ngt|--clear-token|ngt_ci",
            ],
            "{shell}"
        );
        for text in host_text() {
            assert!(
                !log.contains(&text),
                "{shell}: host text {text:?} reached herdr"
            );
        }
        // Cache reads only, once each.
        assert_eq!(w.log("ngt.log"), "next --json\npr list --mine --json\n");
        // The run's lock is gone.
        assert_eq!(std::fs::read_dir(w.root.join("state")).unwrap().count(), 0);
    }
}

#[test]
fn a_failed_ngt_read_is_no_data_never_zero() {
    if !tools() {
        return;
    }
    let w = World::new("no-data", Ngt::Fails);
    let out = w.run("sh", "refresh");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let reports = reports(&w.log("report.log"));
    assert_eq!(reports.len(), 3, "{reports:?}");
    for r in &reports[..2] {
        assert!(r.contains("|ngt=no data from ngt|"), "{r}");
        assert!(r.contains("|ngt_ci=unknown|"), "{r}");
    }
}

/// The lock's folder as ten minutes old: older than the takeover's 2.
fn age_lock(lock: &Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    std::fs::File::open(lock)
        .unwrap()
        .set_modified(old)
        .unwrap();
}

#[test]
fn a_refresh_while_another_runs_does_nothing() {
    if !tools() {
        return;
    }
    let w = World::new("locked", Ngt::Recorded);
    let lock = w.root.join("state/ngt-herdr.lock");
    // A fresh lock, and an old one whose run is alive (this test).
    for alive in [false, true] {
        std::fs::create_dir_all(&lock).unwrap();
        if alive {
            std::fs::write(lock.join("pid"), std::process::id().to_string()).unwrap();
            age_lock(&lock);
        }
        let out = w.run("sh", "refresh");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(w.log("report.log"), "", "alive: {alive}");
        assert_eq!(w.log("ngt.log"), "", "alive: {alive}");
        assert!(lock.is_dir(), "another run's lock stays");
    }
}

/// An old lock whose run has ended is taken over.
#[test]
fn an_old_lock_of_an_ended_run_is_taken_over() {
    if !tools() {
        return;
    }
    let w = World::new("stale", Ngt::Recorded);
    let mut ended = Command::new("true").spawn().unwrap();
    let pid = ended.id();
    ended.wait().unwrap();
    let lock = w.root.join("state/ngt-herdr.lock");
    std::fs::create_dir_all(&lock).unwrap();
    std::fs::write(lock.join("pid"), pid.to_string()).unwrap();
    age_lock(&lock);
    let out = w.run("sh", "refresh");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(reports(&w.log("report.log")).len(), 3);
    assert!(!lock.exists());
}

/// Without herdr's state folder or a runtime folder, the lock goes into
/// a folder of this user's own in TMPDIR (0700), never a shared name.
#[test]
fn the_lock_is_in_a_private_folder() {
    if !tools() {
        return;
    }
    let w = World::new("private", Ngt::Recorded);
    let out = w.run_with("sh", "refresh", false);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(reports(&w.log("report.log")).len(), 3);
    let id = Command::new("id").arg("-u").output().unwrap();
    let uid = String::from_utf8(id.stdout).unwrap();
    let dir = w.root.join("tmp").join(format!("ngt-herdr-{}", uid.trim()));
    let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "{dir:?}");
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        0,
        "the lock is gone"
    );

    // A name another user made first is not used.
    let w = World::new("private-link", Ngt::Recorded);
    std::fs::create_dir_all(w.root.join("tmp")).unwrap();
    std::os::unix::fs::symlink(
        w.root.join("state"),
        w.root.join("tmp").join(format!("ngt-herdr-{}", uid.trim())),
    )
    .unwrap();
    let out = w.run_with("sh", "refresh", false);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(w.log("report.log"), "");
}

/// A source that ngt never synced is `?`, never 0.
#[test]
fn a_count_of_a_source_never_synced_is_a_question_mark() {
    if !tools() {
        return;
    }
    let w = World::new("unsynced", Ngt::Unsynced);
    let out = w.run("sh", "refresh");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let reports = reports(&w.log("report.log"));
    assert_eq!(
        reports[..2],
        [
            "w1:p1|--source|plugin:ngt.counts|--token|ngt=PR ? · ? to review · age unknown|--token|ngt_ci=unknown|--ttl-ms|1800000",
            "w1:p2|--source|plugin:ngt.counts|--token|ngt=PR ? · ? to review · age unknown|--token|ngt_ci=unknown|--ttl-ms|1800000",
        ]
    );
}

/// A pane ID that could read as an option, or that holds other
/// characters, never reaches herdr as an argument.
#[test]
fn an_odd_pane_id_is_skipped() {
    if !tools() {
        return;
    }
    let w = World::new("pane-ids", Ngt::Recorded);
    let plain = w.root.join("plain");
    let agents = serde_json::json!({ "result": { "agents": [
        { "pane_id": "-x", "cwd": plain },
        { "pane_id": "--source=evil", "cwd": plain },
        { "pane_id": "w1:p1;rm", "cwd": plain },
        { "pane_id": "w1 p2", "cwd": plain },
        { "pane_id": "", "cwd": plain },
        { "pane_id": "w3:p1", "cwd": plain },
    ] } });
    std::fs::write(w.root.join("agents.json"), agents.to_string()).unwrap();
    let out = w.run("sh", "refresh");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        reports(&w.log("report.log")),
        ["w3:p1|--source|plugin:ngt.counts|--clear-token|ngt|--clear-token|ngt_ci"]
    );
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(said.matches("skipped a pane").count(), 5, "{said}");
}

#[test]
fn check_names_a_missing_tool() {
    if !tools() {
        return;
    }
    let w = World::new("check", Ngt::Recorded);
    assert_eq!(w.run("sh", "check").status.code(), Some(0));
    std::fs::remove_file(w.root.join("bin/ngt")).unwrap();
    let out = w.run("sh", "check");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("needs"),
        "{out:?}"
    );
}

/// The script is POSIX sh: shellcheck finds nothing, when installed.
#[test]
fn the_script_passes_shellcheck() {
    if !on_path("shellcheck") {
        eprintln!("skipped: shellcheck is not installed");
        return;
    }
    let out = Command::new("shellcheck")
        .args(["-s", "sh"])
        .arg(plugin().join("ngt-herdr.sh"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

/// The manifest runs the script that is there, and names the herdr
/// version it was written for.
#[test]
fn the_manifest_runs_the_script() {
    let manifest = std::fs::read_to_string(plugin().join("herdr-plugin.toml")).unwrap();
    assert!(manifest.contains("min_herdr_version = \""), "{manifest}");
    let runs = manifest
        .matches("command = [\"sh\", \"ngt-herdr.sh\", ")
        .count();
    assert_eq!(runs, 4, "{manifest}");
    assert!(plugin().join("ngt-herdr.sh").is_file());
}
