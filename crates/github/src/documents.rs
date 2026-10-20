//! Every GraphQL document this crate sends (NEX-193), for the weekly
//! schema check (`scripts/check_graphql_schemas.py` in `scheduled.yml`).
//! A query that names a field a host does not have fails whole there,
//! so each document is checked against the schema of each host it goes
//! to. Built queries are written with two parts each (aliases, oids).
//!
//! By hand:
//! `NGT_QUERY_DIR=<dir> cargo test -p ngt-github --lib -- --ignored --exact documents::tests::write_every_document`

/// The hosts a document goes to. Its file name starts with the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hosts {
    /// Every host.
    All,
    /// github.com and GHE.com, which have native stacks.
    Cloud,
    /// GitHub Enterprise Server, which has none.
    Server,
}

impl Hosts {
    fn code(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Cloud => "cloud",
            Self::Server => "server",
        }
    }
}

/// The mutation texts in `write.rs`, as written there. They hold no
/// escapes, so the source text is the text sent.
fn mutations() -> Vec<(String, String)> {
    let source = include_str!("write.rs");
    let mut out = Vec::new();
    for (start, _) in source.match_indices("\"mutation (") {
        let text = &source[start + 1..];
        let text = &text[..text.find('"').expect("a closed literal")];
        assert!(!text.contains('\\'), "a mutation with an escape: {text}");
        let field = text
            .split('{')
            .nth(1)
            .and_then(|t| t.split('(').next())
            .map(str::trim)
            .expect("a mutation field");
        out.push((field.to_owned(), text.to_owned()));
    }
    out
}

/// Each document: its hosts, a name, and its text.
pub(crate) fn documents() -> Vec<(Hosts, String, String)> {
    use crate::{NO_STACKS, WITH_STACKS};
    use Hosts::{All, Cloud, Server};
    let mut out: Vec<(Hosts, &str, String)> = vec![
        (All, "viewer", crate::VIEWER.into()),
        (Cloud, "search", WITH_STACKS.search.into()),
        (Server, "search", NO_STACKS.search.into()),
        (
            Cloud,
            "search_basic",
            crate::search::basic_query(WITH_STACKS.search),
        ),
        (
            Server,
            "search_basic",
            crate::search::basic_query(NO_STACKS.search),
        ),
        (Cloud, "search_by_ids", WITH_STACKS.by_ids.into()),
        (Server, "search_by_ids", NO_STACKS.by_ids.into()),
        (Cloud, "detail", WITH_STACKS.detail.into()),
        (Server, "detail", NO_STACKS.detail.into()),
        (Cloud, "detail_by_number", WITH_STACKS.by_number.into()),
        (Server, "detail_by_number", NO_STACKS.by_number.into()),
        (Cloud, "detail_stack_base", crate::detail::STACK_BASE.into()),
        (All, "checks_page", crate::checks::PAGE.into()),
        (All, "checks_waiting", crate::checks::WAITING.into()),
        (All, "states", crate::states::STATES.into()),
        (All, "file_lists", crate::file_lists::QUERY.into()),
        (All, "viewed", crate::viewed::QUERY.into()),
        (All, "since_start", crate::since::START.into()),
        (All, "since_trees", crate::since::trees_query(2)),
        (All, "landed_history", crate::landed::HISTORY.into()),
        (
            All,
            "landed_history_from",
            crate::landed::HISTORY_FROM.into(),
        ),
        (
            All,
            "landed_merged_search",
            crate::landed::MERGED_SEARCH.into(),
        ),
        (All, "landed_merged", crate::landed::MERGED.into()),
        (All, "landed_releases", crate::landed::RELEASES.into()),
        (All, "landed_tags", crate::landed::TAGS.into()),
        (All, "landed_commit_prs", crate::landed::commit_prs_query(2)),
        (All, "write_context", crate::write::CONTEXT.into()),
    ];
    let oids = [
        "e2d5ae54e7d03ea4268e2536ecd9cf3a08efdf47",
        "351859b0fc8955f18b162056fb3095ffce95fc13",
    ]
    .map(String::from);
    out.push((All, "blobs", crate::blobs::batch_query("o", "n", &oids).0));
    let mut out: Vec<_> = out
        .into_iter()
        .map(|(h, n, d)| (h, n.to_owned(), d))
        .collect();
    for (field, text) in mutations() {
        out.push((All, format!("write_{field}"), text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each document has its own file name, and every mutation of
    /// `write.rs` is one of them.
    #[test]
    fn every_document_has_its_own_name() {
        let docs = documents();
        let mut names: Vec<String> = docs
            .iter()
            .map(|(h, n, _)| format!("{}.{n}", h.code()))
            .collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), docs.len(), "{names:?}");
        let fields: Vec<String> = mutations().into_iter().map(|(f, _)| f).collect();
        for field in [
            "addPullRequestReview",
            "submitPullRequestReview",
            "addComment",
            "addPullRequestReviewThreadReply",
            "resolveReviewThread",
            "unresolveReviewThread",
            "markPullRequestReadyForReview",
            "convertPullRequestToDraft",
            "requestReviews",
            "enqueuePullRequest",
            "enablePullRequestAutoMerge",
            "mergePullRequest",
            "closePullRequest",
            "reopenPullRequest",
        ] {
            assert!(fields.iter().any(|f| f == field), "{field}: {fields:?}");
        }
    }

    /// Writes each document to `NGT_QUERY_DIR`, one file each:
    /// `<hosts>.<name>.graphql`.
    #[test]
    #[ignore = "writes files for the weekly schema check"]
    fn write_every_document() {
        let dir = std::env::var_os("NGT_QUERY_DIR").expect("set NGT_QUERY_DIR");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (hosts, name, text) in documents() {
            let path = dir.join(format!("{}.{name}.graphql", hosts.code()));
            std::fs::write(path, text).unwrap();
        }
    }
}
