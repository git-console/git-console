"""Classify changed insta snapshots after a rename: which differ only by the
name and by spacing (layout shift), and which need a human look."""
import re, subprocess, sys
root, old, new = sys.argv[1], sys.argv[2], sys.argv[3]
def git(*a): return subprocess.run(["git","-C",root,*a],capture_output=True,text=True,check=True).stdout
changed = [l.split("\t") for l in git("diff","--cached","--name-status","-M","origin/main","--","*.snap").splitlines()]
wt = set(git("diff","--name-only","--","*.snap").split())
rx = re.compile(r"(?<![A-Za-z0-9])"+old+r"(?![A-Za-z0-9])")
def norm(t):
    t = "\n".join(l for l in t.splitlines() if not l.startswith(("expression:","source:")))
    t = rx.sub(new, t)
    t = re.sub(r"[ .]+", " ", t)   # spacing and colour-row dots
    return t
paths = {}
for parts in changed:
    status = parts[0]
    src = parts[1]; dst = parts[-1]
    paths[dst] = src
for f in wt:
    paths.setdefault(f, f)
review, shift = [], []
for dst, src in sorted(paths.items()):
    try: before = git("show", f"origin/main:{src}")
    except subprocess.CalledProcessError: before = ""
    after = open(f"{root}/{dst}").read()
    if before == after: continue
    (shift if norm(before) == norm(after) else review).append(dst)
print(f"changed vs origin/main: {len(shift)+len(review)}; name or spacing only: {len(shift)}; need a look: {len(review)}")
for f in review: print("  review:", f)
