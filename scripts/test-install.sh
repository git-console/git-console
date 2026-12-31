#!/usr/bin/env bash
# Install a release from its downloaded files, as a new user, and break it once.
#
#   test-install.sh DIR VERSION [docker]
#
# DIR holds the files of the release:
#   gh release download v0.1.0-rc.0 --repo git-console/git-console --dir DIR
# The installer runs with an empty HOME and takes the archives from DIR, so
# this works for a private release too. `docker` runs it on Alpine and Debian.
set -euo pipefail
[ $# -ge 2 ] || { sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
DIR=$(cd "$1" && pwd) V=$2 WHERE=${3:-here}

# Both functions stand alone: bash prints a function inside a function with the
# word `function`, which Debian's sh cannot read.
try() { # files, home; $dir comes from inner
  env -i PATH="$PATH" HOME="$2" TERM=dumb GIT_CONSOLE_NO_MODIFY_PATH=1 \
    GIT_CONSOLE_DOWNLOAD_URL="file://$1" sh "$dir/git-console-installer.sh" 2>&1
}

# The part that runs on the system under test: $1 files, $2 version.
inner() {
  set -eu
  dir=$1 v=$2 home=$(mktemp -d) bad=$(mktemp -d)
  out=$(try "$dir" "$home") || { echo "$out"; echo "FAILED the installer"; exit 1; }
  case $out in *"no checksums"*|*"skipping sha256"*) echo "FAILED it checked no checksum"; exit 1;; esac
  for name in gic git-console; do
    got=$(env -i HOME="$home" "$home/.cargo/bin/$name" --version | head -1)
    case $got in *"$v"*) echo "ok     $name: $got";; *) echo "FAILED $name --version: $got"; exit 1;; esac
  done
  # One byte more in each archive: the installer must refuse it.
  cp "$dir"/*.tar.gz "$bad"/
  for f in "$bad"/*.tar.gz; do printf x >> "$f"; done
  rm -rf "$home"; mkdir -p "$home"
  if out=$(try "$bad" "$home"); then echo "FAILED it installed a changed archive"; exit 1; fi
  case $out in *"checksum mismatch"*) echo "ok     a changed archive is refused";; *) echo "$out"; echo "FAILED for another reason"; exit 1;; esac
  [ ! -e "$home/.cargo/bin/gic" ] || { echo "FAILED it left a binary"; exit 1; }
  rm -rf "$home" "$bad"
}

# dist ends the file with an empty line, which shasum calls a bad one.
(cd "$DIR" && grep . sha256.sum | shasum -a 256 --check --strict --quiet -) || { echo "FAILED sha256.sum"; exit 1; }
echo "ok     sha256.sum"
if [ "$WHERE" = docker ]; then
  # The tools a small image lacks; the program itself needs none.
  for image in "alpine:3|apk add -q curl" "debian:stable-slim|apt-get update -qq && apt-get install -qqy curl >/dev/null 2>&1"; do
    echo "-- ${image%%|*}"
    docker run --rm -v "$DIR:/files:ro" "${image%%|*}" sh -c "${image#*|}; $(declare -f try inner); inner /files $V"
  done
else
  inner "$DIR" "$V"
fi
