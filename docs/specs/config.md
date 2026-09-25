# Config

The living reference for `config.toml`. ADR 0011 records why the config
works this way. Keys are additive-only; a removal gets one release of
deprecation.

Where: `$XDG_CONFIG_HOME/ngt/config.toml` (usually
`~/.config/ngt/config.toml`), or `$NGT_CONFIG_DIR/config.toml`. `ngt doctor`
prints the path.

- No file means defaults. ngt never writes the file.
- An unknown key is a warning in the log (and in `ngt doctor`), never an
  error, so an older ngt accepts a newer file.
- A bad value is a config error: every command but `ngt doctor` stops, with
  the file and line.

## `[ui]`

| Key | Values | Default |
|---|---|---|
| `icons` | `"unicode"`, `"nerd"`, `"ascii"` (ADR 0005) | `"unicode"` |

## `[[sections]]`

The lists the TUI shows, in this order. `1`–`9` and `Tab` switch between
them. When the file has `[[sections]]`, these replace the defaults (founder,
2026-09-25): to keep a default, copy it.

| Key | Meaning |
|---|---|
| `title` | The tab name. Required, not empty. |
| `query` | A GitHub search query. Required. `is:pr` is added when the query has neither `is:pr` nor `type:pr`; without it the host's total would count issues too. |

A query with `is:issue` or `type:issue` is a config error: a section lists
pull requests. Two sections with the same query (after whitespace is
collapsed) are a config error. ngt sends `sort:updated-desc` with a query
that has no `sort:`, so a fetch of several pages sees one stable order; the
key does not include it. The normalized query is the section's cache key: changing a
query starts that section's cache afresh.

Defaults:

```toml
[[sections]]
title = "Needs my review"
query = "is:pr is:open review-requested:@me archived:false"

[[sections]]
title = "My PRs"
query = "is:pr is:open author:@me archived:false"

[[sections]]
title = "Failing checks"
query = "is:pr is:open author:@me status:failure archived:false"

[[sections]]
title = "Involved"
query = "is:pr is:open involves:@me -author:@me archived:false"
```

The section on screen syncs on the schedule of ADR 0015. Another section
shows its cached rows at once when chosen, and syncs then if its data is
older than one interval.
