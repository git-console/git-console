//! The facts of one PR or issue agree on every view that shows them. Each
//! test asks the demo as the front-end does, and reads only its answers.

use std::collections::{BTreeMap, BTreeSet};

use ngt_proto::{IssueId, IssueState, PrState};

use super::*;
use crate::cache::{IssuePage, IssueTabView, PrView, StoredIssue};
use crate::grammar::IssueTarget;
use crate::issues::{Ship, Tab};
use crate::landed::{LandedRow, Release};

fn gateway() -> String {
    world::full("api-gateway")
}

fn full_ref(repo: &str, number: u64) -> PrTarget {
    PrTarget::Ref {
        host: None,
        full_name: repo.to_owned(),
        number,
    }
}

fn view(demo: &mut Demo, id: &PrId) -> PrView {
    match held(demo, Command::Open(id.clone()), THEN) {
        Update::Pr(view) => *view,
        other => panic!("{other:?}"),
    }
}

fn found(demo: &mut Demo, repo: &str, number: u64) -> PrView {
    let Update::Found { pr, .. } = held(demo, Command::Find(full_ref(repo, number)), THEN) else {
        panic!("{repo}#{number} is not found");
    };
    view(demo, &pr.id)
}

/// Each open PR of the lists, once, as its own view shows it.
fn open_prs(demo: &mut Demo) -> Vec<PrView> {
    let ids: BTreeMap<u64, PrId> = (listed(demo, THEN).into_iter())
        .map(|(id, _)| (id.number, id))
        .collect();
    assert_eq!(ids.len(), 11);
    ids.values().map(|id| view(demo, id)).collect()
}

fn details(pr: &PrView) -> &crate::cache::PrDetailsView {
    pr.summary.details.as_ref().expect("its details")
}

fn landings(demo: &mut Demo) -> Vec<LandedRow> {
    let command = Command::Landed {
        filter: Default::default(),
        pinned: None,
    };
    match held(demo, command, THEN) {
        Update::Landed(feed) => feed.rows,
        other => panic!("{other:?}"),
    }
}

fn overlap_map(demo: &mut Demo) -> crate::overlap::Map {
    match held(demo, Command::Overlap(None), THEN) {
        Update::Overlap(map) => (*map).clone(),
        other => panic!("{other:?}"),
    }
}

/// The three default tabs of the issues view, and each tab's size.
fn issue_tabs(demo: &mut Demo) -> (Vec<Arc<IssueTabView>>, Vec<usize>) {
    let mut sizes = Vec::new();
    let tabs = (0..Tab::defaults().len())
        .map(|tab| {
            let answer = demo.answer(Command::IssueTab { tab, sync: false }, THEN);
            assert!(answer.held, "issue tab {tab}");
            let [
                Update::IssueTab { key, view },
                Update::IssueTabSizes(of),
                ..,
            ] = &answer.updates[..]
            else {
                panic!("{:?}", answer.updates);
            };
            assert_eq!(*key, Tab::defaults()[tab].key);
            sizes = (of.iter())
                .map(|s| s.rows_of.iter().map(|r| r.n).sum())
                .collect();
            view.clone()
        })
        .collect();
    (tabs, sizes)
}

