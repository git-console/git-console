//! Every GraphQL document this crate sends (NEX-193), for the weekly
//! schema check (`scripts/check_graphql_schemas.py` in `scheduled.yml`).
//! A query that names a field a host does not have fails whole there,
//! so each document is checked against the schema of each host it goes
//! to. Built queries are written with two parts each (aliases, oids).
//!
//! By hand:
//! `GIC_QUERY_DIR=<dir> cargo test -p gic-github --lib -- --ignored --exact documents::tests::write_every_document`

/// The hosts a document goes to. Its file name starts with the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hosts {
    /// Every host.
    All,
    /// github.com and GHE.com, which have native stacks.
    Cloud,
    /// GitHub Enterprise Server, which has none.
    Server,
    /// The GitHub Enterprise Server versions (major, minor) from `from`
    /// and below `below` (#614): a document gic sends only there.
    ServerVersions {
        from: (u32, u32),
        below: Option<(u32, u32)>,
    },
}

impl Hosts {
    /// `all`, `cloud`, `server`, or `server-from-3_21-below-3_22` and
    /// `server-from-3_22` (`scripts/check_graphql_schemas.py`).
    fn code(self) -> String {
        match self {
            Self::All => "all".into(),
            Self::Cloud => "cloud".into(),
            Self::Server => "server".into(),
            Self::ServerVersions { from, below } => {
                let mut code = format!("server-from-{}_{}", from.0, from.1);
                if let Some(b) = below {
                    code.push_str(&format!("-below-{}_{}", b.0, b.1));
                }
                code
            }
        }
    }
}

/// The issue reads (#614): github.com's and GHE.com's, then each
/// GitHub Enterprise Server's by the versions it goes to. The reads for
/// a version not known go to every server version. Those of github.com
/// without the issue fields are in `fieldless_documents`.
fn issue_documents() -> Vec<(Hosts, &'static str, String)> {
    let mut sets = vec![(Hosts::Cloud, &crate::ISSUES_CLOUD)];
    for (i, (from, queries)) in crate::SERVER_ISSUES.iter().enumerate() {
        let hosts = if std::ptr::eq(*queries, &crate::ISSUES_SERVER) {
            Hosts::Server
        } else {
            Hosts::ServerVersions {
                from: *from,
                below: crate::SERVER_ISSUES.get(i + 1).map(|(next, _)| *next),
            }
        };
        sets.push((hosts, *queries));
    }
    let mut out = Vec::new();
    for (hosts, q) in sets {
        out.push((hosts, "issue_search", q.search.to_owned()));
        out.push((
            hosts,
            "issue_search_basic",
            crate::search::basic_query(q.search),
        ));
        out.push((hosts, "issue_detail", q.detail.to_owned()));
        out.push((hosts, "issue_by_number", q.by_number.to_owned()));
        out.push((hosts, "issue_related", q.related.to_owned()));
        out.push((hosts, "triage_issues", q.triage.to_owned()));
    }
    out
}

/// github.com's and GHE.com's issue reads after they refused the issue
/// fields (#614).
fn fieldless_documents() -> Vec<(Hosts, &'static str, String)> {
    let q = &crate::ISSUES_CLOUD_NO_FIELDS;
    [
        ("issue_search_no_fields", q.search.to_owned()),
        (
            "issue_search_basic_no_fields",
            crate::search::basic_query(q.search),
        ),
        ("issue_detail_no_fields", q.detail.to_owned()),
        ("issue_by_number_no_fields", q.by_number.to_owned()),
        ("issue_related_no_fields", q.related.to_owned()),
        ("triage_issues_no_fields", q.triage.to_owned()),
    ]
    .map(|(name, document)| (Hosts::Cloud, name, document))
    .into()
}

