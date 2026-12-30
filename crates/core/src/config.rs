//! User config from `config.toml` (ADR 0011).
//!
//! No file means defaults. Unknown keys produce warnings, never errors, so an
//! older binary accepts a newer config. Keys are additive-only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::session::Section;
use crate::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(default)]
pub struct Config {
    pub ui: UiConfig,
    /// `[[sections]]`: when present, exactly these sections in this order;
    /// they replace the defaults (founder, 2026-09-25).
    pub sections: Option<Vec<SectionConfig>>,
    /// `[aliases]`: a short name for a command-bar line, such as
    /// `mine = "pr list --section 'My PRs'"`. The TUI bar only.
    pub aliases: BTreeMap<String, String>,
    /// `[changes]`: the change flow (NEX-48).
    pub changes: ChangesConfig,
    /// `[safety]` (NEX-82).
    pub safety: SafetyConfig,
    /// `[alerts]` (NEX-132).
    pub alerts: AlertsConfig,
    /// `[[scopes]]` (NEX-321): named scopes the TUI can switch between.
    pub scopes: Vec<ScopeConfig>,
    /// `[issues]` (NEX-421).
    pub issues: IssuesConfig,
}

/// `[issues]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(default)]
pub struct IssuesConfig {
    /// `[[issues.tabs]]`: when present, exactly these tabs in this order;
    /// they replace the default tabs, as sections do.
    pub tabs: Option<Vec<SectionConfig>>,
    /// `[issues.triage]` (NEX-424): the Triage tab.
    pub triage: crate::triage::TriageConfig,
}

/// One `[[scopes]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
pub struct ScopeConfig {
    /// One word, for `:scope <name>` and the top line.
    pub name: String,
    /// `repo:` and `org:` terms in the `/` grammar.
    pub filter: String,
}

/// `[alerts]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(default)]
pub struct AlertsConfig {
    /// What alerts, by name; unset: all (founder, 2026-10-01). `[]` turns
    /// alerts off. A name this gic does not know is a warning.
    pub on: Option<Vec<String>>,
}

impl AlertsConfig {
    /// The kinds that alert, and the names this gic does not know.
    pub fn kinds(&self) -> (Vec<crate::alert::Kind>, Vec<String>) {
        let Some(names) = &self.on else {
            return (crate::alert::Kind::ALL.to_vec(), Vec::new());
        };
        let mut kinds = Vec::new();
        let mut unknown = Vec::new();
        for name in names {
            match crate::alert::Kind::parse(name) {
                Some(k) if !kinds.contains(&k) => kinds.push(k),
                Some(_) => {}
                None => unknown.push(name.clone()),
            }
        }
        (kinds, unknown)
    }
}

/// `[safety]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(default)]
pub struct SafetyConfig {
    /// Refuse every write: review actions and CI re-runs.
    pub read_only: bool,
    /// Let an agent send a confirmed write from the CLI (NEX-230). Off:
    /// in agent mode, `--confirm` is refused; dry runs still work.
    pub agent_writes: bool,
}

/// `[changes]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(default)]
pub struct ChangesConfig {
    /// Repos of my world beyond the ones in my sections, as `owner/name`.
    pub repos: Vec<String>,
}

/// One `[[sections]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
pub struct SectionConfig {
    pub title: String,
    /// A GitHub search query; `is:pr` is added when missing.
    pub query: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(default)]
pub struct UiConfig {
    /// Glyph set (ADR 0005). Unicode works in every modern terminal font.
    pub icons: IconSet,
    /// Use the kitty keyboard protocol where the terminal speaks it. Unset:
    /// yes, except in VS Code's terminal on WSL (see `kitty_keyboard`).
    pub kitty_keyboard: Option<bool>,
    /// Ask the terminal for the mouse wheel, so it scrolls inside tmux
    /// with `mouse on`. Unset: yes (NEX-97).
    pub mouse: Option<bool>,
    /// Colours for states and the diff (NEX-85).
    pub palette: Palette,
    /// Where the terminal's cursor is when no input has it (NEX-85).
    pub cursor: Cursor,
    /// Whether the terminal's background is dark or light (NEX-61).
    pub background: Background,
    /// How much moves on screen (NEX-255).
    pub motion: Motion,
    /// The colours: the terminal's own, or a built-in palette (NEX-256).
    pub theme: ThemeName,
    /// A built-in theme leaves the background to the terminal (NEX-256).
    pub transparent: bool,
    /// What gic shows first (NEX-453).
    pub start: Start,
}

/// Whether the TUI may use the kitty keyboard protocol (NEX-78). The
/// `GIC_KITTY_KEYBOARD` variable wins over `[ui] kitty_keyboard`. With
/// neither, yes, except in VS Code's terminal on WSL: there the protocol
/// breaks dead keys (é, ü), as Codex found. `env` reads a variable.
pub fn kitty_keyboard(config: Option<bool>, env: impl Fn(&str) -> Option<String>) -> Result<bool> {
    const VAR: &str = "GIC_KITTY_KEYBOARD";
    let set = |k: &str| env(k).filter(|v| !v.trim().is_empty());
    if let Some(value) = set(VAR) {
        return match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => Ok(true),
            "0" | "false" | "off" | "no" => Ok(false),
            _ => Err(Error::Usage(format!(
                "{VAR} must be 1 or 0 (or true, false, on, off, yes, no)"
            ))),
        };
    }
    if let Some(on) = config {
        return Ok(on);
    }
    let wsl = set("WSL_DISTRO_NAME").is_some();
    let vscode = set("TERM_PROGRAM").is_some_and(|p| p == "vscode");
    Ok(!(wsl && vscode))
}

/// Whether gic refuses every write (NEX-82): `[safety] read_only`, or
/// `GIC_READ_ONLY`. The variable can turn it on, never off: an agent that
/// sets `GIC_READ_ONLY=0` does not unlock a config that says read-only.
pub fn read_only(config: bool, env: impl Fn(&str) -> Option<String>) -> Result<bool> {
    const VAR: &str = "GIC_READ_ONLY";
    let on = match env(VAR).as_deref().map(str::trim) {
        None | Some("") => false,
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => true,
            "0" | "false" | "off" | "no" => false,
            _ => {
                return Err(Error::Usage(format!(
                    "{VAR} must be 1 or 0 (or true, false, on, off, yes, no)"
                )));
            }
        },
    };
    Ok(config || on)
}

/// Whether an agent may send a confirmed write from the CLI (NEX-230,
/// founder 2026-10-24): `GIC_ALLOW_WRITES`, else `[safety] agent_writes`.
/// A person sets it; the variable wins both ways, so `GIC_ALLOW_WRITES=0`
/// also turns a config's `agent_writes = true` off for one run.
pub fn agent_writes(config: bool, env: impl Fn(&str) -> Option<String>) -> Result<bool> {
    const VAR: &str = "GIC_ALLOW_WRITES";
    match env(VAR).as_deref().map(str::trim) {
        None | Some("") => Ok(config),
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => Ok(true),
            "0" | "false" | "off" | "no" => Ok(false),
            _ => Err(Error::Usage(format!(
                "{VAR} must be 1 or 0 (or true, false, on, off, yes, no)"
            ))),
        },
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum IconSet {
    #[default]
    Unicode,
    Nerd,
    Ascii,
}

/// `[ui] palette` (NEX-85). `colorblind` draws pass and added in blue,
/// not green: red and blue stay apart for red-green colour blindness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Palette {
    #[default]
    Default,
    Colorblind,
}

/// `[ui] cursor` (NEX-85). `selection` puts the cursor on the selected
/// row, so screen readers and magnifiers follow it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Cursor {
    #[default]
    Hidden,
    Selection,
}

/// `[ui] background` (NEX-61). `auto` asks the terminal; `dark` and
/// `light` say it and ask nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Background {
    #[default]
    Auto,
    Dark,
    Light,
}

