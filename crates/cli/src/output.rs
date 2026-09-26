//! How results and errors are printed.

use std::ffi::OsString;
use std::io::Write;

use ngt_core::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    Human,
    Json,
    /// One JSON record per line (NEX-62).
    Ndjson,
}

impl OutputMode {
    /// Decide before argument parsing, so usage errors also follow the mode.
    /// `--json` anywhere, or stdout not a terminal, means JSON.
    pub fn detect(args: &[OsString], stdout_is_terminal: bool) -> Self {
        let json_flag = args.iter().skip(1).any(|a| a == "--json");
        if args.iter().skip(1).any(|a| a == "--ndjson") {
            Self::Ndjson
        } else if json_flag || !stdout_is_terminal {
            Self::Json
        } else {
            Self::Human
        }
    }
}

/// The error line. JSON shape (additive-only after 1.0):
/// `{"error":{"code":"auth","message":"…","remediation":"…"}}`.
pub fn render_error(err: &Error, mode: OutputMode) -> String {
    match mode {
        OutputMode::Json | OutputMode::Ndjson => {
            let mut body = serde_json::Map::new();
            body.insert("code".into(), err.code().as_str().into());
            body.insert("message".into(), err.to_string().into());
            if let Some(hint) = err.remediation() {
                body.insert("remediation".into(), hint.into());
            }
            serde_json::json!({ "error": body }).to_string()
        }
        OutputMode::Human => match err.remediation() {
            Some(hint) => format!("error: {err}\nhint: {hint}"),
            None => format!("error: {err}"),
        },
    }
}

/// Print an error to stderr. A closed stderr is ignored: there is no one to tell.
pub fn print_error(err: &Error, mode: OutputMode) {
    let _ = writeln!(std::io::stderr().lock(), "{}", render_error(err, mode));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn json_when_flagged_or_piped() {
        assert_eq!(
            OutputMode::detect(&args(&["ngt", "pr", "list"]), true),
            OutputMode::Human
        );
        assert_eq!(
            OutputMode::detect(&args(&["ngt", "pr", "list"]), false),
            OutputMode::Json
        );
        assert_eq!(
            OutputMode::detect(&args(&["ngt", "pr", "--json", "list"]), true),
            OutputMode::Json
        );
        // The program name is never a flag.
        assert_eq!(
            OutputMode::detect(&args(&["--json"]), true),
            OutputMode::Human
        );
    }

    #[test]
    fn json_error_shape() {
        let err = Error::Usage("no command".into());
        let v: serde_json::Value =
            serde_json::from_str(&render_error(&err, OutputMode::Json)).unwrap();
        assert_eq!(v["error"]["code"], "usage");
        assert_eq!(v["error"]["message"], "no command");
        assert!(v["error"]["remediation"].is_string());

        let v: serde_json::Value = serde_json::from_str(&render_error(
            &Error::Internal("x".into()),
            OutputMode::Json,
        ))
        .unwrap();
        assert!(v["error"].get("remediation").is_none());
    }

    #[test]
    fn human_error_has_hint_line() {
        let text = render_error(&Error::Usage("no command".into()), OutputMode::Human);
        assert!(text.starts_with("error: no command\nhint: "), "{text}");
    }
}
