//! Core's test build only (NEX-360): a new cache file starts as a copy
//! of one cache that this test process migrated once, with the real
//! `schema::migrate`. A migration from empty takes 86 ms of an 88 ms
//! open (each `ALTER TABLE` makes SQLite parse the whole schema again),
//! and about a thousand tests open new caches. On two threads they also
//! queue on SQLite's global memory mutex: the suite took 2.3 times as
//! long as on one thread.
//!
//! The copy gets its own owner and `cache_id` before it appears at its
//! path, so the open that follows runs as on a file the production path
//! migrated: it checks the fit and the owner, and takes the statistics.
//! `a_seeded_cache_equals_a_migrated_one` proves that both end the same.
//! A file that exists is never touched: tests that build an older or
//! broken cache still run the real upgrade and rebuild.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{Owner, connect, create_private_file, schema, write_owner};
use crate::{Error, Result};

/// Put a seeded cache at `path` unless a file is there already.
pub(super) fn new_file(path: &Path, owner: &Owner) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".seed-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let seed = PathBuf::from(name);
    let result = fill(&seed, owner).and_then(|()| {
        // A link appears whole and never replaces a file: two opens of
        // one new path get one cache, as SQLite's lock gives in production.
        match std::fs::hard_link(&seed, path) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                Err(Error::io("cannot link the seeded cache", e))
            }
            _ => Ok(()),
        }
    });
    for suffix in ["", "-wal", "-shm"] {
        let mut side = seed.as_os_str().to_owned();
        side.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(side));
    }
    result
}

/// Write the template to `seed`, then this cache's owner and a new
/// `cache_id`. The connection closes before the link: the last close
/// folds the WAL into the file.
fn fill(seed: &Path, owner: &Owner) -> Result<()> {
    // The file is 0600 before the bytes go in, as in `connect`.
    create_private_file(seed)?;
    std::fs::write(seed, template()).map_err(|e| Error::io("cannot write the seed", e))?;
    let conn = connect(seed)?;
    write_owner(&conn, owner)?;
    conn.execute(
        "UPDATE meta SET value = lower(hex(randomblob(16))) WHERE key = 'cache_id'",
        [],
    )
    .map_err(|e| Error::cache("renew the seed's cache ID", e))?;
    conn.close()
        .map_err(|(_, e)| Error::cache("close the seed", e))
}

/// The bytes of an empty file migrated through every step, once per
/// test process.
fn template() -> &'static [u8] {
    static TEMPLATE: OnceLock<Vec<u8>> = OnceLock::new();
    TEMPLATE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("gic-cache-template-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the template folder");
        let path = dir.join("cache.db");
        let mut conn = connect(&path).expect("open the template");
        schema::migrate(&mut conn).expect("migrate the template");
        conn.close().expect("close the template");
        let wal = dir.join("cache.db-wal");
        assert!(!wal.exists(), "the template's WAL stayed after the close");
        let bytes = std::fs::read(&path).expect("read the template");
        let _ = std::fs::remove_dir_all(&dir);
        bytes
    })
}

#[cfg(test)]
mod tests {
    use gic_proto::{AccountId, Host};
    use rusqlite::Connection;

    use super::super::{Cache, Rebuild, open_connection, open_file};
    use super::*;

    /// Everything a new cache holds that does not change by chance: the
    /// schema, the pragmas a file keeps, each table's rows, and `meta`
    /// but its random ID and the time of the statistics.
    fn contents(conn: &Connection) -> Vec<String> {
        let rows = |sql: &str| -> Vec<String> {
            let mut stmt = conn.prepare(sql).unwrap();
            let n = stmt.column_count();
            stmt.query_map([], |r| {
                (0..n)
                    .map(|i| {
                        r.get::<_, rusqlite::types::Value>(i)
                            .map(|v| format!("{v:?}"))
                    })
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map(|v| v.join("|"))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let mut all =
            rows("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name");
        for pragma in [
            "user_version",
            "page_size",
            "auto_vacuum",
            "journal_mode",
            "encoding",
        ] {
            all.extend(rows(&format!("SELECT '{pragma}', * FROM pragma_{pragma}")));
        }
        let tables = rows(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name <> 'meta' ORDER BY name",
        );
        for table in tables {
            let table = table.trim_start_matches("Text(\"").trim_end_matches("\")");
            let mut stored = rows(&format!("SELECT '{table}', * FROM \"{table}\""));
            stored.sort();
            all.extend(stored);
        }
        all.extend(rows(
            "SELECT * FROM meta WHERE key NOT IN ('cache_id', 'optimized_at_ms') ORDER BY key",
        ));
        all
    }

    fn cache_id(conn: &Connection) -> String {
        conn.query_row("SELECT value FROM meta WHERE key = 'cache_id'", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    #[test]
    fn a_seeded_cache_equals_a_migrated_one() {
        let root =
            std::env::temp_dir().join(format!("gic-cache-seed-equal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let owner = Owner {
            account: AccountId {
                host: Host::github_com(),
                user_db_id: 7,
            },
            login: "user7".into(),
            scopes: "repo".into(),
        };
        let path = |name: &str| {
            let p = Cache::file_path(&root.join(name), &owner.account);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            p
        };
        let migrated = open_file(&path("migrated"), &owner, Rebuild::Allowed)
            .unwrap()
            .0;
        let seeded = open_connection(&path("seeded"), &owner, Rebuild::Allowed)
            .unwrap()
            .0;
        let other = open_connection(&path("other"), &owner, Rebuild::Allowed)
            .unwrap()
            .0;
        let want = contents(&migrated);
        assert!(
            want.len() > 150,
            "{} rows: the dump read nothing",
            want.len()
        );
        assert_eq!(contents(&seeded), want);
        let ids = [cache_id(&migrated), cache_id(&seeded), cache_id(&other)];
        assert_ne!(ids[1], ids[2], "each seeded cache has its own ID");
        assert_eq!(ids[1].len(), ids[0].len());
        drop((migrated, seeded, other));
        let _ = std::fs::remove_dir_all(&root);
    }
}
