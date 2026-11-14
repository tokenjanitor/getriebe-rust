# Reference benchmark

A measurement basis, not a target: throughput is measured, not optimized yet
([ADR 0004](adr/0004-concurrency-and-messaging-model.md)). The numbers say what the store thread does on one machine
today, so that later changes can be compared with them.

## What it measures

- **Reference net:** the example net of the net core (`crates/statur-core/src/example.rs`): a split into two parallel
  branches, a choice on one of them (`work`, or `divide` and `merge`) and a join. The lowest enabled transition fires,
  as in the driver, so an instance takes three firings (`split`, `work`, `join`). The net has no requests and no
  instance data.
- **Workload:** each run creates a pool of 40,000 instances in a fresh database, then opens it with the profile under
  test and starts the store thread ([ADR 0006](adr/0006-embedded-store-sqlite.md)). Each worker thread takes the next
  instance from the pool and fires it to completion: it loads the instance through a reading connection of its own,
  chooses the transition, sends the firing to the store thread and waits for the reply, which leaves only after the
  commit. The shell is not part of the measurement.
- **Measures:** firings per second, and the latency of a firing, from the load to the reply: the median (p50), the
  99th and 99.9th percentile and the maximum. *Firings* is the number of measured firings the percentiles rest on;
  below about 10,000 the 99.9th percentile is one of the last few samples and says little more than the maximum.
  *Writes per commit* is the mean size of a group, over the whole run including the warm-up.
- **Variants:** the profiles `durable` and `dev`, group commit off and on (at most 64 writes per group, the default),
  and 1, 4, 16, 64 and 256 workers. Each variant runs three times for 3 s. The measured time begins after a warm-up of
  0.5 s, and not before every worker has had a reply, because the first firings meet an empty queue. The repetitions
  go round the variants. Throughput shows the median and the range of the three runs, latency the percentiles of all
  firings of the three runs together.
- **Commit:** a minimal SQLite commit, without the engine: single-row transactions on a plain SQLite connection in WAL
  mode, with the settings of the profiles. On macOS this includes `synchronous=FULL` with a plain `fsync`, which is
  what `durable` would be without `F_FULLFSYNC`.
- **Not measured:** the engine without `F_FULLFSYNC` on macOS. The store sets the pragmas of its profile in one place
  and refuses a connection whose settings differ ([ADR 0006](adr/0006-embedded-store-sqlite.md)), and no profile
  leaves out `F_FULLFSYNC`, because a plain `fsync` on macOS does not flush the drive cache. The commit table shows
  what `F_FULLFSYNC` costs.

## Running it

```bash
scripts/bench.sh
```

It takes about five minutes and prints the machine, the versions and the results as Markdown tables; `--quick` runs
once for one second with fewer worker counts, and `--help` lists the options. The databases live in the build
directory, so the disk under `target/` is the one measured. A machine in normal use, not an isolated one, gives
numbers that vary from run to run; the spread is part of the result.

## Results

Measured on 14 November 2026 with `scripts/bench.sh` (defaults), with the benchmark as it was added together with
these results; the engine was that of `6ba6c55`:

- Apple M3 Pro, 12 cores, 36 GiB, internal SSD (APFS)
- macOS 27.0.1 (26A434), arm64
- rustc 1.99.1, SQLite 3.54.1 (bundled)

### Engine

