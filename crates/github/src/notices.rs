//! GitHub's notices of API changes (NEX-277): the `Deprecation`, `Sunset`
//! and `Warning` response headers, and GraphQL warnings
//! (`extensions.warnings`, and a top-level `warnings`). ngt logs each
//! distinct notice once a run, at warn level, so a coming change shows in
//! the log before it breaks a read. The text is the host's: it is cleaned
//! and cut as other host text (`client::host_text`), its IDs are left
//! out (`hide_ids`), and it goes only to the log, never to the screen or
//! the JSON output.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, PoisonError};

use ngt_proto::Host;
use reqwest::header::HeaderMap;

/// The distinct notices one run logs, at most, so that no answer can
/// fill the log.
const MAX_NOTICES: usize = 32;

/// The headers that announce a change (RFC 9745, RFC 8594, RFC 7234).
const HEADERS: [&str; 3] = ["deprecation", "sunset", "warning"];

/// What stands for an ID in a logged notice.
const ID: &str = "<id>";

/// The shortest token that reads as an ID (base64 or a node ID) when it
/// holds letters and digits. Words and dates are shorter, or have no
/// digit or no letter.
const MIN_ID: usize = 12;

/// The notices this run logged, by host.
#[derive(Default)]
struct Seen {
    lines: HashSet<String>,
    /// The cap was met, and its line logged.
    full: bool,
}

impl Seen {
    /// The line to log for a notice, or `None`: logged before, or the cap
    /// was met. At the cap, one line says that the rest are not logged.
    fn admit(&mut self, host: &Host, kind: &str, text: &str) -> Option<String> {
        let line = format!("{kind}: {}", crate::client::host_text(&hide_ids(text)));
        let key = format!("{host} {line}");
        if self.full || self.lines.contains(&key) {
            return None;
        }
        if self.lines.len() == MAX_NOTICES {
            self.full = true;
            return Some(format!(
                "more than {MAX_NOTICES} notices; the rest are not logged"
            ));
        }
        self.lines.insert(key);
        Some(line)
    }
}

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);

/// Each line this run logged, for the tests.
#[cfg(test)]
static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Log the notices of a response's headers.
pub(crate) fn from_headers(host: &Host, headers: &HeaderMap) {
    for name in HEADERS {
        for value in headers.get_all(name) {
            note(host, name, &String::from_utf8_lossy(value.as_bytes()));
        }
    }
}

/// Log the warnings of a GraphQL answer.
pub(crate) fn from_graphql(
    host: &Host,
    extensions: Option<&serde_json::Value>,
    warnings: Option<&serde_json::Value>,
) {
    for text in graphql_texts(extensions, warnings) {
        note(host, "graphql warning", &text);
    }
}

/// The text of each warning of a GraphQL answer: its `extensions.warnings`
/// and a top-level `warnings`. Each is a message, or an object with a
/// `message` and maybe a `type`; other fields (IDs, links) are not logged.
/// GitHub's ID migration names the legacy ID in the message too: the
/// IDs of `data` become `<id>`, so all those warnings are one notice.
fn graphql_texts(
    extensions: Option<&serde_json::Value>,
    warnings: Option<&serde_json::Value>,
) -> Vec<String> {
    let lists = [extensions.and_then(|e| e.get("warnings")), warnings];
    let mut out = Vec::new();
    for warning in lists
        .into_iter()
        .flatten()
        .filter_map(|l| l.as_array())
        .flatten()
    {
        match warning {
            serde_json::Value::String(s) => out.push(s.clone()),
            serde_json::Value::Object(o) => {
                let Some(message) = o.get("message").and_then(|m| m.as_str()) else {
                    continue;
                };
                let mut message = message.to_owned();
                let ids = ["legacy_global_id", "next_global_id"].map(|k| {
                    o.get("data")
                        .and_then(|d| d.get(k))
                        .and_then(|v| v.as_str())
                });
                for id in ids.into_iter().flatten().filter(|id| !id.is_empty()) {
                    message = message.replace(id, ID);
                }
                out.push(match o.get("type").and_then(|t| t.as_str()) {
                    Some(kind) => format!("{kind}: {message}"),
                    None => message,
                });
            }
            _ => {}
        }
    }
    out
}

