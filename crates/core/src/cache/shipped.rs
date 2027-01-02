//! Shipped's census in the cache (NEX-440): the tables of schema step 101
//! (`docs/specs/cache-schema.md` rule 101). One census is stored, whole:
//! a new read replaces it in one transaction, and a failed read changes
//! nothing.

use gic_proto::{Host, PrId, PrRef, PrState};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::read::{
    PrDetailView, PrDetailsView, PrSummary, RowFacts, census_summaries_and_details,
    landing_of_ended, pr_landing_in,
};
use super::write::{execute_cached, to_i64, upsert_repo};
use crate::shipped::{Census, CensusPr, Kind, Listed, Row, Search, Stored};
use crate::standing::{self, Facts};
use crate::{Error, Result};

fn state_str(s: PrState) -> &'static str {
    match s {
        PrState::Open => "open",
        PrState::Closed => "closed",
        PrState::Merged => "merged",
    }
}

/// Each PR once, with the searches that listed it. A merged PR stays
/// merged: a later search's old copy that says open does not undo it.
fn merged_rows(census: &Census) -> Vec<(CensusPr, Listed)> {
    let mut out: Vec<(CensusPr, Listed)> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for k in &census.kinds {
        for pr in &k.prs {
            let key = (pr.repo.db_id, pr.number);
            let i = *at.entry(key).or_insert_with(|| {
                out.push((pr.clone(), Listed::default()));
                out.len() - 1
            });
            let (row, listed) = &mut out[i];
            if row.state != PrState::Merged || pr.state == PrState::Merged {
                *row = pr.clone();
            }
            match k.kind {
                Kind::Merged => listed.merged = true,
                Kind::Closed => listed.closed = true,
                Kind::Created => listed.created = true,
                Kind::OpenBefore => listed.open_before = true,
            }
        }
    }
    out
}

/// Replace the stored census with `census`, in one transaction.
pub(super) fn record_census(conn: &mut Connection, census: &Census) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    tx.execute_batch("DELETE FROM census_prs; DELETE FROM census_searches; DELETE FROM census;")
        .map_err(|e| Error::cache("clear the census", e))?;
    tx.execute(
        "INSERT INTO census (only, days, from_ms, to_ms, read_at_ms) VALUES (1, ?1, ?2, ?3, ?4)",
        params![census.days, census.from_ms, census.to_ms, census.read_at_ms],
    )
    .map_err(|e| Error::cache("store the census", e))?;
    for k in &census.kinds {
        tx.execute(
            "INSERT INTO census_searches (kind, total, read, hidden) VALUES (?1, ?2, ?3, ?4)",
            params![
                k.kind.as_str(),
                to_i64(k.total, "census total")?,
                to_i64(k.prs.len() as u64, "census rows")?,
                to_i64(k.hidden, "hidden rows")?
            ],
        )
        .map_err(|e| Error::cache("store a census search", e))?;
    }
    for (pr, listed) in merged_rows(census) {
        upsert_repo(&tx, &pr.repo, census.read_at_ms)?;
        execute_cached(
            &tx,
            "INSERT INTO census_prs (repo_db_id, number, node_id, url, state, is_draft,
               created_at_ms, merged_at_ms, closed_at_ms, head_ref, base_ref, merge_oid,
               labels_json, in_merged, in_closed, in_created, in_open_before, labels_whole)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                     ?17, ?18)",
            params![
                to_i64(pr.repo.db_id, "repo ID")?,
                to_i64(pr.number, "PR number")?,
                pr.node_id,
                pr.url,
                state_str(pr.state),
                pr.is_draft,
                pr.created_at_ms,
                pr.merged_at_ms,
                pr.closed_at_ms,
                pr.head_ref,
                pr.base_ref,
                pr.merge_oid,
                serde_json::to_string(&pr.labels).expect("names serialize"),
                listed.merged,
                listed.closed,
                listed.created,
                listed.open_before,
                pr.labels_whole
            ],
        )
        .map_err(|e| Error::cache(format!("store census PR {}", pr.number), e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))
}

