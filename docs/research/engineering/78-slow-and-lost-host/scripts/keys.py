"""Keys in gic while the host is well, slow, silent or gone.

usage: keys.py <work dir> <out csv> <port> [rounds: 3]

Report 74's journey and rules (20 rows: down, preview closed and opened, the
PR's view and back; each sample must show the right PR and equal tmux's own
screen), once per host state and round, 200x50. A state starts 5 s before its
first key. The tunnel must listen on <port>, with <work dir>/mode.
"""
import csv, os, sys, time
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "74-gh-dash-benchmark/scripts"))
import bench

STATES = ["pass", "delay:1000", "hang", "cut"]


class Gic(bench.Gic):
    @staticmethod
    def pane(s):
        """The preview beside the rows; a failed sync moves them one down."""
        if not s.text(2).lstrip().startswith("cli"):
            return None
        for top in (3, 4):
            x = s.text(top).find("│")
            if x >= 0:
                return bench.squeeze(" ".join(s.text(y, x + 1) for y in range(top, s.rows)))
        return None


def main():
    work, out = sys.argv[1], sys.argv[2]
    rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 3
    mode = Path(work) / "mode"
    # `block` asks `tool is Gic` for the PR's view: give it this one.
    bench.Gic = Gic
    prs = bench.pinned()[Gic]
    mode.write_text("pass")
    pane = bench.open_pane(work, "gic", 200, 50)
    rows = []
    try:
        bench.warm(pane, Gic)
        for r in range(rounds):
            for state in STATES[r % 4:] + STATES[:r % 4]:
                mode.write_text(state)
                bench.rest(5, [pane])
                bench.take_turn([pane])
                log, load = [], round(os.getloadavg()[0], 2)
                ran = bench.block(pane, Gic, prs, log)
                bench.give_back()
                rows += [[r, state, load] + l for l in log]
                print(r, state, "ran", ran, "samples", len(log), "failed", sum(1 for l in log if l[-1]), flush=True)
    finally:
        bench.give_back()
        mode.write_text("pass")
        with open(out, "w", newline="") as f:
            w = csv.writer(f, lineterminator="\n")
            w.writerow("round,state,load,task,i,pr,first_us,seen_us,then_us,between,fail".split(","))
            w.writerows(rows)
        bench.stop(pane)


main()
