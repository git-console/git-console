# A slow, silent or lost host

Date: 2026-12-31. Issue #934. It asks what a user of `gic` sees when GitHub
or the network fails, how fast `gic` recovers, and if the keys stay fast.

## Result

- **Keys do not depend on the host.** 1,200 samples in four host states:
  the medians are 3.1 to 7.7 ms, and every sample showed the right PR.
  One sample was over the 16 ms budget (28.3 ms).
- **No view filled a gap with a guess.** Offline, the views said "not
  known", "not read yet" or how old the data is.
- **Four faults, all in the release build of `0495c80a5`:**

| Fault | Before | After |
|---|---|---|
| `gic` stays on a connection that died with no word (a laptop woke up or changed its network) | over 900 s, 3 of 3 runs | 17, 21 and 22 s |
| Landed offline says "synced", with no mark of the failure | "synced 29m ago" | "data from …, sync failed" |
| A PR opened offline says "Reading checks and review threads" while nothing is sent | 45 s seen, up to 15 min possible | the error after 9 s |
| Old rows stay after a 15 minute outage ended | 356 to 446 s | not changed, see below |

The first three are fixed with this report.

## Open: the wait after an outage

ADR 0015 sets the wait after a failed sync: random, up to 60 s times
2^(n−1), and at most 15 minutes. The wait protects a host in trouble. When
the network is out, no request reaches the host, so the long wait protects
nothing and only keeps old rows on the screen. `r` does not help: it never
goes inside a wait.

A trial build capped the wait at 60 s, only when the host could not be
reached. After 15 minutes offline, the time to fresh rows was:

| Build | Runs (s) |
|---|---|
| Today | 356, 377, 439, 446 |
| Today, with `r` pressed every 10 s | 48, 285 |
| Trial | 9, 15, 31, 42 |

This changes an accepted ADR, so it waits for the founder's decision.

## Keys

20 rows of a public section, 200×50, three rounds with the order of the
states moved each round. A sample runs from the key to the last piece of the
frame that shows the right PR, read from tmux. It counts only when the
replayed screen equals tmux's own. Median and second slowest of 60, in ms:

| Task | Well | 1 s late | Silent | Cable out |
|---|---|---|---|---|
| Down one row | 3.7 / 6.0 | 3.1 / 7.7 | 3.4 / 7.0 | 3.7 / 8.1 |
| Preview closed | 7.1 / 10.5 | 7.7 / 9.6 | 7.7 / 9.7 | 7.7 / 9.9 |
| Preview opened | 6.8 / 9.4 | 6.9 / 9.5 | 7.1 / 8.9 | 7.0 / 8.9 |
| PR view opened | 5.6 / 10.0 | 6.0 / 10.4 | 7.4 / 9.4 | 7.1 / 9.8 |
| Back to the list | 7.0 / 10.0 | 6.7 / 10.1 | 7.5 / 8.5 | 7.2 / 9.6 |

All PRs were in the cache. The time to read a PR that is not in the cache
is the host's, and this does not measure it.

## The dead connection

All requests to a host share one HTTP/2 connection. A request that times
out does not end the connection, so the next request goes to it too. Go had
the same fault (golang/go#39750). reqwest sets a TCP limit of 30 s for this
on Linux, but macOS has none.

`gic` now sends an HTTP/2 ping after 5 s with no traffic while a request
is open, and leaves the connection when no answer comes in 5 s.

**Does the ping end a good connection?** Two builds read four busy public
repos into an empty cache for 7 minutes, each twice:

| Host | Build | Connections | Requests | Retries | Failures |
|---|---|---|---|---|---|
| Well | before | 2 | 354 | 0 | 0 |
| Well | with ping | 2 | 357 | 0 | 0 |
| 3 s late | before | 2 | 106 | 0 | 0 |
| 3 s late | with ping | 2 | 106 | 0 | 0 |

It did not. A host that needs more than 5 s to answer a ping was not tested.

## Method

`gic` takes its proxy from `HTTPS_PROXY`. `proxy.py` is a local tunnel that
can be late, silent, cut or dead, so the release binary meets the fault with
its real retries and time limits. The tunnel carries encrypted bytes and
cannot read them. The cache held public repos only.

- `outage.py`: the time to fresh rows after an outage. A run counts only
  when its list said the sync failed before the network came back.
- `dead.py`: the time to leave a dead connection, read from the cache.
- `keys.py`: the key times per host state.

The work folder and the timing code of `keys.py` are those of our tmux
benchmark. The samples are in
`78-slow-and-lost-host/2026-12-31/`. In the files, `old` is `0495c80a5`.
In `outage.csv`, `new` is the trial build, and the columns are: build,
minutes offline, `r` used, times pressed, seconds to fresh rows, void. In
`dead.csv` they are: build, seconds, void.

## Limits

- One Mac (M3 Pro, macOS 26.5), in tmux, with a simulated network. No real
  sleep or change of Wi-Fi was tested. Linux and Windows were not tested.
- Few runs per case. The waits are random, so read the ranges, not a mean.
- A second open `gic` was not tested. It stays open on #934.
