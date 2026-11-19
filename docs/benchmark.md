# Reference benchmark

A measurement basis, not a target: throughput is measured, not optimized yet
([ADR 0004](adr/0004-concurrency-and-messaging-model.md)). The numbers say what the store thread does on one machine
today, so that later changes can be compared with them.

## What it measures

- **Reference net:** the example net of the net core (`crates/getriebe-core/src/example.rs`): a split into two parallel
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

## Model check

The same kind of basis for the explorer of `getriebe-check` ([soundness.md](spec/soundness.md), SOUND-008 and
SOUND-009): how many states and edges it creates and how long it takes, on the example models and on models that are
big on purpose. It fixes the budgets of the profiles. Nothing fails because a number is high.

### What it measures

- **Models:** the examples under `examples/` that the compiler translates today (the two that it does not translate
  yet are left out and named in the output), and generated models. A generated model is text in
  the notation, so the compiler translates it like a model of a user. The families:
  - `wide(n)`: `n` parallel service tasks between a split and a join. States grow by a factor of 4 for every branch.
  - `wide-choice(n)`: `n` parallel branches that each choose between two paths.
  - `wide-flawed(n)`: `wide(n)` with a flaw behind the parallel part (an exclusive split into an and-join), to see
    whether a flaw behind a wide part is still found.
  - `blocks(k, w)`: `k` parallel parts one after the other with `w` tasks each; `chain(n)`: `n` tasks in a row. Many
    nodes, few runs.
  - `counters(k, m)`: `k` parallel loops that count a control variable up to `m`; `decisions(n)`: a user task that
    writes `n` control variables, then `n` exclusive decisions on them. Control variables multiply the initial states
    and the alternatives of a write (SOUND-004).
  - `multi(k)`: main example 3 with up to `k` reviewers: a parallel multi-instance user task whose number of copies is
    a start variable in `2..k`, assumed set by the start data (SOUND-004), and a partial join that waits for two.
    `multi-fixed(k)`: `k` copies, a fixed number, and the same join. `multi-sequential(k)`: up to `k` copies one after
    the other, their number in `1..k`. `inclusive(b)`: an inclusive block with `b` conditions on start variables and a
    default branch.
- **Run:** `check` with the budget of 2,500,000 states, above every profile, so that the table shows what each
  profile would have found. Each case runs in a process of its own, so that its peak memory is its own, and repeats up
  to five times for the median; a case that has taken more than 20 s in total stops repeating. *Search ended* says
  whether the search finished or the budget ended it; the verdicts are those of `P-COMPLETE`, `P-SAFE` and `P-LIVE`,
  in this order.
- **Not measured:** the time of the compiler, and the replay of counterexamples beyond what `check` does.

### Running it

```bash
scripts/bench-check.sh
```

It takes about 20 minutes on the machine below and prints the machine and the results as Markdown tables. `--quick`
runs the small cases, `--family <name>` one family, `--budget <n>` and `--reps <n>` change the defaults, and `--help`
lists the options. The gates do not run it; the test `quick_is_enough_for_the_examples` checks the examples against
the profile `quick`.

### Results

Measured on 15 November 2026 with `scripts/bench-check.sh` (defaults), with the explorer as in this change:

- Apple M3 Pro, 12 cores, 36 GiB
- macOS 27.0.1 (26A434), arm64
- rustc 1.99.1

The machine was in use: the load average was 39 at the start and 44 at the end, with a foreign process that held about
nine cores. The times are therefore upper bounds, probably by a good margin for the large cases; the numbers of states
and edges are exact.

