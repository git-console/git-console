#!/bin/zsh
# usage: run_all.sh <out-dir> <baseline worktree> <candidate worktree> <target root>
# Builds both into separate target dirs, then runs the reps in turn:
# baseline, candidate, baseline, ... so drift on the machine hits both.
set -u
out=$1 base=$2 cand=$3 targets=$4 here=${0:A:h}
$here/bench.sh $out/baseline $base $targets/base 0 || exit 1
$here/bench.sh $out/candidate $cand $targets/cand 0 || exit 1
B=$(awk '{print $2}' $out/baseline/binary.sha256); C=$(awk '{print $2}' $out/candidate/binary.sha256)
for i in 1 2 3; do
  for l in baseline candidate; do
    bin=$B; [ $l = candidate ] && bin=$C
    NGT_LATENCY_OUT=$out/$l/rep$i $bin --ignored --nocapture --test-threads=1 > $out/$l/rep$i.log 2>&1
    echo "rep $i exit $?" >> $out/$l/runs.txt
  done
done
shasum -a 256 $B $C
