## Issue
<!-- The GitHub issue that a maintainer accepted. Maintainers: NEX-n. -->
Fixes #

## What changed and why


## Checks
- [ ] `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass
- [ ] Tests added that fail without this change (or none needed, say why)
- [ ] Data paths: failure cases (partial, 403, 429, timeout, bad JSON) leave the cache unchanged; unknown is shown as unknown
- [ ] Docs updated in this PR if behaviour, contracts or setup changed
- [ ] ADR added for any new dependency or architectural choice
- [ ] No secrets, no untrusted host text executed, no I/O on the render path

## AI assistance
State what AI tools were used, or "none". Commits carry a `Co-authored-by:` trailer for the AI tool.