/// The mutation texts in `write.rs` and `issue_write.rs`, as written
/// there. They hold no escapes, so the source text is the text sent.
fn mutations() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let words = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    for source in [include_str!("write.rs"), include_str!("issue_write.rs")] {
        for (field, text) in mutations_in(source) {
            // `addComment` is sent for PRs and issues alike: one document.
            match out.iter().find(|(f, _)| *f == field) {
                Some((_, seen)) => assert_eq!(words(seen), words(&text), "two `{field}` texts"),
                None => out.push((field, text)),
            }
        }
    }
    out
}

/// The mutation literals of one source file.
fn mutations_in(source: &str) -> Vec<(String, String)> {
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
        (
            All,
            "search_named",
            crate::search::with_repos(NO_STACKS.search, &[("cli/cli".into(), true)]),
        ),
        (Cloud, "search_by_ids", WITH_STACKS.by_ids.into()),
        (Server, "search_by_ids", NO_STACKS.by_ids.into()),
        (Cloud, "detail", WITH_STACKS.detail.into()),
        (Cloud, "detail_batch", WITH_STACKS.detail_batch.into()),
        (Server, "detail_batch", NO_STACKS.detail_batch.into()),
        (Server, "detail", NO_STACKS.detail.into()),
        (Cloud, "detail_by_number", WITH_STACKS.by_number.into()),
        (Server, "detail_by_number", NO_STACKS.by_number.into()),
        (Cloud, "detail_stack_base", crate::detail::STACK_BASE.into()),
        (
            All,
            "detail_threads_page",
            crate::detail::THREADS_PAGE.into(),
        ),
        (Cloud, "checks_page", WITH_STACKS.checks_page.into()),
        (Server, "checks_page", NO_STACKS.checks_page.into()),
        (All, "checks_waiting", crate::checks::WAITING.into()),
        (All, "review_asks", crate::asks::QUERY.into()),
        (All, "my_teams", crate::asks::TEAMS.into()),
        (All, "since_my_reviews", crate::review_since::QUERY.into()),
        (All, "issue_links", crate::links::QUERY.into()),
        (
            All,
            "issue_comments_page",
            crate::issues::COMMENTS_PAGE.into(),
        ),
        (All, "saved_replies", crate::triage::SAVED_REPLIES.into()),
        (Cloud, "triage_repos", WITH_STACKS.triage_repos.into()),
        (Server, "triage_repos", NO_STACKS.triage_repos.into()),
        (All, "pr_rollups", crate::links::ROLLUPS.into()),
        (All, "states", crate::states::STATES.into()),
        (All, "issue_states", crate::states::ISSUES.into()),
        (All, "file_lists", crate::file_lists::QUERY.into()),
        (All, "commits", crate::commits::QUERY.into()),
        (All, "viewed", crate::viewed::QUERY.into()),
        (
            All,
            "viewed_marks",
            crate::viewed::marks_mutation(&[true, false]),
        ),
        (All, "diff_head", crate::files::HEAD.into()),
        (All, "since_start", crate::since::START.into()),
        (All, "since_trees", crate::since::trees_query(2)),
        (All, "compare_start", crate::compare::START.into()),
        (All, "compare_trees", crate::compare::trees_query(2)),
        (All, "landed_history", crate::landed::HISTORY.into()),
        (All, "landed_default_tip", crate::landed::DEFAULT_TIP.into()),
        (
            All,
            "landed_history_from",
            crate::landed::HISTORY_FROM.into(),
        ),
        (All, "landed_ancestors", crate::landed::ANCESTORS.into()),
        (
            All,
            "landed_merged_search",
            crate::landed::MERGED_SEARCH.into(),
        ),
        (All, "landed_merged", crate::landed::MERGED.into()),
        (All, "landed_releases", crate::landed::RELEASES.into()),
        (All, "landed_tags", crate::landed::TAGS.into()),
        (All, "landed_points", crate::landed::points_query(2)),
        (All, "landed_holders", crate::landed::holders_query(2)),
        (All, "landed_commit_prs", crate::landed::commit_prs_query(2)),
        (All, "landed_closed_prs", crate::landed::closed_prs_query(2)),
        (All, "landed_pr_sizes", crate::landed::pr_sizes_query(2)),
        (All, "landed_pr_closes", crate::landed::pr_closes_query(2)),
        (All, "push_prs", crate::landed::push_prs_query(2)),
        (All, "push_branch_prs", crate::landed::branch_prs_query(2)),
        (All, "revert_own_prs", crate::reverts::own_query(2)),
        (All, "revert_prs", crate::reverts::prs_query(2)),
        (All, "landed_rollups", crate::rollups::states_query(2)),
        (
            All,
            "landed_rollup_contexts",
            crate::rollups::contexts_query(2),
        ),
        (All, "landed_rollup_page", crate::rollups::page_query()),
        (All, "landed_rollup_counts", crate::rollups::counts_query(2)),
        (All, "base_tip", crate::rollups::tip_query()),
        (All, "write_context", crate::write::CONTEXT.into()),
        (
            All,
            "issue_write_context",
            crate::issue_write::CONTEXT.into(),
        ),
        (All, "issue_write_label", crate::issue_write::LABEL.into()),
        (
            All,
            "issue_write_assignable",
            crate::issue_write::ASSIGNABLE.into(),
        ),
        (
            All,
            "issue_write_duplicate",
            crate::issue_write::DUPLICATE.into(),
        ),
        (All, "issue_write_target", crate::issue_write::TARGET.into()),
        (All, "issue_write_types", crate::issue_write::TYPES.into()),
        (All, "path_facts", crate::paths::FACTS.into()),
        (All, "blame", crate::blame::QUERY.into()),
        (All, "path_merged_files", crate::paths::MERGED_FILES.into()),
        (All, "census", crate::census::QUERY.into()),
        (All, "review_waits", crate::review_waits::QUERY.into()),
    ];
    let oids = [
        "e2d5ae54e7d03ea4268e2536ecd9cf3a08efdf47",
        "351859b0fc8955f18b162056fb3095ffce95fc13",
    ]
    .map(String::from);
    out.push((All, "blobs", crate::blobs::batch_query("o", "n", &oids).0));
    out.push((All, "blobs_at", crate::blobs::at_query(2)));
    out.push((All, "blobs_at_entries", crate::blobs::entries_query(2)));
    out.extend(issue_documents());
    out.extend(fieldless_documents());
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
            "addPullRequestReviewThread",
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
            "addLabelsToLabelable",
            "removeLabelsFromLabelable",
            "addAssigneesToAssignable",
            "removeAssigneesFromAssignable",
            "closeIssue",
            "reopenIssue",
            "transferIssue",
        ] {
            assert!(fields.iter().any(|f| f == field), "{field}: {fields:?}");
        }
    }

    /// Each place that sends a document, by file and first argument, and
    /// the `documents()` entry that holds what it sends (NEX-197). A new
    /// call site, or one that sends another query, fails the test below
    /// until it is listed here and its document is in `documents()`.
    const SENT: &[(&str, &str, &str)] = &[
        // `search_page_of` sends `self.queries.search` and the issue
        // tabs' `issues::SEARCH` (`issue_search`, `issue_search_basic`).
        ("lib.rs", "document", "search"),
        ("lib.rs", "&search::basic_query(document)", "search_basic"),
        ("lib.rs", "VIEWER", "viewer"),
        // The test of the API notices (NEX-277).
        ("notices.rs", "crate::VIEWER", "viewer"),
        ("lib.rs", "self.queries.detail", "detail"),
        ("lib.rs", "self.queries.detail_batch", "detail_batch"),
        ("lib.rs", "self.queries.by_number", "detail_by_number"),
        ("lib.rs", "write::CONTEXT", "write_context"),
        ("issue_write.rs", "CONTEXT", "issue_write_context"),
        ("issue_write.rs", "LABEL", "issue_write_label"),
        ("issue_write.rs", "ASSIGNABLE", "issue_write_assignable"),
        ("issue_write.rs", "DUPLICATE", "issue_write_duplicate"),
        ("issue_write.rs", "TARGET", "issue_write_target"),
        ("issue_write.rs", "TYPES", "issue_write_types"),
        // `triage::repos` and `triage::issues` send their host's
        // `triage_repos` and `triage_issues` (NEX-424).
        ("triage.rs", "document", "triage_repos"),
        ("triage.rs", "SAVED_REPLIES", "saved_replies"),
        // `write::mutation`: every mutation literal of `write.rs`.
        ("lib.rs", "query", "write_mergePullRequest"),
        // `by_ids` is called only with `self.queries.by_ids`.
        ("search.rs", "query", "search_by_ids"),
        ("detail.rs", "STACK_BASE", "detail_stack_base"),
        ("detail.rs", "THREADS_PAGE", "detail_threads_page"),
        // `Read::more` sends `Queries::of(host).checks_page`.
        ("checks.rs", "document", "checks_page"),
        ("checks.rs", "WAITING", "checks_waiting"),
        ("asks.rs", "QUERY", "review_asks"),
        ("asks.rs", "TEAMS", "my_teams"),
        ("review_since.rs", "QUERY", "since_my_reviews"),
        ("links.rs", "QUERY", "issue_links"),
        ("issues.rs", "detail_doc", "issue_detail"),
        ("issues.rs", "by_number_doc", "issue_by_number"),
        ("issues.rs", "related_doc", "issue_related"),
        ("issues.rs", "COMMENTS_PAGE", "issue_comments_page"),
        ("links.rs", "ROLLUPS", "pr_rollups"),
        ("states.rs", "STATES", "states"),
        ("states.rs", "ISSUES", "issue_states"),
        ("file_lists.rs", "QUERY", "file_lists"),
        ("commits.rs", "QUERY", "commits"),
        ("viewed.rs", "QUERY", "viewed"),
        ("viewed.rs", "&marks_mutation(&viewed)", "viewed_marks"),
        ("files.rs", "HEAD", "diff_head"),
        ("since.rs", "START", "since_start"),
        ("since.rs", "&query", "since_trees"),
        ("compare.rs", "START", "compare_start"),
        ("compare.rs", "&trees_query(oids.len())", "compare_trees"),
        ("landed.rs", "HISTORY", "landed_history"),
        ("landed.rs", "DEFAULT_TIP", "landed_default_tip"),
        ("landed.rs", "HISTORY_FROM", "landed_history_from"),
        ("landed.rs", "ANCESTORS", "landed_ancestors"),
        ("landed.rs", "MERGED_SEARCH", "landed_merged_search"),
        ("landed.rs", "MERGED", "landed_merged"),
        ("landed.rs", "&query", "landed_commit_prs"),
        (
            "landed.rs",
            "&pr_sizes_query(batch.len())",
            "landed_pr_sizes",
        ),
        (
            "landed.rs",
            "&closed_prs_query(batch.len())",
            "landed_closed_prs",
        ),
        (
            "landed.rs",
            "&pr_closes_query(batch.len())",
            "landed_pr_closes",
        ),
        ("landed.rs", "&push_prs_query(gaps.len())", "push_prs"),
        (
            "landed.rs",
            "&branch_prs_query(branches.len())",
            "push_branch_prs",
        ),
        ("reverts.rs", "&own_query(part.len())", "revert_own_prs"),
        ("reverts.rs", "&prs_query(part.len())", "revert_prs"),
        ("rollups.rs", "&states_query(chunk.len())", "landed_rollups"),
        (
            "rollups.rs",
            "&contexts_query(chunk.len())",
            "landed_rollup_contexts",
        ),
        ("rollups.rs", "&page_query()", "landed_rollup_page"),
        (
            "rollups.rs",
            "&counts_query(chunk.len())",
            "landed_rollup_counts",
        ),
        ("rollups.rs", "&tip_query()", "base_tip"),
        ("landed.rs", "RELEASES", "landed_releases"),
        ("landed.rs", "TAGS", "landed_tags"),
        ("landed.rs", "&points_query(tags.len())", "landed_points"),
        ("landed.rs", "&holders_query(tags.len())", "landed_holders"),
        ("paths.rs", "FACTS", "path_facts"),
        ("paths.rs", "MERGED_FILES", "path_merged_files"),
        ("census.rs", "QUERY", "census"),
        ("review_waits.rs", "QUERY", "review_waits"),
        ("blame.rs", "QUERY", "blame"),
        ("blobs.rs", "&query", "blobs"),
        ("blobs.rs", "&at_query(expressions.len())", "blobs_at"),
        (
            "blobs.rs",
            "&entries_query(expressions.len())",
            "blobs_at_entries",
        ),
    ];

    /// The first argument of each `.graphql`, `.graphql_partial`,
    /// `.graphql_nodes` and `.mutate` call in `text`.
    fn first_arguments(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for method in [
            ".graphql",
            ".graphql_partial",
            ".graphql_nodes",
            ".mutate",
            ".mutate_each",
        ] {
            for (at, _) in text.match_indices(method) {
                let rest = &text[at + method.len()..];
                // `.graphql_partial` also matches `.graphql`: skip it there.
                if rest.starts_with('_') {
                    continue;
                }
                let mut chars = rest.char_indices().peekable();
                // A turbofish: `::<…>`, with nested `<…>`.
                if rest.starts_with("::<") {
                    let mut depth = 0;
                    for (_, c) in chars.by_ref() {
                        match c {
                            '<' => depth += 1,
                            '>' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                let Some((open, '(')) = chars.next() else {
                    continue;
                };
                let args = &rest[open + 1..];
                let mut depth = 0;
                let end = args
                    .char_indices()
                    .find(|&(_, c)| match c {
                        '(' | '[' | '{' => {
                            depth += 1;
                            false
                        }
                        ')' | ']' | '}' if depth > 0 => {
                            depth -= 1;
                            false
                        }
                        ',' | ')' => depth == 0,
                        _ => false,
                    })
                    .map_or(args.len(), |(i, _)| i);
                out.push(args[..end].split_whitespace().collect::<String>());
            }
        }
        out
    }

    /// NEX-197: every place the crate sends a GraphQL document sends one
    /// of `documents()`, so the weekly schema check sees it. The client
    /// (which defines the methods), this file and the weekly contract
    /// (which replays fixtures in CI, never for users) are not senders.
    #[test]
    fn every_call_site_sends_a_listed_document() {
        let names: Vec<String> = documents().into_iter().map(|(_, n, _)| n).collect();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&src).unwrap() {
            let path = entry.unwrap().path();
            let file = path.file_name().unwrap().to_str().unwrap().to_owned();
            if !file.ends_with(".rs")
                || ["client.rs", "documents.rs", "contract.rs"].contains(&file.as_str())
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for arg in first_arguments(&text) {
                let listed = SENT.iter().find(|(f, a, _)| *f == file && *a == arg);
                let Some((_, _, doc)) = listed else {
                    panic!("{file} sends `{arg}`: add it to SENT and its document to documents()");
                };
                assert!(
                    names.iter().any(|n| n == doc),
                    "{doc} is not in documents()"
                );
                found.push((file.clone(), arg));
            }
        }
        for (file, arg, _) in SENT {
            assert!(
                found.iter().any(|(f, a)| f == file && a == arg),
                "SENT lists `{arg}` in {file}, which no longer sends it"
            );
        }
    }

    /// Writes each document to `GIC_QUERY_DIR`, one file each:
    /// `<hosts>.<name>.graphql`.
    #[test]
    #[ignore = "writes files for the weekly schema check"]
    fn write_every_document() {
        let dir = std::env::var_os("GIC_QUERY_DIR").expect("set GIC_QUERY_DIR");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (hosts, name, text) in documents() {
            let path = dir.join(format!("{}.{name}.graphql", hosts.code()));
            std::fs::write(path, text).unwrap();
        }
    }
}
