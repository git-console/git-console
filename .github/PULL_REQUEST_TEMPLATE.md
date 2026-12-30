## Issue
<!-- The issue with the `accepted` label. A bot closes pull requests without one.
     Maintainers may write a NEX number instead. -->
Fixes #

## What changed and why


## Checks
- [ ] `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass
- [ ] Tests added that fail without this change (or none needed: say why)
- [ ] Data paths: a failed read (partial, 403, 429, timeout, bad JSON) leaves the cache unchanged; unknown is shown as unknown
- [ ] Docs and `CHANGELOG.md` updated if behaviour, contracts or setup changed
- [ ] ADR added for a new dependency or an architectural choice
- [ ] I can explain every line of this change

## AI assistance
Which tools, or "none". Commits carry a `Co-authored-by:` trailer for the tool.
