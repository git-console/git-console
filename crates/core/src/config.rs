//! User config from `config.toml` (ADR 0011).
//!
//! No file means defaults. Unknown keys produce warnings, never errors, so an
//! older binary accepts a newer config. Keys are additive-only.

use std::path::Path;

use serde::Deserialize;

use crate::session::Section;
use crate::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ui: UiConfig,
    /// `[[sections]]`: when present, exactly these sections in this order;
    /// they replace the defaults (founder, 2026-09-25).
    pub sections: Option<Vec<SectionConfig>>,
}

/// One `[[sections]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SectionConfig {
    pub title: String,
    /// A GitHub search query; `is:pr` is added when missing.
    pub query: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Glyph set (ADR 0005). Unicode works in every modern terminal font.
    pub icons: IconSet,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconSet {
    #[default]
    Unicode,
    Nerd,
    Ascii,
}

/// A loaded config plus the unknown keys we skipped.
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    pub unknown_keys: Vec<String>,
    /// The sections to show: the config's, else the defaults. Checked.
    pub sections: Vec<Section>,
}

impl Default for Loaded {
    fn default() -> Self {
        Self {
            config: Config::default(),
            unknown_keys: Vec::new(),
            sections: Section::defaults(),
        }
    }
}

/// The config's sections, checked; the defaults when there are none.
fn sections(config: &Config) -> std::result::Result<Vec<Section>, String> {
    let Some(list) = &config.sections else {
        return Ok(Section::defaults());
    };
    if list.is_empty() {
        return Err("`sections` is empty; remove it to use the defaults".into());
    }
    let mut out: Vec<Section> = Vec::with_capacity(list.len());
    for (i, s) in list.iter().enumerate() {
        let section =
            Section::new(&s.title, &s.query).map_err(|e| format!("sections[{i}]: {e}"))?;
        if let Some(other) = out.iter().find(|o| o.key == section.key) {
            return Err(format!(
                "sections `{}` and `{}` have the same query",
                other.title, section.title
            ));
        }
        out.push(section);
    }
    Ok(out)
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

fn parse(text: &str) -> std::result::Result<Loaded, String> {
    let mut unknown_keys = Vec::new();
    let de = toml::Deserializer::parse(text).map_err(|e| e.to_string())?;
    let config = serde_ignored::deserialize(de, |path| unknown_keys.push(path.to_string()))
        .map_err(|e: toml::de::Error| e.to_string())?;
    // The parser does not keep file order; sort so warnings are stable.
    unknown_keys.sort();
    let sections = sections(&config)?;
    Ok(Loaded {
        config,
        unknown_keys,
        sections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_missing_mean_defaults() {
        assert_eq!(parse("").unwrap().config, Config::default());
        let missing = load(Path::new("/nonexistent/ngt/config.toml")).unwrap();
        assert_eq!(missing.config, Config::default());
    }

    #[test]
    fn unknown_keys_warn_and_known_keys_still_apply() {
        let loaded = parse("[ui]\nicons = \"ascii\"\ncolour = \"red\"\n[future]\nx = 1\n").unwrap();
        assert_eq!(loaded.config.ui.icons, IconSet::Ascii);
        assert_eq!(loaded.unknown_keys, vec!["future", "ui.colour"]);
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

    #[test]
    fn bad_values_are_errors_with_a_location() {
        let err = parse("[ui]\nicons = \"emoji\"\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
    }
}
