//! `ngt skill install` (NEX-164): write the agent skill built into this
//! binary where coding agents read skills. Checked 2026-10-05:
//!
//! - Claude Code: `.claude/skills/<name>` in a project,
//!   `~/.claude/skills/<name>` for the user. It does not read
//!   `.agents/skills` (code.claude.com/docs/en/skills).
//! - Codex: `.agents/skills` from the current directory up to the repo
//!   root, `$HOME/.agents/skills` for the user
//!   (learn.chatgpt.com/docs/build-skills).
//! - GitHub Copilot: `.github/skills`, `.claude/skills` or
//!   `.agents/skills` in a project, `~/.copilot/skills` or
//!   `~/.agents/skills` for the user
//!   (docs.github.com/en/copilot/concepts/agents/about-agent-skills).
//!
//! Codex and Copilot share `.agents/skills`, so one copy serves both.
//! A manifest next to the files keeps the hash of each file ngt wrote:
//! a file that differs from it changed after ngt wrote it, and stays
//! unless `--force`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::grammar::{SkillAgent, SkillScope};
use crate::{Error, ErrorCode, Result};

/// One line per MCP client to add `ngt mcp` (NEX-174), printed by
/// `ngt skill install` and, for Claude Code, by `ngt mcp --help`
/// (NEX-224): [`mcp_setup`] for this system. Each client stores the
/// server in its own config; ngt never edits those files. Sources:
/// code.claude.com/docs/en/mcp, `codex mcp add --help`,
/// code.visualstudio.com (`code --add-mcp`), docs.cursor.com/deeplinks
/// (the config is base64 of `{"command":"ngt","args":["mcp"]}`).
pub const MCP_SETUP: &[(&str, &str)] = mcp_setup(cfg!(windows));

/// Said under the setup lines.
pub const MCP_SETUP_NOTE: &str = mcp_setup_note(cfg!(windows));

const CURSOR_MCP: &str = "open 'cursor://anysphere.cursor-deeplink/mcp/install?name=ngt&config=eyJjb21tYW5kIjoibmd0IiwiYXJncyI6WyJtY3AiXX0='";

/// For sh, bash and zsh. A client started from the desktop can have a
/// shorter PATH than the shell, without ngt or gh: these lines start ngt
/// by the path the shell finds (`command -v ngt`, a link that stays
/// after an update) and pass the shell's PATH. Cursor's link cannot
/// hold either.
const POSIX_MCP: &[(&str, &str)] = &[
    (
        "Claude Code",
        r#"claude mcp add --transport stdio --scope user -e PATH="$PATH" ngt -- "$(command -v ngt)" mcp"#,
    ),
    (
        "Codex",
        r#"codex mcp add --env PATH="$PATH" ngt -- "$(command -v ngt)" mcp"#,
    ),
    (
        "VS Code",
        r#"code --add-mcp "{\"name\":\"ngt\",\"command\":\"$(command -v ngt)\",\"args\":[\"mcp\"],\"env\":{\"PATH\":\"$PATH\"}}""#,
    ),
    ("Cursor", CURSOR_MCP),
];

/// For Windows: PowerShell and cmd have no `$PATH` or `$(…)` as sh has,
/// so the lines name `ngt` and the client finds it on its own PATH.
const PLAIN_MCP: &[(&str, &str)] = &[
    (
        "Claude Code",
        "claude mcp add --transport stdio --scope user ngt -- ngt mcp",
    ),
    ("Codex", "codex mcp add ngt -- ngt mcp"),
    (
        "VS Code",
        r#"code --add-mcp '{"name":"ngt","command":"ngt","args":["mcp"]}'"#,
    ),
    ("Cursor", CURSOR_MCP),
];

/// The setup lines for Windows (`windows`) or for sh, bash and zsh.
pub const fn mcp_setup(windows: bool) -> &'static [(&'static str, &'static str)] {
    if windows { PLAIN_MCP } else { POSIX_MCP }
}

