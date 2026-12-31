#!/usr/bin/env bash
# Prepare a release: version, changelog and checks. It commits nothing,
# tags nothing and pushes nothing; it prints the steps after it.
# docs/releasing.md has the whole flow.
#
#   scripts/release.sh 0.2.0
#   scripts/release.sh --check 0.2.0   # the checks only, on the tree as it is
set -euo pipefail
cd "$(dirname "$0")/.."

check_only=false
[ "${1:-}" = --check ] && { check_only=true; shift; }
version=${1:-}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || { sed -n '6,7p' "$0" | cut -c3- >&2; exit 2; }
die() { echo "release: $*" >&2; exit 1; }

if ! $check_only; then
  [ -z "$(git status --porcelain)" ] || die "the tree has changes: commit them first"
  # A pushed commit shows its author's address for ever.
  [[ "$(git config user.email)" == *@users.noreply.github.com ]] || die "git's user.email is not a GitHub noreply address: set it in this clone (github.com/settings/emails shows yours)"
  ! grep -q "^## $version\b" CHANGELOG.md || die "CHANGELOG.md already has $version"
  python3 - "$version" "$(date -u +%F)" <<'PY'
import re, sys
version, day = sys.argv[1:]
text = open("Cargo.toml").read()
text, n = re.subn(r'(\[workspace\.package\]\nversion = ")[^"]+', rf"\g<1>{version}", text)
assert n == 1, "no [workspace.package] version in Cargo.toml"
open("Cargo.toml", "w").write(text)
# The Claude Code and herdr plugins come from this release, not from main.
for plugin, ref in ((".claude-plugin/marketplace.json", r'("ref": "v)[^"]+'),
                    ("integrations/herdr/README.md", r"(--ref v)\S+")):
    text = open(plugin).read()
    text, n = re.subn(ref, rf"\g<1>{version}", text)
    assert n == 1, f"no ref in {plugin}"
    open(plugin, "w").write(text)
log = open("CHANGELOG.md").read()
assert log.count("\n## Unreleased\n") == 1, "CHANGELOG.md needs one `## Unreleased`"
open("CHANGELOG.md", "w").write(
    log.replace("\n## Unreleased\n", f"\n## Unreleased\n\n## {version} - {day}\n"))
PY
  cargo update --workspace --offline --quiet
fi

grep -q "^version = \"$version\"" Cargo.toml || die "Cargo.toml does not say $version"

grep -q "\"ref\": \"v$version\"" .claude-plugin/marketplace.json || die ".claude-plugin/marketplace.json does not take the skill of v$version"
grep -q -- "--ref v$version\$" integrations/herdr/README.md || die "integrations/herdr/README.md does not install v$version"

# dist copies this section into the GitHub release. GitHub refuses a body
# over 125,000 characters, and that is the last step, after every build.
# dist adds the install lines and a table to it.
notes=$(awk -v v="$version" '/^## /{on = ($2 == v)} on' CHANGELOG.md)
size=$(printf %s "$notes" | wc -m | tr -d ' ')
[ "$size" -gt 40 ] || die "CHANGELOG.md has no text for $version: the release would have no notes"
[ "$size" -lt 100000 ] || die "the notes of $version have $size characters; GitHub takes 125,000 with dist's part. Shorten them"

# The update check asks this repository and follows no redirect.
repo=$(sed -n 's/^pub const RELEASES_REPO: &str = "\(.*\)";/\1/p' crates/core/src/update.rs)
grep -q "^repository = \"https://github.com/$repo\"" Cargo.toml || die "RELEASES_REPO ($repo) and repository in Cargo.toml differ"
origin=$(git remote get-url origin 2>/dev/null | sed -E 's#^.*github\.com[:/]##; s#\.git$##')
[ "$origin" = "$repo" ] || die "origin is $origin, but releases go to $repo"

if command -v dist >/dev/null; then
  scripts/dist-generate.sh --check 2>/dev/null || die "release.yml is not what scripts/dist-generate.sh writes: run it"
  dist plan --tag "v$version" >/dev/null || die "dist plan failed: run dist plan --tag v$version"
else
  echo "release: dist is not installed here, so release.yml and its plan were not checked" >&2
fi

echo "ok: $version, notes of $size characters, releases in $repo"
$check_only || cat <<TXT

Next:
  1. Read the diff, and the notes in CHANGELOG.md.
  2. Merge it as "chore(release): $version".
  3. On main, when CI is green:
       git tag v$version && git push origin v$version
TXT
