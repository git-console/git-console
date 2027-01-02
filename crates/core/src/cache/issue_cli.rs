//! Cache reads for `gic issue list|show|status` and the issue writes
//! (NEX-425). The tables are those of rule 74 (`issues.rs`).

use rusqlite::{OptionalExtension, params};

use super::Cache;
use crate::{Error, Result};

impl Cache {
    /// The stored issue `owner/name#number`, by a name the repo has or had
    /// (any case); `None`: not in the cache.
    pub async fn find_issue(
        &self,
        full_name: String,
        number: u64,
    ) -> Result<Option<gic_proto::IssueId>> {
        let host = self.account.host.clone();
        self.read(move |conn| {
            let number = i64::try_from(number).map_err(|_| Error::Usage("no such issue".into()))?;
            let repo: Option<i64> = conn
                .query_row(
                    "SELECT i.repo_db_id FROM issues i
                     JOIN repos r ON r.repo_db_id = i.repo_db_id
                     JOIN repo_names n ON n.repo_db_id = i.repo_db_id
                     WHERE n.full_name = ?1 COLLATE NOCASE AND i.number = ?2
                     ORDER BY r.full_name = ?1 COLLATE NOCASE DESC, n.last_seen_ms DESC
                     LIMIT 1",
                    params![full_name, number],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| Error::cache("find an issue", e))?;
            Ok(repo.map(|repo| gic_proto::IssueId {
                host,
                repo_db_id: repo.unsigned_abs(),
                number: number.unsigned_abs(),
            }))
        })
        .await
    }
}