/// The note under [`mcp_setup`]'s lines.
pub const fn mcp_setup_note(windows: bool) -> &'static str {
    if windows {
        "A client started from the desktop can have a shorter PATH, without ngt or gh. Then set \
         the server's command to the full path of ngt (`(Get-Command ngt).Source` in \
         PowerShell) and its PATH to one that holds gh."
    } else {
        "These lines are for sh, bash and zsh. They give the client ngt's path and your shell's \
         PATH, so it finds ngt and gh also when it starts from the desktop. Cursor's link \
         cannot: if a tool there says that gh is missing, set the command to the output of \
         `command -v ngt` and PATH in Cursor's MCP settings."
    }
}

/// The skill's name: its directory in each agent's skill directory.
pub const NAME: &str = "ngt";

/// The skill's files as built into this binary, by path in its directory.
/// A test checks that this lists every file of `skills/ngt`.
pub const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../../../skills/ngt/SKILL.md")),
    (
        "references/babysit.md",
        include_str!("../../../skills/ngt/references/babysit.md"),
    ),
    (
        "references/records.md",
        include_str!("../../../skills/ngt/references/records.md"),
    ),
];

/// The hashes of the files ngt wrote, in the skill's directory.
pub const MANIFEST: &str = ".ngt-install.json";

/// What `install` does with one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// The file did not exist.
    Create,
    /// ngt wrote the file before and it did not change since: replace it.
    Update,
    /// The file is already this ngt's.
    Unchanged,
    /// The file changed since ngt wrote it, and `--force` replaces it.
    Replace,
    /// The file changed since ngt wrote it: it stays, and nothing is
    /// written (no `--force`). For `uninstall`: nothing is removed.
    Refuse,
    /// `uninstall` (NEX-245): ngt wrote the file and it did not change
    /// since (or `--force`): it is removed.
    Remove,
    /// `uninstall`: the file is not there.
    Absent,
}

/// One file of the skill in one agent's directory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileReport {
    /// The agents that read this copy.
    pub agents: Vec<&'static str>,
    pub path: String,
    pub action: Action,
}

/// What `install` did. `outcome` is `installed` (every file now holds
/// this ngt's skill) or `refused` (nothing was written). For
/// `uninstall`: `uninstalled` (ngt's files are gone) or `refused`
/// (nothing was removed).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Report {
    pub skill: &'static str,
    pub scope: &'static str,
    pub outcome: &'static str,
    pub files: Vec<FileReport>,
}

impl Report {
    /// 0, or 6 (`refused_write`) when a changed file stopped the install.
    pub fn exit_status(&self) -> u8 {
        if self.outcome == "refused" {
            ErrorCode::RefusedWrite.exit_status()
        } else {
            0
        }
    }
}

/// The directory a project scope writes under: the nearest directory at
/// or above `cwd` that holds `.git`, else `cwd`. As git does, a `.git` or
/// its directory that another user owns is not trusted: on a shared
/// machine, someone can put one in `/tmp`. The search then ends at `cwd`.
pub fn project_root(cwd: &Path) -> PathBuf {
    project_root_owned(cwd, crate::local_repo::owned_by_me)
}

fn project_root_owned(cwd: &Path, mine: impl Fn(&std::fs::Metadata) -> bool) -> PathBuf {
    let mine = |meta: std::io::Result<std::fs::Metadata>| meta.is_ok_and(|m| mine(&m));
    cwd.ancestors()
        .find(|d| d.join(".git").exists())
        .filter(|d| mine(d.metadata()) && mine(d.join(".git").symlink_metadata()))
        .unwrap_or(cwd)
        .to_path_buf()
}

/// The base directory of a scope: the home directory or the project root.
pub fn base(scope: SkillScope, home: Option<&Path>, cwd: &Path) -> Result<PathBuf> {
    match scope {
        SkillScope::Project => Ok(project_root(cwd)),
        SkillScope::User => home
            .filter(|h| h.is_absolute())
            .map(Path::to_path_buf)
            .ok_or_else(|| {
                Error::Usage(
                    "cannot find a home directory: set HOME to an absolute path, or use \
                     --scope project"
                        .into(),
                )
            }),
    }
}

