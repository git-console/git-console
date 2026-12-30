#!/usr/bin/env python3
"""Keep GitHub's own numbers about the repository (NEX-227).

    scripts/metrics.py read   OWNER/REPO FILE   read GitHub, add to FILE
    scripts/metrics.py report FILE              the last weeks, as a table

ngt sends no telemetry. GitHub counts views, clones and release downloads
by itself, but shows views and clones for the last 14 days only: run
`read` at least every 13 days, or days are lost. The report names the
days that no read covered.

The numbers need write access to the repository, so this runs with your
own `gh` login and not in an Action: a workflow's token cannot get that
permission, and a personal token does not belong in a public repository.
FILE is yours: keep it outside the repository.

Read only: it sends no write to GitHub. When a request fails, FILE stays
as it was.
"""

import argparse
import json
import os
import subprocess
import sys
from datetime import date, datetime, timedelta, timezone
from pathlib import Path


def gh(path, *flags):
    out = subprocess.run(
        ["gh", "api", *flags, path], capture_output=True, text=True, timeout=60
    )
    if out.returncode != 0:
        sys.exit(f"{path}: {out.stderr.strip()}\nNothing was written.")
    return json.loads(out.stdout)


def fetch(repo):
    """Every answer, before anything is stored."""
    about = gh(f"repos/{repo}")
    # `--slurp` gives one list of pages.
    pages = gh(f"repos/{repo}/releases?per_page=100", "--paginate", "--slurp")
    return {
        "id": about["id"],
        "stars": about["stargazers_count"],
        "forks": about["forks_count"],
        "views": gh(f"repos/{repo}/traffic/views")["views"],
        "clones": gh(f"repos/{repo}/traffic/clones")["clones"],
        "referrers": gh(f"repos/{repo}/traffic/popular/referrers"),
        "paths": gh(f"repos/{repo}/traffic/popular/paths"),
        "downloads": {
            f"{release['tag_name']}/{asset['name']}": asset["download_count"]
            for page in pages
            for release in page
            for asset in release["assets"]
        },
    }


def add(store, got, today):
    """Adds one read to the store. A second read on a day replaces the first."""
    if store.setdefault("id", got["id"]) != got["id"]:
        sys.exit("FILE holds another repository. Nothing was written.")
    for kind in ("views", "clones"):
        days = store.setdefault(kind, {})
        for row in got[kind]:
            day = row["timestamp"][:10]
            old = days.get(day, {"count": 0, "uniques": 0})
            # Today still grows, and a day at the end of GitHub's window
            # must not shrink.
            days[day] = {k: max(old[k], row[k]) for k in ("count", "uniques")}
    store.setdefault("reads", {})[today.isoformat()] = {
        k: got[k] for k in ("stars", "forks", "referrers", "paths", "downloads")
    }
    return store


def first_day(store):
    """The first day that a read could see."""
    return date.fromisoformat(min(store["reads"])) - timedelta(13)


def uncovered(store, today):
    """Days since the first read that no read could see. GitHub can leave
    out a day without a view: a day that is not there is not always lost."""
    reads = sorted(date.fromisoformat(d) for d in store["reads"])
    lost = []
    for a, b in zip(reads, reads[1:] + [today]):
        # A read surely sees the 13 days before it. GitHub gives 14 days,
        # with or without the day of the read, which is not over yet.
        lost += [a + timedelta(n) for n in range((b - a).days - 13)]
    return lost


def report(store, today):
    lines = ["week of     views  visitor-days  clones"]
    monday = today - timedelta(today.weekday())
    lost = uncovered(store, today)
    for back in range(7, -1, -1):
        start = monday - timedelta(7 * back)
        days = [start + timedelta(n) for n in range(7)]
        if days[-1] < first_day(store):
            continue
        week = {d.isoformat() for d in days}
        part = days[0] < first_day(store) or any(d in lost for d in days)

        def total(kind, key):
            return sum(v[key] for d, v in store[kind].items() if d in week)

        lines.append(
            f"{start}  {total('views', 'count'):5}"
            f"  {total('views', 'uniques'):12}  {total('clones', 'count'):6}"
            + ("  some days not known" if part else "")
        )
    last = max(store["reads"])
    now = store["reads"][last]
    lines += ["", f"Read on {last}: {now['stars']} stars, {now['forks']} forks"]
    lines.append("Downloads, bots and installers included:")
    lines += [f"  {n:6}  {name}" for name, n in sorted(now["downloads"].items())]
    lines.append("From, in the 14 days before that read:")
    lines += [
        f"  {r['count']:6}  {r['referrer']} ({r['uniques']} visitors)"
        for r in now["referrers"]
    ]
    if lost:
        lines.append(f"Not known: {len(lost)} days, {lost[0]} to {lost[-1]}")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    read = sub.add_parser("read")
    read.add_argument("repo")
    read.add_argument("file", type=Path)
    sub.add_parser("report").add_argument("file", type=Path)
    args = parser.parse_args()
    today = datetime.now(timezone.utc).date()
    if args.command == "report":
        print(report(json.loads(args.file.read_text()), today))
        return
    store = json.loads(args.file.read_text()) if args.file.exists() else {}
    add(store, fetch(args.repo), today)
    part = args.file.with_name(args.file.name + ".part")
    part.write_text(json.dumps(store, indent=1, sort_keys=True) + "\n")
    os.replace(part, args.file)


if __name__ == "__main__":
    main()
