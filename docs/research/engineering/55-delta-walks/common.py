import json, subprocess, time
FIELDS = """
id number title body isDraft state createdAt updatedAt
author { login __typename }
repository { databaseId id nameWithOwner isPrivate }
labels(first: 100) { nodes { name color } }
comments { totalCount }
reviewDecision
latestOpinionatedReviews(first: 20, writersOnly: true) { totalCount nodes { state author { __typename } } }
headRefOid headRefName isCrossRepository
commits(last: 1) { nodes { commit { oid committedDate statusCheckRollup { state } } } }
viewerLatestReview { submittedAt commit { oid } }
baseRefName isReadByViewer additions deletions changedFiles mergeable
"""
def gql(query, **vars):
    args = ["gh", "api", "graphql", "-f", "query=" + query]
    for k, v in vars.items():
        if v is None: continue
        args += ["-F" if isinstance(v, int) else "-f", f"{k}={v}"]
    t = time.monotonic()
    p = subprocess.run(args, capture_output=True, text=True)
    dt = time.monotonic() - t
    try: d = json.loads(p.stdout)
    except Exception: d = {"errors": [{"message": p.stderr[:200]}]}
    return d, dt
