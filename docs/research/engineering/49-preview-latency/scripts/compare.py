"""Pool the reps of each scenario, baseline vs candidate.
usage: compare.py <dir holding baseline/ and candidate/>"""
import csv, glob, json, os, sys
ROOT = sys.argv[1]
STAGES = [("key→shown", "key_us", "shown_us"), ("key→sel frame", "key_us", "sel_frame_us"),
          ("cmd→arrived", "cmd_us", "arrived_us"), ("arrived→shown", "arrived_us", "shown_us")]
KINDS = {"all": lambda n: True,
         "100-thread detail": lambda n: n % 5 == 0,
         "65 KB description, no detail": lambda n: n % 10 == 3,
         "plain": lambda n: n % 5 != 0 and n % 10 != 3}
def q(xs, p):
    xs = sorted(xs); k = (len(xs)-1)*p; f = int(k); c = min(f+1, len(xs)-1)
    return xs[f] + (xs[c]-xs[f])*(k-f)
def rows(label, sc):
    for f in sorted(glob.glob(f"{ROOT}/{label}/rep*/{sc}.csv")):
        yield from csv.DictReader(open(f))
def pooled(label, sc, a, b, kind=lambda n: True):
    return [(int(r[b]) - int(r[a])) / 1000 for r in rows(label, sc)
            if r[a] and r[b] and r["superseded"] != "true" and kind(int(r["number"]))]
def sums(label, sc, key):
    return sum(json.load(open(f)).get(key, 0) for f in glob.glob(f"{ROOT}/{label}/rep*/{sc}.json"))
def table(title, scs, a, b, kind):
    print(f"\n### {title}\n")
    print("| scenario | n base / cand | median | p95 | p99 | max |")
    print("|---|---|---|---|---|---|")
    for sc in scs:
        x, y = pooled("baseline", sc, a, b, kind), pooled("candidate", sc, a, b, kind)
        if not x or not y: continue
        cells = [f"{q(x,p):.1f} → {q(y,p):.1f}" for p in (.5, .95, .99)]
        print(f"| {sc} | {len(x)} / {len(y)} | " + " | ".join(cells) + f" | {max(x):.1f} → {max(y):.1f} |")
scs = sorted(os.path.basename(f)[:-4] for f in glob.glob(f"{ROOT}/baseline/rep1/*.csv"))
print("All times in ms, baseline → candidate, 3 reps pooled; superseded selections excluded.")
for stage, a, b in STAGES:
    table(stage, scs, a, b, KINDS["all"])
print("\n## By PR kind, all scenarios pooled\n")
print("| stage | kind | n base / cand | median | p95 | p99 | max |")
print("|---|---|---|---|---|---|---|")
for stage, a, b in STAGES:
    for kn, kind in KINDS.items():
        x = [v for sc in scs for v in pooled("baseline", sc, a, b, kind)]
        y = [v for sc in scs for v in pooled("candidate", sc, a, b, kind)]
        cells = [f"{q(x,p):.1f} → {q(y,p):.1f}" for p in (.5, .95, .99)]
        print(f"| {stage} | {kn} | {len(x)} / {len(y)} | " + " | ".join(cells) + f" | {max(x):.1f} → {max(y):.1f} |")
print("\n## Counts, 3 reps summed: baseline → candidate\n")
keys = [k for k, v in json.load(open(glob.glob(f"{ROOT}/baseline/rep1/*.json")[0])).items() if isinstance(v, int) and k != "prs"]
print("| scenario | " + " | ".join(keys) + " | superseded | not shown |"); print("|---" * (len(keys)+3) + "|")
def sup(label, sc): return sum(r["superseded"] == "true" for r in rows(label, sc))
def unshown(label, sc): return sum(r["superseded"] != "true" and not r["shown_us"] for r in rows(label, sc))
for sc in scs:
    print(f"| {sc} | " + " | ".join(f"{sums('baseline',sc,k)} → {sums('candidate',sc,k)}" for k in keys)
          + f" | {sup('baseline',sc)} → {sup('candidate',sc)} | {unshown('baseline',sc)} → {unshown('candidate',sc)} |")