/// Each skill directory to write for `agent`, with the agents that read it.
fn targets(agent: SkillAgent, base: &Path) -> Vec<(Vec<&'static str>, PathBuf)> {
    let claude = base.join(".claude").join("skills").join(NAME);
    let shared = base.join(".agents").join("skills").join(NAME);
    match agent {
        SkillAgent::All => vec![(vec!["claude"], claude), (vec!["codex", "copilot"], shared)],
        SkillAgent::Claude => vec![(vec!["claude"], claude)],
        SkillAgent::Codex => vec![(vec!["codex"], shared)],
        SkillAgent::Copilot => vec![(vec!["copilot"], shared)],
    }
}

/// FNV-1a, 64 bits: enough to see that a file changed. Not a security
/// check; std's hasher is not stable across Rust releases.
fn fnv1a(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}")
}

/// The manifest this ngt writes: the hash of each file it bundles.
fn manifest() -> String {
    let files: BTreeMap<&str, String> = FILES
        .iter()
        .map(|(rel, text)| (*rel, fnv1a(text.as_bytes())))
        .collect();
    let doc = serde_json::json!({
        "about": "Written by `ngt skill install`. It replaces a file only while the file \
                  has the hash below; it keeps a file you changed (unless --force).",
        "ngt": env!("CARGO_PKG_VERSION"),
        "files": files,
    });
    let mut text = serde_json::to_string_pretty(&doc).unwrap_or_default();
    text.push('\n');
    text
}

/// The hashes of the files ngt wrote before; none when the manifest is
/// missing or unreadable, so a differing file counts as changed.
fn written_before(dir: &Path) -> Result<BTreeMap<String, String>> {
    let path = dir.join(MANIFEST);
    let Some(bytes) = read(&path)? else {
        return Ok(BTreeMap::new());
    };
    let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    Ok(doc["files"]
        .as_object()
        .map(|files| {
            files
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default())
}

/// Never through a link at the skill folder (review of #605). In a
/// project, a link committed at `.claude` or `.claude/skills` would send
/// ngt's writes and removals anywhere: every folder from the project
/// root down to `dir` is checked. In the home folder, a link above the
/// skill folder is the user's own (a dotfiles `~/.claude`): only the
/// skill folder is checked.
fn refuse_links(scope: SkillScope, base: &Path, dir: &Path) -> Result<()> {
    if scope == SkillScope::Project
        && let Ok(rel) = dir.strip_prefix(base)
    {
        let mut at = base.to_path_buf();
        for part in rel.components() {
            at.push(part);
            refuse_link(&at)?;
        }
        return Ok(());
    }
    refuse_link(dir)
}

/// Never write through a link: it could point anywhere.
fn refuse_link(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(Error::io(
            format!("{} is a symbolic link", path.display()),
            std::io::Error::other("ngt does not write through links; remove the link"),
        )),
        _ => Ok(()),
    }
}

/// The file's bytes; `None` when it does not exist.
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    refuse_link(path)?;
    // A FIFO would block for ever.
    if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
        let e = std::io::Error::other("not a regular file");
        return Err(Error::io(format!("cannot read {}", path.display()), e));
    }
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(format!("cannot read {}", path.display()), e)),
    }
}

/// Write `text` to `<path>.ngt-tmp` (0644 on Unix) and rename it over
/// `path`, so a crash never leaves half a file. A rename replaces a link
/// at `path`; it does not follow it.
fn write(path: &Path, text: &str) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".ngt-tmp");
    let tmp = PathBuf::from(tmp);
    let fail = |e| Error::io(format!("cannot write {}", path.display()), e);
    // A file left by a crash; removing a link removes only the link.
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(fail(e)),
        _ => {}
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o644);
    }
    let mut file = opts.open(&tmp).map_err(fail)?;
    file.write_all(text.as_bytes()).map_err(fail)?;
    file.sync_all().map_err(fail)?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(fail)
}

