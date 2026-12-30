//! The issues of the world: what was reported, and the PRs that fix it.
//!
//! An issue names its fix by the PR's number only. Its state, its close,
//! the FIX column, the release and the journey all come from that PR, as
//! the lists and Landed show it, by the rules of the real cache
//! (`issues::ship_placed`). So an issue and its fix cannot disagree.
//!
//! No login here is a GitHub account (checked 2026-12-30).

use std::sync::Arc;

use super::world::{
    self, AKIRA, DAY, HOUR, JO, LENA, MAX, ME, MIN, NINA, Pr, Time, find, full, kind, landing_oid,
    pr_view, repo_id, synced, utc,
};
use crate::cache::{
    ClosedIssue, IssuePage, IssuePreview, IssueTabView, Label, RelatedRows, RepoRecord,
    StoredIssue, StoredIssueDetail, StoredRelated,
};
use crate::issues::{
    Actor, ClosedBy, Closer, Dependencies, FixPr, Fixes, IssueComment, IssueLink, IssueLinkRepo,
    IssueRecord, StateReason, SubIssues, Tab, Timeline, TimelineItem,
};
use crate::landed::Placement;
use crate::markdown::Doc;
use ngt_proto::{Host, IssueId, IssueState, PrState};

/// Two people from outside the org.
const IRIS: &str = "iris-parcelo";
const THEO: &str = "theo-quillbay";

/// One issue. Times are how long ago.
pub(super) struct Issue {
    pub repo: &'static str,
    pub number: u64,
    title: &'static str,
    pub author: &'static str,
    opened: i64,
    labels: &'static [&'static str],
    assignees: &'static [&'static str],
    /// The PR that GitHub links as its fix.
    pub fix: Option<u64>,
    /// Who closed it as not planned, and when.
    not_planned: Option<(&'static str, i64)>,
    parent: Option<u64>,
    thumbs_up: u64,
    body: &'static str,
    /// The comments, oldest first: who, when and what.
    pub said: &'static [(&'static str, i64, &'static str)],
    /// The labels and the assignees, oldest first: who set what, and when.
    pub acts: &'static [(&'static str, i64, Act)],
}

