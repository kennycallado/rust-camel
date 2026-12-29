# Design: reload-watcher-flake

bd rc-0rt08 · base `2398cfb9d` · `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`
`#[cfg(test)]` only.

## Probe (deliverable 1)

### Facts (line refs at base `2398cfb9d`)

- Test `one_edit_runs_exactly_one_pass_over_65_folders` (`:5128`) edits
  `route_files[7]` with `fs::write` (`:5263`); warm-up uses `fs::write` on
  pre-seeded `tracked.jinja` (`:5210`).
- `spawn_idle_watch_watcher_with_idle_tx` (`:4926`) configures
  `drain_timeout = 50 ms`, `debounce = 20 ms` (`:4963-4964`).
- `run_reload_loop` (`:733`): after the first classified event, the drain
  loop (`:933`) collects further events only until `deadline = now + debounce`;
  later events form a new batch and run a new `reload_pass`.
- `classify_event` (`:1298`) reload kinds are Create/Modify/Remove;
  inotify maps `IN_MODIFY` to `Modify(Data(Any))`. `Access` (open, close)
  events are dropped at source in `forward_watch_event` (`:1329`).

### Event probe (temporary test, reverted before commit)

Raw `notify` watcher on a seeded 65-folder tree, printing every event:

- `fs::write(route.yaml, ...)` normally produced three events, ONE
  reload-kind: `Access(Open)` 84.9 µs, `Modify(Data)` 87.5 µs,
  `Access(Close(Write))` 88.0 µs. Kernel inotify coalesces the two
  `IN_MODIFY` events while they are unread.
- Simulated preemption between `open(O_TRUNC)` and `write` (100 ms sleep)
  produced SIX events, TWO reload-kind `Modify(Data)` on `route.yaml`:
  one at the truncate-open (t≈500.410 ms) and one at the write
  (t≈600.717 ms). Proof: `O_TRUNC` alone is a reload-kind event.

### Mutation reproduction (temporary test edit, reverted)

Replace the test's edit with `OpenOptions::truncate(true)` open →
`sleep(100 ms)` → `write_all("routes: []\nedited: true")` (models a
scheduler preemption wider than the 20 ms debounce between the two
syscalls). Result:

```
assertion `left == right` failed: one route-file edit must run exactly one pass
  left: 2
 right: 1
```

at the post-edit attribution assert (`:5289`), identical to missions
851/854/855. The second `Modify` arrives past the drain deadline as
batch 2 → second legitimate pass (discovery also runs twice).

### Stress attempts

Baseline unmodified test binary: 120 runs (12 concurrent processes × 10)
idle-load and 120 runs with 24 CPU burners on 12 cores: 0 failures
(≈0.25 s/run warm cache; 27 s per 120). The natural window needs a
scheduler stall > 20 ms between the test thread's truncate-open and write
(or between two notify reads); rare enough to match the incident rate.

### Root cause (Linux inotify)

`fs::write` = `open(O_TRUNC)` + `write` = two `IN_MODIFY` events on
`route.yaml`. Coalescing is a kernel/host timing accident; the watcher's
debounce is finite (20 ms). Under delay the two events land in separate
batches → 2 passes. Watcher behavior is correct per contract: events
spaced beyond debounce are separate edits. Claim is limited to Linux
inotify; macOS FSEvents delivery and the existing 828 fence/warm-up
machinery are unchanged.

### Rejected alternatives

- Larger debounce / production change: cannot absorb unbounded stalls and
  changes reload latency semantics for all users.
- Sleeps/retries before asserting or relaxed assertion: hides real
  overshoot; forbidden by mission.
- Atomic temp-file rename: yields one `Modify(Name)` on `route.yaml`, but
  changes the exercised event class and adds temp-file events in the
  watched tree; single-write keeps `Modify(Data(Content))`.

## Fix (deliverable 2)

Add test helper in the module:

```rust
fn overwrite_single_write(path: &Path, body: &[u8]) {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for single-write edit");
    let written = file.write(body).expect("single-write edit");
    assert_eq!(
        written,
        body.len(),
        "single-write edit must complete in one write syscall"
    );
    drop(file);
    assert_eq!(
        fs::read(path).expect("read back single-write edit"),
        body,
        "single-write edit must leave exactly the requested bytes"
    );
}
```

No `O_TRUNC`: open emits `Access(Open)` (dropped). ONE `Write::write` call
(not `write_all` — a short write would issue a second write(2) and recreate
the split) emits exactly ONE `IN_MODIFY` on Linux inotify (kernel emits at
most one event per `write(2)`); a short write fails the count assert loudly
with no retry. Close emits `Access(Close(Write))` (dropped). One reload-kind
event regardless of scheduling → one batch → one pass. Callers must not
shrink the file; the byte-for-byte read-back assert catches a stale tail.

Use it at both real-fs edits of the one-edit test:
- `:5210` warm-up write on pre-seeded `tracked.jinja` (`"seed\n"` →
  longer `warmup_body`) — also removes a truncate/write split that could
  leak a late DevTarget batch into the post-drain quiet window. The warm-up
  has no exact-count assertion; only the fence.
- `:5263` the route edit: `route_files[7]` holds `"routes: []"` (10 B);
  overwrite with the existing payload `b"routes: []\nedited: true"` (23 B)
  in one syscall (no truncate). `discover` still observes
  `contains("edited: true")`. The exact one-pass / one-discovery assertions
  apply to this route edit, not the template warm-up.

Probe of the fixed shape: single-write overwrite emitted ONE reload-kind
`Modify(Data)` event and one pass. All assertions unchanged: exact
`pass_baseline + 1`, `discovery_baseline + 1`, 2 s quiet window, 500 ms
observation window, 828 warm-up fence, phase-labeled waits. Overshoot
still fails the test. macOS FSEvents behavior is unchanged and stays
covered by the 828 fence.

Regression: the modified test itself is the regression (65-folder real
watcher, exact one-pass/one-discovery attribution, immediate and across
the observation window). No separate OS event-count test is added: event
coalescing is OS/scheduler dependent and would itself be timing-fragile;
the invariant is documented at the helper. Existing direct-drive
`debounce_coalesces_rapid_edits` (`:2476`) already pins batched coalescing.

## Scope / risks

Only `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` tests
change. No spec delta (`skip_specs: true`; existing `cli-dev-watch` `Bounded watcher
event delivery` scenarios "one pass per settled edit with more than 64
folders" and "reload passes that read more than 64 watched route files
settle" remain the canonical contract). Production paths untouched.
Residual: macOS FSEvents delivery remains covered by the existing 828
fence (unchanged); the fix removes the Linux truncate/write split.

## Verification (deliverable 3)

- Stress: fixed binary 200+ runs (sequentially + 12-way parallel + CPU
  burners), 0 failures; mutation repro on fixed edit sequence impossible to
  construct without adding a second syscall.
- Targeted + filter suite, camel-core lanes, workspace `--lib`, clippy,
  fmt, `openspec validate`, `scripts/gates-local.sh` (per order).
