//! `ngt config import-gh-dash` (#673, ADR 0039): the PR and issue
//! sections of a gh-dash config, as ngt's `[[sections]]` and
//! `[[issues.tabs]]`.
//!
//! The YAML is read with a budget (`options`): a file over
//! [`MAX_BYTES`], deep nesting, an alias bomb or too many nodes is
//! refused before ngt builds anything from it. What ngt cannot map is
//! named in [`Skipped`], with why: nothing is dropped in silence.
//!
//! The import adds sections and never changes one. A title that the
//! config has with another query is a clash, and a clash refuses the
//! whole import. A query that the config has is already there, also
//! under another title. A config without `[[sections]]` shows the
//! defaults: the import writes them first, so they stay.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::issues::Tab;
use crate::session::Section;
use crate::{Error, Result};

/// The largest gh-dash config ngt reads. gh-dash's documented example
/// is about 1.6 KiB.
pub const MAX_BYTES: usize = 256 * 1024;

/// The YAML parser's limits. Each is far above a real gh-dash config
/// and far below what costs time or memory.
fn options() -> serde_saphyr::Options {
    let mut budget = serde_saphyr::Budget::default();
    budget.max_depth = 32;
    budget.max_documents = 1;
    budget.max_events = 100_000;
    budget.max_nodes = 20_000;
    budget.max_aliases = 1_000;
    budget.max_anchors = 1_000;
    budget.max_merge_keys = 1_000;
    budget.max_recorded_anchor_events = 20_000;
    budget.max_recorded_anchor_bytes = MAX_BYTES;
    budget.max_total_scalar_bytes = MAX_BYTES;
    let mut options = serde_saphyr::Options::default();
    options.budget = Some(budget);
    options
}

/// A part of the gh-dash config that is not imported, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    /// Where it is: a top-level key (`theme`), a section
    /// (`prSections[0]`) or a section's field (`prSections[1].layout`).
    pub name: String,
    pub why: String,
}

/// What a gh-dash config holds for ngt.
#[derive(Debug, Default)]
pub struct Found {
    pub sections: Vec<Section>,
    pub tabs: Vec<Tab>,
    pub skipped: Vec<Skipped>,
}

/// Read a gh-dash config. An error says why the file cannot be read as
/// one; a part that ngt cannot map is in `Found::skipped`.
pub fn read(text: &str) -> std::result::Result<Found, String> {
    if text.len() > MAX_BYTES {
        return Err(format!(
            "the file has {} bytes; ngt reads a gh-dash config of at most {} KiB",
            text.len(),
            MAX_BYTES / 1024
        ));
    }
    let value: Value = serde_saphyr::from_str_with_options(text, options()).map_err(|e| {
        let said = e.to_string();
        let line = said.lines().next().unwrap_or("");
        // The parser's advice to programmers is not for the user.
        let line = line
            .split(", set DuplicateKeyPolicy")
            .next()
            .unwrap_or(line);
        format!(
            "not a gh-dash config: {}",
            line.trim_start_matches("error: ")
        )
    })?;
    let Value::Object(top) = value else {
        return Err("not a gh-dash config: the file is not a mapping of keys".into());
    };
    let mut found = Found::default();
    for (key, value) in &top {
        match key.as_str() {
            "prSections" => read_list(key, value, Kind::Pr, &mut found),
            "issuesSections" => read_list(key, value, Kind::Issue, &mut found),
            _ => found.skipped.push(Skipped {
                name: key.clone(),
                why: top_why(key).into(),
            }),
        }
    }
    Ok(found)
}

#[derive(Clone, Copy)]
enum Kind {
    Pr,
    Issue,
}

fn top_why(key: &str) -> &'static str {
    match key {
        "notificationsSections" => "ngt has no notifications view",
        "keybindings" => "ngt has its own keys; it imports sections only",
        "theme" => "ngt has its own themes (`[ui] theme`); it imports sections only",
        "defaults" => {
            "ngt has no gh-dash defaults (view, layout, limits, preview, refetch); it imports \
             sections only"
        }
        "repoPaths" => "ngt does not map repos to local folders",
        _ => "not a section; ngt imports sections only",
    }
}

