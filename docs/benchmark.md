# Reference benchmark

A measurement basis, not a target: throughput is measured, not optimized yet
([ADR 0004](adr/0004-concurrency-and-messaging-model.md)). The numbers say what the store thread does on one machine
today, so that later changes can be compared with them.

## What it measures

- **Reference net:** the example net of the net core (`crates/statur-core/src/example.rs`): a split, two branches and
  a join. The lowest enabled transition fires, as in the driver, so an instance takes three firings (`split`, `work`,
  `join`). The net has no requests and no instance data.
- **Workload:** each run creates a pool of 40,000 instances in a fresh database, then opens it with the profile under
  test and starts the store thread ([ADR 0006](adr/0006-embedded-store-sqlite.md)). Each worker thread takes the next
  instance from the pool and fires it to completion: it loads the instance through a reading connection of its own,
  chooses the transition, sends the firing to the store thread and waits for the reply, which leaves only after the
  commit. The shell is not part of the measurement.
- **Measures:** firings per second, and the latency of a firing, from the load to the reply: the median (p50), the
  99th and 99.9th percentile and the maximum. *Writes per commit* is the mean size of a group.
- **Variants:** the profiles `durable` and `dev`, group commit off and on (at most 64 writes per group, the default),
  and 1, 4, 16, 64 and 256 workers. Each variant runs three times for 3 s after a warm-up of 0.5 s; the repetitions go
  round the variants. Throughput shows the median and the range of the three runs, latency the percentiles of all
  firings of the three runs together.
- **Commit:** the cost of the sync alone, without the engine: single-row transactions on a plain SQLite connection in
  WAL mode, with the settings of the profiles. On macOS this includes `synchronous=FULL` with a plain `fsync`, which is
  what `durable` would be without `F_FULLFSYNC`. The store never runs that way, because a plain `fsync` on macOS does
  not flush the drive cache.

## Running it

```bash
scripts/bench.sh
```

It takes about five minutes and prints the machine, the versions and the results as Markdown tables; `--quick` runs
once for one second with fewer worker counts, and `--help` lists the options. The databases live in the build
directory, so the disk under `target/` is the one measured. A machine in normal use, not an isolated one, gives
numbers that vary from run to run; the spread is part of the result.

## Results

Measured on 14 November 2026 with `scripts/bench.sh` (defaults) on `main` at `6ba6c55` with the benchmark added:

- Apple M3 Pro, 12 cores, 36 GiB, internal SSD (APFS)
- macOS 27.0.1 (26A434), arm64
- rustc 1.99.1, SQLite 3.54.1 (bundled)

### Engine

| profile | group commit | workers | firings/s (median, min–max) | p50 ms | p99 ms | p99.9 ms | max ms | writes per commit |
|---|---|---|---|---|---|---|---|---|
| durable | off | 1 | 224 (217–230) | 4.094 | 7.212 | 9.985 | 10.1 | 1.0 |
| durable | off | 4 | 215 (214–232) | 17.7 | 26.0 | 32.8 | 33.0 | 1.0 |
| durable | off | 16 | 233 (211–234) | 70.0 | 88.1 | 91.2 | 92.0 | 1.0 |
| durable | off | 64 | 225 (224–229) | 281.0 | 334.8 | 338.9 | 339.8 | 1.0 |
| durable | off | 256 | 228 (227–228) | 1114.8 | 1214.0 | 1218.0 | 1219.0 | 1.0 |
| durable | on | 1 | 220 (208–227) | 4.284 | 7.315 | 11.9 | 14.1 | 1.0 |
| durable | on | 4 | 463 (438–466) | 8.303 | 12.9 | 17.6 | 24.0 | 2.0 |
| durable | on | 16 | 1671 (1585–1709) | 9.785 | 15.4 | 22.1 | 24.0 | 8.0 |
| durable | on | 64 | 5578 (5455–5608) | 11.8 | 19.3 | 22.7 | 23.0 | 33.4 |
| durable | on | 256 | 8939 (8875–9169) | 27.9 | 39.1 | 44.9 | 45.5 | 63.9 |
| dev | off | 1 | 11798 (11662–12149) | 0.071 | 0.186 | 1.161 | 7.220 | 1.0 |
| dev | off | 4 | 16521 (14928–16955) | 0.214 | 1.278 | 1.565 | 5.728 | 1.0 |
| dev | off | 16 | 16673 (16195–16863) | 0.881 | 2.131 | 2.466 | 6.630 | 1.0 |
| dev | off | 64 | 16148 (13389–16610) | 3.661 | 11.0 | 25.2 | 53.1 | 1.0 |
| dev | off | 256 | 16069 (13455–16434) | 15.8 | 31.9 | 37.2 | 42.0 | 1.0 |
| dev | on | 1 | 11735 (10998–11860) | 0.073 | 0.221 | 1.149 | 4.697 | 1.0 |
| dev | on | 4 | 20654 (20269–20917) | 0.173 | 0.420 | 1.401 | 2.055 | 2.0 |
| dev | on | 16 | 25487 (24723–25538) | 0.590 | 1.775 | 2.686 | 5.677 | 8.0 |
| dev | on | 64 | 25643 (24303–26016) | 2.394 | 4.966 | 8.715 | 13.3 | 36.6 |
| dev | on | 256 | 25280 (25223–25323) | 9.968 | 12.7 | 14.1 | 14.8 | 63.9 |

### Commit

| synchronous, sync | stands for | commits/s (median, min–max) | p50 ms | p99 ms | max ms |
|---|---|---|---|---|---|
| FULL, `F_FULLFSYNC` | `durable` | 236 (230–241) | 4.035 | 5.168 | 57.6 |
| FULL, `fsync` | `durable` without `F_FULLFSYNC` (not a profile) | 12954 (11925–13636) | 0.030 | 0.059 | 497.0 |
| NORMAL | `dev` | 95865 (94580–96672) | 0.009 | 0.022 | 3.306 |

### Reading the results

- **`durable` costs one `F_FULLFSYNC` per commit,** about 4 ms on this machine. Without group commit the engine fires
  about as often as the disk syncs, whatever the number of workers; more workers only wait longer in the queue, and
  the latency grows with them.
- **Group commit pays only when writes wait.** The store thread commits as soon as a write is waiting and does not
  wait for more, so a group holds the writes that arrived during the previous commit. With one worker nothing changes.
  Here a group held about half the workers, up to the limit of 64; the other half was probably loading or receiving
  its reply. At 256 workers `durable` reaches about 40 times the rate without group commit, with a median latency of
  28 ms.
- **`dev` does not sync per commit.** It reaches about 12,000 firings per second with one worker and levels off at
  about 16,000 from 4 workers on without group commit, and at about 25,000 from 16 workers on with it. Without a sync
  per commit, the limit is probably the work of the single store thread.
- **`F_FULLFSYNC` is the price of `durable` on macOS:** a plain `fsync` commits about 55 times as often, but does not
  flush the drive cache, so it does not give the guarantee of the profile.
- **Spread:** the three runs of a variant lie within about 12 % of each other, except two runs of `dev` without group
  commit that were about 17 % slower. The commit table, which has no engine in it, shows that the disk alone has single
  commits of tens to hundreds of milliseconds.
