# The Follow soak: 7 days of events compared with GitHub

NEX-438, #670. The proof that doc 69 (section 9) asks for before a launch
claim: a 7-day soak on public repos, with every event compared to GitHub.

## Conclusions

- **No event that ngt told was false.** Of 467 events on public repos,
  462 were true and in time, and 5 were true but old (CI on `main` that
  had ended before the follow began). Every `wrong` and `look` of the
  checker was explained on GitHub.
- **Two gaps of ngt, now fixed** (the PR of this report): CI on `main`
  that ended before a follow came as news when ngt had read the landing
  before and its CI after (5 events); and a followed PR merged into
  another branch than the default never told `merged` (6 PRs).
- **Late, by design:** steps in the merge queue of a PR that no list reads
  can come up to an hour late, or not at all when the PR merges within
  that hour (`follow.md`, section 2). The Mac's sleep added up to 14 hours.
- **Recommendation:** Follow can be claimed at launch, worded on what was
  proved: "every event matched GitHub". Before that, run 2 days with the
  fixed binary on a Mac that does not sleep, to prove the two fixes live.
  The founder's own use (doc 69: at least 5 follows a week) is not tested.

## How it ran

- `scripts/follow_soak.py` ran `ngt watch mine` on a scratch cache, read
  only, binary of `main` b8a1c166f (built by CI), from 2026-12-12 14:16 to
  2026-12-19 14:16 UTC. It followed PRs in 14 busy public repos (532 in
  all) and compared each event with GitHub by its own queries, with no
  code of ngt. Every 6 hours it also looked for events that GitHub knows
  and the log did not hold.
- **The Mac slept.** Of 158 hours, ngt ran 85 (logs with no gap over 10
  minutes): 6 to 18 hours a day. The nights and part of 17 and 19
  December are not covered.
- Two runs came before this one: a trial (2026-12-11) and a first run
  (2026-12-11 to 12-12). Their 6 bugs were fixed in #1008 and #1010, and
  the 7 days started again each time.

## Events compared

| Event | Compared | Result |
| --- | --- | --- |
| released | 112 | all true |
| merged | 79 | all true |
| checks_passed | 80 | all true; 2 by GitHub's rollup, which passed with cancelled checks |
| main_passed | 78 | 67 true; 7 true by the CI of the push's newest commit; 4 old news |
| prereleased | 32 | all true |
| main_failed | 26 | 25 true; 1 old news |
| checks_failed | 23 | all true; 1 by GitHub's rollup (cancelled checks and a failed summary job) |
| closed | 10 | all true |
| approved | 7 | all true; 1 had more approvals after it |
| left_queue | 5 | all true |
| ready, queued, changes_requested | 15 | all true |

The checker was wrong 11 times, and each case made it better: a commit
inside a push of several has no run of its own, and ngt takes the push
tip's CI (7); a job that failed because its run was cancelled is no
failure (founder rule of 2026-11-30); and GitHub's rollup of a PR's head is
what ngt shows.

## What came late or never

| What | Count | Why |
| --- | --- | --- |
| `merged` of PRs merged into a release or stacked branch | 6 PRs | gap of ngt, fixed: only a detail dates such a merge |
| `main_failed` of pnpm/pnpm#18899 | 1 | not an event: the failure came from a cancelled run |
| queue steps of rust-lang/cargo#17897, jj-vcs/jj#10200 | 9 | hourly detail read of a PR that no list reads, and the Mac's sleep; 2 merged within that hour |

## Speed

After the first 2 hours, a world round over 21 repos took 25 to 60 s, and
about 2 minutes every 15 minutes, when releases are read again (#1009).