/// The stored census, each row with where it stands as of `now_ms`, in
/// one read transaction. `None`: no census was stored.
pub(super) fn census(conn: &Connection, host: &Host, now_ms: i64) -> Result<Option<Stored>> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin read", e))?;
    let head: Option<(u32, i64, i64, i64)> = tx
        .query_row(
            "SELECT days, from_ms, to_ms, read_at_ms FROM census WHERE only = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read the census", e))?;
    let Some((days, from_ms, to_ms, read_at_ms)) = head else {
        return Ok(None);
    };
    let searches = tx
        .prepare("SELECT kind, total, read, hidden FROM census_searches")
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read the census searches", e))?
        .into_iter()
        .map(|(kind, total, read, hidden)| {
            let n = |v: i64| u64::try_from(v).map_err(|_| corrupt("census count"));
            Ok(Search {
                kind: Kind::parse(&kind).ok_or_else(|| corrupt("census search"))?,
                total: n(total)?,
                read: n(read)?,
                hidden: n(hidden)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The token's scopes, empty when GitHub named none (which kind of
    // token that is, is not known): what the searches could see.
    let scopes: String = tx
        .query_row("SELECT value FROM meta WHERE key = 'scopes'", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| Error::cache("read the token scopes", e))?
        .unwrap_or_default();
    let mut rows = Vec::new();
    // One statement for the stored PRs, and what the landings share
    // (reverts, releases, runs) read once, for the whole census (NEX-440:
    // a statement per row took about 100 ms for 1,300 rows).
    let mut stored = census_summaries_and_details(&tx, host)?;
    let mut facts = RowFacts::default();
    for raw in raw_rows(&tx)? {
        let (pr, listed) = raw?;
        let id = PrId {
            host: host.clone(),
            repo_db_id: pr.repo.db_id,
            number: pr.number,
        };
        let held = stored.remove(&(pr.repo.db_id, pr.number));
        // The title of the row gic holds, whatever its state.
        let title = held.as_ref().map(|(s, _)| s.title.clone());
        // Only the row that the standing rests on (`standing_of`).
        let open_row = (held.as_ref())
            .filter(|(s, _)| pr.state == PrState::Open && s.state == PrState::Open)
            .map(|(s, _)| Box::new(s.clone()));
        let (standing, release_unknown) = standing_of(
            host,
            &pr,
            held,
            (read_at_ms, now_ms),
            (&tx, &id, &mut facts),
        )?;
        rows.push(Row {
            id,
            pr,
            listed,
            standing,
            release_unknown,
            title,
            open_row,
        });
    }
    tx.commit().map_err(|e| Error::cache("end read", e))?;
    Ok(Some(Stored {
        days,
        from_ms,
        to_ms,
        read_at_ms,
        scopes,
        searches,
        rows,
    }))
}

fn corrupt(what: &str) -> Error {
    Error::Internal(format!("the cache holds an invalid {what}"))
}

type RawRow = Result<(CensusPr, Listed)>;

fn raw_rows(tx: &Connection) -> Result<Vec<RawRow>> {
    let mut q = tx
        .prepare(
            "SELECT c.repo_db_id, r.node_id, r.full_name, r.is_private, c.number, c.node_id, c.url,
                    c.state, c.is_draft, c.created_at_ms, c.merged_at_ms, c.closed_at_ms,
                    c.head_ref, c.base_ref, c.merge_oid, c.labels_json,
                    c.in_merged, c.in_closed, c.in_created, c.in_open_before, c.labels_whole
             FROM census_prs c JOIN repos r ON r.repo_db_id = c.repo_db_id
             ORDER BY c.created_at_ms DESC, c.repo_db_id, c.number",
        )
        .map_err(|e| Error::cache("read census PRs", e))?;
    let rows = q
        .query_map([], |r| {
            let state: String = r.get(7)?;
            let labels: String = r.get(15)?;
            let db_id: i64 = r.get(0)?;
            let number: i64 = r.get(4)?;
            Ok((
                db_id,
                number,
                state,
                labels,
                CensusPr {
                    repo: crate::cache::RepoRecord {
                        db_id: 0,
                        node_id: r.get(1)?,
                        full_name: r.get(2)?,
                        is_private: r.get(3)?,
                    },
                    number: 0,
                    node_id: r.get(5)?,
                    url: r.get(6)?,
                    state: PrState::Open,
                    is_draft: r.get(8)?,
                    created_at_ms: r.get(9)?,
                    merged_at_ms: r.get(10)?,
                    closed_at_ms: r.get(11)?,
                    head_ref: r.get(12)?,
                    base_ref: r.get(13)?,
                    merge_oid: r.get(14)?,
                    labels: Vec::new(),
                    labels_whole: r.get(20)?,
                },
                Listed {
                    merged: r.get(16)?,
                    closed: r.get(17)?,
                    created: r.get(18)?,
                    open_before: r.get(19)?,
                },
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| Error::cache("read census PRs", e))?;
    Ok(rows
        .into_iter()
        .map(|(db_id, number, state, labels, mut pr, listed)| {
            pr.repo.db_id = u64::try_from(db_id).map_err(|_| corrupt("repo ID"))?;
            pr.number = u64::try_from(number).map_err(|_| corrupt("PR number"))?;
            pr.state = match state.as_str() {
                "open" => PrState::Open,
                "closed" => PrState::Closed,
                "merged" => PrState::Merged,
                _ => return Err(corrupt("census state")),
            };
            pr.labels = serde_json::from_str(&labels).map_err(|_| corrupt("census labels"))?;
            Ok((pr, listed))
        })
        .collect())
}

/// Where a census PR stands. A merged PR: from its landing (Landed's
/// facts for a repo in my world; for another repo not known, with why).
/// An open PR: from its stored row and detail, when gic holds them. A PR
/// closed without a merge: `closed`, from its state.
/// With it, whether the merged PR's landing leaves its release not known
/// (`shipped::release_unknown`).
fn standing_of(
    host: &Host,
    pr: &CensusPr,
    stored: Option<(PrSummary, Option<PrDetailView>)>,
    (read_at_ms, now_ms): (i64, i64),
    (tx, id, facts): (&Connection, &PrId, &mut RowFacts<'_>),
) -> Result<(Option<standing::Standing>, bool)> {
    // A stored row of another state is older than the census: it does
    // not speak for the PR.
    let stored = stored.filter(|(s, _)| s.state == pr.state);
    match pr.state {
        // Closed without a merge: its stage is its state (review of #854).
        // With no stored detail the close time is the census's.
        PrState::Closed => {
            let (summary, detail) = match stored {
                Some(s) => s,
                None => (summary_of(host, pr, read_at_ms), None),
            };
            // A push can have landed it: its standing goes on. It stays in
            // the count of `closed`, as in GitHub's search.
            let landing = landing_of_ended(pr.state, pr_landing_in(tx, id, None, facts)?);
            let mut s = standing::of(&Facts {
                summary: &summary,
                detail: detail.as_ref(),
                landing: landing.as_ref(),
                merged_at_ms: None,
                now_ms,
            });
            if s.stage == standing::Stage::Closed && s.since_ms.is_none() {
                s.since_ms = pr.closed_at_ms;
            }
            Ok((Some(s), false))
        }
        PrState::Open => Ok((
            stored.map(|(summary, detail)| {
                standing::of(&Facts {
                    summary: &summary,
                    detail: detail.as_ref(),
                    landing: None,
                    merged_at_ms: None,
                    now_ms,
                })
            }),
            false,
        )),
        PrState::Merged => {
            let landing = pr_landing_in(tx, id, pr.merge_oid.as_deref(), facts)?;
            let census_only = stored.is_none();
            let (summary, detail) = match stored {
                Some(s) => s,
                None => (summary_of(host, pr, read_at_ms), None),
            };
            let mut s = standing::of(&Facts {
                summary: &summary,
                detail: detail.as_ref(),
                landing: Some(&landing),
                merged_at_ms: pr.merged_at_ms,
                now_ms,
            });
            // With no stored detail the standing has no merge time: the
            // census's own `mergedAt` is when it came to a stage that
            // starts at the merge. A release starts later, and off track
            // `since_ms` is the off fact's.
            if census_only
                && s.since_ms.is_none()
                && !matches!(s.track, standing::Track::Off(_))
                && matches!(
                    s.stage,
                    standing::Stage::MainCi
                        | standing::Stage::Unreleased
                        | standing::Stage::Landed
                        | standing::Stage::MergedElsewhere
                )
            {
                s.since_ms = pr.merged_at_ms;
            }
            Ok((Some(s), crate::shipped::release_unknown(&landing)))
        }
    }
}

/// The facts the census read gave, as a stored row would hold them, for
/// `standing::of`. Every fact the census does not read is "not known"
/// (a decision gic cannot read, CI not known, nothing read for a head):
/// the standing of a merged PR reads only its state, base and landing.
fn summary_of(host: &Host, pr: &CensusPr, read_at_ms: i64) -> PrSummary {
    PrSummary {
        id: PrId {
            host: host.clone(),
            repo_db_id: pr.repo.db_id,
            number: pr.number,
        },
        pr_ref: PrRef {
            host: host.clone(),
            full_name: pr.repo.full_name.clone(),
            number: pr.number,
        },
        title: String::new(),
        author_login: None,
        author_kind: gic_proto::AuthorKind::Unknown,
        author_association: None,
        state: pr.state,
        is_draft: pr.is_draft,
        labels: Vec::new(),
        labels_whole: false,
        comments_count: 0,
        created_at_ms: pr.created_at_ms,
        updated_at_ms: pr.created_at_ms,
        fetched_at_ms: read_at_ms,
        details: Some(PrDetailsView {
            review_decision: None,
            review_known: false,
            ci_state: None,
            ci_known: false,
            ci_at_ms: read_at_ms,
            waiting: None,
            waiting_not_known: None,
            runs: None,
            head_at_ms: None,
            retention: crate::ci::Retention::default(),
            head_sha: None,
            base_ref: pr.base_ref.clone(),
            head_ref: None,
            fetched_at_ms: read_at_ms,
            my_review: None,
            stack: None,
            read_by_viewer: None,
            opinions: None,
            size: None,
            mergeable: None,
            areas: None,
            asked_at_ms: None,
            since: None,
            links: None,
            auto_merge: None,
        }),
        seen_ms: None,
    }
}
