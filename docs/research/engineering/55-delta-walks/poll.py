import json, time, subprocess, datetime
from common import gql
S = "query($q:String!){ search(query:$q,type:ISSUE_ADVANCED,first:50){ nodes{ ... on PullRequest { id number updatedAt } } } }"
N = "query($ids:[ID!]!){ nodes(ids:$ids){ ... on PullRequest { number updatedAt mergeable commits(last:1){nodes{commit{oid statusCheckRollup{state}}}} } } }"
repos = ["NixOS/nixpkgs", "kubernetes/kubernetes"]
st = {r: {"seen": {}, "mark": "", "fixed": None, "last": {}} for r in repos}
log = open("poll.ndjson", "a")
def emit(**k):
    k["at"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"); log.write(json.dumps(k)+"\n"); log.flush()
end = time.time() + 12*60
n = 0
while time.time() < end:
    t0 = time.time(); n += 1
    for r in repos:
        s = st[r]
        d, _ = gql(S, q=f"is:pr is:open repo:{r} sort:updated-desc")
        nodes = [x for x in (d.get("data") or {}).get("search", {}).get("nodes", []) if x]
        if not nodes: emit(repo=r, kind="search_error"); continue
        newmark = s["mark"]
        for pos, x in enumerate(nodes):
            old = s["seen"].get(x["number"])
            if old != x["updatedAt"]:
                if n > 1:
                    emit(repo=r, kind="changed", pos=pos, updatedAt=x["updatedAt"], mark=s["mark"], late=x["updatedAt"] < s["mark"])
                s["seen"][x["number"]] = x["updatedAt"]
            newmark = max(newmark, x["updatedAt"])
        s["mark"] = newmark
        if s["fixed"] is None: s["fixed"] = [x["id"] for x in nodes]
        args = ["gh","api","graphql","-f","query="+N] + sum([["-f", f"ids[]={i}"] for i in s["fixed"]], [])
        p = subprocess.run(args, capture_output=True, text=True)
        try: fx = [x for x in json.loads(p.stdout)["data"]["nodes"] if x]
        except Exception: emit(repo=r, kind="nodes_error"); continue
        for x in fx:
            c = x["commits"]["nodes"][0]["commit"]
            cur = {"u": x["updatedAt"], "m": x["mergeable"], "ci": (c["statusCheckRollup"] or {}).get("state"), "oid": c["oid"]}
            old = s["last"].get(x["number"])
            if old and old != cur:
                emit(repo=r, kind="fact", same_updated=old["u"] == cur["u"], same_head=old["oid"] == cur["oid"], m=[old["m"], cur["m"]], ci=[old["ci"], cur["ci"]])
            s["last"][x["number"]] = cur
    emit(kind="poll", n=n)
    time.sleep(max(0, 20 - (time.time() - t0)))