| profile | group commit | workers | firings/s (median, min–max) | firings | p50 ms | p99 ms | p99.9 ms | max ms | writes per commit |
|---|---|---|---|---|---|---|---|---|---|
| durable | off | 1 | 215 (207–218) | 1918 | 4.796 | 6.575 | 10.6 | 10.8 | 1.0 |
| durable | off | 4 | 220 (214–233) | 2000 | 17.7 | 26.7 | 38.1 | 48.2 | 1.0 |
| durable | off | 16 | 224 (221–235) | 2040 | 69.1 | 87.9 | 97.2 | 98.1 | 1.0 |
| durable | off | 64 | 224 (222–228) | 2022 | 281.9 | 333.0 | 335.8 | 336.8 | 1.0 |
| durable | off | 256 | 224 (222–239) | 2054 | 1144.7 | 1217.1 | 1221.9 | 1222.1 | 1.0 |
| durable | on | 1 | 219 (215–224) | 1973 | 4.138 | 7.022 | 12.0 | 13.9 | 1.0 |
| durable | on | 4 | 432 (430–440) | 3906 | 9.010 | 13.0 | 18.0 | 19.2 | 2.0 |
| durable | on | 16 | 1508 (1456–1564) | 13583 | 10.1 | 15.9 | 21.1 | 26.0 | 8.0 |
| durable | on | 64 | 5215 (5145–5522) | 47646 | 12.0 | 19.9 | 22.9 | 24.5 | 33.0 |
| durable | on | 256 | 9131 (8875–9152) | 81472 | 27.9 | 37.8 | 41.0 | 41.6 | 63.9 |
| dev | off | 1 | 12529 (12404–12631) | 112691 | 0.069 | 0.119 | 1.124 | 4.124 | 1.0 |
| dev | off | 4 | 17081 (17042–17175) | 153893 | 0.210 | 1.225 | 1.419 | 8.105 | 1.0 |
| dev | off | 16 | 16994 (16731–17038) | 152290 | 0.868 | 2.079 | 2.561 | 7.377 | 1.0 |
| dev | off | 64 | 16853 (16851–16985) | 152067 | 3.553 | 4.973 | 11.4 | 19.8 | 1.0 |
| dev | off | 256 | 16699 (16496–16792) | 149959 | 15.4 | 17.4 | 20.7 | 23.0 | 1.0 |
| dev | on | 1 | 12087 (12019–12113) | 108658 | 0.072 | 0.120 | 1.140 | 1.433 | 1.0 |
| dev | on | 4 | 21021 (20985–21064) | 189211 | 0.172 | 0.287 | 1.368 | 3.901 | 2.0 |
| dev | on | 16 | 26247 (25763–26317) | 234984 | 0.578 | 1.245 | 2.276 | 4.336 | 8.0 |
| dev | on | 64 | 26382 (26012–26635) | 237086 | 2.344 | 4.230 | 5.525 | 15.4 | 35.1 |
| dev | on | 256 | 25579 (25506–25654) | 230216 | 9.868 | 12.5 | 15.1 | 18.2 | 63.9 |

### Commit

| synchronous, sync | stands for | commits/s (median, min–max) | p50 ms | p99 ms | max ms |
|---|---|---|---|---|---|
| FULL, `F_FULLFSYNC` | `durable` | 237 (233–238) | 4.049 | 5.159 | 9.908 |
| FULL, `fsync` | `durable` without `F_FULLFSYNC` (not a profile) | 11570 (11561–11603) | 0.028 | 0.052 | 521.7 |
| NORMAL | `dev` | 97488 (97203–97601) | 0.009 | 0.021 | 4.216 |

### Reading the results

- **`durable` costs one `F_FULLFSYNC` per commit,** about 4 ms on this machine. Without group commit the engine fires
  about as often as the disk syncs, whatever the number of workers; more workers only wait longer in the queue, and
  the latency grows with them.
- **Group commit pays only when writes wait.** The store thread commits as soon as a write is waiting and does not
  wait for more, so a group holds the writes that arrived during the previous commit. With one worker nothing changes.
  Here a group held about half the workers, up to the limit of 64. A likely reason: the workers released by one
  commit send their next firing while the following commit runs, so they land in the group after it, and two halves
  take turns. At 256 workers `durable` reaches about 40 times the rate without group commit, with a median latency of
  28 ms.
- **`dev` does not sync per commit.** It reaches about 12,000 firings per second with one worker and levels off at
  about 17,000 from 4 workers on without group commit, and at about 26,000 from 16 workers on with it. Without a sync
  per commit, the limit is probably the work of the single store thread.
- **`F_FULLFSYNC` is the price of `durable` on macOS:** a plain `fsync` commits about 50 times as often, but does not
  flush the drive cache, so it does not give the guarantee of the profile.
- **Spread:** the three runs of a variant lie within about 7 % of their median. An earlier full run on the same
  machine, before the warm-up waited for every worker, gave medians within about 7 % of these, except `durable` with
  group commit at 16 workers, which was 11 % faster.
- **Outliers:** with a plain `fsync`, single commits took about half a second in every invocation of the benchmark so
  far; the cause was not investigated.