#[derive(Clone, Copy)]
pub(super) enum Act {
    Labeled(&'static str),
    Assigned(&'static str),
}

const NONE: Issue = Issue {
    repo: "",
    number: 0,
    title: "",
    author: "",
    opened: 0,
    labels: &[],
    assignees: &[],
    fix: None,
    not_planned: None,
    parent: None,
    thumbs_up: 0,
    body: "",
    said: &[],
    acts: &[],
};

use Act::{Assigned, Labeled};

/// Every issue the cache holds.
pub(super) const ISSUES: &[Issue] = &[
    // The story of #4812: its fix is open, and its CI fails.
    Issue {
        repo: "api-gateway",
        number: 4779,
        title: "Random 401s under load after the token expires",
        author: ME,
        opened: 5 * DAY,
        labels: &["bug", "auth"],
        assignees: &[MAX],
        fix: Some(4812),
        thumbs_up: 4,
        body: "## What happens\n\nSome requests get a 401 at the moment a session's token expires. A retry works.\n\n## How to see it\n\n1. Send 200 requests per second with one session.\n2. Wait until its token expires (15 minutes).\n3. One to three requests get a 401.\n\n## Expected\n\nThe gateway gets a new token once, and each request uses it.",
        said: &[
            (
                AKIRA,
                5 * DAY - 2 * HOUR,
                "The gateway's log shows two token refreshes in the same second.",
            ),
            (
                MAX,
                4 * DAY,
                "The second refresh wins. The first request then sends a token that the IdP already revoked. I will keep one refresh in flight per session.",
            ),
            (
                LENA,
                26 * HOUR,
                "The web app shows \"Sign in again\" when this happens, so people see it.",
            ),
        ],
        acts: &[
            (AKIRA, 5 * DAY - 2 * HOUR, Labeled("bug")),
            (AKIRA, 5 * DAY - 2 * HOUR, Labeled("auth")),
            (MAX, 4 * DAY, Assigned(MAX)),
        ],
        ..NONE
    },
    // The whole chain: report, fix, merge, CI on main, release.
    Issue {
        repo: "api-gateway",
        number: 4775,
        title: "Deploys send traffic before the gateway is ready",
        author: ME,
        opened: 7 * DAY,
        labels: &["bug", "deploy"],
        assignees: &[ME],
        fix: Some(4798),
        thumbs_up: 2,
        body: "Each deploy gives 502s for about 10 seconds. The load balancer asks `/healthz`, which answers before the gateway has read its keys.\n\nA second route can say when the gateway is ready for requests.",
        said: &[
            (
                LENA,
                7 * DAY - 90 * MIN,
                "Yes. The last deploy gave 212 of them. A `/healthz/ready` route is the usual way.",
            ),
            (
                ME,
                3 * DAY,
                "I will add it. The load balancer's config needs one line after the release.",
            ),
        ],
        acts: &[
            (LENA, 7 * DAY - 90 * MIN, Labeled("bug")),
            (LENA, 7 * DAY - 90 * MIN, Labeled("deploy")),
            (ME, 3 * DAY, Assigned(ME)),
        ],
        ..NONE
    },
    // Someone asked me here, and I answered.
    Issue {
        repo: "api-gateway",
        number: 4786,
        title: "Tell clients when they reach the rate limit",
        author: NINA,
        opened: 4 * DAY + 12 * HOUR,
        labels: &["api"],
        assignees: &[JO],
        fix: Some(4807),
        thumbs_up: 1,
        body: "The iOS app gets a 429 and does not know how long to wait, so it tries again at once. That makes it worse.\n\nEach answer can say how many requests are left, and when the count starts again.",
        said: &[
            (
                JO,
                4 * DAY + 3 * HOUR,
                "I will add the `ratelimit-*` headers to the public endpoints.",
            ),
            (
                NINA,
                100 * MIN,
                "@ana-oc does the console need these headers too, or only the public endpoints?",
            ),
            (
                ME,
                90 * MIN,
                "Only the public endpoints. The console has no rate limit.",
            ),
        ],
        acts: &[
            (JO, 4 * DAY + 3 * HOUR, Labeled("api")),
            (JO, 4 * DAY + 3 * HOUR, Assigned(JO)),
        ],
        ..NONE
    },
    // From outside: these two wait in Triage.
    Issue {
        repo: "api-gateway",
        number: 4814,
        title: "WebSocket upgrades fail behind the gateway",
        author: IRIS,
        opened: 26 * HOUR,
        thumbs_up: 1,
        body: "A WebSocket works when the client connects to the service directly. Through the gateway the upgrade request gets a 400.\n\nGateway: v2.13.2\n\n```\nGET /live HTTP/1.1\nConnection: keep-alive, Upgrade\nUpgrade: websocket\n```\n\nI think that the gateway reads only the first value of the `Connection` header.",
        ..NONE
    },
    Issue {
        repo: "api-gateway",
        number: 4803,
        title: "Gateway stops after a config reload",
        author: THEO,
        opened: 2 * DAY + 2 * HOUR,
        labels: &["needs-info"],
        body: "I send SIGHUP to read a new config. The gateway reads it, and then the process ends with status 0. No error shows.",
        said: &[
            (
                LENA,
                2 * DAY,
                "Which version is it, and how do you start it? Please add the last 20 lines of the log.",
            ),
            (
                THEO,
                5 * HOUR,
                "v2.13.2, from a systemd unit with `Type=simple`. The last line of the log is `config read: 14 routes`.",
            ),
        ],
        acts: &[(LENA, 2 * DAY, Labeled("needs-info"))],
        ..NONE
    },
    // Lena's, and she asked me for a part of it: my PR has its own row in
    // the queue, so the issue has none.
    Issue {
        repo: "web-app",
        number: 9902,
        title: "People lose their work when the session ends",
        author: LENA,
        opened: 4 * DAY,
        labels: &["bug", "account"],
        assignees: &[LENA],
        fix: Some(9935),
        thumbs_up: 6,
        body: "The session ends after 12 hours with no word before it. A person who writes a long form at that time loses the text.\n\nShow when the session ends, and let people stay signed in.\n\n@ana-oc can you do this in the account menu?",
        said: &[
            (
                ME,
                3 * DAY + 20 * HOUR,
                "Yes. I will show the time that is left, with a button to stay signed in.",
            ),
            // From outside: a question in Triage.
            (
                THEO,
                20 * HOUR,
                "Our team lost two long forms this week. Can we make the 12 hours longer?",
            ),
        ],
        acts: &[
            (LENA, 4 * DAY, Labeled("bug")),
            (LENA, 4 * DAY, Labeled("account")),
            (LENA, 4 * DAY, Assigned(LENA)),
        ],
        ..NONE
    },
    // A parent: one part is released, one is in review, one has no fix.
    Issue {
        repo: "web-app",
        number: 9890,
        title: "Open each settings page in less than a second",
        author: LENA,
        opened: 6 * DAY + 12 * HOUR,
        labels: &["performance"],
        assignees: &[LENA],
        thumbs_up: 3,
        body: "Settings takes 3.4 seconds to open on a phone. Most of it is code and data for pages that the person did not open.\n\n@ana-oc has the numbers from the audit log. The parts are the sub-issues.",
        said: &[(
            ME,
            6 * DAY,
            "The audit log reads all its events at once: 1.9 seconds for our largest team.",
        )],
        acts: &[
            (LENA, 6 * DAY + 12 * HOUR, Labeled("performance")),
            (LENA, 6 * DAY + 12 * HOUR, Assigned(LENA)),
        ],
        ..NONE
    },
    Issue {
        repo: "web-app",
        number: 9891,
        title: "Load only the settings page that is open",
        author: LENA,
        opened: 6 * DAY + 11 * HOUR,
        labels: &["performance"],
        assignees: &[LENA],
        fix: Some(9921),
        parent: Some(9890),
        body: "The old router loads all eight pages. The new router can load one page and its data.",
        acts: &[
            (LENA, 6 * DAY + 11 * HOUR, Labeled("performance")),
            (LENA, 6 * DAY + 11 * HOUR, Assigned(LENA)),
        ],
        ..NONE
    },
    Issue {
        repo: "web-app",
        number: 9892,
        title: "Load the billing charts when they show",
        author: LENA,
        opened: 6 * DAY + 11 * HOUR,
        labels: &["performance"],
        assignees: &[LENA],
        fix: Some(9914),
        parent: Some(9890),
        body: "The chart library is 240 KB. Load it when the first chart comes into view.",
        acts: &[
            (LENA, 6 * DAY + 11 * HOUR, Labeled("performance")),
            (LENA, 6 * DAY + 11 * HOUR, Assigned(LENA)),
        ],
        ..NONE
    },
    Issue {
        repo: "web-app",
        number: 9893,
        title: "Read the audit log page by page",
        author: LENA,
        opened: 6 * DAY + 11 * HOUR,
        labels: &["performance"],
        assignees: &[ME],
        parent: Some(9890),
        body: "The page reads every event of the team. Read the newest 50, and more when the person scrolls.",
        said: &[(
            ME,
            5 * DAY,
            "The API has no pages today. I will start with that.",
        )],
        acts: &[
            (LENA, 6 * DAY + 11 * HOUR, Labeled("performance")),
            (LENA, 6 * DAY + 11 * HOUR, Assigned(ME)),
        ],
        ..NONE
    },
    // Fixed, and in no release yet.
    Issue {
        repo: "billing",
        number: 1205,
        title: "Some invoices are one cent off in the ledger",
        author: ME,
        opened: 5 * DAY,
        labels: &["bug"],
        assignees: &[ME],
        fix: Some(1207),
        thumbs_up: 1,
        body: "We round the tax of each line, and then we round the sum again. An invoice with many lines can then be one cent off, and the month does not add up.\n\nRound the tax once, for the whole invoice.",
        said: &[(
            AKIRA,
            4 * DAY + 20 * HOUR,
            "It was 3 invoices last month. I corrected them by hand.",
        )],
        acts: &[
            (AKIRA, 4 * DAY + 20 * HOUR, Labeled("bug")),
            (ME, 4 * DAY + 2 * HOUR, Assigned(ME)),
        ],
        ..NONE
    },
    // Closed as not planned.
    Issue {
        repo: "billing",
        number: 1188,
        title: "Send invoices as Word files",
        author: ME,
        opened: 20 * DAY,
        labels: &["idea"],
        not_planned: Some((AKIRA, 12 * DAY)),
        body: "Two customers asked for invoices that they can edit.",
        said: &[(
            AKIRA,
            12 * DAY,
            "An invoice must not change after we send it. Customers can add their order number in the settings, which is what both of them needed.",
        )],
        acts: &[(AKIRA, 19 * DAY, Labeled("idea"))],
        ..NONE
    },
    Issue {
        repo: "billing",
        number: 1209,
        title: "Invoice sync stops at the first error",
        author: AKIRA,
        opened: 3 * DAY + 12 * HOUR,
        labels: &["bug"],
        assignees: &[ME],
        fix: Some(1212),
        body: "When the ledger answers one invoice with a 503, the sync stops. The invoices after it wait until the next night.",
        said: &[(
            ME,
            3 * DAY + 8 * HOUR,
            "I will try a 5xx again with a wait, and go on with the next invoice.",
        )],
        acts: &[
            (AKIRA, 3 * DAY + 12 * HOUR, Labeled("bug")),
            (AKIRA, 3 * DAY + 12 * HOUR, Assigned(ME)),
        ],
        ..NONE
    },
    Issue {
        repo: "infra",
        number: 309,
        title: "The staging database still has its first password",
        author: AKIRA,
        opened: 4 * DAY,
        labels: &["security"],
        assignees: &[ME],
        fix: Some(318),
        body: "The password of the staging database is two years old, and it is in three config files.\n\nChange it, and let AWS change it from now on.",
        acts: &[
            (AKIRA, 4 * DAY, Labeled("security")),
            (AKIRA, 4 * DAY, Assigned(ME)),
        ],
        ..NONE
    },
];

/// The colour of a label, as GitHub gives it.
fn label(name: &str) -> Label {
    let color = match name {
        "bug" => "d73a4a",
        "security" => "b60205",
        "needs-info" => "fbca04",
        "performance" => "0e8a16",
        "idea" => "a2eeef",
        "auth" => "5319e7",
        _ => "1d76db",
    };
    Label {
        name: name.into(),
        color: color.into(),
    }
}

/// The labels of a repo's issues, sorted.
pub(super) fn labels(repo: &str) -> Vec<String> {
    let mut out: Vec<String> = (ISSUES.iter())
        .filter(|i| i.repo == repo)
        .flat_map(|i| i.labels)
        .chain(&["bug", "needs-info"])
        .map(|l| (*l).to_owned())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn issue(number: u64) -> &'static Issue {
    (ISSUES.iter().find(|i| i.number == number))
        .unwrap_or_else(|| panic!("#{number} is not an issue of the world"))
}

/// The issue with this ID, when the world holds it.
pub(super) fn held(id: &IssueId) -> Option<&'static Issue> {
    (ISSUES.iter()).find(|i| id_of(i) == *id)
}

/// The issue `number` of `repo` (`owner/name`), when the world holds it.
pub fn id(repo: &str, number: u64) -> Option<IssueId> {
    (ISSUES.iter())
        .find(|i| i.number == number && full(i.repo).eq_ignore_ascii_case(repo))
        .map(id_of)
}

pub(super) fn id_of(i: &Issue) -> IssueId {
    IssueId {
        host: Host::github_com(),
        repo_db_id: repo_id(i.repo),
        number: i.number,
    }
}

fn link(i: &Issue) -> IssueLink {
    IssueLink {
        repo_db_id: repo_id(i.repo),
        full_name: full(i.repo),
        number: i.number,
    }
}

pub(super) fn actor(login: &str) -> Actor {
    Actor {
        login: login.into(),
        kind: kind(login),
    }
}

/// How a person belongs to the org, in GitHub's words.
pub(super) fn association(login: &str) -> &'static str {
    match login {
        IRIS | THEO => "NONE",
        _ => "MEMBER",
    }
}

