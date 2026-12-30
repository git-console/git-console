# 0039. serde-saphyr to read gh-dash configs

Date: 2026-11-27
Status: Accepted 2026-11-27 by the founder (#673): a YAML crate for the
gh-dash import. This ADR records the choice of crate.

## Context
`ngt config import-gh-dash` (doc 68, bet 4) reads a gh-dash config,
which is YAML (gh-dash.dev/configuration, read 2026-11-27). No YAML
parser was in `Cargo.lock`. The file is the user's own, but it can come
from a dotfiles repo or a post: it is untrusted input. A YAML parser
must refuse deep nesting, alias bombs ("billion laughs") and huge
scalars fast, and never abort the process.

## Options
Facts from crates.io, the crates' source (unsafe code and limits) and
the local RustSec database, read 2026-11-27. The times come from one
release build on an Apple silicon Mac, in a scratch project.

| Crate | Latest, released | Pure Rust, unsafe | YAML 1.2 | Hostile input | Advisories |
|---|---|---|---|---|---|
| serde-saphyr | 2.2.0, 2026-11-18 (2.0 on 10-13, 3.0.0-rc.1 out) | Yes; `forbid(unsafe_code)`, and in its parser `granit-parser` | Yes | A budget: depth (64), nodes, events, aliases, anchors, replayed anchor events and bytes, total scalar bytes, documents, merge keys. Each refusal took under 1 ms to 53 ms | None |
| saphyr 0.4 | 0.4.1, 2026-11-25 | Yes, no `unsafe` in saphyr or saphyr-parser | Yes | A node budget for aliases (100,000) and a flow nesting limit. `- - - …` 100,000 deep **overflowed the stack and aborted the process** | None |
| yaml-rust2 | 0.13.2, 2026-11-21 | Yes, no `unsafe` | Yes | A flow nesting limit only. An alias clones the anchor's subtree, with no limit | None |
| serde_norway | 0.9.42, 2024-12-21 (no release since) | No: a C port, `unsafe-libyaml-norway`, 238 `unsafe` lines | 1.1 | A recursion limit | Its upstream `unsafe-libyaml` is RUSTSEC-2024-0449 (unmaintained) |
| serde_yml | 0.0.13 | No (`libyml`) | 1.1 | | RUSTSEC-2025-0068 (unsound, unmaintained); `libyml` RUSTSEC-2025-0067 |
| serde_yaml | archived by its author | No (`unsafe-libyaml`) | 1.1 | | RUSTSEC-2024-0449 upstream |

The YAML crates are MIT OR Apache-2.0. serde-saphyr brings
`encoding_rs`, which is `(Apache-2.0 OR MIT) AND BSD-3-Clause`; all of
these are on the `deny.toml` allow list.

Size: serde-saphyr with only `deserialize` adds 7 crates to the lock
(serde-saphyr, granit-parser, annotate-snippets, encoding_rs,
encoding_rs_io, arraydeque, multiversion_no_op); saphyr adds 4. The
others it needs were in the lock already.

Unsafe code in the new crates, read in their source: `arraydeque`
0.5.1 has 72 lines with `unsafe` (a ring buffer), and `encoding_rs`
0.8.44 has 193 (its SIMD and ASCII paths) and a `build.rs` that only
sets a `cfg` for some compiler versions. Neither is on ngt's path:
`from_str_with_options` parses through granit-parser's `StrInput`;
`arraydeque` is in its buffered input and `encoding_rs` (through
`encoding_rs_io`) in serde-saphyr's reader input, which serve
`from_reader` and `include`. Both are compiled in all the same.

## Decision
Use `serde-saphyr` with `default-features = false, features =
["deserialize"]`: the parser only. No serializer, no comment capture,
no `include` (it reads other files), no extras.

`ngt_core::gh_dash` reads the file into a `serde_json::Value` with a
tighter budget than the crate's defaults:

- the file: a regular file only, and at most 256 KiB, read through
  `take`, so a device, a FIFO or a growing file is never read without
  end (review of #847);
- depth 32, nodes 20,000, events 100,000, one document;
- aliases and anchors 1,000 each, replayed anchor events 20,000 and
  bytes 256 KiB, total scalar bytes 256 KiB, merge keys 1,000;
- a duplicate key is an error (the crate's default).

gh-dash's documented example is about 1.6 KiB, nested 5 deep. Tests
feed each attack and check the words of its refusal, and that it comes
in under a second in a debug build
(`gh_dash::tests::hostile_yaml_is_refused_fast`).

## Why
- It is the only candidate whose limits cover every attack we test,
  in the parser, with no code of ours. saphyr aborted on deep block
  nesting; the process dies, and no `Result` comes back.
- No unsafe code, and the crate forbids it.
- The most active project: many releases this year, and about 18
  million downloads in 90 days.
- serde: the import reads into `serde_json::Value`, already in the tree,
  and walks it. Every key that ngt does not map is listed by name.

## Consequences
- 7 new crates in the lock; `cargo deny` and `cargo shear` pass. Cargo
  also moved five crates (errno, rustix, rustls, tempfile, winapi-util)
  from `windows-sys` 0.52 to 0.61.2, which was in the lock already.
- serde-saphyr moves fast (2.0 in October, 3.0 is a release candidate).
  Read its changelog on each major bump: a budget field can be renamed.
  `Budget` and `Options` are `non_exhaustive`, so ngt sets fields on the
  defaults; a new limit is on by default.
- The threat model lists the gh-dash file as untrusted input to a
  parser, and the config write.
- The MSRV is 1.89; `gic`'s toolchain is 1.101 (2026-12-30).

## Amended 2026-12-30: serde-saphyr 3
The manifest names major 3 (3.1.0 in the lock). The parser's budget has
the same fields, and the crate and granit-parser 3.1.1 still hold no
unsafe code. `arraydeque`, with 72 `unsafe` lines, left the lock. The
breaking changes of 3.0 are about typed targets; ngt reads into
`serde_json::Value`. The tests that feed hostile YAML pass unchanged.
