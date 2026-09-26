# ngt records (schema 1)

Field names only grow. Times are UTC milliseconds (`*_ms`). Host text is
cleaned of control, bidi and invisible characters and listed in
`meta.untrusted_fields`.

## `ngt activity`

| Record | Fields |
|---|---|
| `meta` | `schema`, `command`, `account`, `read_at_ms`, `repos`, `failing_repos`, `synced_at_ms` (the stalest repo's last sync; `null` if one never synced), `complete_since_ms` (the history is complete from here on), `untrusted_fields` |
| `event` | `id` (stable, `activity:<n>`), `seq` (insertion order), `repo`, `kind` (`push`, `force_push`, `pr_merge`, `merge_queue_merge`, `branch_creation`, `branch_deletion`), `ref`, `before`, `after`, `actor`, `at` (host time, verbatim: display only), `at_ms` |
| `end` | `count`, `more` (more rows match: call again), `next` (the cursor for `--after`) |

## `ngt landed`

| Record | Fields |
|---|---|
| `meta` | `schema`, `command`, `account`, `read_at_ms`, `since_ms`, `repos`, `failing_repos`, `releases_failing_repos`, `unsynced_repos`, `synced_at_ms`, `complete_since_ms`, `landings_pending`, `landings_unreached`, `landings_gone`, `untrusted_fields` |
| `landed` | `repo`, `oid`, `headline`, `author`, `landed_at_ms`, `kind`, `actor`, `position` (0: the tip the push or merge put there), `pr` (number, `"direct"` or `"unknown"`), `ci` (`pass`, `fail`, `running`, `cancelled`, `no_runs`, `unknown`), `failed` (red workflow names), `release` (`{tag, prerelease}`, `"unreleased"`, `"no_releases"` or `"unknown"`), `red` |
| `red[]` | `workflow`, `red_since` (the first red commit, when older than this one), `last_green` (`null`: no green run stored), `runs_from_ms`, `changes` (`[{oid, pr}]`, newest first, at most 5), `changes_total`, `green_again`, `still_red` |
| `branch` | per repo: `repo`, `tip` (newest landed commit), `landed_at_ms`, `ci`, `failed` |
| `end` | `count`, `total` (can exceed `count`), `more` (true: at most 500 rows are printed; narrow with `--repo` or `--since`), `next` (`null`: a snapshot has no cursor) |
