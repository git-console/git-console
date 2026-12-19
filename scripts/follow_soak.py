#!/usr/bin/env python3
"""Soak of Follow on public repos (NEX-438, docs/specs/follow.md, section 6).

    scripts/follow_soak.py run    NGT DIR [--days 7]   follow, watch, compare
    scripts/follow_soak.py report DIR                  what it found

`run` keeps `ngt watch mine` going on a scratch cache, follows new public
PRs a few times a day, and compares each event of the change log with
GitHub. The comparison asks GitHub itself (`gh api`) and shares no code
with ngt. It also looks for what ngt missed: merges, closes, queue
events, releases and CI on main that GitHub knows and the log does not.
It does not look for missed reverts.

Read only: it sends no write to GitHub. Your own PRs are followed by
themselves, so the scratch cache and `events.ndjson` can hold private
data. The comparison and the report read only the repos in REPOS. Delete
DIR after the soak.
"""

import argparse
import json
import os
import re
import sqlite3
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

# Busy public repos: releases each day or week, merge queues, prereleases,
# release branches, a default branch with another name.
REPOS = {
    699532645: "astral-sh/uv",
    523043277: "astral-sh/ruff",
    212613049: "cli/cli",
    671654508: "biomejs/biome",
    70107786: "vercel/next.js",
    50565430: "pnpm/pnpm",
    133442384: "denoland/deno",
    340547520: "zed-industries/zed",
    17420913: "rust-lang/cargo",
    12888993: "home-assistant/core",
    322484700: "jj-vcs/jj",
    76734068: "renovatebot/renovate",
    633817517: "prefix-dev/pixi",
    348060227: "withastro/astro",
}
HOUR = 3_600_000
FEED_MS = 4 * HOUR
CHECK_MS = HOUR // 4
MISSING_MS = 6 * HOUR
# An event is compared once this old: GitHub's own answers settle.
SETTLE_MS = 10 * 60_000
# How late ngt may be before a fact counts as missed: someone else's PR
# has its details read once an hour, under a cap (section 2).
LATE_MS = 4 * HOUR
OPEN_MAX = 120
# How often ngt reads the detail of a followed PR that no list reads.
DETAIL_MS = HOUR
GOOD = {"SUCCESS", "NEUTRAL", "SKIPPED"}
BAD = {"FAILURE", "TIMED_OUT", "STARTUP_FAILURE", "ACTION_REQUIRED", "ERROR"}


def now_ms():
    return int(time.time() * 1000)


def ms(text):
    if not text:
        return None
    return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp() * 1000)