fn read_list(key: &str, value: &Value, kind: Kind, found: &mut Found) {
    let Value::Array(items) = value else {
        found.skipped.push(Skipped {
            name: key.into(),
            why: "not a list of sections".into(),
        });
        return;
    };
    for (i, item) in items.iter().enumerate() {
        let name = format!("{key}[{i}]");
        let skip = |found: &mut Found, why: String| {
            found.skipped.push(Skipped {
                name: name.clone(),
                why,
            })
        };
        let Value::Object(fields) = item else {
            skip(
                found,
                "not a section (a mapping with title and filters)".into(),
            );
            continue;
        };
        for field in fields.keys() {
            let why = match field.as_str() {
                "title" | "filters" => continue,
                "layout" => "ngt has no columns per section",
                "limit" => "ngt reads every page of a section; it has no limit per section",
                _ => "not a section field that ngt knows",
            };
            found.skipped.push(Skipped {
                name: format!("{name}.{field}"),
                why: why.into(),
            });
        }
        let Some(title) = fields.get("title").and_then(Value::as_str) else {
            skip(found, "no title".into());
            continue;
        };
        // Before any reason quotes the title.
        if let Some(why) = hidden(title, false) {
            skip(found, why);
            continue;
        }
        let Some(filters) = fields.get("filters").and_then(Value::as_str) else {
            skip(found, format!("`{title}` has no filters"));
            continue;
        };
        if let Some(why) = hidden(filters, true) {
            skip(found, why);
            continue;
        }
        if filters.contains("{{") {
            skip(
                found,
                format!(
                    "`{title}` uses a Go template (`{{{{ … }}}}`); ngt does not run templates: \
                     write the date or value in the filters, then import again"
                ),
            );
            continue;
        }
        let query = query(filters);
        let made = match kind {
            Kind::Pr => Section::new(title, &query).map(|s| found.sections.push(s)),
            Kind::Issue => Tab::new(title, &query).map(|t| found.tabs.push(t)),
        };
        if let Err(e) = made {
            skip(found, e.to_string());
        }
    }
}

/// Why a title or filters cannot be imported: a control character, or
/// one a terminal does not show (bidi, zero width, odd spaces), which
/// could make a section look like another. Filters may hold line breaks
/// and tabs (`filters: |`); a title holds none.
fn hidden(text: &str, filters: bool) -> Option<String> {
    let (what, bad) = if filters {
        ("filters hold", crate::text::hidden_in_sent_text(text))
    } else {
        let control = text.chars().enumerate().find(|(_, c)| c.is_control());
        let found = control
            .map(|(i, c)| (i + 1, c))
            .or_else(|| crate::text::hidden_in_sent_text(text));
        ("title holds", found)
    };
    let (at, c) = bad?;
    Some(format!(
        "its {what} a control or hidden character (U+{:04X}, character {at}); \
         write it again in plain text, then import again",
        u32::from(c)
    ))
}

/// gh-dash's filters as ngt's query: gh-dash adds `archived:false`
/// unless the filters say `archived:` (its PR section docs); ngt adds
/// `is:pr` or `is:issue` itself. `-archived:` and `(archived:` count.
fn query(filters: &str) -> String {
    let words: Vec<&str> = filters.split_whitespace().collect();
    let archived = words.iter().any(|w| {
        w.trim_start_matches(['(', '-'])
            .to_ascii_lowercase()
            .starts_with("archived:")
    });
    let mut query = words.join(" ");
    if !archived {
        query.push_str(" archived:false");
    }
    query
}

/// One imported section or tab, and what the import does with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub title: String,
    pub query: String,
    /// `add`, or `already_there`: the config has this query, under this
    /// title or under `as_title`.
    pub action: &'static str,
    /// The config's title for this query, when it is another title.
    pub as_title: Option<String>,
}

/// An imported section that the config cannot take: the config has its
/// title with another query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Clash {
    /// `section` or `issue_tab`.
    pub kind: &'static str,
    pub title: String,
    pub query: String,
    pub with_query: String,
}

/// What the import did, or would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// `preview` (nothing written; `--confirm` writes), `written`,
    /// `refused` (a clash: nothing written) or `nothing_to_add`.
    pub outcome: &'static str,
    pub source: String,
    pub config: String,
    pub sections: Vec<Row>,
    pub issue_tabs: Vec<Row>,
    /// The config had no `[[sections]]` (or `[[issues.tabs]]`): it
    /// showed the defaults, and the import writes them first.
    pub defaults_added: DefaultsAdded,
    pub clashes: Vec<Clash>,
    pub not_imported: Vec<Skipped>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DefaultsAdded {
    pub sections: bool,
    pub issue_tabs: bool,
}

