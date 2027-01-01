//! The overlap map (NEX-173): open PRs in my world that touch the same
//! files. Only PRs of one repo and base branch can overlap. A PR whose
//! file list is not known for its head and base, or is cut, is "not
//! known": never "no overlap".
//!
//! A group is a set of PRs and the files every one of them changes: a
//! path changed by the same PRs as another path joins its group. A PR can
//! be in several groups. Groups never chain: PRs that share nothing are
//! never in one group.

use std::collections::{BTreeMap, HashMap};

use crate::cache::PrSummary;

/// Why a PR's files are not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// No list read for the PR's head and base.
    NotRead,
    /// The list holds fewer files than GitHub counts.
    Cut { listed: u64, total: u64 },
    /// The PR's head or base branch is not known.
    NoBase,
}

impl Why {
    /// The record's word.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::Cut { .. } => "cut",
            Self::NoBase => "no_base",
        }
    }
}

/// One open PR, as the map reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub pr: PrSummary,
    /// The branch the PR targets; `None` when not known.
    pub base: Option<String>,
    /// Its changed paths for its head and base, or why they are not
    /// known.
    pub files: Result<Files, Why>,
}

/// A PR's paths, sorted, and when they were read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    pub paths: Vec<String>,
    pub fetched_at_ms: i64,
}

/// One PR of a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub pr: PrSummary,
    /// When its file list was read.
    pub files_at_ms: i64,
}

/// PRs that change the same files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub repo: String,
    pub base: String,
    /// The newest update first.
    pub prs: Vec<Member>,
    /// The files every PR of the group changes, sorted.
    pub paths: Vec<String>,
}

/// A PR whose files are not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotKnown {
    pub pr: PrSummary,
    pub base: Option<String>,
    pub why: Why,
}

/// The map of one moment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Map {
    /// The most files first, then the most PRs.
    pub groups: Vec<Group>,
    /// The newest update first.
    pub not_known: Vec<NotKnown>,
    /// Open PRs looked at; `not_known` of them have no known files.
    pub prs: usize,
    /// The repos of these PRs.
    pub repos: usize,
    /// The oldest file list read among the known PRs.
    pub oldest_files_ms: Option<i64>,
    /// When the host last confirmed the oldest PR row: heads and states
    /// are as old as this.
    pub oldest_row_ms: Option<i64>,
    /// Why the last file-list read of a section failed, per section key
    /// (NEX-173): lists there may be older.
    pub problems: Vec<String>,
    /// When the map was read.
    pub read_at_ms: i64,
    /// Open PRs of my world the TUI's scope hides (NEX-321), not looked
    /// at. 0 without a scope, for one repo, and in the CLI.
    pub outside: usize,
}

impl Map {
    /// The PRs in some group.
    pub fn overlapping(&self) -> usize {
        let mut ids: Vec<&gic_proto::PrId> = self
            .groups
            .iter()
            .flat_map(|g| g.prs.iter().map(|m| &m.pr.id))
            .collect();
        ids.sort_by_key(|id| (id.repo_db_id, id.number));
        ids.dedup();
        ids.len()
    }
}

