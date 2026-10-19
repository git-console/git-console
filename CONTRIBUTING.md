# Contributing

The project is private for now. These rules apply from day one so they are in
place when it opens.

## Before you start
- Every change is tied to an accepted Linear issue. PRs without one are closed.
- Read `AGENTS.md` and `docs/handoff-brief.md`.
- Everyone in the project follows `CODE_OF_CONDUCT.md` (Contributor Covenant 3.0).
- Requests for local git features, deployment control or AI review quality are
  out of scope and are declined.

## Making a change
1. Branch from `main`.
2. Keep the change small and tied to one issue.
3. Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`.
4. Add or update tests that fail without your change.
5. Update the canonical doc if behaviour, contracts or setup changed.
6. Add an ADR in `docs/adr/` for any new dependency or architectural choice.
7. Open a PR. Fill in the template.

## AI assistance policy
- Disclose AI assistance in the PR description and add an `Assisted-by:` trailer
  to commits, for example `Assisted-by: Claude Code`.
- You must be able to explain every line in your PR.
- Fully AI-generated PRs not tied to an accepted issue are closed without review.
- Repeat low-quality submissions are blocked.

## Commit messages
`type(scope): imperative description`, under 72 characters, for example
`fix(sync): honour retry-after on 429 (NEX-20)`. A short body that says why.
Use plain, simple English. See the change workflow in `AGENTS.md`.
