#!/bin/zsh
# usage: bench.sh <out-dir> <worktree> <target-dir> <reps>
# Builds the ignored preview_latency test from <worktree> into <target-dir>,
# records the commit, any uncommitted change and the binary hash, then
# runs it <reps> times.
out=$1 wt=$2 tdir=$3 reps=$4
cd $wt || exit 1
rm -rf $out; mkdir -p $out
git rev-parse HEAD > $out/commit.txt
git status --short --untracked-files=no > $out/dirty.txt
CARGO_TARGET_DIR=$tdir cargo test --release -p ngt --test preview_latency --no-run --message-format=json 2>$out/build.err \
  | python3 -c 'import sys,json
for l in sys.stdin:
    try: m=json.loads(l)
    except Exception: continue
    if m.get("reason")=="compiler-artifact" and m.get("executable") and m["target"]["name"]=="preview_latency": print(m["executable"])' > $out/bin.txt
bin=$(tail -1 $out/bin.txt)
[ -x "$bin" ] || { echo "no binary"; tail -20 $out/build.err; exit 1; }
shasum -a 256 $bin > $out/binary.sha256
for ((i = 1; i <= reps; i++)); do
  NGT_LATENCY_OUT=$out/rep$i $bin --ignored --nocapture --test-threads=1 > $out/rep$i.log 2>&1
  echo "rep $i exit $?" >> $out/runs.txt
done
cat $out/binary.sha256
