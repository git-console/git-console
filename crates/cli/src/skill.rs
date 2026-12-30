//! `gic skill install` (NEX-164): write the skill, say what was written,
//! and how to add the MCP server (NEX-174).

use std::path::Path;

use clap::CommandFactory;
use gic_core::grammar::{SkillInstallArgs, SkillUninstallArgs};
use gic_core::skill::{self, Action, Report};
use gic_core::{Error, Result};

use crate::output::OutputMode;
use crate::{Cli, Printed};

/// The setup lines, shared with `gic mcp --help` (NEX-224).
pub use gic_core::skill::{MCP_SETUP, MCP_SETUP_NOTE};

/// Said while gic has no `mcp` command.
const NO_MCP: &str = "gic has no MCP server yet; agents run the gic commands that the skill names.";

/// Whether this gic has `gic mcp`: the setup lines name it.
pub fn has_mcp() -> bool {
    Cli::command().find_subcommand("mcp").is_some()
}

/// Run `skill install` for the user's `home` or the project at `cwd`.
pub fn install(
    cli: &Cli,
    args: &SkillInstallArgs,
    out: OutputMode,
    home: Option<&Path>,
    cwd: &Path,
) -> Result<Printed> {
    if cli.feed_flags() {
        return Err(Error::Usage(
            "`skill install` takes --json, and none of --ndjson, --after, --fields, --limit \
             or --sync"
                .into(),
        ));
    }
    let base = skill::base(args.scope, home, cwd)?;
    let report = skill::install(args.agent, args.scope, &base, args.force)?;
    Ok(Printed {
        text: render(&report, out, has_mcp()),
        status: report.exit_status(),
    })
}

/// Run `skill uninstall` (NEX-245) for the user's `home` or the
/// project at `cwd`.
pub fn uninstall(
    cli: &Cli,
    args: &SkillUninstallArgs,
    out: OutputMode,
    home: Option<&Path>,
    cwd: &Path,
) -> Result<Printed> {
    if cli.feed_flags() {
        return Err(Error::Usage(
            "`skill uninstall` takes --json, and none of --ndjson, --after, --fields, --limit \
             or --sync"
                .into(),
        ));
    }
    let base = skill::base(args.scope, home, cwd)?;
    let report = skill::uninstall(args.agent, args.scope, &base, args.force)?;
    Ok(Printed {
        text: render_uninstall(&report, out),
        status: report.exit_status(),
    })
}

/// An uninstall's report: `{skill, scope, outcome, files}` as JSON, or a
/// line per file for people.
pub fn render_uninstall(report: &Report, out: OutputMode) -> String {
    if out != OutputMode::Human {
        return serde_json::to_value(report).unwrap_or_default().to_string();
    }
    if report.outcome != "uninstalled" {
        let mut lines =
            vec!["Nothing was removed. These files changed since gic wrote them:".to_owned()];
        for f in report.files.iter().filter(|f| f.action == Action::Refuse) {
            lines.push(format!("  {}", f.path));
        }
        lines.push("To remove them too, run the command again with --force.".into());
        return lines.join("\n");
    }
    let mut lines = vec![format!("The gic skill ({} scope):", report.scope)];
    for f in &report.files {
        let verb = if f.action == Action::Remove {
            "removed"
        } else {
            "not there"
        };
        let agents: Vec<&str> = f.agents.iter().map(|a| agent_name(a)).collect();
        lines.push(format!("  {verb:<9}  {}  ({})", f.path, agents.join(", ")));
    }
    lines.push(String::new());
    lines.push(
        "The MCP server stays in each client that you added it to: remove it there (Claude \
         Code: claude mcp remove gic)."
            .into(),
    );
    lines.join("\n")
}

fn agent_name(agent: &str) -> &str {
    match agent {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "copilot" => "GitHub Copilot",
        other => other,
    }
}