#### example

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| order_approval (intro/approval.getriebe) | 22 | 23 | yes | VHH | 0.04 ms | 515633 | 3 MiB | 5 |
| invoicing (intro/invoicing.getriebe) | 5 | 4 | yes | HHH | 0.02 ms | 284366 | 3 MiB | 5 |
| fulfilment (intro/parallel.getriebe) | 66 | 113 | yes | HHH | 0.12 ms | 540063 | 4 MiB | 5 |
| payment_wait (intro/waiting.getriebe) | 108 | 187 | yes | VHH | 0.25 ms | 429352 | 4 MiB | 5 |
| order_release_corrected (main/corrected-release.getriebe) | 36 | 37 | yes | VHH | 0.07 ms | 542030 | 4 MiB | 5 |
| order_settlement (main/crash-recovery.getriebe) | 22 | 30 | yes | HHH | 0.04 ms | 623371 | 3 MiB | 5 |
| order_release (main/flawed-release.getriebe) | 20 | 21 | yes | VHV | 0.09 ms | 216022 | 4 MiB | 5 |
| order_multi_approval (main/multi-approval.getriebe) | 6216 | 21680 | yes | VHH | 41 ms | 149911 | 9 MiB | 5 |
| order_payment_deadline (main/timeout-cancel.getriebe) | 62 | 142 | yes | HHH | 0.14 ms | 436365 | 4 MiB | 5 |

These example measurements use no start assumptions: the `VHH` rows include runs with unset control data. The
[example acceptance test](../crates/getriebe-check/tests/examples.rs)::`examples_have_explicit_verdicts_and_start_assumptions`
checks the same files under the explicit start assumptions documented in [examples/README.md](../examples/README.md),
under which all positive models hold. This does not change the measured numbers or budgets above.

#### wide

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| wide(2) | 19 | 27 | yes | HHH | 0.06 ms | 328771 | 3 MiB | 5 |
| wide(4) | 259 | 771 | yes | HHH | 0.99 ms | 261034 | 4 MiB | 5 |
| wide(6) | 4099 | 18435 | yes | HHH | 22 ms | 184985 | 7 MiB | 5 |
| wide(8) | 65539 | 393219 | yes | HHH | 1.05 s | 62203 | 74 MiB | 5 |
| wide(10) | 1048579 | 7864323 | yes | HHH | 24.58 s | 42656 | 862 MiB | 1 |
| wide(12) | 2500000 | 17313825 | budget | ??? | 64.52 s | 38746 | 3179 MiB | 1 |

#### wide-choice

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| wide-choice(1) | 29 | 30 | yes | VHH | 0.05 ms | 546304 | 3 MiB | 5 |
| wide-choice(2) | 501 | 1029 | yes | VHH | 1.70 ms | 295220 | 4 MiB | 5 |
| wide-choice(3) | 10691 | 33439 | yes | VHH | 69 ms | 154262 | 13 MiB | 5 |
| wide-choice(4) | 234369 | 979729 | yes | VHH | 4.36 s | 53705 | 262 MiB | 5 |
| wide-choice(5) | 2500000 | 12693908 | budget | V?? | 74.00 s | 33786 | 2543 MiB | 1 |

#### wide-flawed

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| wide-flawed(4) | 791 | 2331 | yes | VHV | 4.28 ms | 184617 | 5 MiB | 5 |
| wide-flawed(8) | 196631 | 1179675 | yes | VHV | 3.75 s | 52474 | 225 MiB | 5 |
| wide-flawed(10) | 2500000 | 17843748 | budget | ??? | 71.19 s | 35119 | 2298 MiB | 1 |
| wide-flawed(12) | 2500000 | 15512673 | budget | ??? | 62.50 s | 39998 | 4284 MiB | 1 |

#### blocks and chain

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| blocks(10, 3) | 652 | 1461 | yes | HHH | 4.13 ms | 157920 | 5 MiB | 5 |
| blocks(50, 3) | 3252 | 7301 | yes | HHH | 59 ms | 55317 | 35 MiB | 5 |
| blocks(200, 3) | 13002 | 29201 | yes | HHH | 1.29 s | 10118 | 467 MiB | 5 |
| blocks(50, 6) | 204852 | 921701 | yes | HHH | 19.11 s | 10722 | 2679 MiB | 2 |
| chain(10) | 32 | 31 | yes | HHH | 0.05 ms | 667821 | 3 MiB | 5 |
| chain(100) | 302 | 301 | yes | HHH | 1.87 ms | 161807 | 8 MiB | 5 |
| chain(1000) | 3002 | 3001 | yes | HHH | 242 ms | 12400 | 307 MiB | 5 |

