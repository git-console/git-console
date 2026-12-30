# The agent benchmark

Eleven fixed questions that an agent answers with `gic` on the demo
world. The result is the number of correct answers and the API points
spent. It makes no claim about tokens or speed.

## What it is

- **The world.** `gic_core::demo::world`: the fictional org
  `ochre_labs`, seen by the user `ana-oc`. The same world as `gic demo`
  and the README films. No login in it is a GitHub account, except
  `renovate`, a real GitHub app.
- **The cache.** `scripts/agent_bench.py world` writes the world into a
  new Git Console cache, as one complete sync would store it: the four built-in
  sections and the detail of each PR in them. Each run writes the same
  facts. Only the times move with the clock; no answer depends on them.
- **No token, no network.** The world's `gic` wrapper runs Git Console with an
  empty environment and an empty `PATH`: no `GH_TOKEN`, no `gh`. A read
  that needs GitHub (for example `--sync`) fails with `auth` and spends
  nothing. So Git Console spends 0 API points in a run, and the report counts
  the reads that Git Console refused.
- **The questions and answers.** `scripts/agent_bench_questions.json`.
  The test `the_reference_answers_hold` (`crates/gic/tests/agent_bench.rs`)
  runs the real binary on the world for each question and checks that
  the file holds Git Console's answer. A change to the world or to the CLI that
  changes an answer fails that test.
- **The checker.** `scripts/agent_bench.py check`. It compares each
  answer with the file: a PR as `owner/repo#number` (or its URL), case
  ignored; a list in any order; a count as a number.

## Run it

You need Rust and Python 3.9 or later. macOS or Linux.

```sh
python3 scripts/agent_bench.py world /tmp/gic-bench   # a new folder
python3 scripts/agent_bench.py questions > /tmp/gic-bench/questions.txt
```

Give the agent the questions, and tell it to run Git Console only as
`/tmp/gic-bench/gic <command>` (for MCP, `/tmp/gic-bench/gic mcp`) and
to write its answers as a JSON object to a file:

```json
{"q01": 7, "q02": "owner/repo#1", "q08": ["owner/repo#2", "owner/repo#3"]}
```

Then score the answers:

```sh
python3 scripts/agent_bench.py check /tmp/gic-bench answers.json
python3 scripts/agent_bench.py check /tmp/gic-bench answers.json --json
```

The check exits 0 when every answer is correct, else 1. A new folder
gives a clean count of refused reads. Delete the folder after the run.

## The questions

| ID | About | Reference command |
|---|---|---|
| q01 to q04 | The review queue: size, bot PR, failing CI, largest PR | `gic pr list --needs-review` (or `gic next`) |
| q05, q07, q08 | My open PRs: changes requested, CI running, ready | `gic pr list --mine` |
| q06 | Who requested changes | `gic pr show <pr>` |
| q09 | The failing check | `gic ci <pr>` |
| q10, q11 | Unresolved threads and their files | `gic pr threads <pr>` |

The MCP server has no tool that lists my own PRs. Through MCP alone,
q07 is not answerable: `next` leaves out a PR on which I have nothing to
do.

`next` with `following` answers "what changed on what I
follow" from the change log. No question asks it yet: the demo world
runs no pass of the log, so the benchmark's cache holds none.

## Limits

- The agent can run other tools, such as its own `gh`. The checker does
  not see them, and their API points are not counted. Run the agent
  without a GitHub token to keep the count true.
- The world is small (11 open PRs in the sections) and every fact in it is
  known. It does not test stale or unknown data.
- The cache holds the sections and the PR details only, not the landed
  or activity feeds. Questions about main's CI need more of the world.
- Changing the questions or answers changes the result: compare only
  runs with the same `version` in the questions file.
