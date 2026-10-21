#!/bin/sh
# For each stand-in name: fresh worktree, rename, run the TUI render tests
# with snapshots accepted, and count snapshots that changed more than text.
repo="$(cd "$(dirname "$0")/../.." && pwd)"
for name in qvx qvxk qvxkj qvxkjw; do
  wt=/private/tmp/ngt-rename-len-$name
  git -C "$repo" worktree add -q --detach "$wt" origin/main || exit 1
  python3 -I /private/tmp/ngt-rename/rename.py --to $name --brand Q --root "$wt" >/dev/null || exit 1
  ( cd "$wt" && git add -A && CARGO_TARGET_DIR=/private/tmp/ngt-rename-target cargo update -w --offline -q && cargo fmt --all && git add -A \
    && CARGO_TARGET_DIR=/private/tmp/ngt-rename-target INSTA_UPDATE=always INSTA_FORCE_PASS=1 cargo test --locked -q -p $name-tui --test render 2>&1 | grep -E '^test result|FAILED|panicked' ) > /private/tmp/ngt-rename/len-$name.txt 2>&1
  ( cd "$wt" && python3 -I /private/tmp/ngt-rename/tools/snapdiff.py "$wt" ngt $name | head -1 ) >> /private/tmp/ngt-rename/len-$name.txt
  echo "done $name"
done