/// Group open PRs by the files they share.
pub fn map(inputs: Vec<Input>, read_at_ms: i64, problems: Vec<String>) -> Map {
    let prs = inputs.len();
    let oldest_row_ms = inputs.iter().map(|i| i.pr.fetched_at_ms).min();
    let mut repos: Vec<u64> = inputs.iter().map(|i| i.pr.id.repo_db_id).collect();
    repos.sort_unstable();
    repos.dedup();
    let mut not_known = Vec::new();
    // Known PRs per repo and base.
    let mut by_base: BTreeMap<(u64, String), Vec<(PrSummary, Files)>> = BTreeMap::new();
    let mut oldest_files_ms: Option<i64> = None;
    for i in inputs {
        match (i.base, i.files) {
            (Some(base), Ok(files)) => {
                oldest_files_ms = Some(
                    oldest_files_ms.map_or(files.fetched_at_ms, |o| o.min(files.fetched_at_ms)),
                );
                by_base
                    .entry((i.pr.id.repo_db_id, base))
                    .or_default()
                    .push((i.pr, files));
            }
            (base, Err(why)) => not_known.push(NotKnown {
                pr: i.pr,
                base,
                why,
            }),
            (None, Ok(_)) => not_known.push(NotKnown {
                pr: i.pr,
                base: None,
                why: Why::NoBase,
            }),
        }
    }
    let mut groups = Vec::new();
    for ((_, base), members) in by_base {
        if members.len() < 2 {
            continue;
        }
        // Which PRs change each path, then the paths of each set of PRs.
        let mut by_path: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, (_, files)) in members.iter().enumerate() {
            for p in &files.paths {
                by_path.entry(p.as_str()).or_default().push(i);
            }
        }
        let mut by_set: BTreeMap<Vec<usize>, Vec<String>> = BTreeMap::new();
        for (path, who) in by_path {
            if who.len() > 1 {
                by_set.entry(who).or_default().push(path.to_owned());
            }
        }
        for (who, mut paths) in by_set {
            paths.sort();
            let mut prs: Vec<Member> = who
                .iter()
                .map(|&i| Member {
                    pr: members[i].0.clone(),
                    files_at_ms: members[i].1.fetched_at_ms,
                })
                .collect();
            prs.sort_by(|a, b| {
                b.pr.updated_at_ms
                    .cmp(&a.pr.updated_at_ms)
                    .then(a.pr.id.number.cmp(&b.pr.id.number))
            });
            groups.push(Group {
                repo: prs[0].pr.pr_ref.full_name.clone(),
                base: base.clone(),
                prs,
                paths,
            });
        }
    }
    groups.sort_by(|a, b| {
        b.paths
            .len()
            .cmp(&a.paths.len())
            .then(b.prs.len().cmp(&a.prs.len()))
            .then(b.prs[0].pr.updated_at_ms.cmp(&a.prs[0].pr.updated_at_ms))
            .then(a.repo.cmp(&b.repo))
            .then(a.paths.cmp(&b.paths))
    });
    not_known.sort_by(|a, b| {
        b.pr.updated_at_ms
            .cmp(&a.pr.updated_at_ms)
            .then(a.pr.id.number.cmp(&b.pr.id.number))
    });
    Map {
        groups,
        not_known,
        prs,
        repos: repos.len(),
        oldest_files_ms,
        oldest_row_ms,
        problems,
        read_at_ms,
        outside: 0,
    }
}

/// The map as stored now, of every repo of my world or of one
/// `owner/name`. A name that is not `owner/name` is a usage error; a repo
/// the cache does not hold is `not_found`. `scope`: the TUI's, for every
/// repo; one named repo is read whatever the scope (NEX-321).
pub async fn read(
    cache: &crate::cache::Cache,
    repo: Option<&str>,
    scope: Option<std::sync::Arc<crate::scope::Scope>>,
    now_ms: i64,
) -> crate::Result<Map> {
    let id =
        match repo {
            None => None,
            Some(name) => {
                let parts: Vec<&str> = name.split('/').collect();
                if parts.len() != 2 || parts.iter().any(|p| p.trim().is_empty()) {
                    return Err(crate::Error::Usage(format!(
                        "`{}` is not a repo; use owner/name",
                        crate::text::clean(name)
                    )));
                }
                Some(cache.repo_id(name.to_owned()).await?.ok_or_else(|| {
                    crate::Error::NotFound {
                        what: format!(
                            "repo {} in the local cache (no PR of it in your sections)",
                            crate::text::clean(name)
                        ),
                    }
                })?)
            }
        };
    match (id, scope) {
        (None, Some(scope)) => cache.overlap_in(scope, now_ms).await,
        _ => cache.overlap(id, now_ms).await,
    }
}

/// One PR's overlap with the other open PRs on its repo and base, for the
/// PR view (NEX-173).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForPr {
    pub base: String,
    /// Open PRs that change a file this PR changes, the most shared
    /// files first, with those files.
    pub with: Vec<(PrSummary, Vec<String>)>,
    /// Other open PRs on the base whose files are known.
    pub compared: usize,
    /// Other open PRs on the base whose files are not known.
    pub not_known: usize,
    /// This PR's own list is complete: without, "no overlap" is never
    /// said.
    pub complete: bool,
}

