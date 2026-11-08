# Why the instruction gate measured zero

Date: 2026-11-08. Issue #410, a follow-up to
[report 47](47-instruction-gate-diagnostics.md).

## Result

The zero counts on PR #402 were not caused by wildcard matching or by
the collection options. Valgrind loaded no symbols for the benchmark
binary, so no entry point could match.

The cause is a known Valgrind bug,
[KDE 492663](https://bugs.kde.org/show_bug.cgi?id=492663), fixed after
3.22 in commit `1076dc09` (September 2024, in 3.24). The speed job uses
Ubuntu 24.04's Valgrind, which is 3.22.0. The bug only happens with one
memory layout, and #402's binary had it by chance.

The bench binary now links with `-z norelro`. That gives it one writable
segment, which this bug cannot affect. The speed job checks that the
binary has one writable segment, so losing the flag fails at once,
instead of when a rare layout happens to come up.

## The mechanism

The bench binary is a position-independent executable (PIE), linked by
lld. lld gives it two writable (RW) `PT_LOAD` segments: first RELRO,
which is made read-only after start-up, then `.data` and `.bss`.

Valgrind maps the executable itself and records each mapping. It loads
the symbols once it has seen the code mapping and the RW mappings that
the ELF headers promise.

Usually the second RW segment starts in the middle of a page. Its first
page then overlaps RELRO's last page in the file, and the two mappings
stay separate. When RELRO happens to end exactly on a page boundary,
the two segments lie end to end, in memory and in the file, and
Valgrind merges them into one mapping. Valgrind 3.22 checks for that
merge only for non-PIE executables (`ET_EXEC`). For a PIE (`ET_DYN`) it
keeps waiting for a second RW mapping that never comes. So it loads no
symbols for the executable.

The upstream bug report says the same thing. In its case, changing the
length of one string was enough to move the segment boundaries.

#402's binary at `74eedcf9`
([`first-failure/sections.txt`](51-callgrind-symbol-loading/first-failure/sections.txt)):

| Section | Address | File offset | Size |
|---|---|---|---|
| `.got.plt` (end of RELRO) | `0x4dbfd8` | `0x4d9fd8` | `0x28`, so it ends at `0x4dc000` |
| `.relro_padding` | `0x4dc000` | `0x4da000` | **0** |
| `.data` (second RW segment) | `0x4dc000` | `0x4da000` | `0xf20` |

RELRO ends exactly at a page, so `.data` starts on a page boundary, at
both its address and its file offset. Main today has `0x890` bytes of
padding, and its `.data` starts at `0x512770`, in the middle of a page.

## Evidence

- **The retained probe.** It collected from program start (artifact
  `instruction-diagnostics-42034774509-1`, available until 2026-11-12).
  It shows the executable's object as `???`. 149 of its functions
  appear as raw addresses, with no names. libc, libm, libgcc_s and
  ld.so have names. So the symbol table was in the file, but Valgrind
  never read it.
- **One variable at a time.** A temporary workflow ran on the speed
  job's image: ubuntu-24.04, Valgrind 3.22.0, rustc 1.99.1, LLVM 23.1.1
  ([run 42500177446](https://github.com/torbenlabs97/next-gen-tui/actions/runs/42500177446),
  [`experiment.yml`](51-callgrind-symbol-loading/experiment.yml)). It
  ran each case with `valgrind -v`, which prints `Reading syms from`
  for each object it loads symbols for, and then ran the real
  `cargo bench`.

| Case | RW segments | Second RW starts | Symbols read for the bench | Gungraun counts |
|---|---|---|---|---|
| `74eedcf9`, as built in #402 | 2 | `0x4dc000`, on a page boundary | no | 0, 0, 0, 0, 0 |
| `74eedcf9`, `-z norelro` | 1 | — | yes | 7,835,074; 8,185,757; 9,531,569; 8,178,868; 76,115,537 |
| main `a39a9232` | 2 | `0x512770`, mid-page | yes | 7,900,505; 8,208,135; 9,533,770; 8,182,545; 76,035,338 |

The rebuild of `74eedcf9` gave the same layout as #402's CI build.
That build failed every time, and only the linker flag changed between
the first two rows. With the flag, the counts match the counts #402's
later passing run measured (7,833,341 to 76,061,197). Per-case outputs:
`segments.txt`, `rw-sections.txt`, `summary.txt`, `versions.txt` and
`binary.sha256`.

One part is not shown here. The workflow did not capture Valgrind's
own message for the missing mapping: its filtered trace came out
empty. The evidence is the missing `Reading syms` line, the merge
condition, and the upstream fix.

### Why #402 started passing

The exact entry points changed the bench's code, which moved the
segment boundaries off the page. That fixed the zero by chance. The
exact entry points still give a precise measured interval, and they
stay.

## The change

- `crates/tui/build.rs` passes `-Wl,-z,norelro` to the linker for
  bench targets on Linux (`cargo::rustc-link-arg-benches`). It does
  not affect `ngt`, the libraries or the tests. RELRO only matters at
  start-up, outside the measured interval. PR #451's speed job
  measured the same main commit with the flag. Without the flag (the
  `main` row above) and with it:

  | Bench | Without | With | Change |
  |---|---|---|---|
  | move_down | 7,900,505 | 7,897,333 | −0.04 % |
  | jump_to_end | 8,208,135 | 8,189,668 | −0.2 % |
  | filter_keystroke | 9,533,770 | 9,618,262 | +0.9 % |
  | next_thread | 8,182,545 | 8,203,965 | +0.3 % |
  | thread_arrival | 76,035,338 | 76,162,516 | +0.2 % |

  All are within 1 % and well below their caps: 10.6 to 14.1 million
  for the first four, and 102.9 million for `thread_arrival`.
- The speed job checks that the bench binary has exactly one RW
  `PT_LOAD`. If not, it fails with "the bench binary has N RW
  segments". Without this check, losing the flag would only show the
  next time a layout happened to land on a page boundary.
- Instead of the three temporary probes (from program start, raw
  match, no inline), one failure step now records `file`, the program
  headers, and whether Valgrind read the bench's symbols. The
  zero-count check, the bounded upload and its timeout stay as they
  were. The caps do not change.

## Alternatives not taken

- **A newer Valgrind:** it would have to be built from source, or come
  from outside Ubuntu's archive. The image and the caps would move with
  it (ADR 0014 pins them).
- **`-z separate-loadable-segments`:** it pads every segment to a page
  in the file. Then the RW segments would always lie end to end, and
  this bug would hit every build.
- **Collecting from program start:** this counts setup and teardown. It
  would no longer gate the key and its frame.
