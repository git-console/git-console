#!/usr/bin/env bash
# Write .github/workflows/release.yml: dist generates it, and two steps
# and the token's rights change. Use this, never `dist generate` alone.
#
#   scripts/dist-generate.sh           write it
#   scripts/dist-generate.sh --check   fail when it is not what this writes
#
# The first step: dist installs cargo-auditable with `curl … | sh` from
# that project's latest release, in jobs that sign our provenance. Whoever
# can publish a release there could change every gic binary. Our step takes
# one version, and install-action (the commit that ci.yml pins) checks its
# sha-256.
#
# The second step: `gh release create --target <commit>`. GitHub answers 403
# to GITHUB_TOKEN when that commit and the default branch have different
# workflow files. So a workflow change on main during a build, or a rehearsal
# that turns attestations off, would stop the release after every build. The
# tag names the commit already: `--verify-tag` makes no release without it.
#
# The rights of GITHUB_TOKEN: dist gives every job `contents: write`. Only
# the job that makes the release needs it. The others run build tools and
# third-party actions, and can now only read. Our Homebrew job uses no
# GITHUB_TOKEN at all.
#
# dist refuses a changed release.yml, so dist-workspace.toml has
# `allow-dirty = ["ci"]`, and this script does dist's check.
set -euo pipefail
cd "$(dirname "$0")/.."
AUDITABLE=0.7.8
config=dist-workspace.toml release=.github/workflows/release.yml
die() { echo "dist-generate: $*" >&2; exit 1; }

want=$(sed -n 's/^cargo-dist-version = "\(.*\)"$/\1/p' "$config")
[ "$(dist --version)" = "cargo-dist $want" ] || die "needs dist $want, found: $(dist --version)"
pins=$(grep -oE 'taiki-e/install-action@[0-9a-f]{40} # v[0-9.]+' .github/workflows/ci.yml | sort -u)
[ "$(grep -c . <<< "$pins")" = 1 ] || die "ci.yml must pin one commit of install-action"

saved=$(mktemp -d)
cp "$config" "$saved/config"; cp "$release" "$saved/release"
ok=false
# shellcheck disable=SC2329 # the trap calls it
restore() {
  cp "$saved/config" "$config"
  $ok || cp "$saved/release" "$release"
  rm -rf "$saved"
}
trap restore EXIT

grep -qx 'allow-dirty = \["ci"\]' "$config" || die "no allow-dirty = [\"ci\"] in $config"
grep -vx 'allow-dirty = \["ci"\]' "$saved/config" > "$config"
dist generate >&2
python3 - "$release" "$pins" "$AUDITABLE" <<'PY'
import sys
path, pin, version = sys.argv[1:]
text = open(path).read()
old = """      - name: Install cargo-auditable
        run: ${{ matrix.install_cargo_auditable.run }}
"""
new = f"""      # Not dist's step: see scripts/dist-generate.sh.
      - name: Install cargo-auditable
        uses: {pin}
        with:
          tool: cargo-auditable@{version}
          fallback: none
"""
if text.count(old) != 1 or text.count("install_cargo_auditable") != 1:
    sys.exit("dist-generate: dist's cargo-auditable step changed: read release.yml")
text = text.replace(old, new)
target = '--target "$RELEASE_COMMIT"'
if text.count(target) != 1 or text.count("gh release create") != 1:
    sys.exit("dist-generate: dist's release step changed: read release.yml")
text = text.replace(target, "--verify-tag")
for old, new in [
    (
        'permissions:\n  "contents": "write"\n\n',
        'permissions:\n  "contents": "read"\n\n',
    ),
    (
        '  host:\n    needs:\n',
        '  host:\n    permissions:\n      "contents": "write"\n    needs:\n',
    ),
    (
        '    # publish jobs get escalated permissions\n'
        '    permissions:\n      "id-token": "write"\n      "packages": "write"\n',
        '    permissions: {}\n',
    ),
]:
    if text.count(old) != 1:
        sys.exit("dist-generate: dist's permissions changed: read release.yml")
    text = text.replace(old, new)
open(path, "w").write(text)
PY
if [ "${1:-}" = --check ]; then
  diff -u "$saved/release" "$release" >&2 || die "$release differs: run scripts/dist-generate.sh"
fi
ok=true
