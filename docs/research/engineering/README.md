# Engineering research, September 2026

Five focused reports written on 2026-09-20 to prepare M1, M2 and the release
setup. Each report cites a URL per claim and marks what it could not verify.
The "Conclusions" section of each file is what we act on. Decisions that need
the founder are tracked in Linear, not here.

| File | For | Linear |
|---|---|---|
| `01-schema-and-stable-ids.md` | SQLite schema, ID scheme, FTS5, pragmas, migrations | NEX-10 |
| `02-tui-architecture.md` | Event loop, component trait, widget crates, terminal support | NEX-13, NEX-11 |
| `03-speed-gates.md` | Enforcing the speed budgets in CI | NEX-12 |
| `04-github-sync.md` | Token, "needs my review" query, ETags, fields, HTTP crate | NEX-11 |
| `05-release-tooling.md` | dist, installers, Homebrew, binstall, CI budget, branch rules | NEX-6 |

## Corrections to the handoff brief found by this research
- Synchronized output is not automatic in ratatui 0.30. We wrap every draw in
  crossterm's `sync_update` ourselves (as Codex CLI does).
- tmux gained DEC 2026 pass-through in 3.7, not 3.6.
- `tui-textarea` is stuck on ratatui 0.29. Use gitui's `ratatui-textarea` fork
  or drop it.
- ADR 0002 says "contentless FTS5 table". An external-content table is the
  better fit because we store the text anyway. To be decided in NEX-10 and
  recorded in a new ADR.