impl Background {
    /// Every mode, in the order the `:theme` picker's `b` cycles them.
    pub const ALL: [Self; 3] = [Self::Auto, Self::Dark, Self::Light];

    /// The name in `config.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// `[ui] motion` (NEX-255), as Textual's: `full` fades a changed row's
/// tint; `reduced` shows the tint, still, for a moment; `none` shows no
/// tint. The change marks stay in every mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    Full,
    Reduced,
    None,
}

/// `[ui] start` (NEX-453): the view gic opens with. The queue says what
/// needs the user, which is why they open gic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum Start {
    #[default]
    Queue,
    Prs,
}

/// `[ui] theme` (NEX-256): `terminal` takes the terminal's own colours;
/// the others are fixed palettes for 24-bit colour, each a dark and a
/// light variant that `[ui] background` picks between. Cendre has three
/// dark depths under upstream's names, and one light variant (NEX-306).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "lowercase")]
pub enum ThemeName {
    #[default]
    Terminal,
    Primer,
    Kanagawa,
    Everforest,
    Catppuccin,
    Cendre,
    #[serde(rename = "cendre-medium")]
    CendreMedium,
    #[serde(rename = "cendre-soft")]
    CendreSoft,
}

impl ThemeName {
    /// Every theme, in the order the `:theme` picker lists them.
    pub const ALL: [Self; 8] = [
        Self::Terminal,
        Self::Primer,
        Self::Kanagawa,
        Self::Everforest,
        Self::Catppuccin,
        Self::Cendre,
        Self::CendreMedium,
        Self::CendreSoft,
    ];

    /// The name in `config.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Primer => "primer",
            Self::Kanagawa => "kanagawa",
            Self::Everforest => "everforest",
            Self::Catppuccin => "catppuccin",
            Self::Cendre => "cendre",
            Self::CendreMedium => "cendre-medium",
            Self::CendreSoft => "cendre-soft",
        }
    }

    /// The `:theme` picker's rows: one per family (founder, 2026-11-05).
    pub const FAMILIES: [Self; 6] = [
        Self::Terminal,
        Self::Primer,
        Self::Kanagawa,
        Self::Everforest,
        Self::Catppuccin,
        Self::Cendre,
    ];

    /// The family's row in the picker: Cendre for each of its depths.
    pub fn family(self) -> Self {
        match self {
            Self::CendreMedium | Self::CendreSoft => Self::Cendre,
            other => other,
        }
    }

    /// The family's depths, in order; empty when it has one.
    pub fn depths(self) -> &'static [Self] {
        match self.family() {
            Self::Cendre => &[Self::Cendre, Self::CendreMedium, Self::CendreSoft],
            _ => &[],
        }
    }

    /// The depth's own name, upstream's: `hard` for `cendre`.
    pub fn depth(self) -> Option<&'static str> {
        match self {
            Self::Cendre => Some("hard"),
            Self::CendreMedium => Some("medium"),
            Self::CendreSoft => Some("soft"),
            _ => None,
        }
    }
}

/// What `:theme <word>` names (founder, 2026-11-05): a mode, which sets
/// `[ui] background`, or a theme by its config name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeWord {
    Mode(Background),
    Theme(ThemeName),
}

impl ThemeWord {
    /// Every word, modes first: what completion offers.
    pub fn all() -> impl Iterator<Item = Self> {
        Background::ALL
            .into_iter()
            .map(Self::Mode)
            .chain(ThemeName::ALL.into_iter().map(Self::Theme))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mode(mode) => mode.name(),
            Self::Theme(theme) => theme.name(),
        }
    }

    /// `word` as a mode or a theme; else what is allowed.
    pub fn parse(word: &str) -> std::result::Result<Self, String> {
        Self::all().find(|w| w.name() == word).ok_or_else(|| {
            let names: Vec<&str> = Self::all().map(Self::name).collect();
            format!(
                "theme: `{word}` is no mode or theme; use {}",
                names.join(", ")
            )
        })
    }
}

/// The `[ui]` keys that `:theme` writes (founder, 2026-11-05): only the
/// ones that changed are `Some`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThemeSettings {
    pub theme: Option<ThemeName>,
    pub background: Option<Background>,
    pub transparent: Option<bool>,
}

impl ThemeSettings {
    /// The keys that are set, with their values as in `config.toml`:
    /// theme, background, transparent.
    fn values(self) -> Vec<(&'static str, toml_edit::Value)> {
        let mut out = Vec::new();
        if let Some(theme) = self.theme {
            out.push(("theme", toml_edit::Value::from(theme.name())));
        }
        if let Some(mode) = self.background {
            out.push(("background", toml_edit::Value::from(mode.name())));
        }
        if let Some(on) = self.transparent {
            out.push(("transparent", toml_edit::Value::from(on)));
        }
        out
    }

    /// Nothing to write.
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    /// What was written, in words: `theme cendre-soft, background light`.
    pub fn words(self) -> String {
        self.values()
            .iter()
            .map(|(key, value)| format!("{key} {}", value.to_string().trim().trim_matches('"')))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// A loaded config plus the unknown keys we skipped.
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    pub unknown_keys: Vec<String>,
    /// The sections to show: the config's, else the defaults. Checked.
    pub sections: Vec<Section>,
    /// The named scopes, in file order. Checked.
    pub scopes: Vec<crate::scope::Scope>,
    /// The issue tabs: the config's, else the defaults. Checked.
    pub issue_tabs: Vec<crate::issues::Tab>,
}

impl Default for Loaded {
    fn default() -> Self {
        Self {
            config: Config::default(),
            unknown_keys: Vec::new(),
            sections: Section::defaults(),
            scopes: Vec::new(),
            issue_tabs: crate::issues::Tab::defaults(),
        }
    }
}

/// The commented example config `gic config example` prints (NEX-245):
/// every key commented out with its default, so the file as printed
/// changes nothing. Tests keep it equal to the defaults.
pub const EXAMPLE: &str = include_str!("config.example.toml");

impl Loaded {
    /// Said once, at the first load of a config whose `[[sections]]`
    /// differ from the defaults (NEX-245): they replace the defaults, so
    /// one added section hides the four defaults.
    pub fn sections_notice(&self) -> Option<String> {
        self.config.sections.as_ref()?;
        let defaults = Section::defaults();
        (self.sections != defaults).then(|| {
            format!(
                "config: your [[sections]] replace the {} default sections; `gic config \
                 example` lists them",
                defaults.len()
            )
        })
    }