/// The report as JSON or as lines for people. The MCP part follows a
/// complete install only.
pub fn render(report: &Report, out: OutputMode, mcp: bool) -> String {
    let installed = report.outcome == "installed";
    match out {
        OutputMode::Json | OutputMode::Ndjson => {
            let mut doc = serde_json::to_value(report).unwrap_or_default();
            doc["mcp"] = if mcp {
                let setup: Vec<serde_json::Value> = MCP_SETUP
                    .iter()
                    .map(|(client, command)| {
                        serde_json::json!({ "client": client, "command": command })
                    })
                    .collect();
                serde_json::json!({ "available": true, "setup": setup })
            } else {
                serde_json::json!({ "available": false, "note": NO_MCP })
            };
            doc.to_string()
        }
        OutputMode::Human if !installed => {
            let mut lines =
                vec!["Nothing was written. These files changed since gic wrote them:".to_owned()];
            for f in report.files.iter().filter(|f| f.action == Action::Refuse) {
                lines.push(format!("  {}", f.path));
            }
            lines.push(
                "To replace them with this gic's skill, run the command again with --force.".into(),
            );
            lines.join("\n")
        }
        OutputMode::Human => {
            let mut lines = vec![format!("The gic skill ({} scope):", report.scope)];
            for f in &report.files {
                let verb = match f.action {
                    Action::Create => "created",
                    Action::Update => "updated",
                    Action::Unchanged | Action::Absent => "unchanged",
                    Action::Replace => "replaced",
                    Action::Refuse => "kept",
                    Action::Remove => "removed",
                };
                let agents: Vec<&str> = f.agents.iter().map(|a| agent_name(a)).collect();
                lines.push(format!("  {verb:<9}  {}  ({})", f.path, agents.join(", ")));
            }
            lines.push(String::new());
            if mcp {
                lines.push("To add the MCP server, run the line for your client:".into());
                for (client, command) in MCP_SETUP {
                    lines.push(format!("  {client}: {command}"));
                }
                lines.push(MCP_SETUP_NOTE.into());
            } else {
                lines.push(NO_MCP.into());
            }
            lines.join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_core::skill::FileReport;

    fn report(outcome: &'static str, action: Action) -> Report {
        Report {
            skill: "gic",
            scope: "user",
            outcome,
            files: vec![FileReport {
                agents: vec!["codex", "copilot"],
                path: "/home/me/.agents/skills/gic/SKILL.md".into(),
                action,
            }],
        }
    }

    /// The MCP lines show once gic has `gic mcp` (NEX-174), and it has.
    #[test]
    fn mcp_setup_shows_only_when_gic_has_mcp() {
        assert!(has_mcp(), "the setup lines name `gic mcp`");
        let r = report("installed", Action::Create);
        let human = render(&r, OutputMode::Human, false);
        assert!(human.contains("no MCP server yet"), "{human}");
        assert!(!human.contains("claude mcp add"), "{human}");
        let human = render(&r, OutputMode::Human, true);
        for (client, command) in MCP_SETUP {
            assert!(human.contains(&format!("{client}: {command}")), "{human}");
        }
        let json: serde_json::Value =
            serde_json::from_str(&render(&r, OutputMode::Json, true)).unwrap();
        assert_eq!(json["mcp"]["setup"][1]["command"], MCP_SETUP[1].1);
    }

    /// NEX-224: `gic mcp --help` and `skill install` print the same
    /// Claude Code line for this system, whole on one row of the wrapped
    /// help, and the same note.
    #[test]
    fn mcp_help_and_skill_install_print_the_same_setup_line() {
        let (client, line) = MCP_SETUP[0];
        assert_eq!(client, "Claude Code");
        let mut root = Cli::command();
        root.build();
        let help = root.find_subcommand_mut("mcp").unwrap().render_long_help();
        let help = gic_core::grammar::wrap_help(&help.to_string(), 100);
        assert!(help.lines().any(|l| l == format!("  {line}")), "{help}");
        let r = report("installed", Action::Create);
        let human = render(&r, OutputMode::Human, true);
        assert!(human.contains(&format!("{client}: {line}")), "{human}");
        assert!(human.contains(MCP_SETUP_NOTE), "{human}");
        assert!(help.replace('\n', " ").contains(MCP_SETUP_NOTE), "{help}");
    }

    /// The Cursor link's config is the server's JSON, base64.
    #[test]
    fn the_cursor_link_holds_the_server_config() {
        let link = MCP_SETUP[3].1;
        let b64 = link.split("config=").nth(1).unwrap().trim_end_matches('\'');
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bits = 0u32;
        let mut n = 0;
        let mut bytes = Vec::new();
        for c in b64.bytes().filter(|c| *c != b'=') {
            bits = (bits << 6) | alphabet.iter().position(|a| *a == c).unwrap() as u32;
            n += 6;
            if n >= 8 {
                n -= 8;
                bytes.push((bits >> n) as u8);
                bits &= (1 << n) - 1;
            }
        }
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            r#"{"command":"gic","args":["mcp"]}"#
        );
    }

    #[test]
    fn a_refused_install_names_the_changed_files_and_force() {
        let text = render(&report("refused", Action::Refuse), OutputMode::Human, true);
        assert!(text.starts_with("Nothing was written."), "{text}");
        assert!(
            text.contains("/home/me/.agents/skills/gic/SKILL.md"),
            "{text}"
        );
        assert!(text.contains("--force"), "{text}");
        assert!(!text.contains("mcp"), "{text}");
    }

    #[test]
    fn people_see_each_file_and_its_agents() {
        let text = render(
            &report("installed", Action::Update),
            OutputMode::Human,
            false,
        );
        assert!(
            text.contains(
                "  updated    /home/me/.agents/skills/gic/SKILL.md  (Codex, GitHub Copilot)"
            ),
            "{text}"
        );
    }
}
