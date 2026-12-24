# Issue #482: long-session stability of the stdio server

This is a measurement, not a defect report. It checks whether one `xray serve`
process stays correct and bounded across many edit, create, rename, delete,
restore and reindex cycles.

- **Resources and latency.** No preregistered threshold was crossed in the
  analyzed comparison (cycle, idle and fresh arms). The shorter repeat had no
  matched idle control and was not analyzed against the thresholds. Handles
  stayed constant. After subtracting the idle control, private-byte drift was
  −73,728 B.
- **Query values.** Every completed stage matched the expected files, counts and
  definitions. At the two freshness timeouts described below, the values
  matched but the status stayed provisional.
- **One failed check.**
  - One of the three runs planned for 1,000 measured cycles on the final checks
    stopped at cycle 1,016, after 975 measured cycles.
  - After a rename, `xray_definitions` stayed `partial` with
    `index_update_in_progress` for longer than this measurement's 5 s step
    limit, although its values were already correct.
  - One of two diagnostic runs with a 30 s rescan interval showed the same
    pattern, and the state cleared at the next periodic rescan.
  - The provisional responses matched the documented freshness contract. The
    guide sets no time limit for this state. No cause has been proven.

  See [Failed freshness check](#failed-freshness-check).

- Base revision: `a80fddbe2f604dfc1f6c99cca22c3dbefd378fd3`
- Harness: [`benches/long_session_stdio.py`](../../benches/long_session_stdio.py),
  SHA256 `dee3286c7529c5bc750dd488fabe69446349eea98cfb7f6005c33f4aff0a0a36` for
  the analyzed runs (recorded as `harnessSha256` in each file)
- Raw data and analysis: [`issue-482/`](./issue-482/)
- Measured on 2026-12-24 on Windows 11 build 26300, 16 logical CPUs, Python 3.13.7

## Limits of the result

- The binary is a measurement-only build, not the shipped runtime. It is built
  from the base revision with [one patch](./issue-482/measurement-only.patch)
  that hard-codes a private `index_dir()` (`src/index.rs`). A marker file must be
  present in that directory. If the marker is missing or has the wrong content,
  the binary exits with code 86 and has no fallback. The patch only isolates
  this experiment from shared caches and must not be used in a product build.
  Because the cache location is fixed, the results do not describe the default
  cache location, the update check or first launch on a user machine.
- The server ran at Low integrity, so it could only write to Low-labelled
  locations: the binary, the private index directory, the private profile and
  the run directory. A control write to a Medium-labelled directory failed with
  "Access is denied". After the runs, an `icacls /T` scan of the shared
  `%LOCALAPPDATA%\xray` tree found no Low-labelled object. Every "Wrote" and
  "Saved" line in the server logs pointed to the private index directory.
- The fixture is tiny: two Rust files, plus a third during each cycle. The run
  shows how state behaves across repeated lifecycle events. It does not measure
  scale, large repositories or parser memory.
- The results come from one Windows machine. Linux and macOS were not measured.
- Memory is reported as Windows private bytes and working set, read through
  Win32 APIs. The idle arm is the control for time-related allocator effects.
  Explanations of memory steps below are hypotheses, not measured causes.

## Build and isolation

Run these steps from the repository root. `<copy>` is a disposable directory
relative to the root, for example `target/issue-482/src-a80fddbe`.

1. Export the base revision into `<copy>` and apply the patch there. The
   `--directory` option makes `git apply` change `<copy>/src/index.rs`, not the
   checkout. Without it, `git -C <copy> apply` inside this repository reports
   "Skipped patch" and changes nothing.

   ```pwsh
   New-Item -ItemType Directory -Force (Split-Path <copy>) | Out-Null
   git archive --format=tar --prefix=<copy>/ -o <copy>.tar a80fddbe2f604dfc1f6c99cca22c3dbefd378fd3
   tar -xf <copy>.tar
   git apply --directory=<copy> docs\measurements\issue-482\measurement-only.patch
   ```

   Then set the `ISSUE_482_INDEX_DIR` constant in `<copy>/src/index.rs` to the
   private index directory, `<private-index>`.

2. Create the marker. Its exact content must be
   `issue-482 measurement-only private index_dir`, with no trailing newline.

   ```pwsh
   [IO.File]::WriteAllText("<private-index>\ISSUE-482-PRIVATE-INDEX-DIR.marker",
       'issue-482 measurement-only private index_dir')
   ```

3. Build:

   ```pwsh
   $env:CARGO_TARGET_DIR = '<copy>\target'
   cargo build --locked --offline --release --bin xray --manifest-path <copy>\Cargo.toml
   ```

   The measured binary had SHA256
   `709c070603949067cebd5d81361ef2657744064688834a6732286e56ee65aef4`, which
   every published JSONL file records in its `meta` record. The source copy
   differed from the base revision only in `src/index.rs`; `src`, `Cargo.toml`,
   `Cargo.lock` and `build.rs` were compared.

4. Create the private profile: `home\`, `xdg\` and an empty `gitconfig-empty`.
   Then label the binary, the private index directory, the profile and the run
   directory as Low integrity. The owner needs full control before the label can
   be set:

   ```pwsh
   icacls <path> /grant "<DOMAIN>\<user>:F"
   icacls <dir> /setintegritylevel "(OI)(CI)low"
   icacls <binary> /setintegritylevel low
   ```

5. Negative control: with the marker renamed, both `xray serve` and `xray info`
   exited with code 86 and wrote nothing.

The harness enforces isolation as well:

- It refuses to measure unless `xray_info.directory` equals `--expect-index-dir`.
- With `--require-low-integrity`, it also refuses unless the child process runs
  at integrity RID `0x1000`.
- It removes all `GIT_*` variables from the child environment. It sets
  `GIT_CONFIG_NOSYSTEM=1`, an empty global Git config, private
  `HOME`/`USERPROFILE`/`XDG_CONFIG_HOME`, `XRAY_CHECK_UPDATES=0` and
  `XRAY_GUIDANCE_PREFIX=0`.

## Workload

The harness launches the server with:

```text
xray serve --standalone --dir <fixture> --ext rs --watch --definitions --debounce-ms 100 --log-level warn
```

The fixture is a fresh Git repository with one commit, `issue 482 fixture`:

- `lib.rs` defines `i482_anchor`, `I482Holder` (with field `value`) and two
  `i482_sentinel_base` tokens;
- `util.rs` defines `i482_util`.

At startup the harness requires exactly these 4 definitions. Each cycle then
runs these steps in order:

1. **Edit**: `xray_edit` renames the sentinel token and `i482_anchor` to
   `i482_anchor_edited`.
2. **Create**: `xray_edit` creates `scratch.rs` with one function and two tokens.
3. **Rename**: the harness moves `scratch.rs` to `moved.rs` on disk.
4. **Delete**: the harness removes `moved.rs`.
5. **Restore**: `xray_edit` reverses the edit. The harness then compares the file
   manifest with the baseline bytes.
6. **Reindex**:
   - `xray_reindex {}` must report two files and `rebuiltFromDisk: true`.
   - `xray_reindex_definitions {}` must report two files and 4 definitions.
   - The documented retryable conflict ("… changed during rebuild; retry …", see
     [Concurrency](../concurrency.md)) is retried up to three times. `totalMs`
     covers all attempts and backoff.
   - The harness then checks the manifest again and waits for the baseline state.
7. **Git history**: `xray_git_history` for `lib.rs` must return exactly one
   commit, the fixture commit, with its hash and message.

After each step, the harness repeats a fixed query set until it returns the
expected state:

- three `xray_grep` token counts;
- two file-scoped `xray_grep` queries;
- four `xray_definitions` lookups.

A result counts only when it is final. Its `resultStatus` must report
`complete`, `totalKnown` and `safeForExhaustiveClaims` as `true`. Anything else
is recorded as provisional and cannot satisfy the expected state.

The one exception is a file-scoped query for a file that does not exist. Xray
answers `scope_not_found` and reports no matched, indexed or unindexed file. The
harness records that answer as `"absent"`; any other incomplete answer stays
provisional.

One deadline covers each complete pass of the query set. Limits:

- each step: 5 s;
- reindex: 30 s;
- startup: 60 s (`--startup-limit`).

Every cycle ends with the same bytes it started with, so any growth comes from
server state rather than from a larger corpus.

The run has these phases:

- **Smoke**: 10 cycles.
- **Warm-up**: 30 cycles.
- **Measured**: 1,000 cycles.
- **Cooldown**: 300 s of idle sampling every 30 s.

A sample is taken every 25 cycles. It records Win32 private bytes, working set,
peak working set, handles and threads. It also takes two identical settled
`xray_info` probes 1 s apart.

Two comparison arms used the same binary and profile:

- **Idle**: the same server, sampling and query set, but without edits. Each
  idle cycle runs the query set, then sleeps until the time at which the cycle
  arm finished the same cycle (`--idle-schedule` replays the cycle arm's
  `elapsedS`). The analyzer rejects the comparison unless the two measured
  windows differ by at most 5%. They were 819.08 s and 819.12 s.
- **Fresh**: three separate launches on a fresh fixture. Their final queries must
  match the long-running server's final queries.

## Preregistered thresholds

These thresholds and stop conditions were fixed before the first measured run
and were not changed.

| Signal | Flag when |
| --- | --- |
| Private-byte drift, after subtracting the idle arm's drift | > max(16 MiB, 20% of the first sample) |
| Handle drift, after subtracting idle | > 8 |
| Thread drift, after subtracting idle | > 2 |
| Stage p95, last 250 cycles vs first 250 | > 1.5 × and > 100 ms |
| Hard stop | private bytes > 512 MiB, handles > 1,024, threads > 128, or any failed check |

Drift is the median of the last three samples minus the median of the first
three measured samples. A flagged trend must be repeated before it is reported.

The analyzer fails closed. `--analyze` refuses a run unless it meets all of
these conditions:

- it has exactly one `meta` record, with no `failure` or `stopped` record;
- every planned cycle, measured sample and cooldown sample is present;
- it has one `final` record, or one for each fresh launch;
- all three arms used the same binary;
- the idle arm was paced by a cycle-arm schedule and its window matches.

Self-test and diagnostic runs are also refused. `--analyzer-selftest` applies 13
such mutations to complete data and checks that each one is rejected. The time
cap writes a `stopped` record and exits non-zero.

## Results

[`analysis.json`](./issue-482/analysis.json) is produced from the published
`cycle.jsonl`, `idle.jsonl` and `fresh.jsonl` by `--analyze`.

### Resources

| Arm | Private bytes, first → last | Drift | Handles | Threads |
| --- | --- | --- | --- | --- |
| Cycle, 1,000 cycles | 21.97 → 25.22 MB | +2,674,688 B | 100 → 100 | 7 → 6 |
| Idle, 1,000 paced cycles | 12.51 → 15.26 MB | +2,748,416 B | 92 → 92 | 6 → 6 |
| Cycle minus idle | | **−73,728 B** | **0** | **0** |

- No threshold was crossed in this analyzed comparison, and no hard stop was hit.
- Handles stayed exactly at 100 for the whole cycle run and the cooldown.
- After the 300 s cooldown, private bytes settled at 23.59 MB.
- The cycle arm's private bytes moved in one step rather than along a slope:
  - 21.97–23.27 MB from cycle 40 to 340;
  - 24.83–25.66 MB from cycle 365 to 1,040.

  Without any edits, the idle arm grew by almost the same amount. One hypothesis
  is allocator or time-related retention rather than per-cycle accumulation.
  The measurement does not identify the cause.

### Latency

p95 in milliseconds, first 250 measured cycles compared with the last 250.
"Converge" is the time until the full query set returns the expected, final
results.

| Stage | First 250 | Last 250 |
| --- | --- | --- |
| Edit RPC | 15.98 | 13.76 |
| Edit converge | 157.26 | 138.01 |
| Create converge | 137.88 | 135.20 |
| Rename converge | 149.58 | 140.27 |
| Delete converge | 136.00 | 132.18 |
| Restore converge | 148.20 | 137.12 |
| Reindex, all attempts (`totalMs`) | 32.38 | 14.82 |
| Definition reindex, all attempts | 22.99 | 14.25 |
| Reindex converge | 23.05 | 13.50 |
| Git history RPC | 0.57 | 0.46 |

- No latency flag was raised, and no reindex call needed a retry.
- Every lifecycle step converges in about 130–160 ms at p95. A likely reason is
  that results become final only after the watcher batch that follows the
  100 ms debounce has been applied. This is an inference: intermediate polls
  are not recorded.
- In the idle arm, the edit-stage query had a p95 of about 105–118 ms; the
  other idle stages took about 3–4 ms. The edit stage is the first query after
  each scheduled sleep. That is the likely cause, but it was not investigated.

### Failed freshness check

Three runs planned for 1,000 measured cycles used the final checks:

- **v2**, [`failed-v2-cycle.jsonl`](./issue-482/failed-v2-cycle.jsonl), stopped
  early and is not complete;
- **v3**, [`repeat-v3-cycle.jsonl`](./issue-482/repeat-v3-cycle.jsonl), completed
  1,000 measured cycles;
- **v4**, the analyzed `cycle.jsonl`, completed 1,000 measured cycles.

v2 and v3 used two earlier revisions of the harness. Both had the same checks
and thresholds as the final revision, and both lack the rescan option and the
recorded harness hash. v2 also lacked the post-failure diagnosis. v3 already had
it (`diagnose_s` 330 in its `meta`), but no step failed, so it never ran.

**What happened in v2.**
- It completed 1,015 cycles: 10 smoke, 30 warm-up and 975 measured. At cycle
  1,016 it failed the rename step.
- Every query value was already correct, but `xray_definitions` returned
  `resultStatus.status: "partial"` with reason `index_update_in_progress`.
- That state persisted past the 5 s step limit.
- At the same moment (02:32:25) the third periodic rescan ran.
- The server logged:
  ```text
  Definition reconcile baseline changed before apply; applying stable paths sources=1 templates=0 removed=1
  ```
- The run stopped at that failure, so it does not show how long the state lasted.

**Repeats.**
- v3 (1,000 cycles and cooldown) and v4 (the analyzed run) completed without
  failures. Each passed 3–4 periodic rescans.
- In v3, two steps took more than 1 s: 1.25 s at cycle 487 and 1.26 s at cycle 490.
- In v2, before the failure, seven convergence times were 1.0–2.0 s, around
  cycles 429–438 and 724–728. v2 also had two slow reindex calls, neither with
  a retry: `xray_reindex` took 2,280 ms at cycle 455, and
  `xray_reindex_definitions` took 4,016 ms at cycle 557. None of these line up
  with v2's periodic rescans, and their cause was not identified.

**Diagnostic runs.** Both runs used `--rescan-interval-sec 30` to make the
periodic rescan more frequent; the default is 300 s. Everything else matched the
analyzed run except the shorter schedule: 10 warm-up and 600 measured cycles,
with no cooldown. After a failed step, the harness kept polling every 0.25 s for
up to 330 s from the step start and recorded what it saw. The step still counted
as failed. The analyzer refuses both runs, so they are evidence for this section
only.

| Run | Cycles | Rescans that logged drift | Reconcile warnings | Failed steps |
| --- | --- | --- | --- | --- |
| [`rescan30-1.jsonl`](./issue-482/rescan30-1.jsonl) | 141 completed; failed in cycle 142 | 5 | 03:46:09 `removed=0`; 03:47:40 `removed=1` | 1, rename |
| [`rescan30-2.jsonl`](./issue-482/rescan30-2.jsonl) | 610 completed | 16 | 03:52:13 `removed=0` | 0 (negative result) |

**Timing of the rescan30-1 failure.** All offsets are measured from the moment
the rename stage started polling, just after the file was moved on disk.

| Offset | Source | Observation |
| --- | --- | --- |
| 0 s | inferred: 03:48:10.184 − 30.541 s | Polling starts at about 03:47:39.6, just after `scratch.rs` was moved to `moved.rs`. The rename time itself was not recorded. |
| about 0 s | not recorded | First query pass. The polls before the 5 s limit are not stored, so the time at which the result first became `partial` is unknown. |
| about +0.5 s | server log, 03:47:40.149 | Periodic rescan logs the reconcile warning with `removed=1`. |
| 5.0 s (limit) | failure record | Values correct; four `xray_definitions` results `partial` with `index_update_in_progress`. |
| 5.01 s (`valuesMatchedAfterS`) | diagnosis | First diagnostic poll: values correct, status still provisional. This is the earliest *recorded* time with correct values, not the earliest time they were correct. |
| 30.541 s (`settledAfterS`) | diagnosis | First complete, final result set. |
| 03:48:10.184 | server log | Next periodic rescan, within the 0.25 s polling interval of the settle time. |

The 03:47:39.6 polling start and the +0.5 s offset come from aligning
`settledAfterS` with the 03:48:10.184 rescan. They are accurate only to about the 0.25 s polling
interval, and assume the settle was caused by that rescan.

**Sequence linked to the observation.** No smaller reproduction was built. The
smallest sequence the data supports is:

1. `xray_edit` creates `scratch.rs`, and the state converges.
2. `scratch.rs` is renamed on disk to `moved.rs`.
3. Within about a second, a periodic rescan runs a definition reconcile, which
   logs the warning with `removed=1`.
4. No further filesystem event touches these paths, because the harness is
   waiting for the step.

After this sequence, the definition results stayed provisional until the next
periodic rescan.

**What the data shows and does not show.**

- Four reconcile warnings were logged across all runs:
  - both with `removed=1` (v2 and rescan30-1) coincided with a failed step;
  - both with `removed=0` did not.

  This is a correlation over four events, not a proven cause.
- The only freshness timeouts were these two:
  - v2: 1 in 1,015 cycles, at the default 300 s rescan interval;
  - rescan30-1: 1 in 142 cycles, at a 30 s interval.

  v3 and v4 (1,000 measured cycles each at 300 s) and rescan30-2 (610 cycles at
  30 s) had none. The samples are too small to estimate a rate.
- The duration was measured only once: 30.5 s, one 30 s rescan interval. v2
  stopped at the 5 s limit before the diagnosis existed. A duration of up to one
  default rescan interval (300 s) under default settings is an inference from
  this one case and was not observed.
- The raw records cannot show whether the status was already `partial` before
  the reconcile warning, or only after it. The first rename polls are not
  stored, and only warnings are logged.

**Interpretation.** This is an inference from the source, not a verified cause.

- `reconcile_definition_index_with_scope` in
  [`src/definitions/incremental.rs`](../../src/definitions/incremental.rs) starts
  at line 878. It logs this warning at line 1287 and leaves an unstable path
  pending.
- Pending inputs are picked up again by the next reconcile (line 1011).
- In production, that reconcile runs only at startup and from the periodic
  rescan ([`src/mcp/watcher.rs`](../../src/mcp/watcher.rs), lines 554, 3443 and
  3540). A later watcher event goes through the separate watcher batch path,
  which might also resolve the path. The harness produces no such event while
  it waits.
- `DefinitionFreshness` reports `index_update_in_progress` while paths are
  pending ([`src/definitions/mod.rs`](../../src/definitions/mod.rs), lines
  241–249 and 287–297).

No code-level test confirms this path.

**Relation to the documented contract.** The
[MCP guide](../mcp-guide.md) (definition freshness, `index_update_in_progress`) says how results should look during an
update. While a definition update is in progress, `xray_definitions` may return
indexed results but must report:

- `status="partial"`;
- `complete=false`, `totalKnown=false`, `safeForExhaustiveClaims=false`.

Clients must treat such matches as provisional. The guide also says that
"freshness reflects known work, not a check of the filesystem on each request".

The provisional `xray_definitions` responses that were recorded, in the two
failure records and the diagnosis, show `partial` with `index_update_in_progress`,
and their values were correct. The records do not keep the full response
envelope, so the other status fields are not verified here.

The harness keeps only the result of each step, not its intermediate polls. A
poll that does not match the expected state is retried without being recorded,
including a response that is complete but stale. This measurement therefore
cannot show whether such responses occurred.

The guide sets no upper bound on how long `index_update_in_progress` may last. The 5 s step
limit is this measurement's own preregistered threshold, not a product
guarantee.

The observation is therefore a freshness status that lasted longer than this
measurement allowed. It was not a wrong result and did not break a stated
guarantee. Whether that duration is acceptable is a product decision outside
this measurement. No issue was opened, and the product was not changed.

**Reproduction.** Run `rescan30-1` with the diagnostic command under
[Reproduce](#reproduce). Because the timing depends on chance, a run may
complete without failure, as rescan30-2 did.

### Retries and warnings

- **Reindex retries.**
  - The analyzed cycle arm needed none; the 250-cycle repeat none; the v3
    repeat 2; v2 1 before its failure; rescan30-1 1 and rescan30-2 2.
  - Every retry succeeded within the three-attempt limit.
- **Server warnings.** [`server-warnings.txt`](./issue-482/server-warnings.txt)
  lists every WARN line except one: the frequent watcher deferral warning
  "Definition baseline changed before apply; applying stable paths" is counted
  per run instead.
  - The analyzed cycle arm logged 112 deferral warnings, 3 periodic-rescan drift
    warnings and no `ERROR` lines.
  - The deferral warnings mean that a file changed while a watcher batch was being
    prepared and was deferred. That is expected with edits at this rate.
- **Periodic rescan drift.**
  - The periodic rescan reports drift ("notify event stream missed at least one
    event") in most cycle-arm rescans.
  - It also reported drift once in the idle arm (`content_modified=2`), where no
    file changed after startup.
  - `content_modified` counts files whose mtime is newer than
    `index.created_at - 2s`. The fixture is written moments before the server
    starts, which plausibly explains the idle report.
  - This is an unconfirmed observation. It did not affect any value and would
    need a separate minimal reproduction before it is treated as a defect.

### Fresh comparison

- All three fresh launches returned the same final query results as the
  long-running server (`freshMatches`: true, true, true).
- A fresh process used 43.5–45.4 MB of private bytes, with 98 handles at
  start, settling at 92. The
  long-running cycle process stayed at 22–26 MB, so a long session did not exceed
  a fresh start.
- Startup took 2.52–2.67 s (2.46 s for the cycle arm).

### Repeat

A shorter repeat on a new fixture, [`repeat250.jsonl`](./issue-482/repeat250.jsonl),
ran 10 warm-up and 250 measured cycles with a 60 s cooldown:

- no failures and no reindex retries;
- handles constant at 100;
- private bytes between 21.90 and 23.02 MB, ending at 22.82 MB after cooldown.

It has fewer than the 500 cycles the analyzer requires, so it is reported only
here. It shows the same pattern as the main run.

## Deviations from the plan

- The first long run did not yet retry reindex calls. It stopped at cycle 164 on
  the documented retryable conflict "Definition index changed during rebuild;
  retry xray_reindex_definitions". It also ran at Medium integrity, before
  Low-integrity isolation was added. Its data is not published and was not used
  for any result. The harness was then changed to retry up to three times and to
  record every retry.
- A later complete set of Low-integrity runs did not yet require final
  `resultStatus` values. It did not check `rebuiltFromDisk` or the Git history
  commit, and paced the idle arm with a fixed sleep. Its measured windows were
  511 s and 608 s, so they did not match. Acceptance review rejected it. Those
  checks were added and every arm was rerun; that earlier data is not published.
- After the v2 failure, the harness gained two diagnostic additions:
  - the post-failure diagnosis, before v3;
  - `--rescan-interval-sec`, after v3. It is diagnostic only, and the analyzer
    refuses such runs.

  The 5 s step limit, the thresholds and the pass/fail rules did not change.

## Reproduce

Set `$b` to the absolute path of the directory that holds the patched build,
profile and private index. The server starts in the fixture directory, so
relative paths do not work. `--work` must name a directory that does not exist
yet, under a Low-labelled directory such as `$b\lowruns`. The harness creates
it, and refuses an existing directory even if it is empty.

```pwsh
$x = "$b\src-a80fddbe\target\release\xray.exe"
$common = @('--binary', $x, '--expect-index-dir', "$b\private-data\xray",
            '--profile', "$b\profile", '--require-low-integrity')
$L = "$b\lowruns\v4"

# Self-test: the first cycle must fail on a deliberately wrong expectation (exit 1).
python benches\long_session_stdio.py @common --work "$L\selftest" --output "$L\selftest.jsonl" `
    --smoke 1 --warmup 0 --cycles 1 --cooldown-s 0 --inject-bad-expectation

python benches\long_session_stdio.py @common --work "$L\cycle" --output "$L\cycle.jsonl"
python benches\long_session_stdio.py @common --work "$L\idle" --output "$L\idle.jsonl" `
    --mode idle --idle-schedule "$L\cycle.jsonl"
python benches\long_session_stdio.py @common --work "$L\fresh" --output "$L\fresh.jsonl" --mode fresh
python benches\long_session_stdio.py @common --work "$L\repeat250" --output "$L\repeat250.jsonl" `
    --smoke 0 --warmup 10 --cycles 250 --cooldown-s 60

# Diagnostic only: a 30 s periodic rescan to provoke the freshness stall.
python benches\long_session_stdio.py @common --work "$L\rescan30-1" --output "$L\rescan30-1.jsonl" `
    --smoke 0 --warmup 10 --cycles 600 --cooldown-s 0 --rescan-interval-sec 30

python benches\long_session_stdio.py --analyze "$L\cycle.jsonl" "$L\idle.jsonl" "$L\fresh.jsonl"
python benches\long_session_stdio.py --analyzer-selftest "$L\cycle.jsonl" "$L\idle.jsonl" "$L\fresh.jsonl"
```

`--analyze` writes JSON to stdout. Applied to the published files, it reproduces
`analysis.json` exactly, and `--analyzer-selftest` rejects all 13 mutations:

```pwsh
$d = 'docs\measurements\issue-482'
python benches\long_session_stdio.py --analyze "$d\cycle.jsonl" "$d\idle.jsonl" "$d\fresh.jsonl"
python benches\long_session_stdio.py --analyzer-selftest "$d\cycle.jsonl" "$d\idle.jsonl" "$d\fresh.jsonl"
```

## Published data

The JSONL files in [`issue-482/`](./issue-482/) are the raw records with two
changes:

- local paths are replaced by `<work>`, `<index-dir>`, `<profile>`, `<binary>`,
  `<output>` and `<schedule>`;
- the per-poll `queryMs` arrays are removed to keep the files small.

Per-stage RPC and converge times, retries, samples, `xray_info` summaries,
failure records and their diagnoses are kept. All files use LF line endings.
SHA256 of the published files:

| File | SHA256 |
| --- | --- |
| [`analysis.json`](./issue-482/analysis.json) | `b6893d241f226c5382b6027282fd40c26720c189c5ea0ca9433ba61b539b1f23` |
| [`cycle.jsonl`](./issue-482/cycle.jsonl) | `c8611a971b3b8c665e37855723097e935d30d35e8c3e9ccfa6a3f1e390be4c36` |
| [`failed-v2-cycle.jsonl`](./issue-482/failed-v2-cycle.jsonl) | `74c93c918afb69631b6e69b1047f337ab89ef471bfecd6dff9d2ad1d95c59d36` |
| [`fresh.jsonl`](./issue-482/fresh.jsonl) | `c1a64ca743de3aa1704a904feffcab5f2ca99084adaa5e84706b78f4eb8537c3` |
| [`idle.jsonl`](./issue-482/idle.jsonl) | `168f81d5f5dab48ef8bb7cb66c01f32dca5b10997d510bbfaff56c092252e7fe` |
| [`measurement-only.patch`](./issue-482/measurement-only.patch) | `10ef401f7174a11ae171bbcb25f462fa7fe7edb14b6ddfdf37605c7592b2b08c` |
| [`repeat-v3-cycle.jsonl`](./issue-482/repeat-v3-cycle.jsonl) | `326bb1c7fff46fcf72a78190b59fe8596efd8d49bf9c3e8544adb636f5f5040a` |
| [`repeat250.jsonl`](./issue-482/repeat250.jsonl) | `08eee993409279d2b47cc6890f77846309cf5b13d9d2aa6414985b6327d64777` |
| [`rescan30-1.jsonl`](./issue-482/rescan30-1.jsonl) | `4b7a88e78db1bea12659ec8ede24d721441384a4e82078060b1eac020850347c` |
| [`rescan30-2.jsonl`](./issue-482/rescan30-2.jsonl) | `98c6b4be0d31ab7a7a6500fc08fe1dd004a58a2ba719392a2c50ff9b3191c823` |
| [`server-warnings.txt`](./issue-482/server-warnings.txt) | `2666ac62db43edfac57da3626693a5300ce3db4eaf9d4e3c2ae8a931bb256f6e` |