/// When it closed, how long ago, and who closed it: with the merge of its
/// fix, or as not planned.
fn closed(i: &Issue) -> Option<(i64, &'static str, Option<&'static Pr>)> {
    let fix = i.fix.map(find).filter(|p| p.state == PrState::Merged);
    match (fix, i.not_planned) {
        (Some(p), _) => Some((p.upd, world::merger(p), Some(p))),
        (None, Some((who, ago))) => Some((ago, who, None)),
        (None, None) => None,
    }
}

/// Its last update: its newest event.
fn updated(i: &Issue) -> i64 {
    (i.said.iter().map(|s| s.1))
        .chain(i.acts.iter().map(|a| a.1))
        .chain(closed(i).map(|c| c.0))
        .fold(i.opened, i64::min)
}

/// The fix as GitHub links it, with the PR's own state.
fn fix_pr(now: Time, p: &Pr) -> FixPr {
    let merged = p.state == PrState::Merged;
    FixPr {
        node_id: format!("PR_kwDO{}", p.number),
        repo: IssueLinkRepo {
            db_id: repo_id(p.repo),
            full_name: full(p.repo),
        },
        number: p.number,
        title: Some(p.title.into()),
        state: p.state,
        is_draft: false,
        created_at_ms: now - p.opened,
        merged_at_ms: merged.then(|| now - p.upd),
        merge_oid: merged.then(|| landing_oid(p.number)),
        review_decision: Some(p.review),
        review_known: true,
        ci_state: Some(p.ci),
        ci_known: true,
        // The CI of the PR's own row, as the cache reads it (#714).
        row: Some(crate::ci::HeadCi {
            state: Some(p.ci),
            known: true,
            waiting: Some(0),
            waiting_not_known: None,
            head_at_ms: Some(now - p.pushed),
            retention: crate::ci::Retention { days: Some(90) },
        }),
        head_oid: Some(world::head(p.number)),
        author_login: Some(p.author.into()),
        author_kind: kind(p.author),
    }
}

