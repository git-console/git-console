# 0042. cargo-about for the third-party notices

Date: 2026-12-08
Status: Accepted 2026-11-24 by the founder (NEX-225): `cargo-about`
makes the notices of our dependencies, and the release archives carry
them. This ADR records how.

## Context
The ngt binary contains about 260 Rust crates (all five release
targets). Most are under MIT, BSD or ISC. These licences ask that the
copyright notice and the licence text go with every copy of the
software, and a release archive is a copy. The archives carried only
ngt's own licences and the notices of the theme palettes (ADR 0035).

The binary also contains data with its own licences: bat's syntax
definitions and themes, which two-face puts in (ADR 0022;
`two_face::syntax::extra_newlines` and `two_face::theme::extra` in
`crates/core/src/syntax.rs`): 78 licence texts with about 75
copyright lines, under MIT, Apache-2.0 and BSD-style licences.
cargo-about sees only two-face's own licence. two-face gives the list itself:
`two_face::acknowledgement::listing()`, with `to_md()`, the licences
that ask for a notice. It needs no cargo feature.

dist 0.33 has no notices feature. Its `include` copies a file from the
checkout into every archive. `github-build-setup` adds steps to each of
the five build jobs. `extra-artifacts` attaches a file to the GitHub
release, not to the archives.

Facts from crates.io, GitHub and the tools' docs, read 2026-12-08.

## Options
The tool:

| Option | What it gives | Cost |
|---|---|---|
| `cargo-about` 0.9.3 (Embark Studios) | A file from a Handlebars template, from `Cargo.lock` and the licence files in the crates' packages. An accepted-licence list, a target list, and clarifications per crate, pinned by sha-256 | A build tool, not a dependency of ngt. MIT OR Apache-2.0. MSRV 1.88. 1.6 M downloads |
| `cargo-bundle-licenses` 5.0.0 | The licence texts as JSON, YAML or TOML, with a `--check-previous` mode | No template: a reader gets a data file. One maintainer. No clarifications with checksums |
| cargo-deny (in CI) | Checks each crate's licence against `deny.toml` | Writes no file |
| A file by hand | Full control | About 260 crates, and Dependabot changes them each week. It goes stale |

Where it runs:

| Option | All 5 targets | Same output each run | CI minutes | Matches `Cargo.lock` |
|---|---|---|---|---|
| (a) Commit the file. A check runs on PRs that change dependencies | Yes: one file for all targets, `include` copies it | Yes, and the diff shows each change in review | About 2 billed min (one Linux job) per PR that changes `Cargo.lock` | The check fails the PR when the file differs |
| (b) Make the file in each release build job | Yes, but cargo-about must be installed on 5 runners, 2 of them macOS (10x minutes while the repo is private) | Yes, but no one reads it before it ships | About 1 min on each of 5 runners per release (about 25 billed min on a private repo) | Yes, by construction |

Peers: grooveseek makes its file with cargo-about, commits it, lets
dist's `include` pack it and checks it nightly. cobre commits its
notices files and packs them the same way. brush makes the file with
cargo-about in each release job (it does not use dist).

## Decision
- `cargo-about` 0.9.3 writes `THIRD-PARTY-NOTICES.md` from `about.hbs`
  (the template) and `about.toml` (the config). The file is committed.
  dist's `include` puts it into each archive.
- `scripts/notices.sh` writes the file. With `--check` it writes nothing
  and fails when the committed file differs. It fails when the
  cargo-about version is not 0.9.3, and when cargo-about warns.
- It also fails when a licence text holds a placeholder (`<year>`,
  `<owner>`, `[yyyy]`, `[name of copyright owner]` and similar). That
  is the sign that cargo-about put a licence's standard text in place
  of the crate's own file; cargo-about 0.9.3 logs it at debug level
  only. Two exceptions, each exact: the example line of the Apache
  licence's appendix (part of its text), and aws-lc-sys's BSD-3-Clause
  text (below).
- `.github/workflows/notices.yml` runs the check on a PR that changes
  `Cargo.lock`, a `Cargo.toml`, the template, the config, the script or
  the file. The daily CI run on `main` runs it too, as a step of the
  existing job (`if: github.event_name != 'pull_request'`): two PRs
  that each pass can leave the file stale together.
- Both install cargo-about 0.9.3 with `taiki-e/install-action`, at the
  SHA `ci.yml` already pins. It downloads EmbarkStudios' release archive
  and checks its sha-256 against the action's manifest. Locally:
  `cargo install --locked cargo-about@0.9.3 --features cli`.