#### counters and decisions

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| counters(1, 3) | 36 | 50 | yes | VHH | 0.08 ms | 473946 | 4 MiB | 5 |
| counters(1, 20) | 155 | 594 | yes | VHH | 1.22 ms | 127214 | 4 MiB | 5 |
| counters(2, 3) | 868 | 2521 | yes | VHH | 5.40 ms | 160774 | 5 MiB | 5 |
| counters(2, 10) | 5187 | 27126 | yes | VHH | 42 ms | 124895 | 8 MiB | 5 |
| counters(3, 3) | 24516 | 108616 | yes | VHH | 335 ms | 73205 | 28 MiB | 5 |
| counters(3, 6) | 104337 | 623452 | yes | VHH | 2.14 s | 48733 | 107 MiB | 5 |
| counters(4, 3) | 707908 | 4195535 | yes | VHH | 18.73 s | 37785 | 623 MiB | 2 |
| decisions(2) | 90 | 121 | yes | VHH | 0.25 ms | 358865 | 4 MiB | 5 |
| decisions(4) | 990 | 3229 | yes | VHH | 17 ms | 56943 | 5 MiB | 5 |
| decisions(6) | 9630 | 125821 | yes | VHH | 3.36 s | 2870 | 19 MiB | 5 |
| decisions(8) | 89550 | 5841229 | yes | VHH | 299.98 s | 299 | 201 MiB | 1 |

The families of multi-instance nodes and joins were measured on 16 November 2026 on the same machine, with
`scripts/bench-check.sh --family <name>` (defaults) for each of them; the load average was about 10.

#### multi

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| multi(2) | 24 | 32 | yes | HHH | 0.05 ms | 500866 | 4 MiB | 5 |
| multi(3) | 172 | 342 | yes | HHH | 0.57 ms | 302928 | 4 MiB | 5 |
| multi(4) | 1070 | 2911 | yes | HHH | 4.45 ms | 240440 | 5 MiB | 5 |
| multi(5) | 6190 | 21646 | yes | HHH | 35 ms | 174689 | 9 MiB | 5 |
| multi(6) | 33916 | 145603 | yes | HHH | 269 ms | 126163 | 36 MiB | 5 |
| multi(7) | 177588 | 905286 | yes | HHH | 1.84 s | 96572 | 172 MiB | 5 |
| multi(8) | 895574 | 5288467 | yes | HHH | 14.31 s | 62595 | 796 MiB | 2 |
| multi(9) | 2500000 | 15006365 | budget | ??? | 36.45 s | 68593 | 2917 MiB | 1 |
| multi(10) | 2500000 | 14218357 | budget | ??? | 41.71 s | 59945 | 4757 MiB | 1 |

#### multi-fixed

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| multi-fixed(2) | 24 | 32 | yes | HHH | 0.05 ms | 529895 | 4 MiB | 5 |
| multi-fixed(3) | 121 | 250 | yes | HHH | 0.32 ms | 373457 | 4 MiB | 5 |
| multi-fixed(4) | 663 | 1891 | yes | HHH | 2.50 ms | 265319 | 4 MiB | 5 |
| multi-fixed(5) | 3521 | 12904 | yes | HHH | 18 ms | 192460 | 7 MiB | 5 |
| multi-fixed(6) | 17983 | 80701 | yes | HHH | 130 ms | 138476 | 23 MiB | 5 |
| multi-fixed(7) | 88761 | 471502 | yes | HHH | 822 ms | 107945 | 98 MiB | 5 |
| multi-fixed(8) | 426023 | 2613175 | yes | HHH | 5.68 s | 74946 | 471 MiB | 4 |
| multi-fixed(9) | 1998961 | 13895188 | yes | HHH | 29.63 s | 67453 | 1898 MiB | 1 |
| multi-fixed(10) | 2500000 | 15997533 | budget | ??? | 37.04 s | 67487 | 4318 MiB | 1 |

