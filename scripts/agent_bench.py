#!/usr/bin/env python3
"""The gic agent benchmark (docs/agent-bench.md).

  agent_bench.py world DIR [--gic BINARY]   write the demo world and DIR/gic
  agent_bench.py questions                  print the questions for the agent
  agent_bench.py check DIR ANSWERS [--json] score an answers file

Python 3.9 or later, standard library only. `world` needs Rust (cargo).
The world has no token: gic answers from its cache and spends no API
point. The report counts correct answers and the reads that needed
GitHub, which gic refused. It makes no claim about tokens.
"""

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
QUESTIONS = HERE / "agent_bench_questions.json"
# gic logs each refused read with its error code (crates/gic/tests/cli.rs,
# `failed_commands_are_in_the_log`). Without a token, a read that needs
# GitHub fails with `auth`.
REFUSED = 'code="auth"'
PR_URL = re.compile(r"^https?://[^/]+/([^/]+/[^/]+)/pull/(\d+)/?$")


def load_questions():
    with open(QUESTIONS, encoding="utf-8") as f:
        return json.load(f)


def norm_pr(value):
    if not isinstance(value, str):
        return None
    text = value.strip().strip("`")
    url = PR_URL.match(text)
    if url:
        text = f"{url.group(1)}#{url.group(2)}"
    return text.lower()


def norm_text(value):
    if not isinstance(value, str):
        return None
    return value.strip().strip("`\"'").lower()


def norm_count(value):
    if isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value
    if isinstance(value, str) and value.strip().isdigit():
        return int(value.strip())
    return None


def norm(kind, value):
    """The answer in a form to compare; None when it has the wrong shape."""
    if kind == "count":
        return norm_count(value)
    if kind == "pr":
        return norm_pr(value)
    if kind == "prs":
        if not isinstance(value, list):
            return None
        refs = [norm_pr(v) for v in value]
        return None if None in refs else sorted(set(refs))
    if kind == "login":
        text = norm_text(value)
        return text.lstrip("@") if text is not None else None
    if kind == "text":
        return norm_text(value)
    raise ValueError(f"unknown kind {kind}")


def score(questions, answers):
    """One row per question: its id, `right`, `wrong` or `missing`, and
    what was given and expected."""
    rows = []
    for q in questions["questions"]:
        given = answers.get(q["id"])
        want = norm(q["kind"], q["answer"])
        if given is None:
            result = "missing"
        elif norm(q["kind"], given) == want:
            result = "right"
        else:
            result = "wrong"
        rows.append({"id": q["id"], "result": result, "given": given, "expected": q["answer"]})
    return rows


def refused_reads(world):
    logs = Path(world) / "state" / "logs"
    if not logs.is_dir():
        return 0
    return sum(p.read_text(encoding="utf-8", errors="replace").count(REFUSED) for p in logs.iterdir())


def report(questions, rows, refused):
    right = sum(r["result"] == "right" for r in rows)
    return {
        "benchmark": "gic agent benchmark",
        "version": questions["version"],
        "correct": right,
        "questions": len(rows),
        "rows": rows,
        "reads_refused": refused,
        "api_points": 0,
    }


def print_report(rep):
    print(f"{rep['benchmark']} v{rep['version']}")
    print(f"correct: {rep['correct']} of {rep['questions']}")
    for r in rep["rows"]:
        line = f"  {r['id']} {r['result']}"
        if r["result"] == "wrong":
            line += f": given {json.dumps(r['given'])}, expected {json.dumps(r['expected'])}"
        print(line)
    print(f"reads that needed GitHub (refused, no token): {rep['reads_refused']}")
    print("API points spent: 0 (the world has no token; gic read its cache)")


def cmd_questions(_args):
    q = load_questions()
    print(f"Answer with gic on the world ({q['world']}).")
    print("Run gic only through the world's wrapper, `<world>/gic`.")
    print('Write a JSON object: {"q01": <answer>, ...}. A count is a number; a list is a JSON array.')
    print()
    for item in q["questions"]:
        print(f"{item['id']}: {item['question']}")


def cmd_check(args):
    try:
        with open(args.answers, encoding="utf-8") as f:
            answers = json.load(f)
    except (OSError, ValueError) as e:
        sys.exit(f"cannot read the answers: {e}")
    if not isinstance(answers, dict):
        sys.exit('the answers must be a JSON object: {"q01": ..., ...}')
    q = load_questions()
    rep = report(q, score(q, answers), refused_reads(args.world))
    if args.json:
        print(json.dumps(rep, indent=2))
    else:
        print_report(rep)
    return 0 if rep["correct"] == rep["questions"] else 1


def build_gic():
    out = subprocess.run(
        ["cargo", "build", "-p", "gic", "--locked", "--message-format=json-render-diagnostics"],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    ).stdout
    for line in out.splitlines():
        msg = json.loads(line)
        if msg.get("reason") == "compiler-artifact" and msg["target"]["name"] == "gic" and msg.get("executable"):
            return Path(msg["executable"])
    sys.exit("cargo built no gic binary")


WRAPPER = """#!/bin/sh
# gic on the benchmark's world: a clean environment, no token, no gh.
W={world}
exec env -i HOME="$W/home" PATH="$W/empty-bin" GIC_CONFIG_DIR="$W/config" \\
  GIC_CACHE_DIR="$W/cache" GIC_STATE_DIR="$W/state" "$W/bin/gic" "$@"
"""


def cmd_world(args):
    world = Path(args.dir).resolve()
    if world.exists():
        sys.exit(f"{world} exists: give a new folder")
    env = dict(os.environ, GIC_BENCH_DIR=str(world))
    subprocess.run(
        ["cargo", "test", "-p", "gic", "--locked", "--test", "agent_bench", "--",
         "--ignored", "--exact", "write_the_world"],
        cwd=ROOT,
        env=env,
        check=True,
    )
    binary = Path(args.gic).resolve() if args.gic else build_gic()
    for sub in ["bin", "home", "empty-bin"]:
        (world / sub).mkdir(parents=True, exist_ok=True)
    # A copy: a later build can remove or change the built binary.
    shutil.copy2(binary, world / "bin" / "gic")
    wrapper = world / "gic"
    wrapper.write_text(WRAPPER.format(world=shlex.quote(str(world))), encoding="utf-8")
    wrapper.chmod(0o755)
    print(f"world: {world}")
    print(f"run gic as: {shlex.quote(str(wrapper))} <command>   (MCP: {shlex.quote(str(wrapper))} mcp)")
    print("next: give the agent the output of `agent_bench.py questions`")
    return 0


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="command", required=True)
    w = sub.add_parser("world", help="write the demo world and its gic wrapper into a new folder")
    w.add_argument("dir")
    w.add_argument("--gic", help="a gic binary to use (default: cargo build -p git-console)")
    w.set_defaults(run=cmd_world)
    q = sub.add_parser("questions", help="print the questions for the agent")
    q.set_defaults(run=cmd_questions)
    c = sub.add_parser("check", help="score an answers file")
    c.add_argument("world")
    c.add_argument("answers")
    c.add_argument("--json", action="store_true")
    c.set_defaults(run=cmd_check)
    args = p.parse_args(argv)
    return args.run(args) or 0


if __name__ == "__main__":
    sys.exit(main())