    /// One line that names the unknown keys (NEX-245), for where the user
    /// looks: stderr in a shell, the header in the TUI. A typo such as
    /// `ui.icon` otherwise does nothing and says so only in the log and
    /// `gic doctor`. The keys are the file's text, cleaned.
    pub fn unknown_keys_warning(&self) -> Option<String> {
        let keys: Vec<String> = self
            .unknown_keys
            .iter()
            .map(|k| crate::text::clean(k))
            .collect();
        match keys.as_slice() {
            [] => None,
            [one] => Some(format!(
                "config: unknown key `{one}` is ignored; see `gic doctor`"
            )),
            many => Some(format!(
                "config: unknown keys are ignored: {}; see `gic doctor`",
                many.iter()
                    .map(|k| format!("`{k}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

/// One step of the way to a value in the file: a key or a list index.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
}

fn key(k: &str) -> Step {
    Step::Key(k.to_owned())
}

/// A problem the checks after parsing found: where it is, and what.
type Problem = (Vec<Step>, String);

/// The config's sections, checked; the defaults when there are none.
/// Each problem goes into `problems`.
fn sections(config: &Config, problems: &mut Vec<Problem>) -> Vec<Section> {
    let Some(list) = &config.sections else {
        return Section::defaults();
    };
    if list.is_empty() {
        problems.push((
            vec![key("sections")],
            "`sections` is empty; remove it to use the defaults".into(),
        ));
    }
    let mut out: Vec<Section> = Vec::with_capacity(list.len());
    for (i, s) in list.iter().enumerate() {
        let at = vec![key("sections"), Step::Index(i)];
        let section = match Section::new(&s.title, &s.query) {
            Ok(section) => section,
            Err(e) => {
                problems.push((at, format!("sections[{i}]: {e}")));
                continue;
            }
        };
        if let Some(other) = out
            .iter()
            .find(|o| o.title.eq_ignore_ascii_case(&section.title))
        {
            // `:pr list --section <title>` must name one section.
            problems.push((at, format!("two sections are titled `{}`", other.title)));
        } else if let Some(other) = out.iter().find(|o| o.key == section.key) {
            problems.push((
                at,
                format!(
                    "sections `{}` and `{}` have the same query",
                    other.title, section.title
                ),
            ));
        } else {
            out.push(section);
        }
    }
    out
}

/// The config's issue tabs, checked; the defaults when there are none
/// (NEX-421). A tab that searches pull requests is a problem.
fn issue_tabs(config: &Config, problems: &mut Vec<Problem>) -> Vec<crate::issues::Tab> {
    use crate::issues::Tab;
    let Some(list) = &config.issues.tabs else {
        return Tab::defaults();
    };
    if list.is_empty() {
        problems.push((
            vec![key("issues"), key("tabs")],
            "`issues.tabs` is empty; remove it to use the defaults".into(),
        ));
    }
    let mut out: Vec<Tab> = Vec::with_capacity(list.len());
    for (i, t) in list.iter().enumerate() {
        let at = vec![key("issues"), key("tabs"), Step::Index(i)];
        let tab = match Tab::new(&t.title, &t.query) {
            Ok(tab) => tab,
            Err(e) => {
                problems.push((at, format!("issues.tabs[{i}]: {e}")));
                continue;
            }
        };
        if let Some(other) = out
            .iter()
            .find(|o| o.title.eq_ignore_ascii_case(&tab.title))
        {
            problems.push((at, format!("two issue tabs are titled `{}`", other.title)));
        } else if let Some(other) = out.iter().find(|o| o.key == tab.key) {
            problems.push((
                at,
                format!(
                    "issue tabs `{}` and `{}` have the same query",
                    other.title, tab.title
                ),
            ));
        } else {
            out.push(tab);
        }
    }
    out
}

/// Names the bar keeps for itself: an alias cannot hide them.
const RESERVED: &[&str] = &["q", "quit", "theme"];

fn check_aliases(aliases: &BTreeMap<String, String>, problems: &mut Vec<Problem>) {
    if aliases.is_empty() {
        return; // no clap tree on the cold-start path
    }
    let commands = crate::grammar::bar_command();
    for (name, line) in aliases {
        let mut problem = |what: String| problems.push((vec![key("aliases"), key(name)], what));
        let ok_name = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'));
        if !ok_name {
            problem(format!(
                "alias `{name}`: use lower-case letters, digits, - and _"
            ));
        } else if RESERVED.contains(&name.as_str()) || commands.find_subcommand(name).is_some() {
            problem(format!("alias `{name}` hides the command of that name"));
        } else if let Some(first) = line.split_whitespace().next() {
            if aliases.contains_key(first) {
                // One level only, so an alias never loops.
                problem(format!("alias `{name}` uses another alias, `{first}`"));
            }
        } else {
            problem(format!("alias `{name}` is empty"));
        }
    }
}

/// The problems as one message, in file order, each with its line
/// (NEX-224): `line 4: sections[0]: …; line 9: …`. The parser gives a
/// line for errors it finds itself; these come from checks after it, so
/// their lines come from a second, spanned parse of the same text.
fn located(text: &str, problems: Vec<Problem>) -> String {
    let doc = toml_edit::Document::parse(text).ok();
    let line = |at: &[Step]| {
        let mut item = doc.as_ref()?.as_item();
        for step in at {
            item = match step {
                Step::Key(k) => item.get(k.as_str())?,
                Step::Index(i) => item.get(*i)?,
            };
        }
        let start = item.span()?.start;
        Some(text.get(..start)?.matches('\n').count() + 1)
    };
    let mut lines: Vec<(Option<usize>, String)> = problems
        .into_iter()
        .map(|(at, what)| (line(&at), what))
        .collect();
    // A problem with no line goes last; the sort keeps the order of ties.
    lines.sort_by_key(|(line, _)| line.unwrap_or(usize::MAX));
    lines
        .into_iter()
        .map(|(line, what)| match line {
            Some(n) => format!("line {n}: {what}"),
            None => what,
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Load the config file. A missing file is not an error.
pub fn load(path: &Path) -> Result<Loaded> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Loaded::default()),
        Err(e) => return Err(Error::io(format!("cannot read {}", path.display()), e)),
    };
    parse(&text).map_err(|message| Error::Config {
        path: path.to_owned(),
        message,
    })
}

/// Write the keys `set` names under `[ui]` into the config at `path`
/// (NEX-256, ADR 0031): `theme`, `background` and `transparent`, in one
/// write (founder, 2026-11-05). Every other byte stays: comments (also
/// those on a changed line), order, unknown keys, line ends and a
/// byte-order mark. A symlink stays one: its target is written; a link
/// to nothing and a read-only file are left alone. A missing file
/// becomes `[ui]` with the keys. The result must load, or nothing is
/// written. With no key to write, nothing is read or written. Another
/// gic's write waits for this one (`paths::locked`, on `<file>.lock`
/// beside the file a symlink resolves to, so a link and its target share
/// one lock): neither loses the other's key. The refusals come before
/// the lock; a folder where the lock cannot be made (read-only, no
/// access) is refused as a read-only file is.
pub fn set_theme(path: &Path, set: ThemeSettings) -> Result<()> {
    if set.is_empty() {
        return Ok(());
    }
    let target = theme_target(path)?;
    crate::paths::locked(&target, || write_theme(path, &target, set)).map_err(|e| match e {
        Error::Io { source, .. }
            if matches!(
                source.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            refuse_read_only(path)
        }
        e => e,
    })
}

/// The config's text as `edit` gives it: through a symlink, `""` for a
/// missing file, without a byte-order mark and with `\n` line ends.
pub(crate) fn read_text(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(plain(&text).2),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(Error::io(format!("cannot read {}", path.display()), e)),
    }
}

/// A byte-order mark, whether the text has `\r\n` line ends, and the
/// text without both: toml_edit writes `\n` and drops the mark.
fn plain(text: &str) -> (&'static str, bool, String) {
    let (bom, text) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    (bom, text.contains("\r\n"), text.replace("\r\n", "\n"))
}

/// Edit the config at `path` as `set_theme` does (#673): through a
/// symlink, under the config's lock, keeping a byte-order mark and
/// `\r\n` line ends. `edit` gets the text (`""` for a missing file)
/// and gives the new text, or `None` to write nothing, and what to
/// return. Its error refuses the write. The new text must load.
pub(crate) fn edit<T>(
    path: &Path,
    edit: impl FnOnce(&str) -> std::result::Result<(Option<String>, T), String>,
) -> Result<T> {
    let target = theme_target(path)?;
    crate::paths::locked(&target, || {
        let raw = match std::fs::read_to_string(&target) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(Error::io(format!("cannot read {}", path.display()), e)),
        };
        let (bom, crlf, text) = plain(&raw);
        let (new, out) = edit(&text).map_err(|message| refuse(path, &message))?;
        if let Some(new) = new {
            parse(&new).map_err(|message| refuse(path, &message))?;
            let new = if crlf { new.replace('\n', "\r\n") } else { new };
            if let Some(dir) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
                crate::paths::ensure_private_dir(dir)?;
            }
            crate::paths::write_private(&target, &format!("{bom}{new}"))?;
        }
        Ok(out)
    })
    .map_err(|e| match e {
        Error::Io { source, .. }
            if matches!(
                source.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            refuse_read_only(path)
        }
        e => e,
    })
}

fn refuse(path: &Path, message: &str) -> Error {
    Error::Config {
        path: path.to_owned(),
        message: message.to_owned(),
    }
}

fn refuse_read_only(path: &Path) -> Error {
    refuse(path, "the file is read-only")
}

/// The file `:theme` writes: `path`, or the file its symlink names. A
/// link to nothing and a read-only file are refused.
fn theme_target(path: &Path) -> Result<PathBuf> {
    let target = match std::fs::canonicalize(path) {
        Ok(target) => target,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Writing would replace the link with a file.
            if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(refuse(
                    path,
                    "it is a symlink to a file that does not exist",
                ));
            }
            path.to_owned()
        }
        Err(e) => return Err(Error::io(format!("cannot read {}", path.display()), e)),
    };
    if std::fs::metadata(&target).is_ok_and(|m| m.permissions().readonly()) {
        return Err(refuse_read_only(path));
    }
    Ok(target)
}

fn write_theme(path: &Path, target: &Path, set: ThemeSettings) -> Result<()> {
    let text = match std::fs::read_to_string(target) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(Error::io(format!("cannot read {}", path.display()), e)),
    };
    let edited = with_theme(&text, set).map_err(|message| refuse(path, &message))?;
    if let Some(dir) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
        crate::paths::ensure_private_dir(dir)?;
    }
    crate::paths::write_private(target, &edited)
}

