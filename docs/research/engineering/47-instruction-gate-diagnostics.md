# Retain failed instruction measurements

Date: 2026-11-05. Review follow-up; no separate Linear issue.

## Evidence

PR #402 at `17665add502df5a6f4bb939cd204634d8c86807a` failed its
[instruction gate](https://github.com/torbenlabs97/next-gen-tui/actions/runs/42010028066/job/127186382647).
All five benchmarks returned zero instructions and zero cache metrics.
Gungraun reported success, but the workflow's zero-count check rejected
these results. The wall-time and terminal tests did not run in that job.
The separate code-check job passed.

Zero does not establish a speed regression or prove that the code is fast.
The job did not retain Callgrind output. The cause remains unresolved.
The [second attempt](https://github.com/torbenlabs97/next-gen-tui/actions/runs/42010028066/job/127249884496)
failed the same way: all five instruction counts were zero. Both attempts
used the same head. Repeating the same rerun adds no useful evidence;
retain the raw output before the next investigation.

## Change

The instruction step now saves stderr with stdout in `bench.txt` and
logs Gungraun tool commands at debug level. On failure, the same job
uploads that file and `target/gungraun/`. Artifacts expire after seven days. The upload
has a two-minute timeout. No extra job runs, and successful measurements
upload no artifact. Each attempt has a separate artifact name.

The benchmark uses synthetic fixtures. The upload paths exclude the
application cache, account state, credentials and compiled binaries.
The failure status, instruction limits and zero-count check stay intact.

Gungraun documents its [output directory](https://gungraun.github.io/gungraun/latest/html/cli_and_env/output/out_directory.html)
and [debug logging](https://gungraun.github.io/gungraun/latest/html/cli_and_env/output/logging.html).
Its [entry-point documentation](https://gungraun.github.io/gungraun/0.18.1/html/benchmarks/library_benchmarks/custom_entry_point.html)
explains how function names control collection. The next failed artifact
can help check the executed Callgrind command and collection boundaries.
This is a diagnostic change, not a claimed fix for zero counts.

## Validation

Local workflow syntax and security checks passed: `actionlint` and
`zizmor` (offline). Formatting and workspace Clippy with all targets
passed. A shell probe ran the workflow's exact benchmark block with a
stub Cargo command: a positive count passed, zero failed with status 1,
and a tool failure preserved status 7 and saved stderr in `bench.txt`.
`cargo test --workspace --locked --no-fail-fast` passed. The 46 release
frame-budget tests were ignored in this debug run; this is not a release
speed result.

The upload itself requires GitHub Actions; local checks cannot prove
artifact delivery. CI on the PR must pass before merge.