/// An issue as the cache holds it, with its description.
pub(super) fn stored(now: Time, i: &Issue) -> StoredIssue {
    let subs: Vec<&Issue> = subs(i).collect();
    let closed = closed(i);
    let state = match closed {
        Some(_) => IssueState::Closed,
        None => IssueState::Open,
    };
    let updated_at_ms = now - updated(i);
    let fixes = Fixes {
        total: u64::from(i.fix.is_some()),
        prs: (i.fix.iter()).map(|n| fix_pr(now, find(*n))).collect(),
    };
    // Where Landed puts the merge of the fix, as the cache asks it.
    let (ship, ship_at) =
        crate::issues::ship_placed(Some(&fixes), state, closed.map(|c| now - c.0), |pr, _| {
            let landing = pr_view(now, pr.number).landing;
            match landing.as_ref().and_then(|l| l.commits.first()) {
                Some(row) => (
                    Placement::of(row.revert, &row.release),
                    Some(row.reverted_by.clone()),
                    false,
                ),
                None => (
                    Placement::Release(crate::landed::Release::Unknown),
                    None,
                    false,
                ),
            }
        });
    StoredIssue {
        id: id_of(i),
        record: IssueRecord {
            repo: RepoRecord {
                db_id: repo_id(i.repo),
                node_id: format!("R_{}", repo_id(i.repo)),
                full_name: full(i.repo),
                is_private: false,
            },
            number: i.number,
            node_id: format!("I_kwDO{}", i.number),
            title: i.title.into(),
            body: Some(i.body.into()),
            state,
            state_reason: closed.map(|(_, _, by)| match by {
                Some(_) => StateReason::Completed,
                None => StateReason::NotPlanned,
            }),
            state_reason_known: true,
            issue_type: Some(None),
            fields: Some(Default::default()),
            status: Some(None),
            author_login: Some(i.author.into()),
            author_kind: kind(i.author),
            author_association: association(i.author).into(),
            labels: i.labels.iter().map(|l| label(l)).collect(),
            labels_total: i.labels.len() as u64,
            assignees: i.assignees.iter().map(|a| actor(a)).collect(),
            assignees_total: i.assignees.len() as u64,
            comments_total: Some(i.said.len() as u64),
            thumbs_up: Some(i.thumbs_up),
            sub_issues: Some(SubIssues {
                total: subs.len() as u64,
                completed: subs.iter().filter(|s| self::closed(s).is_some()).count() as u64,
            }),
            dependencies: Some(Dependencies {
                blocked_by_open: 0,
                blocked_by_total: 0,
                blocking_open: 0,
                blocking_total: 0,
            }),
            parent: Some(i.parent.map(|n| link(issue(n)))),
            duplicate_of: Some(None),
            created_at_ms: now - i.opened,
            updated_at_ms,
            host_updated_at: utc(updated_at_ms),
            closed_at_ms: closed.map(|(ago, ..)| now - ago),
            fixes: Some(fixes),
            closer: closed.map(|(ago, who, by)| Closer {
                by: match by {
                    Some(p) => ClosedBy::Pr {
                        pr: IssueLink {
                            repo_db_id: repo_id(p.repo),
                            full_name: full(p.repo),
                            number: p.number,
                        },
                    },
                    None => ClosedBy::NoCloser,
                },
                at_ms: Some(now - ago),
                actor: Some(actor(who)),
                reason: Some(
                    match by {
                        Some(_) => StateReason::Completed,
                        None => StateReason::NotPlanned,
                    }
                    .as_str()
                    .into(),
                ),
            }),
        },
        fetched_at_ms: now.read(MIN),
        fixes_at_ms: Some(now.read(MIN)),
        moved_to: None,
        ship,
        ship_at,
        state_read: None,
    }
}