impl Report {
    /// 0 when written or nothing was to add; 6 for a preview (a dry
    /// run, as for other writes); 1 for a refused import.
    pub fn exit_status(&self) -> u8 {
        match self.outcome {
            "preview" => 6,
            "refused" => 1,
            _ => 0,
        }
    }
}

/// The plan against one config: rows, clashes, and the lists to write.
struct Plan {
    sections: Vec<Row>,
    tabs: Vec<Row>,
    clashes: Vec<Clash>,
    defaults: DefaultsAdded,
    /// Each list as the config will hold it: `(title, query)`.
    all_sections: Vec<(String, String)>,
    all_tabs: Vec<(String, String)>,
}

impl Plan {
    fn adds(&self) -> bool {
        self.sections
            .iter()
            .chain(&self.tabs)
            .any(|r| r.action == "add")
    }
}

/// Merge `new` into `have` by title: the same title with another query
/// is a clash. The same query is already there, also under another
/// title: ngt keeps one section per query.
fn merge(
    kind: &'static str,
    have: &mut Vec<(String, String)>,
    new: impl Iterator<Item = (String, String)>,
    clashes: &mut Vec<Clash>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for (title, query) in new {
        let same_title = have.iter().find(|(t, _)| t.eq_ignore_ascii_case(&title));
        if let Some((_, q)) = same_title.filter(|(_, q)| *q != query) {
            clashes.push(Clash {
                kind,
                title,
                query,
                with_query: q.clone(),
            });
            continue;
        }
        let (action, as_title) = match have.iter().find(|(_, q)| *q == query) {
            Some((t, _)) if t.eq_ignore_ascii_case(&title) => ("already_there", None),
            Some((t, _)) => ("already_there", Some(t.clone())),
            None => {
                have.push((title.clone(), query.clone()));
                ("add", None)
            }
        };
        rows.push(Row {
            title,
            query,
            action,
            as_title,
        });
    }
    rows
}

fn plan(loaded: &crate::config::Loaded, found: &Found) -> Plan {
    let mut clashes = Vec::new();
    let mut all_sections: Vec<(String, String)> = loaded
        .sections
        .iter()
        .map(|s| (s.title.clone(), s.key.clone()))
        .collect();
    let mut all_tabs: Vec<(String, String)> = loaded
        .issue_tabs
        .iter()
        .map(|t| (t.title.clone(), t.key.clone()))
        .collect();
    let sections = merge(
        "section",
        &mut all_sections,
        found
            .sections
            .iter()
            .map(|s| (s.title.clone(), s.key.clone())),
        &mut clashes,
    );
    let tabs = merge(
        "issue_tab",
        &mut all_tabs,
        found.tabs.iter().map(|t| (t.title.clone(), t.key.clone())),
        &mut clashes,
    );
    let adds = |rows: &[Row]| rows.iter().any(|r| r.action == "add");
    let defaults = DefaultsAdded {
        sections: loaded.config.sections.is_none() && adds(&sections),
        issue_tabs: loaded.config.issues.tabs.is_none() && adds(&tabs),
    };
    Plan {
        sections,
        tabs,
        clashes,
        defaults,
        all_sections,
        all_tabs,
    }
}