/// `text` with each token that reads as an ID as `<id>`: `MIN_ID` or
/// more characters of base64 or a node ID (letters, digits, `+/=_`), with
/// a letter and a digit. A notice never logs which repo or person it is
/// about.
fn hide_ids(text: &str) -> String {
    let part = |c: char| c.is_ascii_alphanumeric() || "+/=_".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(part) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c: char| !part(c)).unwrap_or(rest.len());
        let token = &rest[..end];
        let id = token.len() >= MIN_ID
            && token.chars().any(|c| c.is_ascii_digit())
            && token.chars().any(|c| c.is_ascii_alphabetic());
        out.push_str(if id { ID } else { token });
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn note(host: &Host, kind: &str, text: &str) {
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(line) = seen.admit(host, kind, text) else {
        return;
    };
    drop(seen);
    tracing::warn!(host = %host, "GitHub API notice: {line}");
    #[cfg(test)]
    LOGGED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(line);
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::client::{Client, Pacing};
    use secrecy::SecretString;

    /// How many logged lines hold `token`. Each test that goes through
    /// the client uses its own token: the crate's tests share one run.
    fn logged(token: &str) -> usize {
        let logged = LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
        logged.iter().filter(|l| l.contains(token)).count()
    }

    fn test_client(server: &httpmock::MockServer) -> Client {
        let pacing = Pacing {
            min_gap: std::time::Duration::ZERO,
            mutation_gap: std::time::Duration::ZERO,
            retries: 0,
            ..Pacing::default()
        };
        let endpoint = format!("{}/graphql", server.base_url());
        Client::for_local_test(&endpoint, SecretString::from("t".to_owned()), pacing).unwrap()
    }

    fn host(name: &str) -> Host {
        Host::parse(name).unwrap()
    }

    /// Two reads that each carry a `Deprecation`, a `Sunset` and a
    /// `Warning` header and two GraphQL warnings: each is logged once.
    #[tokio::test]
    async fn each_notice_is_logged_once_a_run() {
        let server = httpmock::MockServer::start_async().await;
        let answer = serde_json::json!({
            "data": { "viewer": { "login": "ngt-viewer" } },
            "extensions": { "warnings": [{
                "type": "DEPRECATION",
                "message": "The field `oldField-tok1` is deprecated.\u{1b}[31m",
                "data": { "legacy_global_id": "MDQ6VXNlcjE=" },
            }] },
            "warnings": ["top-tok2 goes away"],
        });
        let read = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .header("deprecation", "@1700000000")
                    .header("sunset", "Wed, 01 Jul 2026 00:00:00 GMT")
                    .header("warning", "299 - \"head-tok3 is deprecated\"")
                    .json_body(answer);
            })
            .await;
        let client = test_client(&server);
        for _ in 0..2 {
            client
                .graphql::<serde_json::Value>(crate::VIEWER, serde_json::json!({}))
                .await
                .unwrap();
        }
        read.assert_calls_async(2).await;
        assert_eq!(logged("oldField-tok1"), 1);
        assert_eq!(logged("top-tok2"), 1);
        assert_eq!(logged("head-tok3"), 1);
        assert_eq!(logged("@1700000000"), 1);
        assert_eq!(logged("01 Jul 2026"), 1);
        let logged = LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
        let line = logged.iter().find(|l| l.contains("oldField-tok1")).unwrap();
        assert_eq!(
            line, "graphql warning: DEPRECATION: The field `oldField-tok1` is deprecated. [31m",
            "cleaned"
        );
    }

    /// A write's answer (`decode_each`) logs its warnings too, once.
    #[tokio::test]
    async fn a_write_answer_logs_its_warnings_once() {
        let server = httpmock::MockServer::start_async().await;
        let answer = serde_json::json!({
            "data": { "viewer": { "login": "ngt-viewer" } },
            "extensions": { "warnings": [{
                "type": "DEPRECATION",
                "message": "The input `write-tok4` goes away.",
            }] },
        });
        let write = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        let client = test_client(&server);
        for _ in 0..2 {
            let fields = ["viewer".to_owned()];
            let answers = client
                .mutate_each(crate::VIEWER, serde_json::json!({}), &fields)
                .await
                .unwrap();
            assert!(answers[0].is_ok());
        }
        write.assert_calls_async(2).await;
        assert_eq!(logged("write-tok4"), 1);
    }

    /// GitHub's ID migration warns once for each legacy ID, and names it
    /// in the message (all 11 fixtures with warnings): one notice for
    /// all, with no ID.
    #[test]
    fn id_migration_warnings_are_one_notice_with_no_id() {
        let warning = |legacy: &str, next: &str| {
            serde_json::json!({
                "type": "DEPRECATION",
                "message": format!("The id {legacy} is deprecated. Update your cache to use \
                                    the next_global_id from the data payload."),
                "data": { "legacy_global_id": legacy, "next_global_id": next },
                "link": "https://docs.github.com",
            })
        };
        let extensions = serde_json::json!({ "warnings": [
            warning("MDEwOlJlcG9zaXRvcnkzNTc3Mjg5Njk=", "R_kgDOFVKCyQ"),
            warning("MDEwOlJlcG9zaXRvcnkyMTI2MTMwNDk=", "R_kgDODKw3uc"),
            // IDs too short for `hide_ids`: only `data` names them.
            warning("Xy1", "R_a"),
            warning("Zq2", "R_b"),
        ] });
        let mut seen = Seen::default();
        let lines: Vec<String> = graphql_texts(Some(&extensions), None)
            .iter()
            .filter_map(|t| seen.admit(&host("github.com"), "graphql warning", t))
            .collect();
        assert_eq!(
            lines,
            [
                "graphql warning: DEPRECATION: The id <id> is deprecated. Update your cache to \
              use the next_global_id from the data payload."
            ]
        );
    }

    /// An ID that no `data` names is left out too; words and dates stay.
    #[test]
    fn a_notice_logs_no_id() {
        let mut seen = Seen::default();
        let line = seen.admit(
            &host("github.com"),
            "warning",
            "MDEwOlJlcG9zaXRvcnkyMTI2MTMwNDk= and PR_kwDODKw3uc8AAAABGLgDqw: \
             next_global_id, Deprecation, 2026-07-01T00:00:00Z, @1700000000",
        );
        assert_eq!(
            line.as_deref(),
            Some(
                "warning: <id> and <id>: next_global_id, Deprecation, \
                 2026-07-01T00:00:00Z, @1700000000"
            )
        );
    }

    /// A run logs at most `MAX_NOTICES` notices, then once that it stops.
    #[test]
    fn the_cap_line_comes_once() {
        let mut seen = Seen::default();
        let github = host("github.com");
        let lines: Vec<String> = (0..MAX_NOTICES + 5)
            .filter_map(|n| seen.admit(&github, "warning", &format!("notice {n}")))
            .collect();
        assert_eq!(lines.len(), MAX_NOTICES + 1);
        assert_eq!(
            lines.last().unwrap(),
            "more than 32 notices; the rest are not logged"
        );
        assert_eq!(seen.admit(&github, "warning", "notice 0"), None);
    }

    /// The same notice from two hosts is logged for each.
    #[test]
    fn each_host_logs_its_own_notice() {
        let mut seen = Seen::default();
        for name in ["github.com", "ghe.example.com", "github.com"] {
            seen.admit(&host(name), "sunset", "Wed, 01 Jul 2026 00:00:00 GMT");
        }
        assert_eq!(seen.lines.len(), 2);
    }
}