fn subs(i: &Issue) -> impl Iterator<Item = &'static Issue> {
    let number = i.number;
    ISSUES.iter().filter(move |s| s.parent == Some(number))
}

/// The detail read of an issue: every comment and event.
fn detail(now: Time, i: &Issue) -> StoredIssueDetail {
    let comments: Vec<IssueComment> = (i.said.iter().enumerate())
        .map(|(n, (who, ago, text))| IssueComment {
            node_id: comment_id(i, n),
            author_login: Some((*who).into()),
            author_kind: kind(who),
            author_association: association(who).into(),
            body: (*text).into(),
            created_at_ms: now - *ago,
            updated_at_ms: now - *ago,
            is_minimized: false,
            minimized_reason: None,
        })
        .collect();
    let mut items: Vec<TimelineItem> = (i.acts.iter())
        .map(|(who, ago, act)| {
            let (kind, subject) = match act {
                Labeled(name) => ("labeled", name),
                Assigned(login) => ("assigned", login),
            };
            TimelineItem {
                kind: kind.into(),
                at_ms: now - *ago,
                actor: Some(actor(who)),
                subject: Some((*subject).into()),
            }
        })
        .collect();
    items.extend(closed(i).map(|(ago, who, _)| TimelineItem {
        kind: "closed".into(),
        at_ms: now - ago,
        actor: Some(actor(who)),
        subject: None,
    }));
    StoredIssueDetail {
        fetched_at_ms: now.read(25_000),
        issue_updated_ms: Some(now - updated(i)),
        comments_total: comments.len() as u64,
        comments,
        older: false,
        timeline: Timeline {
            total: items.len() as u64,
            items,
        },
    }
}

