# Release, CI and repo hygiene (second pass)

Date: 2026-09-24. For NEX-6. Verifies and corrects `05-release-tooling.md`.

## Corrections to the first pass
- aarch64 musl is not a gap: dist issue #1581 closed 2024-11-30. Since v0.30 dist builds aarch64 Linux on native `ubuntu-22.04-arm` runners. https://github.com/axodotdev/cargo-dist/issues/1581
- arm64 standard runners work in private repos since 2026-01-29. https://github.blog/changelog/2026-01-29-arm64-standard-runners-are-now-available-in-private-repositories/
- OS minute multipliers are gone. Per-minute list prices: Linux x64 0.006, Linux arm64 0.005, Windows 0.010, macOS 0.062 USD. Included minutes are used "based on list price". Exact mapping to the 2,000 free minutes: UNVERIFIED. https://docs.github.com/en/billing/reference/actions-runner-pricing
- ratatui uses release-plz (as a library that publishes to crates.io).
- dist skips crates with `publish = false` unless the crate sets `dist = true` (`cargo-dist/src/announce.rs`). Our workspace sets `publish = false`.

## 1. dist
- v0.30 native arm64 runners; v0.31 (2026-02) mirror hosting; v0.32 (2026-05) auditable with zigbuild, `actions/attest@v4`; v0.33 (2026-09-11) Azure signing. https://github.com/axodotdev/cargo-dist/releases
- Open issues of note, none blocking: #2514 signing secrets visible to build scripts; #2420 generated CI installs dist without a checksum check; #2506 0.33 not on crates.io; #2432 `pr-run-mode` takes no pattern.
- Bus factor: in six months 38 human commits, 25 by one maintainer (axo.dev), others from Astral staff. Effectively one maintainer. Funding UNVERIFIED.
- New projects get `dist-workspace.toml`; the book still shows `[workspace.metadata.dist]`.
- `pr-run-mode`: `skip`, `plan` (Linux only), `upload` (all targets).
- `github-action-commits` pins actions in the generated workflow by SHA.
- Rename later: change `[[bin]] name` and re-run `dist init`; `bin-aliases` can keep the old command. Receipt and formula migration UNVERIFIED.
- Release notes come from the matching heading in `CHANGELOG.md`.
- Who uses what: dist in uv, ruff, atuin. Hand-rolled workflows in ripgrep, helix, starship, bottom, zellij, yazi, bat, gitui, jj, television (mostly older than dist).
  https://github.com/astral-sh/uv/blob/main/dist-workspace.toml , https://github.com/BurntSushi/ripgrep/blob/master/.github/workflows/release.yml

## 2. Versioning and changelog
- Conventional Commits fixes only the prefix `type(scope)!:`; the description is free text, so it is compatible with Simplified Technical English. https://www.conventionalcommits.org/en/v1.0.0/
- git-cliff can filter or require conventional commits. release-plz adds a release PR and a bot token.
- Keep a Changelog with an `Unreleased` section fits a solo maintainer, and dist reads it. https://keepachangelog.com/en/1.1.0/

## 3. CI practices, value vs ceremony

| Item | Verdict |
|---|---|
| Pin actions by SHA | Value. tj-actions/changed-files (CVE-2025-30066) moved tags to a malicious commit and hit about 23k repos. Repo setting `sha_pinning_required` enforces it. |
| `permissions: contents: read` | Value |
| Dependabot for actions, cargo, rust-toolchain (3-day cooldown default) | Value |
| cargo-deny | Value; covers cargo-audit and more |
| zizmor workflow audit | Value, cheap; used by uv and ratatui |
| `concurrency` cancel-in-progress | Value |
| rust-cache | Value |
| sccache, cargo-udeps, `cargo hack` powerset, separate MSRV job | Ceremony for us |
| cargo-machete | Low value, cheap; weekly |
| nextest | Optional later |

- `actions/checkout@v4` used Node 20, which GitHub removed from runners on 2026-09-23. https://github.blog/changelog/2026-09-23-node-20-is-no-longer-available-in-github-actions/
- Estimate once the stack is in: 2–4 minutes per cached Linux run; one release about 160 Linux-equivalent minutes for macOS plus about 30 for the rest. UNVERIFIED.

## 4. Security baseline
- Secret scanning and push protection: public repos only on user accounts. Use gitleaks while private.
- CodeQL for Rust GA since 2025-10-14; code scanning on Free is public-only. Scorecard and private vulnerability reporting: public only.
- Signed commits: low value for a solo maintainer; skip. 2FA: required.

## 5. Branch protection and Linear
- Confirmed: `GET /repos/torbenlabs97/next-gen-tui/rulesets` returns 403 "Upgrade to GitHub Pro or make this repository public".
- GitHub Pro (about 4 USD/month, UNVERIFIED price) unlocks rulesets on private repos and 3,000 minutes.
- Linear's GitHub integration links PRs by branch name, title or magic word, and moves issues to In Progress on open and Done on merge (per team settings). Commits link only with a magic word and a manual push webhook. https://linear.app/docs/github
- Linear Free plan: 250 issues, 2 teams. Archived issues reportedly do not count (UNVERIFIED). https://linear.app/pricing

## 6. Supply chain
- sha256 checksums now (dist default). cargo-auditable now.
- Attestations and immutable releases: public repos only on Free; enable at open-sourcing.
- SBOM optional. crates.io trusted publishing not applicable while `publish = false`.

## 7. Dependency hygiene
- Caret requirements, committed Cargo.lock, `--locked` in CI. `resolver = "3"` is MSRV-aware.
- Comparable TUIs set `rust-version` 1.88–1.98. uv, ruff and atuin pin an exact toolchain.
- Pin an exact toolchain, keep `rust-version` equal, let Dependabot bump it. No MSRV job.

## Conclusions
See ADR 0009.
