"""How long gic stays on a connection that died with no word.

usage: dead.py <work dir> <out csv> <name=gic binary> ...

As outage.py, but the network works all the time: only the tunnel that is
open stays silent for ever (proxy.py `dead`). The time ends with the first
good sync that started after that, read from the cache, not the screen.
"""
import csv, sqlite3, sys, time
from pathlib import Path

sys.dont_write_bytecode = True
from outage import Run

LIMIT = 900


def synced(run):
    """When the last good sync of the section started, in ms."""
    db = next((run.dir / "gic/cache").rglob("cache.db"))
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=5) as c:
        row = c.execute("SELECT max(last_synced_at_ms) FROM sync_state WHERE scope LIKE 'section:repo:cli/cli%'").fetchone()
    return row[0] or 0


work, out = Path(sys.argv[1]).resolve(), sys.argv[2]
runs = [Run(work, s.split("=")[0], s.split("=")[1], False, 18200 + i) for i, s in enumerate(sys.argv[3:])]
try:
    time.sleep(45)
    began = {}
    for r in runs:
        # The run synced over the tunnel that now dies.
        r.valid = synced(r) > (time.time() - 45) * 1000 and "open" in (r.dir / "proxy.log").read_text()
        r.mode("dead")
        began[r] = time.time()
    while time.time() - min(began.values()) < LIMIT and any(r.fresh is None for r in runs):
        for r in runs:
            if r.fresh is None and synced(r) > (began[r] + 0.2) * 1000:
                r.fresh = round(time.time() - began[r], 1)
                print(r.name, "synced after", r.fresh, flush=True)
        time.sleep(0.5)
finally:
    for r in runs:
        r.end()
with open(out, "a", newline="") as f:
    csv.writer(f, lineterminator="\n").writerows(
        [r.name, r.fresh if r.fresh is not None else f"over {LIMIT}", "" if r.valid else "void"] for r in runs)
