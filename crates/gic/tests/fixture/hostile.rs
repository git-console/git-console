//! A cache with rows in many tables, and hostile text in each of them
//! (#1025).

use super::{Events, ratatui};

/// Fill the cache as syncs would: a PR with threads, commits, versions
/// and compares, one with failed checks, my PRs, the CI board, the
/// overlap, landings with releases, issues with their fixes.
pub fn fill(store: &Events) {
    let now = gic_core::time::now_ms();
    for answer in [
        include_str!("../../../github/tests/fixtures/pr_detail_ratatui_1997.json"),
        include_str!("../../../github/tests/fixtures/pr_detail_cli_14474.json"),
    ] {
        store.store_detail(answer);
    }
    store.store_commits(
        "ratatui/ratatui",
        1997,
        include_str!("../../../github/tests/fixtures/pr_commits_ratatui_1997.json"),
    );
    store.store_diff("ratatui/ratatui", 1997, diff(now));
    store.store_compare("ratatui/ratatui", 1997, ratatui::v2_v3(now, true));
    store.store_compare("ratatui/ratatui", 1997, ratatui::v3_group(now));
    store.store_overlap();
    store.store_board();
    store.store_mine();
    store.store_released_with_fixes(now);
    let tab = gic_core::issues::Tab::defaults().remove(0);
    store.store_issue_ships(&tab.key, now);
}

/// A diff with the text in a line of each kind and in the hunk's section.
/// `poison` leaves patches alone: a hunk needs its first characters.
fn diff(now: i64) -> gic_core::diff::PrDiff {
    let text = TEXT.replace("\r\n", "\r");
    gic_core::diff::PrDiff {
        head_oid: "1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d".into(),
        base_oid: "a".repeat(40),
        base_ref: Some("main".into()),
        files: vec![gic_core::diff::FileDiff {
            path: "src/block.rs".into(),
            previous_path: None,
            status: gic_core::diff::FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some(format!(
                "@@ -1,2 +1,2 @@ fn {text}\n // {text}\n-let a = \"{text}\";\n+let b = \"{text}\";"
            )),
            blob_oid: None,
        }],
        files_total: 1,
        fetched_at_ms: now,
        blob_oids_known: true,
    }
}

/// What a hostile text holds: a word that shows that it came through, a
/// clipboard write, a link, a CSI in both forms, a C1 line break, bidi
/// controls, zero-width characters, Tags, selectors, fillers, line ends
/// and a tall stack of marks.
pub const TEXT: &str = "HOSTILE\u{1b}]52;c;SE9TVElMRQ==\u{7}\u{1b}]8;;http://hostile.test\u{7}\
    \u{1b}[7777X\u{9b}7777X\u{85}\u{202e}\u{2066}\u{200b}\u{200d}\u{feff}\u{e0041}\u{fe0f}\u{fe0f}\
    \u{3164}\u{61c}\u{2028}\r\n\t\u{8}\u{7f}e\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}";

/// The characters of `TEXT` that no output may have as they are.
pub const BAD: &[char] = &[
    '\u{1b}',
    '\u{7}',
    '\u{8}',
    '\u{7f}',
    '\u{85}',
    '\u{9b}',
    '\r',
    '\t',
    '\u{61c}',
    '\u{200b}',
    '\u{200d}',
    '\u{202e}',
    '\u{2028}',
    '\u{2066}',
    '\u{3164}',
    '\u{feff}',
    '\u{fe0f}',
    '\u{e0041}',
];

/// Whether a text column holds no host text: object IDs, node IDs, keys,
/// cursors, times and errors as gic's own codes. A repo's full name is
/// one too: GitHub takes only ASCII letters, digits and `-_.` there. A
/// new column gets the hostile text unless it is named here. `patch` has
/// it from [`diff`].
fn is_structure(table: &str, column: &str) -> bool {
    const ENDS: &[&str] = &[
        "oid", "_id", "_key", "_head", "_at", "etag", "cursor", "error",
    ];
    const NAMES: &[&str] = &[
        "key",
        "scope",
        "full_name",
        "pr_full_name",
        "head_sha",
        "a_base",
        "b_base",
        "a_blob",
        "b_blob",
        "first_parent",
        "lease_owner",
        "host_watermark",
        "patch",
        "areas_json",
        "ci_state",
    ];
    table == "meta" || ENDS.iter().any(|e| column.ends_with(e)) || NAMES.contains(&column)
}

/// The same for the strings in a stored JSON value, by their key.
const NOT_TEXT_KEYS: &[&str] = &["kind", "state", "source", "mergeable", "color", "full_name"];

/// Put `TEXT` into each text of the cache file, after its first
/// character, so that a cut to a column keeps a part of it. Returns the
/// columns it changed.
pub fn poison(cache_file: &std::path::Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(cache_file).unwrap();
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    let names = |sql: &str| -> Vec<(String, String)> {
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let columns = names(
        "SELECT t.name, c.name FROM pragma_table_list t, pragma_table_info(t.name) c
         WHERE t.schema = 'main' AND t.type = 'table' AND t.name NOT LIKE 'sqlite_%'
           AND c.type = 'TEXT' ORDER BY 1, 2",
    );
    let mut changed = Vec::new();
    for (table, column) in columns {
        let name = format!("{table}.{column}");
        if is_structure(&table, &column) {
            continue;
        }
        let rows = if column.ends_with("_json") {
            // By value: some tables have no rowid.
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT DISTINCT \"{column}\" FROM \"{table}\" WHERE \"{column}\" IS NOT NULL"
                ))
                .unwrap();
            let values: Vec<String> = stmt
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let mut n = 0;
            for old in values {
                let mut v: serde_json::Value = serde_json::from_str(&old).unwrap();
                if poison_json(&mut v) {
                    n += conn
                        .execute(
                            &format!(
                                "UPDATE \"{table}\" SET \"{column}\" = ?1 WHERE \"{column}\" = ?2"
                            ),
                            [v.to_string(), old],
                        )
                        .unwrap();
                }
            }
            n
        } else {
            // A CHECK or a UNIQUE that refuses it keeps the row as it is.
            conn.execute(
                &format!(
                    "UPDATE OR IGNORE \"{table}\"
                     SET \"{column}\" = substr(\"{column}\", 1, 1) || ?1 || substr(\"{column}\", 2)
                     WHERE \"{column}\" <> '' AND \"{column}\" <> ?2"
                ),
                [TEXT, super::LOGIN],
            )
            .unwrap()
        };
        if rows > 0 {
            changed.push(name);
        }
    }
    changed
}

fn poison_json(v: &mut serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::String(s) if !s.is_empty() => {
            let at = s.chars().next().map_or(0, char::len_utf8);
            s.insert_str(at, TEXT);
            true
        }
        Value::Array(items) => items.iter_mut().fold(false, |any, x| poison_json(x) | any),
        Value::Object(map) => map
            .iter_mut()
            .filter(|(k, _)| !NOT_TEXT_KEYS.contains(&k.as_str()))
            .fold(false, |any, (_, x)| poison_json(x) | any),
        _ => false,
    }
}