/// Write the skill for `agent` under `base`. Every file is checked before
/// the first is written: when one changed since ngt wrote it (and no
/// `force`), nothing is written and the report says `refused`.
pub fn install(agent: SkillAgent, scope: SkillScope, base: &Path, force: bool) -> Result<Report> {
    let mut files = Vec::new();
    let mut writes: Vec<(PathBuf, &str)> = Vec::new();
    let manifest = manifest();
    for (agents, dir) in targets(agent, base) {
        refuse_links(scope, base, &dir)?;
        refuse_link(&dir.join("references"))?;
        let before = written_before(&dir)?;
        for (rel, text) in FILES {
            let path = rel.split('/').fold(dir.clone(), |p, part| p.join(part));
            let action = match read(&path)? {
                None => Action::Create,
                Some(bytes) if bytes == text.as_bytes() => Action::Unchanged,
                Some(bytes) if before.get(*rel) == Some(&fnv1a(&bytes)) => Action::Update,
                Some(_) if force => Action::Replace,
                Some(_) => Action::Refuse,
            };
            if action != Action::Unchanged {
                writes.push((path.clone(), text));
            }
            files.push(FileReport {
                agents: agents.clone(),
                path: path.display().to_string(),
                action,
            });
        }
        let path = dir.join(MANIFEST);
        if read(&path)?.as_deref() != Some(manifest.as_bytes()) {
            writes.push((path, &manifest));
        }
    }
    let scope = match scope {
        SkillScope::User => "user",
        SkillScope::Project => "project",
    };
    if files.iter().any(|f| f.action == Action::Refuse) {
        return Ok(Report {
            skill: NAME,
            scope,
            outcome: "refused",
            files,
        });
    }
    for (path, text) in writes {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| Error::io(format!("cannot create {}", parent.display()), e))?;
        }
        write(&path, text)?;
    }
    Ok(Report {
        skill: NAME,
        scope,
        outcome: "installed",
        files,
    })
}

