//! `gic doctor --verify` (NEX-92): compare a sample of the cache with what
//! the host says now. Sections heal on every sync; stores that grow step by
//! step (PR rows between syncs, landed commits) are never read again, so
//! drift there would stay. The report holds counts and field names only,
//! never host text, so it can go into a bug report.
//!
//! A value that differs is drift only when the host says the thing did not
//! change since gic stored it: a PR with the same `updatedAt`. A PR that
//! changed since counts apart, as "changed since". CI can change without
//! `updatedAt`, as can native stack membership, so neither is compared.

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use crate::Result;
use crate::cache::{PrRecord, PrSummary};
use crate::landed::PrLink;
use crate::provider::Provider;
use crate::session::Section;

/// PRs the check reads at most: 1 GraphQL point.
pub const PR_SAMPLE: usize = 20;
/// Landed commits the check reads at most.
pub const LANDED_SAMPLE: usize = 20;

/// What the cache holds for the check, read without changing it.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    /// The PRs fetched most recently, with their node IDs.
    pub prs: Vec<(String, PrSummary)>,
    /// The first section's members, when it was ever synced.
    pub section: Option<SectionSample>,
    pub landed: Vec<LandedSample>,
}

#[derive(Debug, Clone)]
pub struct SectionSample {
    pub key: String,
    /// Start of the last successful sync.
    pub synced_at_ms: i64,
    /// Node ID and `updatedAt` of each member.
    pub members: Vec<(String, i64)>,
}

/// One landed commit with a known PR link.
#[derive(Debug, Clone)]
pub struct LandedSample {
    pub repo_node_id: String,
    pub branch: String,
    pub oid: String,
    pub link: PrLink,
    /// When its landing event happened: the merged PRs are read back to
    /// the oldest one, as the sync reads them.
    pub landed_at_ms: i64,
}

/// The result, per part of the sample.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Verify {
    pub prs: PrDrift,
    /// `None`: the first section was never synced.
    pub section: Option<SectionDrift>,
    pub landed: LandedDrift,
}