def iso(at):
    return datetime.fromtimestamp(at / 1000, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


class NotNow(Exception):
    """GitHub did not answer. Says nothing about ngt."""


# An answer of another shape than asked for: a deleted PR, a moved repo.
ODD = (KeyError, TypeError, IndexError, ValueError)


def gh(*args):
    try:
        out = subprocess.run(["gh", "api", *args], capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired as e:
        raise NotNow("timeout") from e
    if out.returncode:
        if "HTTP 404" in out.stderr or "HTTP 422" in out.stderr:
            return None
        raise NotNow(out.stderr.strip()[:200])
    return json.loads(out.stdout)


PR = """query($o:String!,$n:String!,$pr:Int!){repository(owner:$o,name:$n){
 defaultBranchRef{name}
 pullRequest(number:$pr){state isDraft createdAt mergedAt closedAt headRefOid
  baseRefName reviewDecision mergeCommit{oid}
  timelineItems(last:100,itemTypes:[READY_FOR_REVIEW_EVENT,ADDED_TO_MERGE_QUEUE_EVENT,
   REMOVED_FROM_MERGE_QUEUE_EVENT]){nodes{__typename
   ... on ReadyForReviewEvent{createdAt} ... on AddedToMergeQueueEvent{createdAt}
   ... on RemovedFromMergeQueueEvent{createdAt reason}}}
  reviews(last:60,states:[APPROVED,CHANGES_REQUESTED,DISMISSED]){nodes{state submittedAt}}}}}"""


def read_pr(repo, number):
    owner, name = repo.split("/")
    got = gh("graphql", "-f", f"query={PR}", "-F", f"o={owner}", "-F", f"n={name}", "-F", f"pr={number}")
    repository = got["data"]["repository"]
    pr = repository["pullRequest"]
    pr["default"] = repository["defaultBranchRef"]["name"]
    return pr


ROLLUP = """query($o:String!,$n:String!,$oid:GitObjectID!){repository(owner:$o,name:$n){
 object(oid:$oid){... on Commit{statusCheckRollup{state}}}}}"""


def rollup(repo, oid):
    """GitHub's own word for the commit now: SUCCESS, FAILURE, ... or None."""
    owner, name = repo.split("/")
    got = gh("graphql", "-f", f"query={ROLLUP}", "-F", f"o={owner}", "-F", f"n={name}", "-F", f"oid={oid}")
    commit = got["data"]["repository"]["object"]
    return commit and commit["statusCheckRollup"] and commit["statusCheckRollup"]["state"]


def suites(repo, oid):
    """Each Actions run of the commit by its check suite: (event, conclusion
    of its newest attempt, when that attempt started)."""
    out, page = {}, 1
    while page <= 10:
        got = gh(f"repos/{repo}/actions/runs?head_sha={oid}&per_page=100&page={page}") or {"workflow_runs": []}
        for r in got["workflow_runs"]:
            out[r["check_suite_id"]] = (r["event"], (r["conclusion"] or "").upper(), ms(r["run_started_at"]))
        if len(got["workflow_runs"]) < 100:
            break
        page += 1
    return out


def runs(repo, oid):
    """Every check run and status of a commit, re-runs too:
    (name, started, ended, conclusion). As GitHub's rollup does, without
    the runs of other events (a nightly on a schedule, a comment), and a job
    that may fail (`continue-on-error`: its run passed) is no failure:
    zed-industries/zed 4617e17, 2026-12-11."""
    of, out, page = suites(repo, oid), [], 1
    while page <= 10:
        got = gh(f"repos/{repo}/commits/{oid}/check-runs?filter=all&per_page=100&page={page}")
        if got is None:
            return None
        for r in got["check_runs"]:
            event, ended, attempt_ms = of.get(r["check_suite"]["id"], (None, None, None))
            if event not in (None, "push", "merge_group", "pull_request", "pull_request_target", "dynamic"):
                continue
            verdict = (r["conclusion"] or "").upper()
            # A job of an earlier attempt that failed did fail then.
            newest = attempt_ms and r["started_at"] and ms(r["started_at"]) >= attempt_ms
            if verdict in BAD and ended == "SUCCESS" and newest:
                verdict = "NEUTRAL"
            # A job that failed because its run was cancelled: the run's
            # end decides (pnpm/pnpm e992708, 2026-12-13).
            if verdict in BAD and ended == "CANCELLED" and newest:
                verdict = "CANCELLED"
            # Two workflows can have a job of one name.
            name = f"{r['check_suite']['id']}/{r['name']}" if event is None else f"{event}/{r['name']}"
            out.append((name, ms(r["started_at"]), ms(r["completed_at"]), verdict))
        if len(got["check_runs"]) < 100:
            break
        page += 1
    for s in gh(f"repos/{repo}/commits/{oid}/statuses?per_page=100") or []:
        done = s["state"] != "pending"
        out.append((s["context"], ms(s["created_at"]), ms(s["created_at"]) if done else None, s["state"].upper()))
    return out


def ci_at(all_runs, at):
    """What GitHub's checks said at `at`: the last run of each name that had
    started by then. ('failed' | 'passed' | 'runs' | 'none', names)."""
    last = {}
    for name, start, end, verdict in all_runs:
        if start is None or start > at:
            continue
        if name not in last or start >= last[name][0]:
            last[name] = (start, end, verdict)
    if not last:
        return "none", []
    ended = {n: v for n, (_, e, v) in last.items() if e is not None and e <= at}
    bad = [n for n, v in ended.items() if v in BAD]
    if bad:
        return "failed", bad
    waits = [n for n in last if n not in ended]
    if waits:
        return "runs", waits
    other = [n for n, v in ended.items() if v not in GOOD]
    return ("cancelled", other) if other else ("passed", [])


def holds(repo, tag, oid):
    """Whether the tag's history holds the commit."""
    got = gh(f"repos/{repo}/compare/{oid}...{tag}?per_page=1")
    return None if got is None else got["status"] in ("ahead", "identical")


# The spec's rule (section 1), written again here on purpose.
PRE = re.compile(
    r"\d[-.](alpha|beta|rc|pre|preview|canary|nightly|next|dev|snapshot|insiders|experimental)"
    r"([.-]?\d+)*$|\d(a|b|rc)\d+$",
    re.I,
)


def releases(repo, since):
    """Published releases since `since`, oldest first: (at, tag, pre)."""
    out = []
    for page in range(1, 6):
        got = gh(f"repos/{repo}/releases?per_page=50&page={page}") or []
        for r in got:
            if r["published_at"] and ms(r["published_at"]) >= since:
                out.append((ms(r["published_at"]), r["tag_name"], r["prerelease"] or bool(PRE.search(r["tag_name"]))))
        if len(got) < 50 or min(ms(r["created_at"]) for r in got) < since - 30 * 24 * HOUR:
            break
    return sorted(out)


OK, WRONG, LOOK = "ok", "wrong", "look"
# What has no host time can be old news: what happened this long before the
# follow began is wrong, also when it is true.
OLD_MS = 10 * 60_000


def compare(event, repo, number):
    """(verdict, why) for one event. `look`: a person has to decide; it is
    not counted as right."""
    kind, subject, host, seen = event["kind"], event["subject"], event["host_ms"], event["seen_ms"]
    pr = read_pr(repo, number)
    if kind == "opened":
        return (OK, "") if ms(pr["createdAt"]) == host else (WRONG, f"GitHub: {pr['createdAt']}")
    if kind in ("ready", "queued", "left_queue"):
        name = {"ready": "ReadyForReviewEvent", "queued": "AddedToMergeQueueEvent",
                "left_queue": "RemovedFromMergeQueueEvent"}[kind]
        for i in pr["timelineItems"]["nodes"]:
            if i["__typename"] == name and ms(i["createdAt"]) == host:
                if i.get("reason") == "merged":
                    return WRONG, "the queue merged it"
                return OK, i.get("reason") or ""
        return WRONG, "no such event on GitHub"
    if kind in ("merged", "closed"):
        at = ms(pr["mergedAt"] if kind == "merged" else pr["closedAt"])
        if kind == "closed" and pr["state"] == "OPEN":
            return LOOK, "open again"
        # The push that landed it can be a second before `mergedAt`.
        near = at and host and abs(at - host) <= 5000
        return (OK, "") if near else (WRONG, f"GitHub: {pr['mergedAt'] or pr['closedAt']}")
    if kind in ("approved", "changes_requested"):
        want = kind.upper()
        given = [r for r in pr["reviews"]["nodes"] if r["state"] in (want, "DISMISSED") and ms(r["submittedAt"]) <= seen]
        if not given:
            return WRONG, "no such review on GitHub before it"
        # GitHub gives the decision now, not as it was: with a review since,
        # only a person can tell.
        after = [r for r in pr["reviews"]["nodes"] if ms(r["submittedAt"]) > seen]
        if after or pr["reviewDecision"] != want:
            return LOOK, f"{len(after)} reviews since, GitHub decides {pr['reviewDecision']} now"
        return OK, ""
    if kind in ("checks_failed", "checks_passed", "main_failed", "main_passed"):
        if kind.startswith("main") and (not pr["mergeCommit"] or pr["mergeCommit"]["oid"] != subject):
            return WRONG, f"GitHub's merge commit is {pr['mergeCommit'] and pr['mergeCommit']['oid']}"
        every = runs(repo, subject)
        if every is None:
            return LOOK, "the commit is gone"
        # A commit inside a push of several has no run of its own: CI ran on
        # the push's newest commit, and ngt takes that one's (cli.md, NEX-335;
        # astral-sh/uv 20b5dd7, 2026-12-16).
        tip = subject
        if kind.startswith("main") and not every and rollup(repo, subject) is None:
            later = gh(f"repos/{repo}/compare/{subject}...{pr['default']}?per_page=10") or {"commits": []}
            for c in later["commits"][:10]:
                found = runs(repo, c["sha"])
                if found:
                    every, tip = found, c["sha"]
                    break
        want = "failed" if kind.endswith("failed") else "passed"
        # ngt saw the state at its last read, up to 5 minutes before the
        # pass for its own reads and up to an hour for a detail.
        said = {ci_at(every, seen - back)[0] for back in (0, 60_000, 180_000, 360_000, 900_000, HOUR)}
        ends = [e for _, _, e, _ in every if e]
        if want in said and kind.startswith("main") and ends and max(ends) < event["began_ms"] - OLD_MS:
            return WRONG, f"old news: its checks ended {iso(max(ends))}, followed {iso(event['began_ms'])}"
        # A PR's own checks: GitHub's rollup counts a cancelled one as a
        # failure, and ngt says what GitHub says (renovatebot/renovate#48853).
        # CI on main has the founder's rule: a cancelled check is no failure.
        if kind == "checks_failed" and "cancelled" in said:
            return OK, "cancelled checks, as GitHub's rollup counts them"
        # A PR's head: GitHub's rollup is what ngt shows, and a rollup of a
        # fixed commit changes only by a re-run.
        if kind.startswith("checks") and rollup(repo, subject) == {"failed": "FAILURE", "passed": "SUCCESS"}[want]:
            return OK, "as GitHub's rollup says"
        if want in said:
            return OK, "" if tip == subject else f"CI of the push's tip {tip[:9]}"
        state, names = ci_at(every, seen)
        why = f"its checks said {state}: {', '.join(names[:4])}"
        if rollup(repo, subject) == {"failed": "FAILURE", "passed": "SUCCESS"}[want]:
            return LOOK, f"GitHub's rollup agrees now, {why}"
        return WRONG, why
    if kind == "reverted":
        commit = gh(f"repos/{repo}/commits/{subject}")
        if commit is None:
            return WRONG, "no such commit"
        text = commit["commit"]["message"]
        merge = pr["mergeCommit"] and pr["mergeCommit"]["oid"]
        if subject == merge or not re.search(r"revert|back(s|ed)? out", text, re.I):
            return LOOK, "the commit does not say that it reverts"
        if not ((merge and merge[:7] in text) or re.search(rf"#{number}\b", text)):
            return LOOK, "the commit names neither the PR nor its commit"
        return (OK, "") if holds(repo, pr["default"], subject) else (WRONG, "not on the default branch")
    if kind in ("released", "prereleased"):
        oid = pr["mergeCommit"] and pr["mergeCommit"]["oid"]
        if not oid:
            return WRONG, "not merged on GitHub"
        inside = holds(repo, subject, oid)
        if not inside:
            return WRONG, "no such tag" if inside is None else "the tag does not hold the commit"
        pre = kind == "prereleased"
        before = releases(repo, ms(pr["mergedAt"]) - 7 * 24 * HOUR)
        mine = [r for r in before if r[1] == subject]
        if mine and host and mine[0][0] != host:
            return WRONG, f"published {iso(mine[0][0])}"
        is_pre = mine[0][2] if mine else bool(PRE.search(subject))
        if is_pre != pre:
            # A repo of prereleases only: its prerelease is the release.
            stable = [r for r in releases(repo, 0) if not r[2]]
            if pre or stable:
                return WRONG, "a stable release" if pre else "a prerelease"
            pre = True
        cut = mine[0][0] if mine else (host or seen)
        for at, tag, other in before:
            if at < cut and (other == pre) and at >= ms(pr["mergedAt"]) and holds(repo, tag, oid):
                return WRONG, f"{tag} held it first"
        return OK, ""
    return LOOK, "unknown kind"


def missing(change, repo, number, have, began, now):
    """What GitHub knows since the log began, and the log does not hold."""
    pr = read_pr(repo, number)
    out = []

    def want(kind, at, subject=None):
        if at and began < at < now - LATE_MS:
            if not any(k == kind and (subject is None or s == subject) for k, s in have):
                out.append((kind, subject or iso(at), at))

    if pr["mergedAt"]:
        want("merged", ms(pr["mergedAt"]))
    elif pr["state"] == "CLOSED":
        want("closed", ms(pr["closedAt"]))
    names = {"ReadyForReviewEvent": "ready", "AddedToMergeQueueEvent": "queued",
             "RemovedFromMergeQueueEvent": "left_queue"}
    end = ms(pr["mergedAt"] or pr["closedAt"])
    for i in pr["timelineItems"]["nodes"]:
        if i.get("reason") == "merged":
            continue
        # A PR of someone else has its detail read once an hour while it is
        # open (follow.md, section 2): a step its end came within the hour of
        # can be missed by design (zed-industries/zed#68141).
        if end and end - ms(i["createdAt"]) < DETAIL_MS:
            continue
        want(names[i["__typename"]], ms(i["createdAt"]), str(ms(i["createdAt"])))
    oid = pr["mergeCommit"] and pr["mergeCommit"]["oid"]
    if oid and pr["baseRefName"] == pr["default"]:
        merged = ms(pr["mergedAt"])
        first = {}
        for at, tag, pre in releases(repo, merged):
            if pre in first or (pre and False in first):
                continue
            if holds(repo, tag, oid):
                first[pre] = at
                want("prereleased" if pre else "released", at, tag)
        every = runs(repo, oid)
        if every and not any(k in ("main_passed", "main_failed") for k, _ in have):
            state, _ = ci_at(every, now - LATE_MS)
            if state in ("passed", "failed"):
                end = max(e for _, _, e, _ in every if e)
                want(f"main_{state}", max(end, merged), oid)
    return out


class Soak:
    def __init__(self, ngt, dir_):
        self.ngt, self.dir = ngt, dir_
        self.env = {k: os.environ[k] for k in ("PATH", "HOME", "USER", "LANG", "TMPDIR", "NGT_LOG") if k in os.environ}
        self.env |= {f"NGT_{k.upper()}_DIR": str(dir_ / k) for k in ("config", "cache", "state")}
        self.env |= {"GH_BROWSER": "/usr/bin/true", "NGT_NO_UPDATE_NOTIFIER": "1", "GH_TELEMETRY": "0"}
        self.db = sqlite3.connect(dir_ / "soak.db")
        self.db.executescript(
            """CREATE TABLE IF NOT EXISTS verdicts (seq INTEGER PRIMARY KEY, pr TEXT, kind TEXT, subject TEXT,
                 host_ms INTEGER, seen_ms INTEGER, verdict TEXT, why TEXT, at_ms INTEGER);
               CREATE TABLE IF NOT EXISTS missing (pr TEXT, kind TEXT, subject TEXT, host_ms INTEGER,
                 first_ms INTEGER, came_ms INTEGER, PRIMARY KEY (pr, kind, subject));
               CREATE TABLE IF NOT EXISTS done (what TEXT PRIMARY KEY, at_ms INTEGER);
               CREATE TABLE IF NOT EXISTS followed (pr TEXT PRIMARY KEY, at_ms INTEGER, state TEXT);"""
        )
        self.watch, self.cursor = None, None

    def log(self, text):
        line = f"{iso(now_ms())} {text}"
        print(line, flush=True)
        with open(self.dir / "soak.log", "a") as f:
            f.write(line + "\n")

    def call(self, *args):
        return subprocess.run([self.ngt, *args], env=self.env, capture_output=True, text=True, timeout=300)

    def cache(self):
        found = sorted(self.dir.glob("cache/**/cache.db"))
        if not found:
            return None
        db = sqlite3.connect(f"file:{found[0]}?mode=ro", uri=True, timeout=10)
        db.row_factory = sqlite3.Row
        return db

    def due(self, what, every):
        row = self.db.execute("SELECT at_ms FROM done WHERE what = ?", (what,)).fetchone()
        return row is None or now_ms() - row[0] >= every

    def did(self, what):
        with self.db:
            self.db.execute("INSERT OR REPLACE INTO done VALUES (?, ?)", (what, now_ms()))

    def keep_watching(self):
        """`watch mine` in turns of 2 hours, each from the last cursor."""
        if self.watch and self.watch.poll() is None:
            return
        if self.watch:
            self.log(f"watch mine ended with {self.watch.returncode}")
            if self.watch.returncode == 7:
                raise SystemExit("the cursor is gone: the log began again, and so must the soak")
        last = self.dir / "events.ndjson"
        if last.exists():
            for line in last.read_text().splitlines():
                try:
                    record = json.loads(line)
                except ValueError:
                    continue
                if record.get("type") == "end" and record.get("next"):
                    self.cursor = record["next"]
        args = ["watch", "mine", "--timeout", "7200"] + (["--after", self.cursor] if self.cursor else [])
        with open(last, "a") as out, open(self.dir / "watch.err", "a") as err:
            self.watch = subprocess.Popen([self.ngt, *args], env=self.env, stdout=out, stderr=err)
        self.log("watch mine started" + (" from its last cursor" if self.cursor else ""))

    def feed(self):
        """Follow a few open PRs and one just merged in each repo."""
        files = list(self.dir.glob("state/follows/*.json"))
        # cache/<host>/<user id>/cache.db, state/follows/<host>-<user id>.json
        account = next(self.dir.glob("cache/*/*/cache.db")).parent
        path = files[0] if files else self.dir / "state/follows" / f"{account.parent.name}-{account.name}.json"
        stored = json.loads(path.read_text()) if files else {"version": 1, "follows": {}}
        open_now = self.db.execute("SELECT count(*) FROM followed WHERE state = 'open'").fetchone()[0]
        added, new = 0, []
        for db_id, repo in REPOS.items():
            query = f"repo:{repo} is:pr"
            picks = [("open", f"{query} is:open draft:false review:approved sort:updated-desc", 3),
                     ("open", f"{query} is:open draft:false sort:updated-desc", 2),
                     ("merged", f"{query} is:merged sort:updated-desc", 1)]
            for state, search, count in picks:
                if state == "open" and open_now + added >= OPEN_MAX:
                    continue
                got = gh("-X", "GET", "search/issues", "-f", f"q={search}", "-F", "per_page=15")
                taken = 0
                for item in (got or {"items": []})["items"]:
                    key = f"pr:gh:{db_id}:{item['number']}"
                    if key in stored["follows"] or taken == count:
                        continue
                    view = self.call("pr", "show", f"{repo}#{item['number']}", "--sync", "--json")
                    if view.returncode:
                        self.log(f"pr show of {key} ended with {view.returncode}")
                        continue
                    stored["follows"][key] = {"how": "follow", "at_ms": now_ms()}
                    new.append((key, now_ms(), state))
                    taken += 1
                    added += state == "open"
                time.sleep(2)
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        fresh = path.with_suffix(".new")
        fresh.write_text(json.dumps(stored, indent=2))
        fresh.chmod(0o600)
        fresh.replace(path)
        with self.db:
            self.db.executemany("INSERT OR IGNORE INTO followed VALUES (?, ?, ?)", new)
        self.log(f"follows {len(stored['follows'])} changes, {added} open ones new")

    def public(self, key):
        parts = key.split(":")
        repo = REPOS.get(int(parts[2])) if len(parts) == 4 and parts[0] == "pr" else None
        return (repo, int(parts[3])) if repo else None

    def check(self):
        cache = self.cache()
        if cache is None:
            return
        rows = cache.execute(
            """SELECT e.*, c.began_ms FROM change_events e JOIN changes c USING (key)
               WHERE silent = 0 AND seen_ms < ? ORDER BY seq""",
            (now_ms() - SETTLE_MS,),
        ).fetchall()
        settled = {r[0] for r in self.db.execute("SELECT seq FROM verdicts")}
        failed = 0
        for e in rows:
            where = self.public(e["pr"])
            if e["seq"] in settled or not where:
                continue
            try:
                verdict, why = compare(e, *where)
            except NotNow as stop:
                # Asked again in the next check; a person looks after a day.
                self.log(f"GitHub did not answer for {where[0]}#{where[1]} {e['kind']}: {stop}")
                if now_ms() - e["seen_ms"] < 24 * HOUR:
                    failed += 1
                    if failed == 5:
                        return
                    continue
                verdict, why = LOOK, f"no answer: {stop}"
            except ODD as odd:
                verdict, why = LOOK, f"no such answer: {type(odd).__name__}: {odd}"
            if verdict != OK:
                self.log(f"{verdict}: {where[0]}#{where[1]} {e['kind']} {e['subject']}: {why}")
            with self.db:
                self.db.execute(
                    "INSERT OR REPLACE INTO verdicts VALUES (?,?,?,?,?,?,?,?,?)",
                    (e["seq"], e["pr"], e["kind"], e["subject"], e["host_ms"], e["seen_ms"], verdict, why, now_ms()),
                )
                if e["kind"] in ("merged", "closed"):
                    self.db.execute("UPDATE followed SET state = ? WHERE pr = ?", (e["kind"], e["pr"]))

        waits = [e for e in rows if self.public(e["pr"]) and e["seq"] not in settled]
        left = len(waits) - self.db.execute(
            f"SELECT count(*) FROM verdicts WHERE seq IN ({','.join(str(e['seq']) for e in waits) or 0})"
        ).fetchone()[0]
        with self.db:
            self.db.execute("INSERT OR REPLACE INTO done VALUES ('not compared', ?)", (left,))

    def look_for_missing(self):
        cache = self.cache()
        if cache is None:
            return
        whole, failed = True, 0
        for c in cache.execute("SELECT key, began_ms FROM changes WHERE gone_ms IS NULL").fetchall():
            where = self.public(c["key"])
            if not where:
                continue
            have = [(r[0], r[1]) for r in cache.execute("SELECT kind, subject FROM change_events WHERE pr = ?", (c["key"],))]
            try:
                gaps = missing(c["key"], *where, have, c["began_ms"], now_ms())
            except (NotNow, *ODD) as stop:
                self.log(f"no missing check of {where[0]}#{where[1]}: {type(stop).__name__}: {stop}")
                whole = False
                failed += 1
                if failed == 5:
                    return
                continue
            with self.db:
                for kind, subject in have:
                    self.db.execute(
                        "UPDATE missing SET came_ms = ? WHERE pr = ? AND kind = ? AND subject = ? AND came_ms IS NULL",
                        (now_ms(), c["key"], kind, subject),
                    )
                for kind, subject, at in gaps:
                    new = self.db.execute(
                        "INSERT OR IGNORE INTO missing VALUES (?,?,?,?,?,NULL)", (c["key"], kind, subject, at, now_ms())
                    ).rowcount
                    if new:
                        self.log(f"missing: {where[0]}#{where[1]} {kind} {subject} ({iso(at)})")
        if whole:
            self.did("missing whole")

    def run(self, days):
        os.umask(0o077)
        config = self.dir / "config/config.toml"
        if not config.exists():
            for sub in ("config", "cache", "state"):
                (self.dir / sub).mkdir(mode=0o700, parents=True, exist_ok=True)
            config.write_text("[changes]\nrepos = []\n\n[alerts]\non = []\n\n[safety]\nread_only = true\n")
            first = self.call("pr", "show", "cli/cli#1", "--sync", "--json")
            if first.returncode:
                raise SystemExit(f"ngt cannot read GitHub: exit {first.returncode}")
            self.did("start")
        start = self.db.execute("SELECT at_ms FROM done WHERE what = 'start'").fetchone()[0]
        steps = [("feed", FEED_MS, self.feed), ("check", CHECK_MS, self.check),
                 ("missing", MISSING_MS, self.look_for_missing)]
        try:
            while now_ms() - start < days * 24 * HOUR:
                for name, every, step in steps:
                    # The first follows come before the first watch.
                    if name == "check":
                        self.keep_watching()
                    if self.due(name, every):
                        try:
                            step()
                        except NotNow as stop:
                            self.log(f"{name}: GitHub did not answer: {stop}")
                        except (sqlite3.Error, subprocess.TimeoutExpired, KeyError, TypeError) as e:
                            self.log(f"{name} failed: {type(e).__name__}: {e}")
                        self.did(name)
                time.sleep(30)
            self.log("the soak ended")
        finally:
            if self.watch and self.watch.poll() is None:
                self.watch.terminate()
                self.watch.wait(timeout=30)


def report(dir_):
    db = sqlite3.connect(f"file:{dir_ / 'soak.db'}?mode=ro", uri=True)
    start = db.execute("SELECT at_ms FROM done WHERE what = 'start'").fetchone()[0]
    hours = (now_ms() - start) / HOUR
    print(f"since {iso(start)} ({hours:.1f} h), {db.execute('SELECT count(*) FROM followed').fetchone()[0]} changes followed")
    done = dict(db.execute("SELECT what, at_ms FROM done"))
    whole = done.get("missing whole")
    print(f"not compared yet: {done.get('not compared', '?')}; last whole look for missing events: {iso(whole) if whole else 'none'}")
    print(f"{'event':<18}{'ok':>6}{'wrong':>7}{'look':>6}")
    for row in db.execute(
        """SELECT kind, sum(verdict='ok'), sum(verdict='wrong'), sum(verdict='look')
           FROM verdicts GROUP BY kind ORDER BY kind"""
    ):
        print(f"{row[0]:<18}{row[1]:>6}{row[2]:>7}{row[3]:>6}")
    for pr, kind, subject, verdict, why in db.execute(
        "SELECT pr, kind, subject, verdict, why FROM verdicts WHERE verdict <> 'ok' ORDER BY seq"
    ):
        print(f"{verdict}: {REPOS[int(pr.split(':')[2])]}#{pr.split(':')[3]} {kind} {subject[:40]}: {why}")
    for pr, kind, subject, at, came in db.execute("SELECT pr, kind, subject, host_ms, came_ms FROM missing ORDER BY host_ms"):
        said = f"came by {iso(came)}" if came else "never came"
        print(f"late: {REPOS[int(pr.split(':')[2])]}#{pr.split(':')[3]} {kind} {subject[:40]} at {iso(at)}, {said}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="what", required=True)
    run = sub.add_parser("run")
    run.add_argument("ngt", type=Path)
    run.add_argument("dir", type=Path)
    run.add_argument("--days", type=float, default=7)
    sub.add_parser("report").add_argument("dir", type=Path)
    args = parser.parse_args()
    if args.what == "report":
        return report(args.dir)
    args.dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    return Soak(str(args.ngt.resolve()), args.dir.resolve()).run(args.days)


if __name__ == "__main__":
    sys.exit(main())
