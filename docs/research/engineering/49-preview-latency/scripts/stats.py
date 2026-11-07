"""Summarize preview_latency CSVs: per scenario, the stage durations."""
import csv, sys, os, statistics as st
def q(xs, p):
    if not xs: return None
    xs = sorted(xs); k = (len(xs)-1)*p; f = int(k); c = min(f+1, len(xs)-1)
    return xs[f] + (xs[c]-xs[f])*(k-f)
def fmt(v): return "-" if v is None else f"{v/1000:.2f}"
stages = [("key→shown","key","shown"),("key→sel frame","key","sel_frame_us"),("cmd→arrived","cmd_us","arrived_us"),("arrived→shown","arrived_us","shown_us")]
for path in sys.argv[1:]:
    rows = list(csv.DictReader(open(path)))
    name = os.path.basename(path)[:-4]
    sup = sum(r["superseded"]=="true" for r in rows)
    unshown = [r for r in rows if not r["shown_us"] and r["superseded"]!="true"]
    print(f"\n{name}: {len(rows)} selections, {sup} superseded, {len(unshown)} not shown and not superseded")
    print(f"  {'stage':16} {'n':>4} {'median':>8} {'p95':>8} {'p99':>8} {'max':>8}  (ms)")
    for label,a,b in stages:
        a = "key_us" if a=="key" else a; b = "shown_us" if b=="shown" else b
        xs = [int(r[b])-int(r[a]) for r in rows if r[a] and r[b] and r["superseded"]!="true"]
        print(f"  {label:16} {len(xs):>4} {fmt(q(xs,.5)):>8} {fmt(q(xs,.95)):>8} {fmt(q(xs,.99)):>8} {fmt(max(xs) if xs else None):>8}")