impl Verify {
    /// Rows that differ from the host with no change on the host.
    pub fn drift(&self) -> u64 {
        self.prs.drifted
            + self.section.as_ref().map_or(0, |s| s.missing + s.extra)
            + self.landed.drifted
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PrDrift {
    pub checked: u64,
    /// PRs the host changed after gic stored them: not drift.
    pub changed_since: u64,
    /// PRs the host no longer returns (deleted, or out of the token's reach).
    pub gone: u64,
    /// PRs with at least one field that differs.
    pub drifted: u64,
    /// How many PRs differ in each field.
    pub fields: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SectionDrift {
    pub section: String,
    /// The walk was complete and stable, so its members were compared.
    pub compared: bool,
    /// On the host, unchanged since the last sync, but not in the cache.
    pub missing: u64,
    /// In the cache, unchanged since the last sync, but not on the host.
    pub extra: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LandedDrift {
    pub checked: u64,
    /// Commits whose PR the host now names differently, by the sync's
    /// rule: a merged PR whose merge commit it is, else the host's
    /// association (NEX-368).
    pub drifted: u64,
}

/// Compare the stored PRs with the live ones.
pub fn compare_prs(stored: &[(String, PrSummary)], live: &[PrRecord]) -> PrDrift {
    let mut out = PrDrift {
        checked: stored.len() as u64,
        ..PrDrift::default()
    };
    for (node_id, s) in stored {
        let Some(l) = live.iter().find(|l| l.node_id == *node_id) else {
            out.gone += 1;
            continue;
        };
        if l.updated_at_ms != s.updated_at_ms {
            out.changed_since += 1;
            continue;
        }
        let differs = pr_fields_that_differ(s, l);
        if !differs.is_empty() {
            out.drifted += 1;
        }
        for field in differs {
            *out.fields.entry(field.to_owned()).or_default() += 1;
        }
    }
    out
}

/// The fields of one PR that differ. Details are compared only where both
/// sides know them: "not asked" is not "none".
fn pr_fields_that_differ(s: &PrSummary, l: &PrRecord) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut check = |name, same: bool| {
        if !same {
            out.push(name);
        }
    };
    check("title", s.title == l.title);
    check("state", s.state == l.state);
    check("is_draft", s.is_draft == l.is_draft);
    // Labels not read whole say nothing about a difference (#931).
    if s.labels_whole && l.labels_whole {
        check("labels", s.labels == l.labels);
    }
    check("comments", s.comments_count == l.comments_count);
    check("author", s.author_login == l.author_login);
    if let (Some(sd), Some(ld)) = (&s.details, &l.details) {
        check("head", sd.head_sha == ld.head_sha);
        if sd.review_known && ld.review_known {
            check("review", sd.review_decision == ld.review_decision);
        }
        if let (Some(a), Some(b)) = (&sd.base_ref, &ld.base_ref) {
            check("base", a == b);
        }
        // NEX-170: only when both know it.
        if let (Some(a), Some(b)) = (&sd.head_ref, &ld.head_ref) {
            check("head branch", a == b);
        }
        // NEX-151: only when both know it.
        if let (Some(a), Some(Some(b))) = (&sd.opinions, &ld.opinions) {
            check("opinions", a == b);
        }
        // Stack membership can change without moving updatedAt, as CI can.
        // A difference alone is no evidence of cache drift.
        // NEX-160: only when both know it for the same head. `mergeable`
        // is left out: GitHub computes it again after each base push.
        if let (Some(a), Some(Some(b))) = (&sd.size, &ld.size)
            && sd.head_sha == ld.head_sha
        {
            check("size", a == b);
        }
    }
    out
}

/// Compare a section's members with a complete, stable walk of it.
/// `refetched`: the live rows of members the walk did not list.
pub fn compare_section(
    sample: &SectionSample,
    walk: &[PrRecord],
    complete: bool,
    refetched: &[PrRecord],
) -> SectionDrift {
    let mut out = SectionDrift {
        section: sample.key.clone(),
        compared: complete,
        ..SectionDrift::default()
    };
    if !complete {
        return out;
    }
    let members: HashSet<&str> = sample.members.iter().map(|(id, _)| id.as_str()).collect();
    let listed: HashSet<&str> = walk.iter().map(|p| p.node_id.as_str()).collect();
    // Listed now, not changed since the last sync, yet not stored.
    out.missing = walk
        .iter()
        .filter(|p| !members.contains(p.node_id.as_str()) && p.updated_at_ms <= sample.synced_at_ms)
        .count() as u64;
    // Stored, not listed, and not changed since the last sync.
    out.extra = sample
        .members
        .iter()
        .filter(|(id, _)| !listed.contains(id.as_str()))
        .filter(|(id, _)| {
            refetched
                .iter()
                .find(|p| p.node_id == *id)
                .is_some_and(|p| p.updated_at_ms <= sample.synced_at_ms)
        })
        .count() as u64;
    out
}

/// Compare stored PR links of landed commits with the host's.
pub fn compare_landed(stored: &[LandedSample], live: &[(String, PrLink)]) -> LandedDrift {
    let mut out = LandedDrift::default();
    for s in stored {
        let Some((_, l)) = live.iter().find(|(oid, _)| *oid == s.oid) else {
            continue;
        };
        if *l == PrLink::Unknown {
            continue;
        }
        out.checked += 1;
        if *l != s.link {
            out.drifted += 1;
        }
    }
    out
}

/// Read the sample's live side and compare. About 3 GraphQL points, one
/// search walk of the first section, and for each repo of the landed
/// sample the PRs merged since its oldest landing (1 point per 50).
pub async fn check<P: Provider>(
    provider: &P,
    sample: &Sample,
    section: &Section,
) -> Result<Verify> {
    let ids: Vec<String> = sample.prs.iter().map(|(id, _)| id.clone()).collect();
    let live = provider.prs_by_id(&ids).await?;
    let prs = compare_prs(&sample.prs, &live);

    let section = match &sample.section {
        None => None,
        Some(s) => {
            let found = provider.search_prs(&section.search_query()).await?;
            let listed: HashSet<&str> = found.prs.iter().map(|p| p.node_id.as_str()).collect();
            let unlisted: Vec<String> = s
                .members
                .iter()
                .map(|(id, _)| id.clone())
                .filter(|id| !listed.contains(id.as_str()))
                .take(100)
                .collect();
            let refetched = if found.complete && !unlisted.is_empty() {
                provider.prs_by_id(&unlisted).await?
            } else {
                Vec::new()
            };
            Some(compare_section(s, &found.prs, found.complete, &refetched))
        }
    };

    let mut landed = LandedDrift::default();
    let mut by_repo: BTreeMap<(&str, &str), Vec<&LandedSample>> = BTreeMap::new();
    for l in &sample.landed {
        by_repo
            .entry((l.repo_node_id.as_str(), l.branch.as_str()))
            .or_default()
            .push(l);
    }
    for ((repo, branch), rows) in by_repo {
        let oids: Vec<&str> = rows.iter().map(|r| r.oid.as_str()).collect();
        let Some(oldest) = rows.iter().map(|r| r.landed_at_ms).min() else {
            continue;
        };
        // The sync's own rule (NEX-368): the host's association alone
        // misses a squash merge GitHub links to no PR.
        let live: Vec<(String, PrLink)> =
            crate::landed::links_since(provider, repo, branch, &oids, oldest)
                .await?
                .into_iter()
                .map(|(oid, (link, _))| (oid, link))
                .collect();
        let stored: Vec<LandedSample> = rows.into_iter().cloned().collect();
        let part = compare_landed(&stored, &live);
        landed.checked += part.checked;
        landed.drifted += part.drifted;
    }
    Ok(Verify {
        prs,
        section,
        landed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{Label, PrDetailsView, RepoRecord};
    use gic_proto::{Host, PrId, PrRef, PrState};

    fn stored(n: u64, updated: i64) -> (String, PrSummary) {
        let s = PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 7,
                number: n,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "org/app".into(),
                number: n,
            },
            title: format!("PR {n}"),
            author_login: Some("a".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![Label {
                name: "bug".into(),
                color: "d73a4a".into(),
            }],
            labels_whole: true,
            comments_count: 2,
            created_at_ms: 1,
            updated_at_ms: updated,
            fetched_at_ms: updated,
            details: None,
            seen_ms: None,
        };
        (format!("PR_{n}"), s)
    }

    fn live(n: u64, updated: i64) -> PrRecord {
        let (_, s) = stored(n, updated);
        PrRecord {
            repo: RepoRecord {
                db_id: 7,
                node_id: "R_7".into(),
                full_name: "org/app".into(),
                is_private: false,
            },
            number: n,
            node_id: format!("PR_{n}"),
            title: s.title,
            body: String::new(),
            body_known: true,
            labels_known: true,
            author_login: s.author_login,
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: s.state,
            is_draft: s.is_draft,
            labels: s.labels,
            labels_whole: s.labels_whole,
            comments_count: s.comments_count,
            created_at_ms: 1,
            updated_at_ms: updated,
            host_updated_at: String::new(),
            details: None,
        }
    }

    /// Drift is a difference with no change on the host; a PR that
    /// changed since counts apart; one the host no longer has is gone.
    #[test]
    fn only_unchanged_prs_count_as_drift() {
        let stored = vec![stored(1, 10), stored(2, 10), stored(3, 10), stored(4, 10)];
        let mut same_time_other_label = live(1, 10);
        same_time_other_label.labels.clear();
        let mut changed = live(2, 20);
        changed.title = "renamed".into();
        let r = compare_prs(&stored, &[same_time_other_label, changed, live(3, 10)]);
        assert_eq!(
            r,
            PrDrift {
                checked: 4,
                changed_since: 1,
                gone: 1,
                drifted: 1,
                fields: [("labels".to_owned(), 1)].into(),
            }
        );
    }

    /// #931: labels not known whole on either side say nothing about a
    /// difference. Labels whole on both sides still do.
    #[test]
    fn labels_not_whole_are_not_drift() {
        let (id, s) = stored(1, 10);
        let mut l = live(1, 10);
        l.labels.clear();
        let differs = |s: &PrSummary, l: &PrRecord| {
            compare_prs(&[(id.clone(), s.clone())], std::slice::from_ref(l)).drifted
        };
        assert_eq!(differs(&s, &l), 1, "both whole: a real difference");
        l.labels_whole = false;
        assert_eq!(differs(&s, &l), 0, "the live list is cut");
        let mut cut = s.clone();
        cut.labels_whole = false;
        l.labels_whole = true;
        assert_eq!(differs(&cut, &l), 0, "the stored list is cut");
    }

    /// Compare known details only when updatedAt can establish their version.
    #[test]
    fn unknown_details_are_not_drift() {
        let (id, mut s) = stored(1, 10);
        s.details = Some(PrDetailsView {
            runs: None,
            stack: None,
            read_by_viewer: None,
            review_decision: None,
            review_known: false,
            ci_state: None,
            ci_known: false,
            ci_at_ms: 0,
            waiting: None,
            waiting_not_known: None,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: None,
            retention: crate::ci::Retention::default(),
            head_sha: Some("a".repeat(40)),
            base_ref: None,
            head_ref: None,
            fetched_at_ms: 10,
            my_review: None,
            opinions: None,
            size: None,
            mergeable: None,
            areas: None,
            auto_merge: None,
        });
        let mut l = live(1, 10);
        l.details = Some(crate::cache::PrDetails {
            stack: Some(None),
            read_by_viewer: None,
            review_decision: Some(gic_proto::ReviewDecision::Approved),
            review_known: true,
            ci_state: None,
            ci_known: false,
            head_at_ms: None,
            head_sha: Some("a".repeat(40)),
            base_ref: Some("main".into()),
            head_ref: None,
            my_review: None,
            opinions: None,
            size: None,
            mergeable: None,
            auto_merge: None,
        });
        let r = compare_prs(&[(id.clone(), s.clone())], std::slice::from_ref(&l));
        assert_eq!(
            r.drifted, 0,
            "review, base, stack unknown on one side: {r:?}"
        );
        // A stack can change without changing the PR updatedAt.
        s.details.as_mut().unwrap().stack = Some(Some(crate::stack::Place {
            number: 9,
            size: 2,
            position: 1,
            base_ref: "main".into(),
        }));
        let r = compare_prs(&[(id.clone(), s.clone())], std::slice::from_ref(&l));
        assert_eq!(r.drifted, 0, "a stack change is not proof of cache drift");
        s.details.as_mut().unwrap().stack = None;
        l.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
        let r = compare_prs(&[(id, s)], &[l]);
        assert_eq!(r.fields, [("head".to_owned(), 1)].into());
    }

    #[test]
    fn a_section_counts_only_rows_that_did_not_change_since_its_sync() {
        let sample = SectionSample {
            key: "s".into(),
            synced_at_ms: 100,
            members: vec![
                ("PR_1".into(), 50),
                ("PR_2".into(), 50),
                ("PR_3".into(), 50),
            ],
        };
        // PR 4 is listed, old, and not stored: missing. PR 5 is new.
        // PR 2 is stored, not listed, and unchanged: extra. PR 3 changed.
        let walk = [live(1, 50), live(4, 60), live(5, 150)];
        let refetched = [live(2, 50), live(3, 120)];
        let r = compare_section(&sample, &walk, true, &refetched);
        assert_eq!((r.missing, r.extra, r.compared), (1, 1, true));
        let r = compare_section(&sample, &walk, false, &refetched);
        assert_eq!((r.missing, r.extra, r.compared), (0, 0, false));
    }

    #[test]
    fn landed_links_compare_where_the_host_knows() {
        let row = |oid: &str, link| LandedSample {
            repo_node_id: "R".into(),
            branch: "main".into(),
            oid: oid.into(),
            link,
            landed_at_ms: 0,
        };
        let stored = [
            row("a", PrLink::Pr(1)),
            row("b", PrLink::None),
            row("c", PrLink::Pr(3)),
        ];
        let live = [
            ("a".to_owned(), PrLink::Pr(1)),
            ("b".to_owned(), PrLink::Pr(2)),
            ("c".to_owned(), PrLink::Unknown),
        ];
        assert_eq!(
            compare_landed(&stored, &live),
            LandedDrift {
                checked: 2,
                drifted: 1
            }
        );
    }
}