impl ForPr {
    /// "No overlap" holds: nothing shared, every list complete.
    pub fn none(&self) -> bool {
        self.with.is_empty() && self.not_known == 0 && self.complete
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gic_proto::{Host, PrId, PrRef, PrState};

    pub(crate) fn summary(repo: u64, number: u64, updated: i64) -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: repo,
                number,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: format!("o/r{repo}"),
                number,
            },
            title: format!("PR {number}"),
            author_login: None,
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: updated,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        }
    }

    fn known(repo: u64, number: u64, base: &str, paths: &[&str]) -> Input {
        let mut paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        paths.sort();
        Input {
            pr: summary(repo, number, number as i64),
            base: Some(base.into()),
            files: Ok(Files {
                paths,
                fetched_at_ms: 100 + number as i64,
            }),
        }
    }

    fn numbers(g: &Group) -> Vec<u64> {
        g.prs.iter().map(|m| m.pr.id.number).collect()
    }

    /// PRs that change the same files form a group with those files; a
    /// PR can be in two groups; groups never chain through a PR.
    #[test]
    fn prs_are_grouped_by_the_files_they_share() {
        let m = map(
            vec![
                known(1, 1, "main", &["a.rs", "b.rs", "c.rs"]),
                known(1, 2, "main", &["a.rs", "b.rs"]),
                known(1, 3, "main", &["c.rs", "d.rs"]),
                known(1, 4, "main", &["e.rs"]),
            ],
            9,
            vec![],
        );
        assert_eq!(m.groups.len(), 2);
        assert_eq!(numbers(&m.groups[0]), [2, 1]);
        assert_eq!(m.groups[0].paths, ["a.rs", "b.rs"]);
        assert_eq!(numbers(&m.groups[1]), [3, 1]);
        assert_eq!(m.groups[1].paths, ["c.rs"]);
        // #2 and #3 share nothing: no group holds both.
        assert!(
            m.groups
                .iter()
                .all(|g| !(numbers(g).contains(&2) && numbers(g).contains(&3)))
        );
        assert_eq!(m.overlapping(), 3);
        assert_eq!((m.prs, m.repos), (4, 1));
        assert_eq!(m.oldest_files_ms, Some(101));
        assert!(m.not_known.is_empty());
    }

    /// Only one repo and base branch: the same path on another base or in
    /// another repo is no overlap.
    #[test]
    fn other_bases_and_repos_never_overlap() {
        let m = map(
            vec![
                known(1, 1, "main", &["a.rs"]),
                known(1, 2, "release-1.0", &["a.rs"]),
                known(2, 3, "main", &["a.rs"]),
                known(1, 4, "main", &["a.rs"]),
            ],
            9,
            vec![],
        );
        assert_eq!(m.groups.len(), 1);
        assert_eq!(numbers(&m.groups[0]), [4, 1]);
        assert_eq!(m.groups[0].base, "main");
        assert_eq!(m.repos, 2);
    }

    /// A PR whose list is not read, is cut, or whose base is not known
    /// is "not known", and in no group, even when its listed files
    /// match.
    #[test]
    fn unknown_and_cut_lists_are_not_known() {
        let m = map(
            vec![
                known(1, 1, "main", &["a.rs"]),
                Input {
                    pr: summary(1, 2, 2),
                    base: Some("main".into()),
                    files: Err(Why::Cut {
                        listed: 100,
                        total: 250,
                    }),
                },
                Input {
                    pr: summary(1, 3, 3),
                    base: Some("main".into()),
                    files: Err(Why::NotRead),
                },
                Input {
                    pr: summary(1, 4, 4),
                    base: None,
                    files: Ok(Files {
                        paths: vec!["a.rs".into()],
                        fetched_at_ms: 1,
                    }),
                },
            ],
            9,
            vec![],
        );
        assert!(m.groups.is_empty());
        let why: Vec<(u64, &str)> = m
            .not_known
            .iter()
            .map(|n| (n.pr.id.number, n.why.code()))
            .collect();
        assert_eq!(why, [(4, "no_base"), (3, "not_read"), (2, "cut")]);
        assert_eq!(m.overlapping(), 0);
    }
}