/// `text` with the keys of `set` under `[ui]`, checked by the config
/// parser.
fn with_theme(text: &str, set: ThemeSettings) -> std::result::Result<String, String> {
    // toml_edit writes `\n` and drops a byte-order mark: both come back.
    let (bom, text) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    let crlf = text.contains("\r\n");
    let text = text.replace("\r\n", "\n");
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let out = match doc.get_mut("ui") {
        Some(ui) => {
            let ui = ui
                .as_table_like_mut()
                .ok_or_else(|| "`ui` is not a table".to_owned())?;
            for (key, new) in set.values() {
                // An existing value changes in place, with its comments.
                match ui.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
                    Some(value) => {
                        let decor = value.decor().clone();
                        *value = new;
                        *value.decor_mut() = decor;
                    }
                    None => {
                        ui.insert(key, toml_edit::Item::Value(new));
                    }
                }
            }
            doc.to_string()
        }
        // No `[ui]` yet: a new table at the end, after any comments.
        None => {
            let body = text.trim_end();
            let gap = if body.is_empty() { "" } else { "\n\n" };
            let lines: String = set
                .values()
                .iter()
                .map(|(key, value)| format!("{key} = {}\n", value.to_string().trim()))
                .collect();
            format!("{body}{gap}[ui]\n{lines}")
        }
    };
    parse(&out)?;
    let out = if crlf { out.replace('\n', "\r\n") } else { out };
    Ok(format!("{bom}{out}"))
}

pub(crate) fn parse(text: &str) -> std::result::Result<Loaded, String> {
    let mut unknown_keys = Vec::new();
    // The parser's text ends with a line break: the hint follows at once.
    let said = |e: toml::de::Error| e.to_string().trim_end().to_owned();
    let de = toml::Deserializer::parse(text).map_err(said)?;
    let config: Config =
        serde_ignored::deserialize(de, |path| unknown_keys.push(path.to_string())).map_err(said)?;
    // An alert this gic does not know: a warning, as an unknown key is.
    let (_, unknown_alerts) = config.alerts.kinds();
    unknown_keys.extend(unknown_alerts.iter().map(|n| format!("alerts.on.{n}")));
    // The parser does not keep file order; sort so warnings are stable.
    unknown_keys.sort();
    let mut problems = Vec::new();
    let sections = sections(&config, &mut problems);
    check_aliases(&config.aliases, &mut problems);
    for (i, name) in config.changes.repos.iter().enumerate() {
        if !crate::grammar::is_repo_name(name) {
            problems.push((
                vec![key("changes"), key("repos"), Step::Index(i)],
                format!("changes.repos: `{name}` is not owner/name"),
            ));
        }
    }
    let scopes = scopes(&config.scopes, &mut problems);
    let issue_tabs = issue_tabs(&config, &mut problems);
    for p in config.issues.triage.problems() {
        problems.push((vec![key("issues"), key("triage")], p));
    }
    if !problems.is_empty() {
        return Err(located(text, problems));
    }
    Ok(Loaded {
        config,
        unknown_keys,
        sections,
        scopes,
        issue_tabs,
    })
}