/// `text` (a config that loads) with the plan's lists written in it:
/// the defaults first where the config had none, then the added rows.
/// The result is checked: it must load, with exactly the planned lists.
fn with_rows(text: &str, plan: &Plan) -> std::result::Result<String, String> {
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let added = |rows: &[Row]| -> Vec<(String, String)> {
        rows.iter()
            .filter(|r| r.action == "add")
            .map(|r| (r.title.clone(), r.query.clone()))
            .collect()
    };
    let mut sections = Vec::new();
    if plan.defaults.sections {
        sections.extend(Section::defaults().into_iter().map(|s| (s.title, s.key)));
    }
    sections.extend(added(&plan.sections));
    let mut tabs = Vec::new();
    if plan.defaults.issue_tabs {
        tabs.extend(Tab::defaults().into_iter().map(|t| (t.title, t.key)));
    }
    tabs.extend(added(&plan.tabs));
    if !sections.is_empty() {
        push_tables(doc.as_table_mut(), "sections", "sections", &sections)?;
    }
    if !tabs.is_empty() {
        let issues = doc
            .entry("issues")
            .or_insert_with(|| {
                let mut t = toml_edit::Table::new();
                t.set_implicit(true);
                toml_edit::Item::Table(t)
            })
            .as_table_mut()
            .ok_or("`issues` is not written as a table: add the tabs by hand")?;
        push_tables(issues, "tabs", "issues.tabs", &tabs)?;
    }
    let out = doc.to_string();
    let loaded = crate::config::parse(&out)?;
    let got_sections: Vec<(String, String)> = loaded
        .sections
        .into_iter()
        .map(|s| (s.title, s.key))
        .collect();
    let got_tabs: Vec<(String, String)> = loaded
        .issue_tabs
        .into_iter()
        .map(|t| (t.title, t.key))
        .collect();
    if got_sections != plan.all_sections || got_tabs != plan.all_tabs {
        return Err("the written config would not hold the planned sections".into());
    }
    Ok(out)
}

fn push_tables(
    parent: &mut toml_edit::Table,
    key: &str,
    shown: &str,
    rows: &[(String, String)],
) -> std::result::Result<(), String> {
    let list = parent
        .entry(key)
        .or_insert_with(|| toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| format!("`{shown}` is not written as [[{shown}]]: add them by hand"))?;
    for (title, query) in rows {
        let mut table = toml_edit::Table::new();
        table.insert("title", toml_edit::value(title.as_str()));
        table.insert("query", toml_edit::value(query.as_str()));
        list.push(table);
    }
    Ok(())
}

/// Import the gh-dash config `text` (read from `source`) into the config
/// at `config`. Without `confirm` it writes nothing and says what it
/// would write. A clash refuses the import; a config that does not load
/// is an error, as is a gh-dash file that cannot be read.
pub fn import(config: &Path, source: &Path, text: &str, confirm: bool) -> Result<Report> {
    let found = read(text).map_err(|message| Error::Import {
        path: source.to_owned(),
        message,
    })?;
    let report = |outcome: &'static str, plan: Plan| Report {
        outcome,
        source: source.display().to_string(),
        config: config.display().to_string(),
        sections: plan.sections,
        issue_tabs: plan.tabs,
        defaults_added: plan.defaults,
        clashes: plan.clashes,
        not_imported: found.skipped.clone(),
    };
    let decide = |plan: &Plan| {
        if !plan.clashes.is_empty() {
            Some("refused")
        } else if !plan.adds() {
            Some("nothing_to_add")
        } else {
            None
        }
    };
    if !confirm {
        let current = crate::config::read_text(config)?;
        let plan = plan(&loads(config, &current)?, &found);
        let outcome = decide(&plan).unwrap_or("preview");
        return Ok(report(outcome, plan));
    }
    crate::config::edit(config, |current| {
        let plan = plan(&crate::config::parse(current)?, &found);
        if let Some(outcome) = decide(&plan) {
            return Ok((None, report(outcome, plan)));
        }
        let edited = with_rows(current, &plan)?;
        Ok((Some(edited), report("written", plan)))
    })
}

fn loads(path: &Path, text: &str) -> Result<crate::config::Loaded> {
    crate::config::parse(text).map_err(|message| Error::Config {
        path: path.to_owned(),
        message,
    })
}

/// gh-dash's own config file, as gh-dash looks for it outside a repo:
/// `GH_DASH_CONFIG`, else `XDG_CONFIG_HOME/gh-dash/config.yml`, else
/// `~/.config/gh-dash/config.yml`. `None`: no home to look in.
pub fn default_path(
    env: impl Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Option<std::path::PathBuf> {
    let set = |k: &str| env(k).filter(|v| !v.is_empty());
    if let Some(file) = set("GH_DASH_CONFIG") {
        return Some(file.into());
    }
    let base = match set("XDG_CONFIG_HOME") {
        Some(dir) => std::path::PathBuf::from(dir),
        None => home?.join(".config"),
    };
    Some(base.join("gh-dash").join("config.yml"))
}

#[cfg(test)]
mod tests;
