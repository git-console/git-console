#!/bin/zsh
# usage: run_all.sh <out-dir> <baseline worktree> <candidate worktree> <target root>
# Builds both into separate target dirs, then runs the reps in turn:
# baseline, candidate, baseline, ... so drift on the machine hits both.
#
# A fixed CPU load runs during the reps (#466): NGT_BENCH_LOAD spinners,
# 2 by default, 0 for a quiet run. On a quiet machine the build that does
# less work looks slower: the OS clocks the cores down and parks threads
# between keys (report 52). The condition and the load before each rep
# go to <out-dir>/condition.txt and load.txt.
set -u
out=$1 base=$2 cand=$3 targets=$4 here=${0:A:h}
load=${NGT_BENCH_LOAD:-2}
$here/bench.sh $out/baseline $base $targets/base 0 || exit 1
$here/bench.sh $out/candidate $cand $targets/cand 0 || exit 1
B=$(awk '{print $2}' $out/baseline/binary.sha256); C=$(awk '{print $2}' $out/candidate/binary.sha256)
spinners=()
stop() { (( ${#spinners} )) && kill $spinners 2>/dev/null; spinners=() }
trap stop EXIT
trap 'stop; exit 130' INT TERM
for ((s = 0; s < load; s++)); do
  yes > /dev/null &
  spinners+=($!)
done
echo "load: $load spinners (NGT_BENCH_LOAD)" > $out/condition.txt
for i in 1 2 3; do
  for l in baseline candidate; do
    bin=$B; [ $l = candidate ] && bin=$C
    echo "$l rep$i $(uptime | sed 's/.*load averages*: //')" >> $out/load.txt
    NGT_LATENCY_OUT=$out/$l/rep$i $bin --ignored --nocapture --test-threads=1 > $out/$l/rep$i.log 2>&1
    echo "rep $i exit $?" >> $out/$l/runs.txt
  done
done
stop
shasum -a 256 $B $C
