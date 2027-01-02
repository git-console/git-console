# Releasing

For maintainers. A release is a tag: `release.yml` (made by
[dist](https://axodotdev.github.io/cargo-dist/) and
`scripts/dist-generate.sh`) builds every target, signs
the build provenance and publishes the archives, the installers and the notes.

1. `main` is green: CI, the speed gates, and the last daily run on macOS and
   Windows (`gh workflow run Platforms` starts one).
2. On a branch, run `scripts/release.sh 0.2.0`. It sets the version, points the
   Claude Code and herdr plugins at the new tag, and gives the changelog's `Unreleased` part
   its heading. It stops when the notes are
   missing or too long for GitHub, when the update check would ask another
   repository, or when git's `user.email` is not a GitHub noreply address: a
   pushed commit shows its author's address for ever.
3. Edit the notes. They are for users: what they can do now, what changed for
   them, what was fixed. No internal numbers.
4. Merge it as `chore(release): 0.2.0`.
5. On `main`: `git tag v0.2.0 && git push origin v0.2.0`.
   Push the tag soon after the merge: until then the plugins name a tag that
   does not exist, and a new install of them fails.
6. When the workflow is green, download the files of the release and run
   `scripts/test-install.sh <folder> <version>`, then again with `docker`: the
   shell installer must check its checksum and refuse a changed archive.
   Then run `gh workflow run "Release test" -f tag=v0.2.0` and read it. It
   installs the release with the shell installer, Homebrew and PowerShell on
   machines that are not yours (macOS, Linux and Windows, ARM and Intel),
   reads one pull request with each, and checks each archive and installer
   as the README tells users to. Start `gic demo` once yourself.
   To check an archive by hand, use gh 2.102.0 or later: older versions
   compare the workflow and the tag too loosely. With `--repo` alone, each
   workflow of the repository passes.

A tag with a suffix, such as `v0.2.0-rc.1`, makes a pre-release: it does not go
to Homebrew, and Git Console does not announce it; the release test installs its
formula from a tap of its own. Use one to test the pipeline before the first
release, and after a change to `dist-workspace.toml`. Tag it on a commit that
does not go to `main`: the notes then stay under `Unreleased` for the release.

`release.yml` runs dist's installer straight from dist's own release. That
release is immutable, so nobody can change the file behind the link. When you
take a new version of dist, check that its release is immutable too:
`gh api repos/axodotdev/cargo-dist/releases/tags/v<version> --jq .immutable`.

GitHub retires its runners. `[dist.github-custom-runners]` names ours: one
target without a runner stops the whole release.

Both Mac builds run on an Intel machine and take about 30 minutes. GitHub is
short of Apple silicon machines since December 2026
([actions/runner-images#15291](https://github.com/actions/runner-images/issues/15291)).

Sometimes GitHub has no free machine for a job ("The job was not acquired by
Runner"). Nothing is published before every build passes, so start only that
job again: `gh run rerun <run> --failed`. The tag stays. The release test has
one Apple silicon job, which can wait or end this way too.

Releases are immutable: you cannot change a published one. To fix a bad
release, publish the next patch version.

## Homebrew

`publish-homebrew.yml` writes dist's formula to the tap, with the shell
completions, which dist leaves out. It needs the secret `HOMEBREW_TAP_TOKEN`:
a fine-grained token for the tap only, with "Contents: read and write".
Without it the job says so and passes, and the release is still complete. The
token expires: put a date in your calendar.

Homebrew loads a formula of another tap only when the user trusts it.
`brew install <owner>/<tap>/<formula>` gives that trust, for the formula's own
name only. So every text that tells users to install shows this full line,
never an alias, and never `brew tap` with a short name after it.
