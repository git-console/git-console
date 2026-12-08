# 0035. Licence: MIT OR Apache-2.0

Date: 2026-11-24
Status: Accepted 2026-11-24 by the founder (NEX-8)

## Context
The public repo and the first release need a licence. Without one the
code is "all rights reserved", and `dist` ships none in the archives.
Peers: of 18 tools checked, 12 use MIT, 4 Apache-2.0, 1 both, 1 MPL-2.0.

## Decision
- ngt is licensed under **MIT OR Apache-2.0**, at the user's choice, as
  most Rust projects. Apache-2.0 gives a patent grant; MIT keeps use in
  GPLv2 projects possible.
- **No CLA and no DCO sign-off** at the start. GitHub's terms (D.6)
  license a contribution under the repo's licence, and Apache-2.0
  section 5 says the same. None of 13 peers checked asks for a sign-off,
  and an agent must not sign. "Issue first" and the AI disclosure line
  stay. A sign-off can be added later.
- The copyright line is "The ngt contributors". The rename kit changes
  the name with the rest.

## Consequences
- `LICENSE-MIT` and `LICENSE-APACHE` are in the repo, and `dist` puts
  them in each archive.
- cargo-deny checks the licence of our own crates too.
- Release archives must also carry the notices of our dependencies. The
  tool for that (`cargo-about`) comes with its own decision (NEX-225):
  ADR 0042.
- A later change of licence for new versions stays possible; code
  already published keeps its licence.