/// The `[[scopes]]` entries, parsed (NEX-321). A bad name or filter is a
/// problem: a scope that hid nothing in silence would show repos the
/// user meant to leave out.
fn scopes(entries: &[ScopeConfig], problems: &mut Vec<Problem>) -> Vec<crate::scope::Scope> {
    let mut out: Vec<crate::scope::Scope> = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let at = |k: &str| vec![key("scopes"), Step::Index(i), key(k)];
        let name = entry.name.trim();
        if let Err(why) = crate::scope::check_name(name) {
            problems.push((at("name"), format!("scopes[{i}]: {why}")));
            continue;
        }
        if out.iter().any(|s| s.name() == Some(name)) {
            problems.push((
                at("name"),
                format!("scopes[{i}]: a scope `{name}` comes before"),
            ));
            continue;
        }
        match crate::scope::Scope::parse(Some(name.to_owned()), &entry.filter) {
            Ok(scope) => out.push(scope),
            Err(why) => problems.push((at("filter"), format!("scopes[{i}] `{name}`: {why}"))),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-132: alerts are on unless the config says which; `[]` turns
    /// them off; a name this gic does not know is a warning.
    #[test]
    fn alerts_default_on_and_warn_on_unknown_names() {
        use crate::alert::Kind;
        let kinds = |text: &str| parse(text).unwrap().config.alerts.kinds().0;
        assert_eq!(kinds(""), Kind::ALL);
        assert_eq!(kinds("[alerts]\non = []\n"), []);
        assert_eq!(kinds("[alerts]\non = [\"main_red\"]\n"), [Kind::MainRed]);
        let loaded = parse("[alerts]\non = [\"review_requested\", \"pager\"]\n").unwrap();
        assert_eq!(loaded.config.alerts.kinds().0, [Kind::ReviewRequested]);
        assert_eq!(loaded.unknown_keys, ["alerts.on.pager"]);
    }

    /// #776: the parser's text ends with a line break, and the CLI put a
    /// blank line between it and its hint.
    #[test]
    fn a_parse_error_ends_with_its_text() {
        for text in ["[changes\nrepos = []\n", "[ui]\nkitty_keyboard = \"no\"\n"] {
            let Err(said) = parse(text) else {
                panic!("{text:?} parsed")
            };
            assert!(said.contains("line"), "{said:?}");
            assert_eq!(said.trim_end(), said, "{text:?}");
        }
    }

    #[test]
    fn the_kitty_switch_env_wins_then_config_then_the_terminal() {
        let with = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let vscode_wsl: &[_] = &[("WSL_DISTRO_NAME", "Ubuntu"), ("TERM_PROGRAM", "vscode")];
        assert!(kitty_keyboard(None, with(&[])).unwrap());
        assert!(!kitty_keyboard(None, with(vscode_wsl)).unwrap());
        // VS Code alone, or WSL alone, keeps it.
        assert!(kitty_keyboard(None, with(&[("TERM_PROGRAM", "vscode")])).unwrap());
        assert!(kitty_keyboard(None, with(&[("WSL_DISTRO_NAME", "Ubuntu")])).unwrap());
        // The config wins over the default, both ways.
        assert!(kitty_keyboard(Some(true), with(vscode_wsl)).unwrap());
        assert!(!kitty_keyboard(Some(false), with(&[])).unwrap());
        // The variable wins over the config.
        assert!(!kitty_keyboard(Some(true), with(&[("GIC_KITTY_KEYBOARD", "0")])).unwrap());
        assert!(kitty_keyboard(Some(false), with(&[("GIC_KITTY_KEYBOARD", " On ")])).unwrap());
        // Empty is unset; anything else is a usage error, never a guess.
        assert!(!kitty_keyboard(Some(false), with(&[("GIC_KITTY_KEYBOARD", "")])).unwrap());
        let err = kitty_keyboard(None, with(&[("GIC_KITTY_KEYBOARD", "maybe")])).unwrap_err();
        assert_eq!(err.code(), crate::ErrorCode::Usage);
        let loaded = parse("[ui]\nkitty_keyboard = false\n").unwrap();
        assert_eq!(loaded.config.ui.kitty_keyboard, Some(false));
        assert!(parse("[ui]\nkitty_keyboard = \"no\"\n").is_err());
    }

    /// NEX-82: the config or the variable turns read-only on; the variable
    /// never turns a config lock off.
    #[test]
    fn read_only_comes_from_the_config_or_the_variable() {
        let with =
            |value: &'static str| move |k: &str| (k == "GIC_READ_ONLY").then(|| value.into());
        let unset = |_: &str| None;
        assert!(!read_only(false, unset).unwrap());
        assert!(read_only(true, unset).unwrap());
        assert!(read_only(false, with("1")).unwrap());
        assert!(read_only(false, with(" Yes ")).unwrap());
        assert!(!read_only(false, with("0")).unwrap());
        assert!(!read_only(false, with("")).unwrap());
        assert!(read_only(true, with("0")).unwrap(), "no unlock");
        assert!(read_only(true, with("false")).unwrap(), "no unlock");
        let err = read_only(false, with("please")).unwrap_err();
        assert_eq!(err.code(), crate::ErrorCode::Usage);
        let loaded = parse("[safety]\nread_only = true\n").unwrap();
        assert!(loaded.config.safety.read_only);
        assert!(loaded.unknown_keys.is_empty());
        assert!(!parse("").unwrap().config.safety.read_only);
        assert!(parse("[safety]\nread_only = \"yes\"\n").is_err());
    }

    /// NEX-230: agents send confirmed writes only when a person allows
    /// it, through the variable or the config; the variable wins.
    #[test]
    fn agent_writes_come_from_the_variable_or_the_config() {
        let with =
            |value: &'static str| move |k: &str| (k == "GIC_ALLOW_WRITES").then(|| value.into());
        let unset = |_: &str| None;
        assert!(!agent_writes(false, unset).unwrap());
        assert!(agent_writes(true, unset).unwrap());
        assert!(agent_writes(false, with(" 1 ")).unwrap());
        assert!(!agent_writes(true, with("0")).unwrap());
        assert!(agent_writes(true, with("")).unwrap());
        let err = agent_writes(false, with("please")).unwrap_err();
        assert_eq!(err.code(), crate::ErrorCode::Usage);
        let loaded = parse("[safety]\nagent_writes = true\n").unwrap();
        assert!(loaded.config.safety.agent_writes);
        assert!(loaded.unknown_keys.is_empty());
        assert!(!parse("").unwrap().config.safety.agent_writes);
    }

    #[test]
    fn empty_and_missing_mean_defaults() {
        assert_eq!(parse("").unwrap().config, Config::default());
        let missing = load(Path::new("/nonexistent/gic/config.toml")).unwrap();
        assert_eq!(missing.config, Config::default());
    }

    /// NEX-245: `gic config example` changes nothing as printed, and
    /// says each default truly: with every commented key line put in,
    /// it still loads, with no unknown key, the default sections and
    /// issue tabs, and the default `[ui]` values.
    #[test]
    fn the_example_config_is_the_defaults() {
        let loaded = parse(EXAMPLE).unwrap();
        assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.sections, Section::defaults());
        assert_eq!(loaded.sections_notice(), None);
        let open = opened_example();
        let loaded = parse(&open).unwrap_or_else(|e| panic!("{e}\n{open}"));
        assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
        assert_eq!(loaded.sections, Section::defaults());
        assert_eq!(loaded.issue_tabs, crate::issues::Tab::defaults());
        assert_eq!(
            loaded.config.ui,
            UiConfig {
                kitty_keyboard: Some(true),
                mouse: Some(true),
                ..UiConfig::default()
            }
        );
        assert!(!loaded.config.safety.read_only && !loaded.config.safety.agent_writes);
        assert_eq!(
            loaded.config.alerts.kinds().0,
            crate::alert::Kind::ALL.to_vec()
        );
        assert_eq!(loaded.scopes.len(), 1);
        assert_eq!(loaded.config.aliases.len(), 1);
        assert_eq!(loaded.config.changes.repos.len(), 2);
        // Each line fits an 80-column terminal.
        for line in EXAMPLE.lines() {
            assert!(line.chars().count() <= 80, "{line}");
        }
    }

    /// The example with the `#` taken off every commented key line.
    fn opened_example() -> String {
        let key = |rest: &str| {
            rest.starts_with("[[")
                // The rest of a list that began on the line before.
                || rest.starts_with("  \"")
                || rest.starts_with("[issues.triage.repo.")
                || rest.split_once(" = ").is_some_and(|(k, _)| {
                    !k.is_empty() && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                })
        };
        EXAMPLE
            .lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(rest) if key(rest) => rest,
                _ => l,
            })
            .map(|l| format!("{l}\n"))
            .collect()
    }

    /// Review of #605: the example lists every key of the config. A new
    /// key fails here until `config.example.toml` has it. Every field is
    /// named below, so a new field of `Config` fails to compile first.
    #[test]
    fn the_example_lists_every_key() {
        let section = SectionConfig {
            title: "t".into(),
            query: "q".into(),
        };
        // `Some` and one entry each, so the keys inside show.
        let full = Config {
            ui: UiConfig::default(),
            sections: Some(vec![section.clone()]),
            aliases: BTreeMap::from([("a".into(), "b".into())]),
            changes: ChangesConfig::default(),
            safety: SafetyConfig::default(),
            alerts: AlertsConfig::default(),
            scopes: vec![ScopeConfig {
                name: "n".into(),
                filter: "f".into(),
            }],
            issues: IssuesConfig {
                tabs: Some(vec![section]),
                triage: crate::triage::TriageConfig {
                    repos: vec!["my-org/service".into()],
                    skip: vec!["my-org/sandbox".into()],
                    warn_days: Some(3),
                    alert_days: Some(7),
                    window_days: Some(30),
                    repo: [(
                        "my-org/service".to_owned(),
                        crate::triage::RepoRules {
                            maintainers: vec!["m".into()],
                            intake_label: Some("needs-triage".into()),
                            needs_info_label: Some("needs-info".into()),
                        },
                    )]
                    .into(),
                    replies: vec![crate::triage::ReplyConfig {
                        title: "t".into(),
                        body: "b".into(),
                    }],
                },
            },
        };
        // Each key as a path; a list is read at its first entry.
        // `[aliases]` holds your own names: only the table counts.
        fn paths(v: &serde_json::Value, at: &str, out: &mut Vec<String>) {
            match v {
                serde_json::Value::Object(map) if at != "aliases" => {
                    for (k, v) in map {
                        let key = if at.is_empty() {
                            k.clone()
                        } else {
                            format!("{at}.{k}")
                        };
                        paths(v, &key, out);
                    }
                }
                serde_json::Value::Array(items) if items.first().is_some_and(|i| i.is_object()) => {
                    paths(&items[0], at, out);
                }
                _ => out.push(at.to_owned()),
            }
        }
        let mut keys = Vec::new();
        paths(&serde_json::to_value(&full).unwrap(), "", &mut keys);
        assert!(keys.len() >= 20, "{keys:?}");
        let open: toml::Value = toml::from_str(&opened_example()).unwrap();
        for key in keys {
            let found = key.split('.').try_fold(&open, |v, part| {
                let v = match v {
                    toml::Value::Array(items) => items.first()?,
                    v => v,
                };
                v.get(part)
            });
            assert!(found.is_some(), "`{key}` is not in config.example.toml");
        }
    }

    /// NEX-245: custom sections are told once that they replace the
    /// defaults; the defaults written out are not custom.
    #[test]
    fn custom_sections_are_told_they_replace_the_defaults() {
        let loaded = parse("[[sections]]\ntitle = \"Team\"\nquery = \"is:pr team:x\"\n").unwrap();
        assert_eq!(
            loaded.sections_notice().as_deref(),
            Some(
                "config: your [[sections]] replace the 4 default sections; `gic config example` \
                 lists them"
            )
        );
        assert_eq!(parse("").unwrap().sections_notice(), None);
    }

    /// NEX-245: one line names the unknown keys, cleaned of control
    /// characters; none when every key is known.
    #[test]
    fn unknown_keys_make_one_warning_line() {
        let warning = |text: &str| parse(text).unwrap().unknown_keys_warning();
        assert_eq!(warning("[ui]\nicons = \"ascii\"\n"), None);
        assert_eq!(
            warning("[ui]\nicon = \"ascii\"\n").as_deref(),
            Some("config: unknown key `ui.icon` is ignored; see `gic doctor`")
        );
        assert_eq!(
            warning("sectons = 1\n[ui]\n\"a\\u001b[2Jb\" = 1\n").as_deref(),
            Some("config: unknown keys are ignored: `sectons`, `ui.a [2Jb`; see `gic doctor`")
        );
    }

    #[test]
    fn unknown_keys_warn_and_known_keys_still_apply() {
        let loaded = parse("[ui]\nicons = \"ascii\"\ncolour = \"red\"\n[future]\nx = 1\n").unwrap();
        assert_eq!(loaded.config.ui.icons, IconSet::Ascii);
        assert_eq!(loaded.unknown_keys, vec!["future", "ui.colour"]);
    }

    /// NEX-453: gic opens on the queue; `prs` opens the PR list.
    #[test]
    fn start_parses() {
        assert_eq!(parse("").unwrap().config.ui.start, Start::Queue);
        for (word, start) in [("queue", Start::Queue), ("prs", Start::Prs)] {
            let text = format!("[ui]\nstart = \"{word}\"\n");
            assert_eq!(parse(&text).unwrap().config.ui.start, start);
        }
        assert!(parse("[ui]\nstart = \"landed\"\n").is_err());
    }

    /// NEX-255: motion is full by default; `reduced` and `none` parse;
    /// another word is an error.
    #[test]
    fn motion_parses() {
        assert_eq!(parse("").unwrap().config.ui.motion, Motion::Full);
        for (word, motion) in [("reduced", Motion::Reduced), ("none", Motion::None)] {
            let text = format!("[ui]\nmotion = \"{word}\"\n");
            assert_eq!(parse(&text).unwrap().config.ui.motion, motion);
        }
        assert!(parse("[ui]\nmotion = \"wild\"\n").is_err());
    }

    /// NEX-85: the palette and the cursor; both off by default.
    #[test]
    fn palette_and_cursor_parse() {
        let ui = parse("[ui]\npalette = \"colorblind\"\ncursor = \"selection\"\n")
            .unwrap()
            .config
            .ui;
        assert_eq!(
            (ui.palette, ui.cursor),
            (Palette::Colorblind, Cursor::Selection)
        );
        let ui = parse("").unwrap().config.ui;
        assert_eq!((ui.palette, ui.cursor), (Palette::Default, Cursor::Hidden));
        assert!(parse("[ui]\npalette = \"pink\"\n").is_err());
    }

    /// NEX-256: the theme is the terminal's unless the config names one;
    /// its background is painted unless `transparent` says not to.
    #[test]
    fn theme_parses() {
        let ui = parse("").unwrap().config.ui;
        assert_eq!((ui.theme, ui.transparent), (ThemeName::Terminal, false));
        for name in ThemeName::ALL {
            let text = format!("[ui]\ntheme = \"{}\"\ntransparent = true\n", name.name());
            let ui = parse(&text).unwrap().config.ui;
            assert_eq!((ui.theme, ui.transparent), (name, true));
        }
        assert!(parse("[ui]\ntheme = \"solarized\"\n").is_err());
    }

    /// Settings that write only `theme`.
    fn only(theme: ThemeName) -> ThemeSettings {
        ThemeSettings {
            theme: Some(theme),
            ..ThemeSettings::default()
        }
    }

    /// NEX-256: the picker's write keeps the file as the user wrote
    /// it and changes only `[ui] theme`.
    #[test]
    fn set_theme_keeps_the_rest_of_the_file() {
        let k = only(ThemeName::Kanagawa);
        let text = "# my config\n[ui]\n# glyphs\nicons = \"ascii\"  # keep\ntheme = \"primer\"\n\n[changes]\nrepos = [\"cli/cli\"]\n";
        let out = with_theme(text, k).unwrap();
        assert_eq!(out, text.replace("\"primer\"", "\"kanagawa\""));
        // No `[ui]` yet: one is added at the end.
        let out = with_theme("[changes]\nrepos = []\n", k).unwrap();
        assert_eq!(out, "[changes]\nrepos = []\n\n[ui]\ntheme = \"kanagawa\"\n");
        assert_eq!(with_theme("", k).unwrap(), "[ui]\ntheme = \"kanagawa\"\n");
        // Inline and dotted tables take the key where they are.
        let out = with_theme("ui = { icons = \"ascii\" }\n", k).unwrap();
        assert_eq!(parse(&out).unwrap().config.ui.theme, ThemeName::Kanagawa);
        assert!(out.contains("icons = \"ascii\""), "{out}");
        let out = with_theme("ui.icons = \"ascii\"\n", k).unwrap();
        let ui = parse(&out).unwrap().config.ui;
        assert_eq!((ui.theme, ui.icons), (ThemeName::Kanagawa, IconSet::Ascii));
        // Comments on the `theme` line stay, above it and after it.
        let text = "[ui]\n# why\ntheme   =   'primer'   # fav\n";
        let out = with_theme(text, k).unwrap();
        assert_eq!(out, "[ui]\n# why\ntheme   =   \"kanagawa\"   # fav\n");
        let out = with_theme("ui.theme = \"primer\" # dotted\n", k).unwrap();
        assert_eq!(out, "ui.theme = \"kanagawa\" # dotted\n");
        // Windows line ends and a byte-order mark stay.
        let text = "\u{feff}[ui]\r\nicons = \"ascii\"\r\n\r\n[changes]\r\nrepos = []\r\n";
        let out = with_theme(text, k).unwrap();
        assert_eq!(
            out,
            "\u{feff}[ui]\r\nicons = \"ascii\"\r\ntheme = \"kanagawa\"\r\n\r\n[changes]\r\nrepos = []\r\n"
        );
        // A file that would not load is never written.
        assert!(with_theme("[ui]\nicons = \"emoji\"\n", k).is_err());
        assert!(with_theme("ui = 3\n", k).is_err());
        assert!(with_theme("[ui\n", k).is_err());
    }

    /// NEX-256: the write goes to the file on disk, through a symlink to
    /// its target, and a missing file and folder are created.
    #[test]
    fn set_theme_writes_the_file() {
        let dir = std::env::temp_dir().join(format!("gic-set-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("new").join("config.toml");
        set_theme(&path, only(ThemeName::Everforest)).unwrap();
        assert_eq!(load(&path).unwrap().config.ui.theme, ThemeName::Everforest);
        #[cfg(unix)]
        {
            let real = dir.join("dotfiles.toml");
            std::fs::write(&real, "# mine\n").unwrap();
            let link = dir.join("link.toml");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            set_theme(&link, only(ThemeName::Catppuccin)).unwrap();
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            let text = std::fs::read_to_string(&real).unwrap();
            assert_eq!(text, "# mine\n\n[ui]\ntheme = \"catppuccin\"\n");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // A link to nothing stays a link; nothing is written.
            let dangling = dir.join("dangling.toml");
            std::os::unix::fs::symlink(dir.join("gone.toml"), &dangling).unwrap();
            assert!(set_theme(&dangling, only(ThemeName::Primer)).is_err());
            assert!(
                std::fs::symlink_metadata(&dangling)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert!(!dir.join("gone.toml").exists());
            // A read-only file is left as it is.
            let locked = dir.join("locked.toml");
            std::fs::write(&locked, "# locked\n").unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o444)).unwrap();
            assert!(set_theme(&locked, only(ThemeName::Primer)).is_err());
            assert_eq!(std::fs::read_to_string(&locked).unwrap(), "# locked\n");
        }
        #[cfg(unix)]
        {
            // A link and its target share one lock, beside the target.
            let _ = std::fs::remove_file(dir.join("dotfiles.toml.lock"));
            set_theme(&dir.join("link.toml"), only(ThemeName::Primer)).unwrap();
            assert!(dir.join("dotfiles.toml.lock").exists());
            assert!(!dir.join("link.toml.lock").exists());
        }
        // A broken file stays as it was.
        let bad = dir.join("bad.toml");
        std::fs::write(&bad, "[ui]\nicons = \"emoji\"\n").unwrap();
        assert!(set_theme(&bad, only(ThemeName::Primer)).is_err());
        assert_eq!(
            std::fs::read_to_string(&bad).unwrap(),
            "[ui]\nicons = \"emoji\"\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A config in a read-only folder: no lock can be made there, and
    /// `:theme` says the file is read-only, as for a read-only file,
    /// not "cannot lock".
    #[cfg(unix)]
    #[test]
    fn set_theme_in_a_read_only_folder_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gic-theme-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("ro");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.toml");
        std::fs::write(&path, "# mine\n").unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let err = set_theme(&path, only(ThemeName::Primer)).unwrap_err();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            matches!(&err, Error::Config { message, .. } if message == "the file is read-only"),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# mine\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Founder, 2026-11-05: one write sets `theme`, `background` and
    /// `transparent`, each only when it changed: a key that is `None`
    /// stays as it is, or absent. Comments and order stay.
    #[test]
    fn set_theme_writes_the_three_keys_at_once() {
        let all = ThemeSettings {
            theme: Some(ThemeName::CendreSoft),
            background: Some(Background::Light),
            transparent: Some(true),
        };
        let text = "[ui]\n# mode\nbackground = \"dark\" # mine\ntheme = \"primer\"\n\n[changes]\nrepos = []\n";
        assert_eq!(
            with_theme(text, all).unwrap(),
            "[ui]\n# mode\nbackground = \"light\" # mine\ntheme = \"cendre-soft\"\ntransparent = true\n\n[changes]\nrepos = []\n"
        );
        let ui = parse(&with_theme(text, all).unwrap()).unwrap().config.ui;
        assert_eq!(
            (ui.theme, ui.background, ui.transparent),
            (ThemeName::CendreSoft, Background::Light, true)
        );
        // Only the mode: the theme line stays, and no other key is added.
        let mode = ThemeSettings {
            background: Some(Background::Auto),
            ..ThemeSettings::default()
        };
        assert_eq!(
            with_theme(text, mode).unwrap(),
            text.replace("\"dark\"", "\"auto\"")
        );
        let out = with_theme("[ui]\ntheme = \"primer\"\n", mode).unwrap();
        assert_eq!(out, "[ui]\ntheme = \"primer\"\nbackground = \"auto\"\n");
        // No `[ui]` yet: the table gets only the keys that are set.
        let out = with_theme("# mine\n", all).unwrap();
        assert_eq!(
            out,
            "# mine\n\n[ui]\ntheme = \"cendre-soft\"\nbackground = \"light\"\ntransparent = true\n"
        );
        assert_eq!(
            all.words(),
            "theme cendre-soft, background light, transparent true"
        );
        // Nothing to write: the file is not even made.
        let dir = std::env::temp_dir().join(format!("gic-set-none-{}", std::process::id()));
        let path = dir.join("config.toml");
        set_theme(&path, ThemeSettings::default()).unwrap();
        assert!(!dir.exists());
    }

    /// Founder, 2026-11-05: `:theme <word>` takes a mode or any config
    /// name; a wrong word says what is allowed.
    #[test]
    fn a_theme_word_is_a_mode_or_a_theme() {
        assert_eq!(
            ThemeWord::parse("dark"),
            Ok(ThemeWord::Mode(Background::Dark))
        );
        assert_eq!(
            ThemeWord::parse("auto"),
            Ok(ThemeWord::Mode(Background::Auto))
        );
        assert_eq!(
            ThemeWord::parse("cendre-soft"),
            Ok(ThemeWord::Theme(ThemeName::CendreSoft))
        );
        let e = ThemeWord::parse("solarized").unwrap_err();
        assert!(
            e.contains("`solarized`") && e.contains("auto, dark, light, terminal"),
            "{e}"
        );
        assert!(e.ends_with("cendre-medium, cendre-soft"), "{e}");
        // Each mode's name parses back as the config reads it.
        for mode in Background::ALL {
            let text = format!("[ui]\nbackground = \"{}\"\n", mode.name());
            assert_eq!(parse(&text).unwrap().config.ui.background, mode);
        }
    }

    /// Founder, 2026-11-05: the picker has one row per family; Cendre's
    /// three config names are its depths.
    #[test]
    fn cendre_is_one_family_of_three_depths() {
        for name in ThemeName::ALL {
            assert!(ThemeName::FAMILIES.contains(&name.family()), "{name:?}");
            assert_eq!(name.depths().is_empty(), name.depth().is_none(), "{name:?}");
        }
        let depths = ThemeName::CendreSoft.depths();
        assert_eq!(depths, ThemeName::Cendre.depths());
        let names: Vec<_> = depths.iter().filter_map(|d| d.depth()).collect();
        assert_eq!(names, ["hard", "medium", "soft"]);
    }

    /// NEX-61: the background is `auto` unless the config says it.
    #[test]
    fn background_parses() {
        let ui = |text: &str| parse(text).unwrap().config.ui.background;
        assert_eq!(ui(""), Background::Auto);
        assert_eq!(ui("[ui]\nbackground = \"auto\"\n"), Background::Auto);
        assert_eq!(ui("[ui]\nbackground = \"dark\"\n"), Background::Dark);
        assert_eq!(ui("[ui]\nbackground = \"light\"\n"), Background::Light);
        assert!(parse("[ui]\nbackground = \"grey\"\n").is_err());
        assert!(parse("[ui]\nbackground = true\n").is_err());
    }

    /// NEX-421: `[[issues.tabs]]` replaces the default tabs, in file
    /// order; a tab that searches pull requests, an empty list, and two
    /// tabs with one title or one query are config errors, each with its
    /// line. No `[issues]` means the defaults.
    #[test]
    fn issue_tabs_replace_the_defaults_and_list_issues() {
        let titles = |text: &str| -> Vec<String> {
            parse(text)
                .unwrap()
                .issue_tabs
                .into_iter()
                .map(|t| t.title)
                .collect()
        };
        assert_eq!(titles(""), ["Assigned", "Reported", "Mentioned"]);
        let loaded = parse(
            "[[issues.tabs]]\ntitle = \"Bugs\"\nquery = \"repo:cli/cli label:bug is:open\"\n\
             [[issues.tabs]]\ntitle = \"Mine\"\nquery = \"is:issue author:@me\"\n",
        )
        .unwrap();
        let keys: Vec<_> = loaded.issue_tabs.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "is:issue repo:cli/cli label:bug is:open",
                "is:issue author:@me"
            ]
        );
        let err = parse(
            "[issues]\n\
             [[issues.tabs]]\ntitle = \"PRs\"\nquery = \"is:pr is:open\"\n\
             [[issues.tabs]]\ntitle = \"a\"\nquery = \"is:open\"\n\
             [[issues.tabs]]\ntitle = \"A\"\nquery = \"is:closed\"\n\
             [[issues.tabs]]\ntitle = \"b\"\nquery = \"is:issue   is:open\"\n",
        )
        .unwrap_err();
        assert_eq!(
            err,
            "line 2: issues.tabs[0]: issue tab `PRs` searches pull requests; issue tabs \
             list issues; line 8: two issue tabs are titled `a`; line 11: issue tabs `a` \
             and `b` have the same query"
        );
        assert!(
            parse("[issues]\ntabs = []\n")
                .unwrap_err()
                .contains("empty")
        );
        // A PR section still refuses an issue query (doc 16).
        assert!(parse("[[sections]]\ntitle = \"x\"\nquery = \"is:issue\"\n").is_err());
    }

    #[test]
    fn no_sections_means_the_defaults() {
        assert_eq!(parse("").unwrap().sections, Section::defaults());
    }

    /// NEX-27: `[[sections]]` replaces the defaults, in file order.
    #[test]
    fn configured_sections_replace_the_defaults() {
        let loaded = parse(
            "[[sections]]\ntitle = \"Team\"\nquery = \"is:open team-review-requested:org/web\"\n\
             [[sections]]\ntitle = \"Mine\"\nquery = \"is:pr is:open author:@me\"\n",
        )
        .unwrap();
        let got: Vec<(&str, &str)> = loaded
            .sections
            .iter()
            .map(|s| (s.title.as_str(), s.key.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("Team", "is:pr is:open team-review-requested:org/web"),
                ("Mine", "is:pr is:open author:@me")
            ]
        );
    }

    #[test]
    fn bad_sections_are_config_errors() {
        for (text, want) in [
            ("sections = []\n", "empty"),
            ("[[sections]]\ntitle = \"x\"\n", "query"),
            ("[[sections]]\ntitle = \"\"\nquery = \"is:open\"\n", "title"),
            (
                "[[sections]]\ntitle = \"a\"\nquery = \"is:open\"\n[[sections]]\ntitle = \"b\"\nquery = \"is:pr  is:open\"\n",
                "same query",
            ),
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.contains(want), "{text:?}: {err}");
        }
    }

    /// NEX-321: named scopes load in file order; a bad one stops the
    /// load with its line, never hides nothing in silence.
    #[test]
    fn scopes_load_and_bad_ones_are_errors() {
        let loaded = parse(
            "[[scopes]]\nname = \"work\"\nfilter = \"org:org -repo:org/dotfiles\"\n\
             [[scopes]]\nname = \"oss\"\nfilter = \"repo:cli/cli\"\n",
        )
        .unwrap();
        let names: Vec<_> = loaded.scopes.iter().map(|s| s.label()).collect();
        assert_eq!(names, ["work", "oss"]);
        assert!(loaded.scopes[0].holds("org/api") && !loaded.scopes[0].holds("org/dotfiles"));
        for (text, want) in [
            (
                "[[scopes]]\nname = \"w\"\nfilter = \"author:me\"\n",
                "line 3: scopes[0] `w`",
            ),
            ("[[scopes]]\nname = \"w\"\nfilter = \"\"\n", "needs a repo"),
            (
                "[[scopes]]\nname = \"my work\"\nfilter = \"org:o\"\n",
                "line 2: scopes[0]: scope name",
            ),
            (
                "[[scopes]]\nname = \"off\"\nfilter = \"org:o\"\n",
                "turns the scope off",
            ),
            (
                "[[scopes]]\nname = \"w\"\nfilter = \"org:o\"\n[[scopes]]\nname = \"w\"\nfilter = \"org:p\"\n",
                "comes before",
            ),
            ("[[scopes]]\nname = \"w\"\n", "filter"),
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.contains(want), "{text:?}: {err}");
        }
    }

    #[test]
    fn aliases_load_and_bad_ones_are_errors() {
        let loaded = parse("[aliases]\nmine = \"pr list --section 'My PRs'\"\n").unwrap();
        assert_eq!(loaded.config.aliases["mine"], "pr list --section 'My PRs'");
        for (text, want) in [
            ("[aliases]\npr = \"sync\"\n", "hides"),
            ("[aliases]\nq = \"sync\"\n", "hides"),
            ("[aliases]\nMine = \"sync\"\n", "lower-case"),
            ("[aliases]\nx = \"  \"\n", "empty"),
            ("[aliases]\na = \"b\"\nb = \"sync\"\n", "another alias"),
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.contains(want), "{text:?}: {err}");
        }
    }

    #[test]
    fn change_repos_are_owner_and_name() {
        let loaded = parse("[changes]\nrepos = [\"cli/cli\", \"org/my.repo\"]\n").unwrap();
        assert_eq!(loaded.config.changes.repos, ["cli/cli", "org/my.repo"]);
        for bad in ["\"cli\"", "\"a/b/c\"", "\"../x\"", "\"a/b?c\""] {
            let err = parse(&format!("[changes]\nrepos = [{bad}]\n")).unwrap_err();
            assert!(err.contains("not owner/name"), "{bad}: {err}");
        }
    }

    /// Security audit 2026-12-30: a config can come from someone else.
    #[test]
    fn titles_hold_no_escape_sequence() {
        let title = "T\u{1b}]0;x\u{7}\u{e0041}";
        let section = Section::new(title, "is:open").unwrap();
        let tab = crate::issues::Tab::new(title, "is:open").unwrap();
        assert_eq!([section.title, tab.title], ["T ]0;x", "T ]0;x"]);
        assert!(Section::new("\u{1b}", "is:open").is_err(), "nothing shows");
        // An emoji sequence keeps its joiner: `--section` finds it.
        let real = "\u{1F469}\u{200D}\u{1F4BB} Mine";
        assert_eq!(Section::new(real, "is:open").unwrap().title, real);
    }

    #[test]
    fn section_titles_are_unique() {
        let err = parse(
            "[[sections]]\ntitle = \"Mine\"\nquery = \"is:open\"\n\
             [[sections]]\ntitle = \"mine\"\nquery = \"is:closed\"\n",
        )
        .unwrap_err();
        assert!(err.contains("titled"), "{err}");
    }

    #[test]
    fn bad_values_are_errors_with_a_location() {
        let err = parse("[ui]\nicons = \"emoji\"\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
    }

    /// NEX-224: an error found after parsing (a section, an alias, a repo)
    /// names its line too, and every such error shows, not only the first.
    #[test]
    fn checks_after_parsing_name_the_line_and_all_errors() {
        let err = parse(
            "# my config\n\
             [[sections]]\ntitle = \"Issues\"\nquery = \"is:issue\"\n\n\
             [[sections]]\ntitle = \"Mine\"\nquery = \"author:@me\"\n\n\
             [[sections]]\ntitle = \"mine\"\nquery = \"is:closed\"\n\n\
             [changes]\nrepos = [\n  \"cli/cli\",\n  \"cli\",\n]\n\n\
             [aliases]\nQ = \"next\"\n",
        )
        .unwrap_err();
        assert_eq!(
            err,
            "line 2: sections[0]: section `Issues` searches issues; sections list pull \
             requests; line 10: two sections are titled `Mine`; line 17: changes.repos: \
             `cli` is not owner/name; line 21: alias `Q`: use lower-case letters, digits, - \
             and _"
        );
        // Inline tables and arrays have lines too.
        let err = parse("sections = [\n  { title = \"\", query = \"x\" },\n]\n").unwrap_err();
        assert_eq!(err, "line 2: sections[0]: a section needs a title");
        let err = parse("sections = []\n").unwrap_err();
        assert_eq!(
            err,
            "line 1: `sections` is empty; remove it to use the defaults"
        );
    }
}