/// The Triage tab's queue, as each tab of the view gets it.
fn triage(demo: &mut Demo, tab: usize) -> Arc<crate::triage::Queue> {
    let updates = updates(demo, Command::IssueTab { tab, sync: false }, THEN);
    (updates.into_iter())
        .find_map(|u| match u {
            Update::TriageQueue(q) => Some(q),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no Triage queue with tab {tab}"))
}

fn issue_page(demo: &mut Demo, target: IssueTarget) -> IssuePage {
    let command = Command::OpenIssue {
        target,
        refresh: false,
    };
    match held(demo, command, THEN) {
        Update::IssuePage {
            page: Some(page), ..
        } => (*page).clone(),
        other => panic!("{other:?}"),
    }
}

/// Every issue that a tab lists, Triage too, and their sub-issues and
/// parents.
fn all_issues(demo: &mut Demo) -> BTreeMap<u64, IssuePage> {
    let mut ids: Vec<IssueId> = (issue_tabs(demo).0.iter())
        .flat_map(|t| t.issues.iter().map(|i| i.id.clone()))
        .collect();
    let queue = triage(demo, Tab::defaults().len());
    ids.extend((queue.lanes.iter()).flat_map(|(_, rows)| rows.iter().map(|r| r.issue.id.clone())));
    let mut pages = BTreeMap::new();
    while let Some(id) = ids.pop() {
        if pages.contains_key(&id.number) {
            continue;
        }
        let page = issue_page(demo, IssueTarget::Id(id.clone()));
        let related = page.related.as_ref().unwrap();
        ids.extend((related.sub_issues.issues.iter()).map(|(_, i)| i.as_ref().unwrap().id.clone()));
        ids.extend(page.parent.iter().map(|p| p.id.clone()));
        pages.insert(id.number, page);
    }
    pages
}

/// What a visitor opens from any row of the list is there: the diff with
/// its colours, each commit's diff, and the PRs that share its files. And
/// each says the same size: the row, the diff, the files and the commits.
#[test]
fn a_pr_has_one_size_on_every_view() {
    let mut demo = Demo::film(THEN);
    for pr in open_prs(&mut demo) {
        let (id, n) = (pr.summary.id.clone(), pr.summary.id.number);
        let row = details(&pr).size.expect("a size");
        let of_row = (row.additions, row.deletions, row.changed_files);
        let Update::Diff { diff, .. } = held(&mut demo, Command::OpenDiff(id.clone()), THEN) else {
            panic!("no diff of #{n}");
        };
        let files = &diff.diff.files;
        let sum = |of: fn(&crate::diff::FileDiff) -> u64| files.iter().map(of).sum::<u64>();
        assert_eq!(
            (
                sum(|f| f.additions),
                sum(|f| f.deletions),
                files.len() as u64
            ),
            of_row,
            "#{n}: the diff and the row"
        );
        assert_eq!(Some(&diff.diff.head_oid), details(&pr).head_sha.as_ref());
        // Each count is the count of its patch.
        for f in files {
            let hunks = crate::diff::parse_patch(f.patch.as_ref().unwrap()).unwrap();
            assert!(!hunks.is_empty(), "#{n} {}", f.path);
            let count = |mark: char| {
                (f.patch.as_ref().unwrap().lines())
                    .filter(|l| l.starts_with(mark))
                    .count() as u64
            };
            assert_eq!((f.additions, f.deletions), (count('+'), count('-')));
        }
        let list = pr.files.as_ref().expect("its files");
        let paths = |files: Vec<(&String, u64, u64)>| -> BTreeSet<(String, u64, u64)> {
            (files.into_iter())
                .map(|(p, a, d)| (p.clone(), a, d))
                .collect()
        };
        let in_diff = paths((files.iter().map(|f| (&f.path, f.additions, f.deletions))).collect());
        assert_eq!(
            in_diff,
            paths(
                (list
                    .files
                    .iter()
                    .map(|f| (&f.path, f.additions, f.deletions)))
                .collect()
            ),
            "#{n}: the diff and the files"
        );
        // Its commits together touch the files of its diff.
        let xray = Command::Xray {
            id: id.clone(),
            refresh: false,
        };
        let Update::Xray { stored, .. } = held(&mut demo, xray, THEN) else {
            panic!("no commits of #{n}");
        };
        let commits = &stored.commits.as_ref().unwrap().commits;
        assert!(!commits.is_empty());
        let touched: BTreeSet<&String> = (commits.iter())
            .flat_map(|c| stored.files[&c.oid].files.iter().map(|f| &f.path))
            .collect();
        assert_eq!(
            touched,
            in_diff.iter().map(|(p, ..)| p).collect(),
            "#{n}: the commits and the diff"
        );
        for c in commits {
            let ask = Command::CommitDiff {
                id: id.clone(),
                oid: Some(c.oid.clone()),
            };
            held(&mut demo, ask, THEN);
        }
        let colour = Command::Colour {
            id,
            paths: files.iter().map(|f| f.path.clone()).collect(),
            ahead: vec![],
        };
        held(&mut demo, colour, THEN);
    }
}

/// Two open PRs that change one file say so on both sides, and the map
/// has them in one group.
#[test]
fn prs_that_share_a_file_say_so_on_both_sides() {
    let mut demo = Demo::film(THEN);
    let prs = open_prs(&mut demo);
    let paths = |pr: &PrView| -> BTreeSet<String> {
        let files = pr.files.as_ref().expect("its files");
        files.files.iter().map(|f| f.path.clone()).collect()
    };
    let mut pairs = BTreeSet::new();
    for pr in &prs {
        let n = pr.summary.id.number;
        let others: Vec<&PrView> = (prs.iter())
            .filter(|o| {
                o.summary.pr_ref.full_name == pr.summary.pr_ref.full_name
                    && o.summary.id.number != n
            })
            .collect();
        let shared: BTreeMap<u64, BTreeSet<String>> = (others.iter())
            .map(|o| (o.summary.id.number, &paths(pr) & &paths(o)))
            .filter(|(_, shared)| !shared.is_empty())
            .collect();
        let said = pr.overlap.as_ref().expect("its overlap");
        assert_eq!((said.compared, said.not_known), (others.len(), 0), "#{n}");
        let with: BTreeMap<u64, BTreeSet<String>> = (said.with.iter())
            .map(|(o, paths)| (o.id.number, paths.iter().cloned().collect()))
            .collect();
        assert_eq!(with, shared, "#{n}");
        pairs.extend(shared.into_keys().map(|o| (n.min(o), n.max(o))));
    }
    assert!(pairs.contains(&(4812, 4815)), "{pairs:?}");
    let map = overlap_map(&mut demo);
    assert_eq!((map.prs, map.not_known.len()), (prs.len(), 0));
    let in_map: BTreeSet<(u64, u64)> = (map.groups.iter())
        .flat_map(|g| {
            let n: Vec<u64> = g.prs.iter().map(|m| m.pr.id.number).collect();
            (n.iter())
                .flat_map(|a| n.iter().map(|b| (*a, *b)))
                .filter(|(a, b)| a < b)
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(in_map, pairs);
}

/// A PR is in the merge queue on each view, or on none: its queue entry,
/// the last event of its journey, and where it stands.
#[test]
fn a_pr_is_in_the_merge_queue_everywhere_or_nowhere() {
    use crate::life::ItemKind;
    use crate::standing::Stage;
    let mut demo = Demo::film(THEN);
    let followed = (demo.start().into_iter())
        .find_map(|u| match u {
            Update::Followed(view) => Some(view),
            _ => None,
        })
        .expect("what is followed");
    let mut queued = Vec::new();
    for pr in open_prs(&mut demo) {
        let n = pr.summary.id.number;
        let detail = pr.detail.as_ref().unwrap();
        let entry = detail.merge.as_ref().unwrap().queue.is_some();
        let journey = detail.life.as_ref().unwrap().journey.as_ref().unwrap();
        let last = (journey.items.iter().rev())
            .find(|i| matches!(i.kind, ItemKind::Queued | ItemKind::Unqueued { .. }));
        let event = last.is_some_and(|i| i.kind == ItemKind::Queued);
        let stage = pr.standing.as_ref().unwrap().stage == Stage::Queue;
        assert_eq!((entry, stage), (event, event), "#{n}");
        if let Some(row) = followed.rows.iter().find(|r| r.number() == n) {
            assert_eq!(row.standing, pr.standing, "#{n}");
        }
        // GitHub updates a PR when it goes in the queue.
        if let Some(at) = last {
            assert!(pr.summary.updated_at_ms >= at.at_ms, "#{n}");
            assert!(detail.pr_updated_at_ms >= Some(at.at_ms), "#{n}");
            queued.push(n);
        }
    }
    assert_eq!(queued, [318]);
}

/// A PR that has commits since my review shows them, and never waits for
/// them: the answer comes with the view, and `i` opens the diff.
#[test]
fn what_is_new_since_my_review_is_there() {
    let mut demo = Demo::film(THEN);
    let mut moved = Vec::new();
    for pr in open_prs(&mut demo) {
        let n = pr.summary.id.number;
        let Some(mine) = details(&pr).my_review.clone().flatten() else {
            continue;
        };
        if Some(&mine.commit_oid) == details(&pr).head_sha.as_ref() {
            assert_eq!(pr.since_review, None, "#{n}");
            continue;
        }
        let since = (pr.since_review.clone()).unwrap_or_else(|| panic!("#{n} still waits"));
        assert_eq!(since.reviewed.commit_oid, mine.commit_oid);
        assert_eq!(Some(&since.head_oid), details(&pr).head_sha.as_ref());
        assert!(!since.files.is_empty() && since.files_complete, "#{n}");
        let ask = Command::SinceDiff {
            id: pr.summary.id.clone(),
            from: mine.commit_oid,
            to: since.head_oid,
        };
        held(&mut demo, ask, THEN);
        moved.push(n);
    }
    assert_eq!(moved, [1204, 4812]);
}

/// The log of an open PR's failing check is there, opens at its error,
/// and names a test in a file that the PR changes.
#[test]
fn a_failing_check_has_the_log_of_a_test_the_pr_breaks() {
    let mut demo = Demo::film(THEN);
    let mut read = 0;
    for pr in open_prs(&mut demo) {
        for c in &pr.detail.as_ref().unwrap().checks {
            if c.conclusion.as_deref() != Some("FAILURE") {
                continue;
            }
            let job_id = c.key.strip_prefix("run:").unwrap().parse().unwrap();
            let ask = Command::JobLog {
                repo: pr.summary.pr_ref.full_name.clone(),
                job_id,
            };
            let Update::JobLog { log, .. } = held(&mut demo, ask, THEN) else {
                panic!("no log of {}", c.name);
            };
            let first = log.first_error.expect("an error to open at");
            let near: Vec<&str> = (log.rows[first..].iter())
                .take(6)
                .map(|r| r.text.as_str())
                .collect();
            let files = &pr.files.as_ref().expect("its files").files;
            assert!(
                files
                    .iter()
                    .any(|f| near.iter().any(|l| l.contains(&f.path))),
                "no file of #{}: {near:#?}",
                pr.summary.id.number
            );
            read += 1;
        }
    }
    assert_eq!(read, 1);
}

/// An issue and its fix are one story: the state, the merge, the release,
/// the landing, the PR's own Fixes line and its description.
#[test]
fn an_issue_and_its_fix_agree() {
    let mut demo = Demo::film(THEN);
    let landed = landings(&mut demo);
    let mut told = BTreeMap::new();
    let issues = all_issues(&mut demo);
    for (n, page) in &issues {
        let r = &page.issue.record;
        let fixes = &r.fixes.as_ref().unwrap().prs;
        assert_eq!(r.closed_at_ms.is_some(), r.state == IssueState::Closed);
        let Some(fix) = fixes.first() else {
            assert_eq!(page.issue.ship, Ship::NoFix, "#{n}");
            told.insert(*n, "no fix");
            continue;
        };
        let pr = found(&mut demo, &fix.repo.full_name, fix.number);
        assert_eq!(fix.title.as_deref(), Some(pr.summary.title.as_str()));
        assert_eq!(fix.state, pr.summary.state, "#{n}");
        assert_eq!(fix.ci_now(THEN), details(&pr).ci(THEN), "#{n}");
        assert!(r.created_at_ms < fix.created_at_ms, "#{n} is after its fix");
        assert!(
            pr.body.contains(&format!("Fixes #{n}.")),
            "#{}'s description does not name #{n}",
            fix.number
        );
        // What the PR says of the issue.
        let answer = demo.answer(Command::Open(pr.summary.id.clone()), THEN);
        let closes = (answer.updates.iter())
            .find_map(|u| match u {
                Update::PrFixes { issues, .. } => Some(issues.clone()),
                _ => None,
            })
            .expect("the Fixes line");
        let named = (closes.iter()).find(|c| c.number == *n && c.repo == r.repo.full_name);
        let named = named.and_then(|c| c.issue.as_ref()).expect("the issue");
        assert_eq!(
            (named.record.state, &named.ship),
            (r.state, &page.issue.ship)
        );
        // It closed with the merge, and ships with it.
        let row = (landed.iter())
            .find(|l| l.repo == fix.repo.full_name && l.pr == PrLink::Pr(fix.number));
        assert_eq!(row.is_some(), fix.state == PrState::Merged, "#{n}");
        let Some(row) = row else {
            assert_eq!(
                (r.state, &page.issue.ship),
                (IssueState::Open, &Ship::NotMerged)
            );
            told.insert(*n, "open");
            continue;
        };
        assert_eq!(r.closed_at_ms, Some(row.landed_at_ms), "#{n}");
        assert_eq!(fix.merged_at_ms, r.closed_at_ms, "#{n}");
        assert_eq!(fix.merge_oid.as_ref(), Some(&row.oid));
        assert!(row.closes.contains(&(r.repo.full_name.clone(), *n)));
        let shipped = match (&page.issue.ship, &row.release) {
            (Ship::In { release, .. }, Release::Tag { name, .. }) if release == name => "released",
            (Ship::NotReleased, Release::NotYet) => "not released",
            other => panic!("#{n}: {other:?}"),
        };
        told.insert(*n, shipped);
    }
    // The stories the demo tells.
    assert_eq!((told[&4775], told[&1205]), ("released", "not released"));
    assert_eq!((told[&4779], told[&9893]), ("open", "no fix"));
    assert_eq!(told[&1188], "no fix");
    assert_eq!(
        issues[&1188].issue.record.state_reason,
        Some(crate::issues::StateReason::NotPlanned)
    );
    // No landing closes an issue that the world does not hold.
    for (repo, number) in landed.iter().flat_map(|l| &l.closes) {
        let target = IssueTarget::Ref {
            host: None,
            full_name: repo.clone(),
            number: *number,
        };
        assert_eq!(issue_page(&mut demo, target).issue.record.number, *number);
    }
}

/// The issues view: a tab counts the rows it lists, each row opens and
/// has a preview, and a sub-issue and its parent name each other.
#[test]
fn an_issue_tab_counts_its_rows_and_each_row_opens() {
    let mut demo = Demo::film(THEN);
    let (tabs, sizes) = issue_tabs(&mut demo);
    // Triage's count is its queue's, which comes with every tab.
    let queue = triage(&mut demo, tabs.len());
    assert!((0..tabs.len()).all(|tab| triage(&mut demo, tab) == queue));
    let rows: Vec<usize> = tabs.iter().map(|t| t.issues.len()).collect();
    assert_eq!(rows, sizes[..tabs.len()]);
    assert!(rows.iter().all(|n| *n >= 2), "{rows:?}");
    // A search with `is:open` or a name lists no other issue.
    let opens = |i: &StoredIssue| i.record.state == IssueState::Open;
    let me = |i: &StoredIssue| i.record.assignees.iter().any(|a| a.login == world::ME);
    assert!(tabs[0].issues.iter().all(|i| opens(i) && me(i)));
    assert!((tabs[1].issues.iter()).all(|i| i.record.author_login.as_deref() == Some(world::ME)));
    for row in tabs.iter().flat_map(|t| &t.issues) {
        let n = row.record.number;
        held(&mut demo, Command::IssuePreview(row.id.clone()), THEN);
        let page = issue_page(&mut demo, IssueTarget::Id(row.id.clone()));
        assert_eq!(page.issue.record.title, row.record.title);
        let detail = page.detail.as_ref().unwrap();
        assert_eq!(
            row.record.comments_total,
            Some(detail.comments.len() as u64)
        );
        // GitHub updates an issue at each comment and event.
        let newest = (detail.comments.iter().map(|c| c.created_at_ms))
            .chain(detail.timeline.items.iter().map(|i| i.at_ms))
            .chain([row.record.created_at_ms])
            .max();
        assert_eq!(Some(row.record.updated_at_ms), newest, "#{n}");
        assert_eq!(page.comment_docs.len(), detail.comments.len());
    }
    for (n, page) in all_issues(&mut demo) {
        let subs = &page.related.as_ref().unwrap().sub_issues.issues;
        let count = page.issue.record.sub_issues.as_ref().unwrap();
        let done = (subs.iter())
            .filter(|(_, i)| !opens(i.as_ref().unwrap()))
            .count() as u64;
        assert_eq!((count.total, count.completed), (subs.len() as u64, done));
        for (link, _) in subs {
            let target = IssueTarget::Ref {
                host: None,
                full_name: link.full_name.clone(),
                number: link.number,
            };
            let sub = issue_page(&mut demo, target);
            assert_eq!(sub.parent.map(|p| p.record.number), Some(n));
        }
    }
}

/// Every PR of the world, as its own view shows it: the open ones, what
/// landed, and what `:search` finds.
fn all_prs(demo: &mut Demo) -> Vec<PrView> {
    let mut refs: BTreeSet<(String, u64)> = (landings(demo).into_iter())
        .filter_map(|l| match l.pr {
            PrLink::Pr(n) => Some((l.repo, n)),
            _ => None,
        })
        .collect();
    let search = Command::Search {
        seq: 1,
        query: "lock".into(),
    };
    let Update::Searched { found: hits, .. } = held(demo, search, THEN) else {
        panic!("no hits");
    };
    refs.extend((hits.hits.iter()).map(|h| (h.pr.pr_ref.full_name.clone(), h.pr.id.number)));
    refs.extend((listed(demo, THEN).into_iter()).map(|(id, r)| (r.full_name, id.number)));
    (refs.iter())
        .map(|(repo, n)| found(demo, repo, *n))
        .collect()
}

/// When each issue and PR of each repo opened, by its number.
fn opened(prs: &[PrView], issues: &BTreeMap<u64, IssuePage>) -> BTreeMap<(String, u64), i64> {
    let prs = (prs.iter()).map(|p| {
        let s = &p.summary;
        ((s.pr_ref.full_name.clone(), s.id.number), s.created_at_ms)
    });
    let issues = (issues.values()).map(|p| {
        let r = &p.issue.record;
        ((r.repo.full_name.clone(), r.number), r.created_at_ms)
    });
    prs.chain(issues).collect()
}

/// A repo gives its issues and its PRs one row of numbers, in the order of
/// opening.
#[test]
fn a_later_number_opened_later() {
    let mut demo = Demo::film(THEN);
    let (prs, issues) = (all_prs(&mut demo), all_issues(&mut demo));
    let opened = opened(&prs, &issues);
    assert_eq!(opened.len(), prs.len() + issues.len());
    assert_eq!((prs.len(), issues.len()), (25, 14));
    let all: Vec<_> = opened.iter().collect();
    let wrong: Vec<_> = (all.windows(2))
        .filter(|w| w[0].0.0 == w[1].0.0 && w[0].1 > w[1].1)
        .map(|w| (&w[0].0.0, w[0].0.1, w[1].0.1))
        .collect();
    assert_eq!(wrong, [], "the first opened after the second");
}

/// The numbers that `text` names as `#4812`.
fn named(text: &str) -> Vec<u64> {
    (text.split('#').skip(1))
        .filter_map(|t| {
            let end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
            t[..end].parse().ok()
        })
        .collect()
}

/// Nobody can name an issue or a PR before it has its number: not in a
/// description, a comment, a commit's headline or its code.
#[test]
fn no_text_names_a_number_that_came_later() {
    let mut demo = Demo::film(THEN);
    let (prs, issues) = (all_prs(&mut demo), all_issues(&mut demo));
    let opened = opened(&prs, &issues);
    // Where, when and what.
    let mut texts: Vec<(String, String, i64, String)> = Vec::new();
    for page in issues.values() {
        let r = &page.issue.record;
        let mut said = |what: &str, at, text: &str| {
            let place = format!("{what} of #{}", r.number);
            texts.push((r.repo.full_name.clone(), place, at, text.to_owned()));
        };
        said("the text", r.created_at_ms, r.body.as_deref().unwrap());
        for c in &page.detail.as_ref().unwrap().comments {
            said("a comment", c.created_at_ms, &c.body);
        }
    }
    for pr in &prs {
        let (id, s) = (&pr.summary.id, &pr.summary);
        let mut said = |what: &str, at, text: &str| {
            let place = format!("{what} of #{}", id.number);
            texts.push((s.pr_ref.full_name.clone(), place, at, text.to_owned()));
        };
        said("the text", s.created_at_ms, &pr.body);
        let detail = pr.detail.as_ref().unwrap();
        for c in &detail.conversation.as_ref().unwrap().comments {
            said("a comment", c.created_at_ms, &c.body);
        }
        for c in detail.threads.iter().flat_map(|t| &t.comments) {
            said("a review comment", c.created_at_ms, &c.body);
        }
        if s.state != PrState::Open {
            continue;
        }
        let xray = Command::Xray {
            id: id.clone(),
            refresh: false,
        };
        let Update::Xray { stored, .. } = held(&mut demo, xray, THEN) else {
            panic!("no commits of #{}", id.number);
        };
        for c in &stored.commits.as_ref().unwrap().commits {
            let at = c.authored_at_ms.unwrap();
            said("a commit", at, &c.headline);
            for f in &stored.files[&c.oid].files {
                let code = f.patch.as_deref().unwrap().lines();
                let new: Vec<&str> = code.filter(|l| l.starts_with('+')).collect();
                said("a commit", at, &new.join("\n"));
            }
        }
    }
    let mut names = 0;
    let mut wrong = Vec::new();
    for (repo, place, at, text) in &texts {
        for n in named(text) {
            names += 1;
            match opened.get(&(repo.clone(), n)) {
                Some(open) if open <= at => {}
                Some(_) => wrong.push(format!("{place} names #{n} before it opened")),
                None => wrong.push(format!("{place} names #{n}, which {repo} does not have")),
            }
        }
    }
    assert!(names > 8, "{names}");
    assert_eq!(wrong, Vec::<String>::new());
}

/// A PR that says it has tests or docs changes such a file. #4812 has its
/// own tasks, and three of the four are done.
#[test]
fn a_ticked_task_has_its_file() {
    use crate::files::{Area, area_of};
    let mut demo = Demo::film(THEN);
    let mut ticks = 0;
    let mut wrong = Vec::new();
    for pr in all_prs(&mut demo) {
        let n = pr.summary.id.number;
        for (task, area) in [("- [x] Tests", Area::Tests), ("- [x] Docs", Area::Docs)] {
            if !pr.body.lines().any(|l| l == task) {
                continue;
            }
            ticks += 1;
            let files = pr.files.iter().flat_map(|f| &f.files);
            if !files.into_iter().any(|f| area_of(&f.path) == area) {
                wrong.push((n, task));
            }
        }
        if n == 4812 {
            let done = pr.body.matches("- [x] ").count();
            assert_eq!((done, pr.body.matches("- [ ] ").count()), (3, 1));
        }
    }
    assert!(ticks > 0);
    assert_eq!(wrong, []);
}

/// The unit tests in a patch of `path`: each with the mark of its line.
fn unit_tests(path: &str, patch: &str) -> Vec<(String, char)> {
    let Some(module) = (path.strip_prefix("src/")).and_then(|p| p.strip_suffix(".rs")) else {
        return Vec::new();
    };
    let lines: Vec<&str> = patch.lines().collect();
    (lines.iter().enumerate())
        .filter_map(|(i, l)| {
            let name = l[1..].trim_start().trim_start_matches("async ");
            let name = name.strip_prefix("fn ")?.split('(').next()?;
            // Its attribute is above it, in the same version of the file.
            let mark = l.chars().next().unwrap();
            let mut above = lines[..i].iter().rev();
            let above = above.find(|a| a.starts_with(' ') || a.starts_with(mark))?;
            let name = format!("{}::tests::{name}", module.replace('/', "::"));
            (above[1..].trim() == "#[test]").then_some((name, mark))
        })
        .collect()
}

/// A failed job's log is of its commit: it runs each unit test that the
/// commit has, and none that came later or went before, and it builds the
/// crates of its lock file.
#[test]
fn a_log_has_the_tests_and_the_crates_of_its_commit() {
    let mut demo = Demo::film(THEN);
    let landed: Vec<LandedRow> = (landings(&mut demo).into_iter())
        .filter(|l| l.repo == gateway())
        .collect();
    let mut diffs = BTreeMap::new();
    for pr in all_prs(&mut demo) {
        if pr.summary.pr_ref.full_name != gateway() || pr.files.is_none() {
            continue;
        }
        let id = pr.summary.id.clone();
        let Update::Diff { diff, .. } = held(&mut demo, Command::OpenDiff(id.clone()), THEN) else {
            panic!("no diff of #{}", id.number);
        };
        diffs.insert(id.number, diff);
    }
    // Each log: its PR, when its main was the tip, and its job.
    let mut jobs: Vec<(u64, i64, u64)> = Vec::new();
    for l in landed.iter().filter(|l| l.ci == crate::landed::Ci::Fail) {
        let PrLink::Pr(n) = l.pr else {
            panic!("{l:?}");
        };
        let runs = Command::LandingRuns {
            repo: l.repo.clone(),
            oid: l.oid.clone(),
        };
        let Update::LandingRuns(runs) = held(&mut demo, runs, THEN) else {
            panic!("no runs of #{n}");
        };
        let failed = runs.jobs.iter().flat_map(|r| &r.failed);
        jobs.extend(failed.map(|j| (n, l.landed_at_ms, j.id)));
    }
    let red = found(&mut demo, &gateway(), 4812);
    let base = &diffs[&4812].diff.base_oid;
    let base = (landed.iter().find(|l| l.oid == *base)).expect("its base landed");
    for c in &red.detail.as_ref().unwrap().checks {
        if c.conclusion.as_deref() == Some("FAILURE") {
            let job = c.key.strip_prefix("run:").unwrap().parse().unwrap();
            jobs.push((4812, base.landed_at_ms, job));
        }
    }
    assert_eq!(jobs.len(), 4);
    let mut wrong = Vec::new();
    for (of, main_ms, job_id) in jobs {
        let ask = Command::JobLog {
            repo: gateway(),
            job_id,
        };
        let Update::JobLog { log, .. } = held(&mut demo, ask, THEN) else {
            panic!("no log of #{of}");
        };
        let lines: Vec<&str> = log.rows.iter().map(|r| r.text.trim()).collect();
        for (n, diff) in &diffs {
            let merged = landed.iter().find(|l| l.pr == PrLink::Pr(*n));
            let has = *n == of || merged.is_some_and(|l| l.landed_at_ms <= main_ms);
            for f in &diff.diff.files {
                let patch = f.patch.as_deref().unwrap();
                for (test, mark) in unit_tests(&f.path, patch) {
                    let there = mark == ' ' || (mark == '+') == has;
                    let run = format!("test {test} ... ");
                    if lines.iter().any(|l| l.starts_with(&run)) != there {
                        wrong.push(format!("the log of #{of}: {test}, there: {there}"));
                    }
                }
                if f.path != "Cargo.lock" {
                    continue;
                }
                let mut name = "";
                for l in patch.lines() {
                    if let Some((_, of)) = l.split_once("@@ name = ") {
                        name = of.trim_matches('"');
                    }
                    let gone = if has { "-version = " } else { "+version = " };
                    if let Some(v) = l.strip_prefix(gone) {
                        let built = format!("Compiling {name} v{}", v.trim_matches('"'));
                        if lines.contains(&built.as_str()) {
                            wrong.push(format!("the log of #{of}: {built}"));
                        }
                    }
                    let held = if has { "+version = " } else { "-version = " };
                    if let Some(v) = l.strip_prefix(held) {
                        let built = format!("Compiling {name} v{}", v.trim_matches('"'));
                        if !lines.contains(&built.as_str()) {
                            wrong.push(format!("the log of #{of} has no {built}"));
                        }
                    }
                }
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// The queue shows each piece of work once: no issue of YOUR ISSUES has a
/// fix with its own row there. A second row pushes the last lane off a
/// screen of 35 rows.
#[test]
fn the_queue_lists_no_work_twice() {
    let mut demo = Demo::film(THEN);
    let next = updates(&mut demo, Command::Next { sync: false }, THEN);
    let shown = (next.into_iter())
        .find_map(|u| match u {
            Update::Next { shown, .. } => Some(shown),
            _ => None,
        })
        .expect("the queue");
    let prs: BTreeSet<(&str, u64)> = (shown.queue.rows.iter().chain(&shown.snoozed))
        .map(|r| (r.pr.pr_ref.full_name.as_str(), r.pr.id.number))
        .collect();
    let twice: Vec<(u64, u64)> = (shown.queue.issues.iter())
        .chain(&shown.snoozed_issues)
        .flat_map(|row| {
            let r = &row.issue.record;
            let fixes = &r.fixes.as_ref().expect("its fixes").prs;
            fixes.iter().map(move |fix| (r.number, fix))
        })
        .filter(|(_, fix)| prs.contains(&(fix.repo.full_name.as_str(), fix.number)))
        .map(|(n, fix)| (n, fix.number))
        .collect();
    assert_eq!(twice, [], "an issue and the PR that fixes it");
    // A lane without a row is a fact here, not a read that is missing.
    assert_eq!(shown.queue.issue_unknown, Default::default());
}

/// A scope on one repo (`S`) leaves the rows of the others out of each
/// view that reads under it, and says how many, as the real session does.
#[test]
fn a_scope_holds_on_every_view_that_reads_under_it() {
    let mut demo = Demo::film(THEN);
    let scope = crate::scope::Scope::parse(None, &format!("repo:{}", gateway())).unwrap();
    let read = |demo: &mut Demo| {
        let landed = Command::Landed {
            filter: Default::default(),
            pinned: None,
        };
        let activity = Command::Activity {
            filter: Default::default(),
            pinned: None,
        };
        let search = Command::Search {
            seq: 1,
            query: "lock".into(),
        };
        let mut repos: Vec<(&str, BTreeSet<String>)> = Vec::new();
        let Update::Landed(feed) = held(demo, landed, THEN) else {
            panic!("no landed feed");
        };
        repos.push(("landed", feed.rows.into_iter().map(|r| r.repo).collect()));
        let Update::Activity(feed) = held(demo, activity, THEN) else {
            panic!("no activity feed");
        };
        repos.push(("activity", feed.rows.into_iter().map(|r| r.repo).collect()));
        let Update::CiBoard(board) = held(demo, Command::CiBoard, THEN) else {
            panic!("no board");
        };
        let branches = board.red.iter().chain(&board.retried);
        repos.push(("red", branches.map(|b| b.tip.repo.clone()).collect()));
        let Update::Searched { found, .. } = held(demo, search, THEN) else {
            panic!("no hits");
        };
        let hits = (found.hits.iter().map(|h| h.pr.pr_ref.full_name.clone()))
            .chain(found.commits.iter().map(|c| c.repo.clone()));
        repos.push(("search", hits.collect()));
        let map = overlap_map(demo);
        repos.push(("overlap", map.groups.into_iter().map(|g| g.repo).collect()));
        (
            repos,
            found.total + found.commits_total,
            found.outside + found.commits_outside,
        )
    };
    let (all, hits, outside) = read(&mut demo);
    assert!(all[0].1.len() > 1 && all[1].1.len() > 1 && all[3].1.len() > 1);
    assert_eq!(outside, 0);
    demo.answer(Command::Scope(Some(scope.saved())), THEN);
    let (scoped, in_scope, hidden) = read(&mut demo);
    for (view, repos) in scoped {
        assert_eq!(repos, BTreeSet::from([gateway()]), "{view}");
    }
    assert!(hidden > 0);
    assert_eq!(in_scope + hidden, hits);
    demo.answer(Command::Scope(None), THEN);
    assert_eq!(read(&mut demo).0, all);
}

/// `*` on an issue follows it for this run: it stands where its fix does.
#[test]
fn an_issue_is_followed_for_the_run() {
    use crate::follows::{How, Key};
    let mut demo = Demo::film(THEN);
    let id = issue_page(
        &mut demo,
        IssueTarget::Ref {
            host: None,
            full_name: gateway(),
            number: 4779,
        },
    )
    .issue
    .id;
    let fix = found(&mut demo, &gateway(), 4812);
    let key = Key::Issue(id);
    let follow = |demo: &mut Demo| {
        let answer = demo.answer(Command::Follow { key: key.clone() }, THEN);
        let [Update::FollowChanged { how, .. }, Update::Followed(view)] = &answer.updates[..]
        else {
            panic!("{:?}", answer.updates);
        };
        let row = (view.rows.iter()).find(|r| r.number() == 4779).cloned();
        (*how, row)
    };
    let (how, row) = follow(&mut demo);
    let row = row.expect("a row of Following");
    // Its words come from the fix's own row, as the fix's do.
    assert_eq!(row.fix_row.as_deref(), Some(&fix.summary));
    let standing = row.standing.expect("a fix");
    assert_eq!(how, Some(How::Follow));
    let of_fix = fix.standing.unwrap();
    assert_eq!(
        (standing.stage, standing.track),
        (of_fix.stage, of_fix.track)
    );
    assert_eq!(follow(&mut demo), (None, None));
}

/// The Triage tab: a decision is kept for this run and can be taken back,
/// and nothing is sent.
#[test]
fn a_triage_decision_is_kept_and_never_sent() {
    let mut demo = Demo::film(THEN);
    let queue = |updates: &[Update]| {
        (updates.iter())
            .find_map(|u| match u {
                Update::TriageQueue(q) => Some(q.clone()),
                _ => None,
            })
            .expect("the queue")
    };
    let tab = Command::IssueTab {
        tab: Tab::defaults().len(),
        sync: false,
    };
    let answer = demo.answer(tab.clone(), THEN);
    assert!(answer.held);
    let shown = queue(&answer.updates);
    let rows: Vec<_> = shown.lanes.iter().flat_map(|(_, rows)| rows).collect();
    assert!((2..=6).contains(&rows.len()), "{}", rows.len());
    assert!(rows.iter().all(|r| r.staged.is_none()));
    let row = rows[0].clone();
    let stage = crate::triage::Stage {
        id: row.issue.id.clone(),
        seen_updated: row.issue.record.host_updated_at.clone(),
        writes: vec![crate::triage::Write::AddLabels {
            names: vec!["bug".into()],
        }],
        leaves: vec![],
    };
    let staged = updates(&mut demo, Command::TriageStage { items: vec![stage] }, THEN);
    let of_row = |q: &crate::triage::Queue| {
        (q.lanes.iter().flat_map(|(_, rows)| rows))
            .find(|r| r.issue.id == row.issue.id)
            .and_then(|r| r.staged.clone())
    };
    let now = of_row(&queue(&staged)).expect("the decision");
    assert_eq!(
        of_row(&queue(&updates(&mut demo, tab.clone(), THEN))),
        Some(now)
    );
    let send = demo.answer(Command::TriagePrepare { only: None }, THEN);
    assert!(!send.held);
    assert!(matches!(&send.updates[..], [Update::TriageRefused(m)] if m == NO_WRITE));
    let items = vec![(row.issue.id.clone(), None)];
    let back = updates(&mut demo, Command::TriageUnstage { items }, THEN);
    assert_eq!(of_row(&queue(&back)), None);
}
