import sys, json
from common import *
Q = "query($q:String!,$first:Int!,$after:String){ rateLimit{cost remaining} search(query:$q,type:ISSUE_ADVANCED,first:$first,after:$after){ issueCount pageInfo{hasNextPage endCursor} nodes{ __typename ... on PullRequest {"+FIELDS+"} } } }"
B = "query($ids:[ID!]!){ rateLimit{cost} nodes(ids:$ids){ __typename ... on PullRequest {"+FIELDS+"} } }"
out = []
for repo in ["NixOS/nixpkgs", "rust-lang/rust", "kubernetes/kubernetes"]:
    q = f"is:pr is:open repo:{repo} sort:updated-desc"
    after, ids = None, []
    for i in range(6):
        first = 10 if i == 0 else 25
        d, dt = gql(Q, q=q, first=first, after=after)
        if "errors" in d and not d.get("data"):
            out.append({"repo": repo, "page": i, "first": first, "s": round(dt,2), "error": d["errors"][0].get("message","")[:80]}); break
        s = d["data"]["search"]
        nodes = [n for n in s["nodes"] if n]
        pend = sum(1 for n in nodes if (n["commits"]["nodes"][0]["commit"]["statusCheckRollup"] or {}).get("state") in ("PENDING","EXPECTED"))
        ids += [(n["id"]) for n in nodes]
        out.append({"repo": repo, "page": i, "first": first, "rows": len(nodes), "s": round(dt,2), "cost": d["data"]["rateLimit"]["cost"], "total": s["issueCount"], "pending": pend})
        print(out[-1], flush=True)
        after = s["pageInfo"]["endCursor"]
    for n in (10, 25):
        import subprocess, time
        args = ["gh","api","graphql","-f","query="+B] + sum([["-f", f"ids[]={x}"] for x in ids[:n]], [])
        t = time.monotonic(); p = subprocess.run(args, capture_output=True, text=True); dt = time.monotonic()-t
        d = json.loads(p.stdout)
        out.append({"repo": repo, "by_id": n, "s": round(dt,2), "cost": d.get("data",{}).get("rateLimit",{}).get("cost"), "errors": len(d.get("errors",[]))})
        print(out[-1], flush=True)
json.dump(out, open("pages.json","w"), indent=1)
