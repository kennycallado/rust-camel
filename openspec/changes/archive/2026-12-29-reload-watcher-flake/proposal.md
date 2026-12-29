# Proposal: reload-watcher-flake

bd rc-0rt08 (P2, `flaky`). Source: missions 851/854/855 full
`cargo test --workspace --lib` runs; isolated and full reruns pass.

## Why

`camel-core hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders`
intermittently fails with `one route-file edit must run exactly one pass`
(`left: 2`, `right: 1`). The watcher is correct: one debounce batch is one
pass. The test's edit uses `fs::write`, which emits TWO reload-kind inotify
`Modify` events: one from `open(O_TRUNC)` and one from the following
`write(2)`. Linux inotify usually coalesces them while unread, but under
scheduler delay the truncate event can reach the reload loop past the 20 ms
debounce window as a second batch, running a second legitimate pass.

## What Changes

Test-only, inside `#[cfg(test)]` of
`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`:

1. Add a helper `overwrite_single_write(path, body)` that opens the existing
   file write-only WITHOUT truncation and issues ONE `Write::write` call (not
   `write_all`). It asserts the returned count equals `body.len()` (a short
   write fails loudly; no retry), then asserts the file bytes equal `body`
   (callers must not shrink the file). On Linux inotify, open/close map to
   dropped `Access` events and the single write emits exactly one `Modify`
   event for any scheduler interleaving; macOS FSEvents delivery and the
   existing 828 fence are unchanged.
2. Use it for the two edits in the one-edit test (warm-up `tracked.jinja`,
   route-file edit of `route_files[7]`, preserving the existing payload
   `b"routes: []\nedited: true"`) so each logical edit is one OS write syscall
   and therefore one classified event. The exact pass/discovery counts apply
   to the route edit, not the template warm-up (which only feeds the fence).

Explicitly excluded: production watcher code (no behavior change is
warranted; a finite debounce cannot absorb arbitrary scheduler stalls),
assertion weakening (the test still requires exactly one pass and one
discovery per edit, keeps both measurement windows and the 828 fence),
retries/sleeps, spec/canon edits, other crates.

## Acceptance criteria

- The one-edit test still asserts `pass_baseline + 1` and
  `discovery_baseline + 1` immediately and across the 500 ms observation
  window; a real watcher overshoot still fails the test.
- Mutation repro (delayed truncate-open) fails with `left: 2 right: 1` on
  baseline and cannot be constructed from the fixed edit sequence.
- Targeted test + filter suite green over repeated runs under CPU load;
  camel-core lanes, workspace `--lib`, clippy, fmt and the registry sweep
  exit 0.
- `openspec validate reload-watcher-flake --type change --json` passes with
  `skip_specs: true`.

## Risk budget

Acceptable: test-only edit facility change; pre-existing watcher debounce
semantics are untouched (events spaced beyond the debounce window remain
separate batches). Out of bounds: production reload-loop changes, weakening
any assertion, hiding overshoot, canonical spec edits.

## Spec impact

None. Test-only. Existing canonical requirements are already satisfied and
unchanged: `cli-dev-watch` `Bounded watcher event delivery` — scenarios
"one pass per settled edit with more than 64 folders" and "reload passes that
read more than 64 watched route files settle" — plus `Debounce coalesces
rapid edits` / `script and route file edits in one batch run a single pass`.
`skip_specs: true`.

Affected crates: camel-core (tests only).
