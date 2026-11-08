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

## First retained failure

The diagnostic run on #402 at `5a1b52d3` also failed. Its
[artifact](https://github.com/torbenlabs97/next-gen-tui/actions/runs/42032583684/artifacts/13417580230)
contains the runner output and all five Callgrind logs and profiles.
Valgrind 3.22.0 reports no crash. For example, `move_down` executed
5,150,895 basic blocks, but its collected instruction count is zero.
The collection trigger was `*::__gungraun_wrapper_mod::*` for every case.

This points to the entry-point trigger not activating. It does not yet
prove why. The library and runner both use version 0.20.0. The next failed
run also retains the executable's file type, ELF sections and demangled
symbols in `bench-symbols.txt`. This can distinguish missing debug data
or symbols from names that do not match the trigger. The benchmark and
its limits remain unchanged.

## Symbols are present

The run on `74eedcf9` retained an unstripped ELF with `.debug_info` and
`.symtab`. All five `frame::<case>::__gungraun_wrapper_mod::<case>`
functions appear in the demangled symbol table. Missing symbols do not
explain this failure.

A failure-only probe now runs the first case in three ways: collect from
program start, match the raw wrapper name, and match the demangled wrapper
name with inline debug information disabled. These profiles are diagnostic,
not gate results. They retain the original failed status and have a shared
two-minute timeout. Their output is included in the seven-day artifact.
The dispatch arguments come from the retained runner log for version 0.20.0.

## Remediation

The benchmark now supplies an exact demangled wrapper symbol for each case
and disables Gungraun's implicit trigger. The probe showed that program-start
collection works while the broad patterns do not. Exact matching is a hypothesis still under test; the probes do not prove
that wildcard matching is the cause. Collection must cover the same reducer
and frame work.
The fixed instruction caps are unchanged. CI must prove the counts are
non-zero and the limits remain valid.

The first exact-entry run stopped before measurement: the benchmark supplied
`collect-at-start=no`, which Valgrind 3.22.0 rejects. The option is
`collect-atstart=no`. This error was corrected. The earlier Clippy failure
was `useless_format`, not a type error; replacing that expression with a
plain borrowed string caused a local type error, then `.to_string()` fixed
both. Earlier progress messages overstated the root-cause and validation
claims. The collection failure remains unresolved until CI proves otherwise.

Tracked in [#410](https://github.com/torbenlabs97/next-gen-tui/issues/410).
The full-collection profile contains no `frame::` or wrapper names;
application functions appear as addresses. The next diagnostic artifact
includes ELF program headers and Valgrind's symbol-loading trace. This
checks symbol loading before further changes to benchmark boundaries.

## Resolved (2026-11-08)

[Report 51](51-callgrind-symbol-loading.md): Valgrind 3.22 loaded no
symbols for the bench binary. Its two RW segments lay end to end, and
this Valgrind does not handle that for a PIE (KDE bug 492663). The
bench now links with one RW segment, and the probes above are gone.