#### multi-sequential

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| multi-sequential(2) | 20 | 18 | yes | HHH | 0.03 ms | 598516 | 4 MiB | 5 |
| multi-sequential(3) | 39 | 36 | yes | HHH | 0.06 ms | 610960 | 4 MiB | 5 |
| multi-sequential(4) | 64 | 60 | yes | HHH | 0.11 ms | 581818 | 4 MiB | 5 |
| multi-sequential(5) | 95 | 90 | yes | HHH | 0.17 ms | 553130 | 4 MiB | 5 |
| multi-sequential(6) | 132 | 126 | yes | HHH | 0.25 ms | 526247 | 4 MiB | 5 |
| multi-sequential(7) | 175 | 168 | yes | HHH | 0.44 ms | 397389 | 4 MiB | 5 |
| multi-sequential(8) | 224 | 216 | yes | HHH | 0.46 ms | 488239 | 4 MiB | 5 |
| multi-sequential(9) | 279 | 270 | yes | HHH | 0.64 ms | 437561 | 4 MiB | 5 |
| multi-sequential(10) | 340 | 330 | yes | HHH | 0.76 ms | 449265 | 4 MiB | 5 |

#### inclusive

| model | states | edges | search ended | verdicts | time | states/s | peak RSS | reps |
|---|---|---|---|---|---|---|---|---|
| inclusive(2) | 222 | 470 | yes | HHH | 1.50 ms | 147791 | 4 MiB | 5 |
| inclusive(3) | 1614 | 4666 | yes | HHH | 6.96 ms | 231730 | 5 MiB | 5 |
| inclusive(4) | 12498 | 45698 | yes | HHH | 78 ms | 160196 | 14 MiB | 5 |

### Reading the results

- **The examples are small, one of them less so.** Eight of the nine have at most 108 states and take under 0.5 ms.
  `order_multi_approval` has 6,216 states (41 ms), a third of the budget of `quick` (20,000 states); no example ends
  *unknown*. The headroom of `quick` is therefore about 3 times, not a large margin.
- **A verdict is not good news by itself.** Five of the nine examples have `P-COMPLETE` violated. In the three
  examples looked at (`order_approval`, `payment_wait`, `order_release_corrected`) the counterexample is the run
  described in the note on unset control variables in `soundness.md`: a task answers with a result that leaves a
  control variable unset, and the branch on it then enables nothing. That is a finding about the assumption that the handler returns the variable; it is not
  a flaw of the explorer, and it is why `quick` ending with a verdict does not mean the model is sound. `order_release`
  is flawed on purpose. `order_multi_approval` hangs in the run that starts without the number of reviewers
  (LANG-019); with the configuration that assumes the start sets it (SOUND-004) it is sound, in 6,190 states.
- **Parallel branches are what makes the state count explode,** by a factor of 4 for each branch of a plain parallel
  part (`wide`): 6 branches are 4,099 states, 8 are 65,539, 10 are 1,048,579 and 12 do not end within 2.5 million.
  A choice per branch (`wide-choice`) is steeper: 4 branches are 234,369 states and 5 do not end. Against the
  profiles: `quick` ends 6 plain branches (7 by the factor, not measured), `standard` 8 and `thorough` 10; with a
  choice per branch, `quick` and `standard` end 3 branches and `thorough` 4.
- **A flaw behind a wide part is found only if the whole part is explored.** `wide-flawed(8)` has 196,631 states,
  just inside `standard`; `P-COMPLETE` and `P-LIVE` are violated and `P-SAFE` holds, as at 4 branches. At 10
  branches the search needs about 3.1 million states (three times `wide(10)`, as at 4 and at 8 branches; read off the
  pattern, not measured), the budget ends it, and the verdicts are all *unknown*, even under `thorough`. The explorer is
  breadth-first, so it reaches the flaw only after the states of all shorter runs.
