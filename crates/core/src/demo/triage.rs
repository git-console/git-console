//! The Triage tab of the world: the issues that wait on the org, by the
//! real rules (`triage::judge`, `triage::lanes`), and what the user decides
//! about them. A decision is staged for this run only; nothing is sent.

use ngt_proto::{IssueId, IssueState};

use super::issues::{self, Act, ISSUES, Issue};
use super::world::{ME, REPOS, Time, full, kind, repo_id, synced};
use crate::cache::RepoRecord;
use crate::triage::{
    self, Can, Known, Queue, RepoState, Row, Rules, Said, Snooze, Stage, Staged, StagedNow,
    TriageConfig, TriageFacts, TriageRepo, Write,
};

/// What the user decided in this run.
#[derive(Debug, Clone, Default)]
pub(super) struct Decisions {
    staged: Vec<Staged>,
    snoozed: Vec<Snooze>,
}

impl Decisions {
    fn next_seq(&self) -> i64 {
        self.staged.iter().map(|s| s.seq).max().unwrap_or(0) + 1
    }

    fn take(&mut self, id: &IssueId) -> Option<Staged> {
        let at = self.staged.iter().position(|s| s.issue == *id)?;
        Some(self.staged.remove(at))
    }

    /// Stage decisions, as the cache does: each ends its issue's snooze.
    pub(super) fn stage(&mut self, items: Vec<Stage>, now_ms: i64) -> Vec<StagedNow> {
        (items.into_iter())
            .map(|item| {
                let seq = self.next_seq();
                let before = self.take(&item.id);
                self.snoozed.retain(|s| s.issue != item.id);
                let writes = triage::ordered(item.writes);
                // A write that an inverse staged keeps what that inverse
                // does not take back.
                let leaves: Vec<(Write, Vec<String>)> = match &item.leaves[..] {
                    [] => before.iter().flat_map(|s| s.leaves.clone()).collect(),
                    leaves => (writes.iter())
                        .map(|w| (w.clone(), leaves.to_vec()))
                        .collect(),
                };
                self.staged.push(Staged {
                    issue: item.id.clone(),
                    seq,
                    decided_at_ms: now_ms,
                    seen_updated: item.seen_updated.clone(),
                    leaves: (leaves.into_iter())
                        .filter(|(w, _)| writes.contains(w))
                        .collect(),
                    writes: writes.clone(),
                    sending: false,
                });
                StagedNow {
                    id: item.id,
                    before,
                    seen_updated: item.seen_updated,
                    writes,
                }
            })
            .collect()
    }

    pub(super) fn unstage(&mut self, items: Vec<(IssueId, Option<Staged>)>) {
        for (id, before) in items {
            self.take(&id);
            self.staged.extend(before);
        }
    }

    pub(super) fn snooze(&mut self, items: Vec<(IssueId, i64, String)>) {
        for (issue, until_ms, activity) in items {
            self.snoozed.retain(|s| s.issue != issue);
            self.snoozed.push(Snooze {
                issue,
                until_ms,
                activity,
            });
        }
    }
}

fn facts(now: Time, i: &Issue) -> TriageFacts {
    let said: Vec<Said> = (i.said.iter().enumerate())
        .map(|(n, (who, ago, _))| Said {
            node_id: issues::comment_id(i, n),
            login: Some((*who).into()),
            kind: kind(who),
            association: issues::association(who).into(),
            at_ms: now - *ago,
            minimized: false,
        })
        .collect();
    let first = said.len().saturating_sub(triage::RECENT as usize);
    let acts: Vec<triage::Act> = (i.acts.iter())
        .map(|(who, ago, act)| {
            let (kind, label) = match act {
                Act::Labeled(name) => ("labeled", Some((*name).into())),
                Act::Assigned(_) => ("assigned", None),
            };
            triage::Act {
                kind: kind.into(),
                at_ms: now - *ago,
                actor: Some(issues::actor(who)),
                label,
            }
        })
        .collect();
    TriageFacts {
        comments_total: said.len() as u64,
        recent: (said.iter().zip(i.said).skip(first))
            .map(|(s, (_, _, text))| (s.node_id.clone(), (*text).into()))
            .collect(),
        said,
        acts_total: acts.len() as u64,
        acts,
        suggestions: Some(Vec::new()),
        can: Can {
            label: Some(true),
            close: Some(true),
            assign: Some(true),
            kind: Some(true),
        },
        locked: false,
    }
}

fn repo(name: &str) -> TriageRepo {
    let labels = issues::labels(name);
    TriageRepo {
        repo: RepoRecord {
            db_id: repo_id(name),
            node_id: format!("R_{}", repo_id(name)),
            full_name: full(name),
            is_private: false,
        },
        permission: Some("WRITE".into()),
        has_issues: true,
        archived: false,
        creation_policy: Some("ALL".into()),
        labels_total: labels.len() as u64,
        labels,
        issue_types: Some(Vec::new()),
    }
}

/// The tab, with what the user decided in this run.
pub(super) fn queue(now: Time, decisions: &Decisions) -> Queue {
    let config = TriageConfig::default();
    let mut rows = Vec::new();
    let mut repos = Vec::new();
    for name in REPOS {
        let repo = repo(name);
        let rules = Rules::of(&config, &repo, Some(ME));
        let open: Vec<_> = (ISSUES.iter().filter(|i| i.repo == name))
            .map(|i| (i, issues::stored(now, i)))
            .filter(|(_, s)| s.record.state == IssueState::Open)
            .collect();
        repos.push(RepoState {
            full_name: repo.repo.full_name.clone(),
            repo_db_id: repo.repo.db_id,
            private: repo.repo.is_private,
            triaged: repo.triaged(),
            permission: repo.permission,
            gone: false,
            creation_policy: repo.creation_policy,
            sync: Some(synced(now)),
            stored: open.len(),
            intake: rules.intake.clone(),
            needs_info: rules.needs_info.clone(),
            intake_unknown: rules.intake_unknown,
            needs_info_unknown: rules.needs_info_unknown,
            labels: repo.labels,
            labels_total: repo.labels_total,
            issue_types: repo.issue_types,
        });
        rows.extend(open.into_iter().map(|(i, issue)| {
            let facts = facts(now, i);
            Row {
                judged: triage::judge(&issue.record, &facts, &rules, None, now.ms()),
                tags: triage::tags(&issue.record, &facts),
                similar: Vec::new(),
                staged: (decisions.staged.iter())
                    .find(|s| s.issue == issue.id)
                    .cloned(),
                facts_at_ms: issue.fetched_at_ms,
                known: Known::Current,
                open_at_ms: issue.fetched_at_ms,
                facts,
                issue,
            }
        }));
    }
    let (lanes, on_reporter, on_reporter_unknown, snoozed) =
        triage::lanes(rows, &decisions.snoozed, now.ms());
    let sync = synced(now);
    Queue {
        lanes,
        on_reporter,
        on_reporter_unknown,
        decisions_not_shown: 0,
        snoozed,
        repos,
        unknown_repos: 0,
        synced_at_ms: sync.last_synced_at_ms,
        sync: Some(sync),
        warn_ms: config.warn_ms(),
        alert_ms: config.alert_ms(),
        window_ms: config.window_ms(),
    }
}
