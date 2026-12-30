#!/usr/bin/env bash
# Write .github/workflows/release.yml: dist generates it, and one step
# changes. Use this, never `dist generate` alone.
#
#   scripts/dist-generate.sh           write it
#   scripts/dist-generate.sh --check   fail when it is not what this writes
#
# The changed step: dist installs cargo-auditable with `curl … | sh` from
# that project's latest release, in jobs that sign our provenance. Whoever
# can publish a release there could change every ngt binary. Our step takes
# one version, and install-action (the commit that ci.yml pins) checks its
# sha-256. dist refuses a changed release.yml, so dist-workspace.toml has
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
open(path, "w").write(text.replace(old, new))
PY
if [ "${1:-}" = --check ]; then
  diff -u "$saved/release" "$release" >&2 || die "$release differs: run scripts/dist-generate.sh"
fi
ok=true