- **Long models are cheap in states, dearer in time and memory per state.** `chain(1000)` has 3,002 states and takes
  0.24 s and 307 MiB; `blocks(200, 3)` has 13,002 states and takes 1.3 s and 467 MiB. The cost per state grows with
  the size of the net: every state carries the counts of every place in its key and every move clones the whole
  state. A state has about 1 KB in a net of ten nodes and up to 100 KB in a net of a thousand. So a budget in states
  does not bound memory for a big net: at the 13 KB per state of `blocks(50, 6)`, 2 million states would need about
  25 GiB (extrapolated, not measured).
- **Control variables cost edges, not states.** A user task that writes `n` control variables has 3 to the `n`
  alternatives for the write, and each one clones the state. `decisions(8)` has 89,550 states, which is inside
  `standard`, but 5.8 million edges, and it took 300 s. `decisions(6)` takes 3.4 s. The budget counts states, so the
  time of a check is not bounded by the profile. A limit on the edges would bound it; the explorer has none.
- **Time per state falls as the graph grows,** from about 500,000 states per second for tiny models to 34,000 to
  43,000 at one to two and a half million states. The memory is about 0.8 to 1.8 KB per state in the `wide` families.
- **The profiles.** No case ends exactly at the budget of `quick` or `standard`; read off the rates, a check that uses
  the whole budget takes roughly 0.1 s at 20,000 states (`wide-choice(3)`: 10,691 states in 69 ms) and 4 s at 200,000
  (`wide-choice(4)`: 234,369 states in 4.4 s), and about 70 s at 2,000,000 (`wide-flawed(10)`: 2,500,000 states in
  71 s), with 0.3 GiB at 200,000 states and up to 4 GiB at 2,000,000. The exceptions are the two points above: many
  nodes, and many control variables in one task.
- **Parallel copies grow like parallel branches, by a factor of about 5 per copy.** A copy of a user task in front of a
  partial join has more states of its own than a service task in `wide`: its token waits, its request is open or
  answered, it has arrived, and after the join it waits for its `late` token. `multi-fixed(k)` grows from 3,521 states
  at 5 copies to 1,998,961 at 9; `multi(k)`, which explores every number of reviewers from 2 to `k`, is about 1.4 to
  2.1 times `multi-fixed(k)`, since the largest number dominates. Against the profiles: `quick` ends `multi(5)` (main
  example 3, 6,190 states, under a third of the budget) and `multi-fixed(6)`, `standard` ends `multi(7)` and
  `multi-fixed(7)`, `thorough` ends `multi(8)` and `multi-fixed(9)`. `multi(9)` and `multi(10)` do not end within 2.5
  million states; by the factor, `multi(10)` needs about 20 million. So the exhaustive search decides parallel copies
  of a task that waits for an answer up to about 8 under `thorough`, not up to the 16 that the translation allows
  (`E-MULTI-SIZE`). Sequential copies cost almost nothing (`multi-sequential(10)`: 340 states), and an inclusive
  block grows by a factor of about 8 per branch (`inclusive(4)`: 12,498 states).
- **The copies are interchangeable, and the explorer does not know it.** The states of `multi-fixed(k)` are, to a large
  part, permutations of each other: which copies have answered matters only as a number. A search that keeps one state
  per multiset of copy states would need far fewer states (a symmetry reduction); it is not built, and it would be the
  means if more copies must be decided.
- **The cost of a state before and after the prefilter.** Until this change `expand` asked the net for the binding of
  every transition in every state, and the net scans all places for each. The cost of a state was then the number of
  transitions times the number of places. `expand` now first compares the token counts with the tokens each
  transition needs. On this machine, measured once on each side with the load as above: `chain(100)` 39 ms to 1.9 ms,
  `chain(1000)` 54 s to 0.24 s, `blocks(200, 3)` 185 s to 1.3 s, `blocks(50, 6)` 704 s to 19 s. The numbers of
  states and edges did not change. `decisions(8)` did not gain: its cost is in the edges. The numbers before the change
  were taken from runs that are not kept.