/// Remove the skill for `agent` under `base` (NEX-245), with the same
/// care as `install`: only the files ngt bundles, and only while each
/// still holds what ngt wrote (its hash in the manifest, or this ngt's
/// text). A file that changed since stops it: nothing is removed and the
/// report says `refused`, unless `force`. Then the manifest goes, and
/// each directory ngt made, when it is empty: a file of yours in it stays,
/// and so does the directory. Never through a symbolic link.
pub fn uninstall(agent: SkillAgent, scope: SkillScope, base: &Path, force: bool) -> Result<Report> {
    let mut files = Vec::new();
    let mut removals: Vec<PathBuf> = Vec::new();
    let mut dirs = Vec::new();
    for (agents, dir) in targets(agent, base) {
        // Codex and Copilot read one copy (review of #605): removing it
        // for one removes it for both, and the report names both.
        let agents = if agents.contains(&"codex") || agents.contains(&"copilot") {
            vec!["codex", "copilot"]
        } else {
            agents
        };
        refuse_links(scope, base, &dir)?;
        refuse_link(&dir.join("references"))?;
        let before = written_before(&dir)?;
        for (rel, text) in FILES {
            let path = rel.split('/').fold(dir.clone(), |p, part| p.join(part));
            let action = match read(&path)? {
                None => Action::Absent,
                Some(bytes) if bytes == text.as_bytes() => Action::Remove,
                Some(bytes) if before.get(*rel) == Some(&fnv1a(&bytes)) => Action::Remove,
                Some(_) if force => Action::Remove,
                Some(_) => Action::Refuse,
            };
            if action == Action::Remove {
                removals.push(path.clone());
            }
            files.push(FileReport {
                agents: agents.clone(),
                path: path.display().to_string(),
                action,
            });
        }
        let manifest = dir.join(MANIFEST);
        if read(&manifest)?.is_some() {
            removals.push(manifest);
        }
        dirs.push(dir);
    }
    let scope = match scope {
        SkillScope::User => "user",
        SkillScope::Project => "project",
    };
    if files.iter().any(|f| f.action == Action::Refuse) {
        return Ok(Report {
            skill: NAME,
            scope,
            outcome: "refused",
            files,
        });
    }
    for path in removals {
        std::fs::remove_file(&path)
            .or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            })
            .map_err(|e| Error::io(format!("cannot remove {}", path.display()), e))?;
    }
    // Only an empty directory goes: a file ngt does not know stays.
    for dir in dirs {
        for d in [dir.join("references"), dir] {
            match std::fs::remove_dir(&d) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) if d.read_dir().is_ok_and(|mut r| r.next().is_some()) => {
                    tracing::info!("kept {}: it holds other files ({e})", d.display());
                }
                Err(e) => {
                    return Err(Error::io(format!("cannot remove {}", d.display()), e));
                }
            }
        }
    }
    Ok(Report {
        skill: NAME,
        scope,
        outcome: "uninstalled",
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-245: uninstall removes only what ngt wrote. A changed file
    /// stops it (nothing removed) unless force; a file of yours in the
    /// directory stays, and so does the directory; a link is refused.
    #[test]
    fn uninstall_removes_only_what_ngt_wrote() {
        let d = Dir::new("uninstall");
        install(SkillAgent::All, SkillScope::User, &d.0, false).unwrap();
        let claude = d.0.join(".claude/skills/ngt");
        let shared = d.0.join(".agents/skills/ngt");
        // A file of yours, beside ngt's.
        std::fs::write(shared.join("notes.md"), "mine").unwrap();
        // A file ngt wrote and you changed: refused, nothing removed.
        std::fs::write(claude.join("SKILL.md"), "changed").unwrap();
        let r = uninstall(SkillAgent::All, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(r.outcome, "refused");
        assert_eq!(r.exit_status(), 6);
        assert_eq!(r.files[0].action, Action::Refuse);
        assert!(
            shared.join("SKILL.md").is_file(),
            "a refusal removes nothing"
        );
        assert!(claude.join(MANIFEST).is_file());

        // Codex only: its copy goes, but not your file or its directory.
        // Copilot reads the same copy: the report names both.
        let r = uninstall(SkillAgent::Codex, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(r.outcome, "uninstalled");
        assert_eq!(actions(&r), vec![Action::Remove; FILES.len()]);
        assert_eq!(r.files[0].agents, ["codex", "copilot"]);
        let mut left: Vec<String> = std::fs::read_dir(&shared)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["notes.md"]);

        // Force removes the changed file; the directories go when empty.
        let r = uninstall(SkillAgent::Claude, SkillScope::User, &d.0, true).unwrap();
        assert_eq!(r.outcome, "uninstalled");
        assert!(!claude.exists(), "an empty skill directory goes");
        assert!(
            d.0.join(".claude/skills").is_dir(),
            "only ngt's own folder goes"
        );

        // Again: nothing there.
        let r = uninstall(SkillAgent::Claude, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(r.outcome, "uninstalled");
        assert_eq!(actions(&r), vec![Action::Absent; FILES.len()]);

        // A file whose text is not this ngt's, with no manifest: kept.
        std::fs::create_dir_all(&claude).unwrap();
        std::fs::write(claude.join("SKILL.md"), "an older skill").unwrap();
        let r = uninstall(SkillAgent::Claude, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(r.outcome, "refused");

        #[cfg(unix)]
        {
            let elsewhere = d.0.join("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            std::fs::remove_dir_all(&claude).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &claude).unwrap();
            assert!(uninstall(SkillAgent::Claude, SkillScope::User, &d.0, true).is_err());
            assert!(elsewhere.is_dir());
        }
    }

    /// NEX-224: the setup lines with ngt's path and PATH need sh, bash or
    /// zsh, and the note says so. Windows (PowerShell, cmd) gets the plain
    /// lines: there `$PATH` and `$(command -v ngt)` would store nothing.
    #[test]
    fn setup_lines_fit_the_shell() {
        for (_, line) in mcp_setup(false).iter().take(3) {
            assert!(line.contains("$(command -v ngt)"), "{line}");
            assert!(line.contains("$PATH"), "{line}");
        }
        assert!(mcp_setup_note(false).contains("sh, bash and zsh"));
        for (_, line) in mcp_setup(true) {
            assert!(!line.contains('$'), "{line}");
            assert!(line.contains("mcp"), "{line}");
        }
        assert!(!mcp_setup_note(true).contains("command -v"));
        assert_eq!(MCP_SETUP, mcp_setup(cfg!(windows)));
        assert_eq!(MCP_SETUP_NOTE, mcp_setup_note(cfg!(windows)));
        let clients = |w| mcp_setup(w).iter().map(|(c, _)| *c).collect::<Vec<_>>();
        assert_eq!(clients(true), clients(false));
    }

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("ngt-skill-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn actions(r: &Report) -> Vec<Action> {
        r.files.iter().map(|f| f.action).collect()
    }

    /// The binary carries every file of `skills/ngt`, and only those.
    #[test]
    fn the_bundle_holds_every_file_of_the_skill() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/ngt");
        let mut on_disk = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let rel = path.strip_prefix(&root).unwrap();
                    let rel: Vec<String> = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    on_disk.push(rel.join("/"));
                }
            }
        }
        on_disk.sort();
        let mut bundled: Vec<String> = FILES.iter().map(|(r, _)| (*r).to_owned()).collect();
        bundled.sort();
        assert_eq!(bundled, on_disk);
    }

    #[test]
    fn each_agent_gets_the_directory_it_reads() {
        let base = Path::new("/b");
        let dirs = |a| -> Vec<(Vec<&str>, PathBuf)> { targets(a, base) };
        assert_eq!(
            dirs(SkillAgent::All),
            [
                (vec!["claude"], PathBuf::from("/b/.claude/skills/ngt")),
                (
                    vec!["codex", "copilot"],
                    PathBuf::from("/b/.agents/skills/ngt")
                ),
            ]
        );
        assert_eq!(
            dirs(SkillAgent::Claude),
            [(vec!["claude"], PathBuf::from("/b/.claude/skills/ngt"))]
        );
        assert_eq!(
            dirs(SkillAgent::Codex),
            [(vec!["codex"], PathBuf::from("/b/.agents/skills/ngt"))]
        );
        assert_eq!(
            dirs(SkillAgent::Copilot),
            [(vec!["copilot"], PathBuf::from("/b/.agents/skills/ngt"))]
        );
    }

    #[test]
    fn a_project_is_the_nearest_git_root() {
        let d = Dir::new("root");
        let deep = d.0.join("repo/src/a");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(project_root(&deep), deep, "no repo: the directory itself");
        std::fs::create_dir_all(d.0.join("repo/.git")).unwrap();
        assert_eq!(project_root(&deep), d.0.join("repo"));
        // A worktree or submodule has a `.git` file.
        std::fs::write(d.0.join("repo/src/.git"), "gitdir: x").unwrap();
        assert_eq!(project_root(&deep), d.0.join("repo/src"));
        assert_eq!(
            project_root_owned(&deep, |_| false),
            deep,
            "another user's .git is not trusted"
        );
        assert!(base(SkillScope::User, None, &deep).is_err());
        assert!(base(SkillScope::User, Some(Path::new("rel")), &deep).is_err());
    }

    /// Install, install again, update after an ngt upgrade, keep a file
    /// the user changed, and replace it only with force.
    #[test]
    fn install_updates_its_own_files_and_keeps_changed_ones() {
        let d = Dir::new("cycle");
        let all = FILES.len() * 2;
        let r = install(SkillAgent::All, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(r.outcome, "installed");
        assert_eq!(actions(&r), vec![Action::Create; all]);
        let skill = d.0.join(".claude/skills/ngt/SKILL.md");
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), FILES[0].1);
        assert!(
            d.0.join(".agents/skills/ngt/references/records.md")
                .is_file()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&skill).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode & !0o644, 0, "{mode:o}");
        }

        let r = install(SkillAgent::All, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(actions(&r), vec![Action::Unchanged; all]);

        // An older ngt wrote this text, and its manifest says so.
        let old = "---\nname: ngt\ndescription: old\n---\n";
        std::fs::write(&skill, old).unwrap();
        let manifest_path = d.0.join(".claude/skills/ngt").join(MANIFEST);
        let manifest = std::fs::read_to_string(&manifest_path)
            .unwrap()
            .replace(&fnv1a(FILES[0].1.as_bytes()), &fnv1a(old.as_bytes()));
        std::fs::write(&manifest_path, manifest).unwrap();
        let r = install(SkillAgent::Claude, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(r.files[0].action, Action::Update);
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), FILES[0].1);

        // The user changed a file: nothing is written, also not elsewhere.
        std::fs::write(&skill, "mine").unwrap();
        let other = d.0.join(".agents/skills/ngt/SKILL.md");
        std::fs::remove_file(&other).unwrap();
        let r = install(SkillAgent::All, SkillScope::User, &d.0, false).unwrap();
        assert_eq!(r.outcome, "refused");
        assert_eq!(r.exit_status(), 6);
        assert_eq!(r.files[0].action, Action::Refuse);
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), "mine");
        assert!(!other.exists(), "a refused install writes nothing");

        let r = install(SkillAgent::All, SkillScope::User, &d.0, true).unwrap();
        assert_eq!(r.outcome, "installed");
        assert_eq!(r.files[0].action, Action::Replace);
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), FILES[0].1);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), FILES[0].1);
    }

    /// Without a manifest, a file that differs is the user's.
    #[test]
    fn a_differing_file_without_a_manifest_is_kept() {
        let d = Dir::new("nomanifest");
        let dir = d.0.join(".agents/skills/ngt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "someone else's").unwrap();
        let r = install(SkillAgent::Codex, SkillScope::Project, &d.0, false).unwrap();
        assert_eq!(r.outcome, "refused");
        assert_eq!(r.scope, "project");
        assert!(!dir.join(MANIFEST).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_written_through() {
        let d = Dir::new("link");
        let outside = d.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(d.0.join(".claude/skills")).unwrap();
        std::os::unix::fs::symlink(&outside, d.0.join(".claude/skills/ngt")).unwrap();
        let err = install(SkillAgent::Claude, SkillScope::User, &d.0, true).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert!(err.to_string().contains("symbolic link"), "{err}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

        // A link in place of a file.
        let d = Dir::new("filelink");
        let dir = d.0.join(".agents/skills/ngt");
        std::fs::create_dir_all(&dir).unwrap();
        let target = d.0.join("target.md");
        std::fs::write(&target, "x").unwrap();
        std::os::unix::fs::symlink(&target, dir.join("SKILL.md")).unwrap();
        let err = install(SkillAgent::Copilot, SkillScope::User, &d.0, true).unwrap_err();
        assert!(err.to_string().contains("symbolic link"), "{err}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "x");

        // Review of #605: in a project, a committed link above the skill
        // folder (`.claude` itself) is refused too; nothing goes there.
        let d = Dir::new("projectlink");
        let outside = d.0.join("outside");
        std::fs::create_dir_all(outside.join("skills/ngt")).unwrap();
        std::fs::write(outside.join("skills/ngt/SKILL.md"), FILES[0].1).unwrap();
        let project = d.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::os::unix::fs::symlink(&outside, project.join(".claude")).unwrap();
        let err = install(SkillAgent::Claude, SkillScope::Project, &project, true).unwrap_err();
        assert!(err.to_string().contains("symbolic link"), "{err}");
        let err = uninstall(SkillAgent::Claude, SkillScope::Project, &project, true).unwrap_err();
        assert!(err.to_string().contains("symbolic link"), "{err}");
        assert!(outside.join("skills/ngt/SKILL.md").is_file());
        assert!(!outside.join("skills/ngt").join(MANIFEST).exists());
        // In the home folder, a link above the skill folder is the
        // user's own (dotfiles): it is followed.
        install(SkillAgent::Claude, SkillScope::User, &project, true).unwrap();
        assert!(outside.join("skills/ngt").join(MANIFEST).is_file());
    }

    #[test]
    fn fnv1a_is_stable() {
        // The published FNV-1a 64 test vectors.
        assert_eq!(fnv1a(b""), "fnv1a64:cbf29ce484222325");
        assert_eq!(fnv1a(b"a"), "fnv1a64:af63dc4c8601ec8c");
    }
}