- `THIRD-PARTY-NOTICES-SYNTAXES.md` holds two-face's listing of bat's
  syntaxes and themes, after a short header. It is committed, and
  dist's `include` puts it into each archive. A unit test in
  `crates/core` (`syntax::tests::the_syntax_notices_are_current`)
  compares the file with `listing().to_md()` and fails when a two-face
  update changes the list; `UPDATE_NOTICES=1` writes the file. It runs
  in the normal CI job, so it costs no extra job. `ci.yml`'s `paths`
  include the file, since a test reads it. No new cargo feature.
- `about.toml`:
  - `accepted` is `deny.toml`'s allow list, in the same order. The
    order is a priority: a crate under "MIT OR Apache-2.0" is listed
    under MIT, the shorter text. A licence is added to both files in
    one change.
  - `targets` are the five release targets, so one file covers every
    archive, Windows-only crates too.
  - Test crates are left out (`ignore-dev-dependencies`). Build crates
    stay in. Our own crates are left out (`private.ignore`; they are
    `publish = false`).
  - Clarifications for crates whose licence file cargo-about cannot
    read: it then puts the licence's standard text, with no copyright
    line. Each one names the crate's own file and the sha-256 of the
    text used. Today: aws-lc-sys and aws-lc-rs (one file with all of
    AWS-LC's notices), chrono (MIT and Apache in one file), encoding_rs
    (else a Rust source file is taken as a licence), granit-parser (a
    notice that asks for the notices of three authors), and five
    windows crates (an indented `license-mit`).
- `about.hbs` holds the palette notices (they moved from the file), then
  a table of licences and, for each licence text, the crates that use
  it. Texts are in `text` fences of four backticks, since some licence
  files hold three. Line ends are LF (`.gitattributes`).

## Why
- One committed file works the same for all five targets, with no tool
  on the macOS and Windows runners and no change to the generated
  release workflow.
- The file is read in review. A change of a licence or a notice shows
  in the PR's diff, not first in a release.
- cargo-about 0.9 reads licence texts only from the crates' packages,
  so the file depends only on `Cargo.lock`, the config, the template
  and the tool's version. This is true only while `about.toml` has no
  `clarify.git` entries and no `workarounds`: those read from git
  repositories. A probe on Linux (2026-12-08) made the same bytes as a
  run on macOS: 224,823 bytes, 137 licence texts, 260 crates.
- It costs minutes only on PRs that change dependencies, and about 1
  minute a day on `main`.
- cargo-about checks a clarification's checksum, so a crate that
  changes its licence file cannot keep an old clarification by mistake.
- two-face's own listing is the source for its data: two-face makes it
  from bat's licence files and ships it in its package. cargo-about
  cannot see those files.

## Consequences
- A PR that changes `Cargo.lock` also runs `scripts/notices.sh` and
  commits the file. Dependabot cannot: its weekly cargo PR fails the
  Notices check until someone runs the script on its branch and
  pushes. After that push, Dependabot stops rebasing the PR. An
  automatic fix needs a PAT or an App token, which we do not use.
  A two-face update also needs `UPDATE_NOTICES=1` (above).
- About 2 billed minutes per PR that changes dependencies (install in
  seconds, about 1 min to check). 30 PRs changed `Cargo.lock` in the
  60 days to 2026-12-08, so about 30 min a month, and about 30 min a
  month on `main`. A build from source took 2 min 51 s more per run.
- Trust in cargo-about is trust in EmbarkStudios' release archive and
  in the pinned install-action, which holds its checksum (threat model
  T8).
- A clarified file that changes makes cargo-about warn and fall back to
  the standard text; the script then fails. Read the new text, then
  update the checksum in `about.toml`. A crate whose licence file
  cargo-about cannot read, with no clarification, fails the placeholder
  check: add a clarification.
- aws-lc-sys's package has no BSD-3-Clause text (its jitterentropy code).
  The standard text is used; the copyright line is in AWS-LC's notice
  file, listed once under ISC.
- A new cargo-about version can change the file. Update the version in
  the script and both workflows, and the file, in one PR.
- `THIRD-PARTY-NOTICES.md` is about 223 KB and
  `THIRD-PARTY-NOTICES-SYNTAXES.md` about 201 KB: about 31 KB together
  in each compressed archive.
