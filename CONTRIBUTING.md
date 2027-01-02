# Contributing

Thank you for your interest. One person maintains Git Console, so this page is
short and the rules are few. They are the same for people and for agents.

## Before you open a pull request

Every pull request starts with an accepted issue. We agree on the change before
you spend time on it.

1. Find an issue with the `accepted` label, or open one with the bug or the
   feature form. `good first issue` marks the small ones.
2. Wait for the `accepted` label. If the answer is "not planned", the issue says why.
3. Say on the issue that you work on it.
4. Open the pull request with `Fixes #<issue>` in the description.

A bot closes a pull request that links no accepted issue. This is not a
judgement of your work. If it is a mistake, comment there. For a typo, an issue
is enough.

Out of scope: local git features, deployment control and AI review.

## Build and test

You need [rustup](https://rustup.rs/), a C compiler and the
[GitHub CLI](https://cli.github.com/). `rust-toolchain.toml` pins the Rust version.

```sh
cargo run -p git-console -- demo   # the app on demo data: no token, no network
cargo test -p gic-tui      # the tests of one crate

# before you push: the main checks of CI
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
```

CI also runs cargo-deny and cargo-shear, and checks the third-party notices.
They matter only when you change a dependency.

To run your build against GitHub with your own or with empty data, see
[Test a checkout](docs/test-a-checkout.md).

| Folder | Holds |
|---|---|
| `crates/core` | state, cache, sync, the command grammar |
| `crates/github` | the GitHub client |
| `crates/tui`, `crates/cli`, `crates/mcp` | the three front-ends |
| `crates/gic` | the binary, and the end-to-end tests |
| `docs/specs` | the contracts: CLI, config, keys, design |
| `docs/adr` | one record per architectural decision |

`AGENTS.md`, in the root and in each crate, holds the detailed notes. Give it to
your agent, and read the one of the crate you change.

## What a change needs

- It is small and does one thing.
- It has a test that fails without it.
- It never shows a guess: what Git Console does not know is "unknown". A failed
  fetch leaves the cached data as it was.
- It waits for no network and no disk on the render path.
- It updates the spec, and `CHANGELOG.md` under `## Unreleased`, when behaviour changes.
- It adds an ADR when it adds a dependency.

Commit messages: `type(scope): imperative description`, under 72 characters,
for example `fix(sync): honour retry-after on 429 (#20)`, then a short body that says why.
(`NEX-` numbers in older commits, code and docs are from the maintainer's own tracker.
You do not need them.)

## AI assistance

AI tools are welcome here; Git Console itself is built with them.

- Say in the pull request which tools you used, and add a `Co-authored-by:`
  trailer for the tool to each commit it helped with, for example
  `Co-authored-by: Claude <noreply@anthropic.com>`.
- You can explain every line of your change, and you answer the review yourself.
- Do not let an agent open issues or pull requests on its own.
- Repeated low-quality submissions are blocked.

## Conduct, security and licence

- Everyone here follows the [code of conduct](CODE_OF_CONDUCT.md).
- Report a security problem as [SECURITY.md](SECURITY.md) says, never in an issue.
- Git Console is licensed under MIT OR Apache-2.0
  ([ADR 0035](docs/adr/0035-licence.md)). Unless you say otherwise, a contribution
  you submit is licensed the same way, with no other terms. There is no CLA and
  no sign-off.
