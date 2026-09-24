//! User config from `config.toml` (ADR 0011).
//!
//! No file means defaults. Unknown keys produce warnings, never errors, so an
//! older binary accepts a newer config. Keys are additive-only.

use std::path::Path;

use serde::Deserialize;

use crate::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ui: UiConfig,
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
#[derive(Debug, Default)]
pub struct Loaded {
    pub config: Config,
    pub unknown_keys: Vec<String>,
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
    Ok(Loaded {
        config,
        unknown_keys,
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
    fn bad_values_are_errors_with_a_location() {
        let err = parse("[ui]\nicons = \"emoji\"\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
    }
}
