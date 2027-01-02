# 0009. Release tooling, CI baseline and change workflow

Date: 2026-09-24
Status: Accepted. Scheduled checks changed by 0011 (daily advisories). CI jobs and budget changed by NEX-54 and NEX-357 (see "CI minutes"). Amended 2026-09-27 (NEX-57): the distributed crate is `crates/ngt` (ADR 0011); releases run on version tags; Pro was declined (NEX-17). Amended 2026-10-20 (NEX-193): the weekly GraphQL schema check.

## Context
We need release builds for five targets, a CI baseline that protects the
supply chain, and a change workflow that keeps Linear in sync with code. The
repo is private on GitHub's Free plan and stays within 20 USD per month.

## Decision
Release:
- dist 0.33.0, config in `dist-workspace.toml`, version pinned. Only
  `crates/ngt` (binary `ngt`) is distributed (`dist = true`).
- Targets: `aarch64-apple-darwin`, `x86_64-apple-darwin`,
  `aarch64-unknown-linux-musl`, `x86_64-unknown-linux-musl`,
  `x86_64-pc-windows-msvc`. Shell and PowerShell installers, and a
  Homebrew formula for the tap `torbenlabs97/homebrew-ngt`, attached to
  the release but not published until launch (no `publish-jobs`, NEX-225).
  Each archive carries shell completion scripts (ADR 0040).
- `pr-run-mode = "skip"` (NEX-54), `.tar.gz` archives, `cargo-auditable = true`,
  sha256 checksums, all actions pinned by SHA. Releases run on tags that hold a version (`x.y.z`, as dist generates).
- Release notes from `CHANGELOG.md` (Keep a Changelog, `Unreleased` section).

CI (Linux only, `contents: read`, `--locked`; a newer push cancels a PR's
older run, never a run on `main`):
- `ci.yml`, skipped for changes to docs only: one `check` job (fmt,
  cargo-shear, cargo-deny, clippy, test) and the `speed` job (ADR 0014).
- `audit.yml`, always: one job with gitleaks and zizmor.
- `security.yml` (NEX-19): CodeQL for Rust (pushes, PRs, weekly) and
  OpenSSF Scorecard (`main`, weekly). Both jobs skip while the repository
  is private (code scanning is paid there), so they cost nothing until
  open-sourcing day.
  CodeQL leaves test code out (2027-01-02): all its first findings
  were in tests, and none was a fault.
- `platforms.yml`: the whole test suite on macOS and Windows
  (`--no-fail-fast`), daily when `main` changed and each Monday.
- `scheduled.yml`: advisories daily; on Mondays the fixture contract (NEX-92), which opens a Linear issue when
  GitHub's answers no longer match `crates/github/tests/fixtures`.
- Before a build-dependency change is merged, `platforms.yml` can run
  with `portability=true` on its branch: the tests above and native builds
  of both musl targets with the `dist` profile, followed by a static-link
  check and a `--version` smoke test. It adds no scheduled or per-PR jobs and publishes
  nothing. Use it when a change affects the release toolchain, as the
  switch to aws-lc-rs does (ADR 0008).
  Manual Windows runs cache their build for follow-up checks. A separate
  job reports the combined result as the commit status `Native portability`,
  since dispatch jobs do not appear in the PR check rollup. Only this
  reporting job has `statuses: write`; it checks out no repository code.
Dependabot for actions, cargo and the toolchain.

CI minutes since the repository is public (2027-01-01): standard runners
are free, macOS and Windows too. So both run daily. They do not run per PR:
macOS takes about 15 minutes, Windows 25. The rest of this part is from the private time.

CI minutes (NEX-54): GitHub bills each job by the started minute, and the
Free plan gives 2,000 Linux minutes a month on private repos. So jobs that
share a build are one job. Budget: about 5 billed minutes per PR push
(check 2, speed 2, audit 1) and 1 for a change to docs only. Measured
2026-10-08 (NEX-147): check 7 and speed 5 billed minutes per push; the
tests and gates grew since NEX-54. Windows adds
about 8 a week (2x rate); the fixture contract about 4 (a build
without a cache). macOS stays off CI: its minutes cost 10x, and
local builds run on macOS.

Amended 2026-11-11 (NEX-357): CI used more minutes than its budget.
A CI run then billed about 21 minutes (check 9, speed gates 12).
Of the first 1,000 runs, CI ran 220 times on PRs and 100 times on
pushes to `main`; each push to `main` is a squash merge of a PR whose
checks passed, so CI and Audit no longer run on it. CI runs daily on
`main` instead (a merge of two PRs that pass apart can still fail),
and Audit daily (it covers direct pushes to `main`). Security's jobs
are skipped while the repo is private and cost nothing. Each push to a
PR runs CI again, and a cancelled run still bills its started minutes:
push when the PR is ready.
The speed gates moved to `speed.yml`: on a PR they run only with the
`speed` label (founder, 2026-11-11), and daily on `main`. Research and
the other options: doc 54.

Toolchain: exact `1.98.1` in `rust-toolchain.toml`; `rust-version = "1.98"`.

Workflow: one branch and one PR per Linear issue. Branch name from Linear.
PR title `type(scope): description (NEX-n)`. PR body starts with
`Fixes NEX-n`. Squash merge. CI green before merge.

## Why
- dist gives installers, checksums and pinned workflows from one file; uv,
  ruff and atuin use it. The hand-rolled alternative is 150–400 lines of
  YAML we would own. Risk: one main maintainer; mitigated by pinning.
- SHA pinning after the tj-actions incident (CVE-2025-30066).
- Secret scanning and code scanning are public-only on Free; gitleaks
  covers secrets until then.
- An exact toolchain makes builds reproducible and stops a new clippy lint
  from breaking CI without notice.
- Linear links and moves issues automatically from PRs, not from plain commits.
- Conventional prefixes are free text after the colon, so they fit
  Simplified Technical English and allow a generated changelog later.

Details: `docs/research/engineering/09-release-ci-and-repo-hygiene.md`.

Amended by NEX-193 (2026-10-20): the weekly `contract` job also checks
every GraphQL document ngt sends against the schemas of github.com,
GHE.com and each supported GitHub Enterprise Server, read from one
commit of github/docs `main`. A document a host cannot run opens a NEX
issue. The check is `scripts/check_graphql_schemas.py`, with
graphql-core 3.3.0 (the reference GraphQL validator for Python, no
dependencies), pinned by version and hash and installed as a wheel in a
venv. It runs only in CI. A Rust validator (`apollo-compiler`) with a
vendored schema was the other choice: it needs a new crate, and a
vendored schema would not see a new GHES release.

## Consequences
- zizmor findings in the generated `release.yml` are accepted with reasons
  in `.github/zizmor.yml`. Review at open-sourcing.
- Rules on `main` are kept by discipline while private: rulesets need GitHub
  Pro or a public repo. Decided (NEX-17): stay on Free until open-sourcing.
- At open-sourcing: ruleset on `main`, secret scanning, push protection,
  private vulnerability reporting, attestations (CodeQL and Scorecard
  start by themselves once the repository is public),
  immutable releases, Homebrew tap once named. Done by 2027-01-02, except
  the tap: `docs/specs/threat-model.md` lists what is on.
- Not doing: release-plz, cargo-udeps, feature powerset, MSRV job, sccache,
  signed commits, Renovate, macOS or Windows on PRs, `dist plan` on PRs.