pub(super) fn comment_id(i: &Issue, n: usize) -> String {
    format!("IC_kwDO{}_{}", i.number, n + 1)
}

// ---- the tabs ----

/// The default tabs, in their order, each by its own query.
pub fn tabs(now: Time) -> Vec<(Tab, IssueTabView)> {
    let since = now.ms() - 30 * DAY;
    let open = |i: &Issue| closed(i).is_none();
    let assigned = |i: &Issue| open(i) && i.assignees.contains(&ME);
    let reported =
        |i: &Issue| i.author == ME && closed(i).is_none_or(|(ago, ..)| now - ago > since);
    let mentioned = |i: &Issue| {
        let mention = format!("@{ME}");
        open(i) && (i.body.contains(&mention) || i.said.iter().any(|s| s.2.contains(&mention)))
    };
    let filters: [&dyn Fn(&Issue) -> bool; 3] = [&assigned, &reported, &mentioned];
    Tab::defaults()
        .into_iter()
        .zip(filters)
        .map(|(tab, holds)| {
            let mut rows: Vec<&Issue> = ISSUES.iter().filter(|i| holds(i)).collect();
            rows.sort_by_key(|i| updated(i));
            let view = IssueTabView {
                sync: Some(synced(now)),
                issues: rows.into_iter().map(|i| stored(now, i)).collect(),
            };
            (tab, view)
        })
        .collect()
}

/// A tab as the list reads it: the rows without their descriptions.
pub fn listed(mut view: IssueTabView) -> IssueTabView {
    for i in &mut view.issues {
        i.record.body = None;
    }
    view
}

/// What the list's preview shows of an issue.
pub fn preview(now: Time, id: &IssueId) -> Option<IssuePreview> {
    let i = held(id)?;
    let issue = stored(now, i);
    Some(IssuePreview {
        doc: Arc::new(Doc::parse(i.body)),
        reply: Some(crate::issues::first_reply(&issue.record, &detail(now, i))),
        issue,
        moved_ref: None,
    })
}

/// The issue view.
pub fn page(now: Time, id: &IssueId) -> Option<IssuePage> {
    let i = held(id)?;
    let detail = detail(now, i);
    let row = |i: &Issue| listed_row(now, i);
    let sub_issues: Vec<_> = subs(i).map(|s| (link(s), Some(row(s)))).collect();
    let parent = i.parent.map(|n| row(issue(n)));
    let issue = stored(now, i);
    let landing = IssuePage::decided_by(&issue)
        .and_then(|at| issue.record.fixes.as_ref()?.prs.get(at))
        .and_then(|pr| pr_view(now, pr.number).landing);
    Some(IssuePage {
        doc: Arc::new(Doc::parse(i.body)),
        comment_docs: (detail.comments.iter())
            .map(|c| Arc::new(Doc::parse(&c.body)))
            .collect(),
        related: Some(StoredRelated {
            fetched_at_ms: detail.fetched_at_ms,
            sub_issues: RelatedRows {
                total: sub_issues.len() as u64,
                issues: sub_issues,
            },
            blocked_by: Some(RelatedRows {
                total: 0,
                issues: Vec::new(),
            }),
        }),
        parent,
        detail: Some(detail),
        landing,
        moved_ref: None,
        intake: None,
        issue,
    })
}

fn listed_row(now: Time, i: &Issue) -> StoredIssue {
    let mut row = stored(now, i);
    row.record.body = None;
    row
}

// ---- the PRs that fix them ----

/// The issues that PR `number` closes, as the PR view's Fixes line reads
/// them.
pub fn closed_by(now: Time, number: u64) -> Vec<ClosedIssue> {
    (ISSUES.iter())
        .filter(|i| i.fix == Some(number))
        .map(|i| ClosedIssue {
            repo: full(i.repo),
            number: i.number,
            issue: Some(listed_row(now, i)),
        })
        .collect()
}

/// The same as a landing names them: `owner/name` and the number.
pub(super) fn closes(number: u64) -> Vec<(String, u64)> {
    (ISSUES.iter())
        .filter(|i| i.fix == Some(number))
        .map(|i| (full(i.repo), i.number))
        .collect()
}

/// Where an issue stands: where its fix does, as of the read of the link.
/// `None`: no PR fixes it.
pub(super) fn standing(now: Time, i: &Issue) -> Option<crate::standing::Standing> {
    let standing = pr_view(now, i.fix?).standing?;
    Some(match standing.ended() {
        true => standing,
        false => standing.resting_on(now.read(MIN), crate::standing::FIXES_OLD_MS, now.ms()),
    })
}

/// What `:next` reads for its lane of issues.
pub(super) fn next_inputs(now: Time) -> crate::next::issues::IssueInputs {
    use crate::next::issues::{IssueInputs, IssueSource};
    let mut tabs = tabs(now);
    let mut rows = |source: IssueSource| {
        let at = (tabs.iter().position(|(t, _)| t.key == source.tab().key)).expect("a default tab");
        std::mem::take(&mut tabs[at].1.issues)
    };
    let assigned = rows(IssueSource::Assigned);
    let mentioned = rows(IssueSource::Mentioned);
    let of = |id: &IssueId| held(id).expect("a row of the world");
    IssueInputs {
        syncs: (IssueSource::ALL.iter())
            .map(|s| (*s, Some(synced(now))))
            .collect(),
        details: (mentioned.iter())
            .map(|i| (i.id.clone(), detail(now, of(&i.id))))
            .collect(),
        standings: (assigned.iter().chain(&mentioned))
            .filter_map(|i| Some((i.id.clone(), standing(now, of(&i.id))?)))
            .collect(),
        assigned,
        mentioned,
    }
}
