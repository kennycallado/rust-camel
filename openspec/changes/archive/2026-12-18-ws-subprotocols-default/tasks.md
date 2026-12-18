# Tasks: ws-subprotocols-default

<!-- Single-phase change: design.md has no `## Phases` section. -->

## camel-component-ws (metadata fix + runtime regression lock)

### Task 1.1: mark `subprotocols` optional in URI metadata; lock parsing behavior

**Spec:** owns scenarios "absent option parses to an empty list" (existing
WS-007 test, locked unchanged) and "present option parses to the split list"
(new filter regression) plus the metadata SHALL (optional, empty-string
default) of `Requirement: subprotocols URI option is optional`.

**Files:**
- `crates/components/camel-ws/src/config.rs` (modified)

**Steps:**
1. In the `WsUriConfig` struct (line ~120), change the attribute on
   `subprotocols_str` from
   `#[uri_param(name = "subprotocols", desc = "Comma-separated WebSocket subprotocols")]`
   to a multi-line attribute adding `default = ""` between `name` and `desc`:
   `#[uri_param(name = "subprotocols", default = "", desc = "Comma-separated WebSocket subprotocols")]`.
   Do NOT touch the `subprotocols_str` field type, `from_uri`, `Default`,
   or any other option's attribute.
2. In the `#[cfg(test)]` module of `config.rs`, next to the existing WS-007
   block (after `test_from_uri_subprotocols_trims_whitespace`, ~line 755),
   add test `ws_metadata_marks_subprotocols_optional_with_empty_default`:
   arrange `let meta = WsEndpointConfig::metadata();`, act
   `let opt = meta.uri_options.iter().find(|o| o.name == "subprotocols")`,
   assert with `.expect("metadata() must list subprotocols")` that
   `!opt.required` (message: `"subprotocols must not be required: plain ws:// URIs are valid"`)
   and `opt.default_value.as_deref() == Some("")`.
3. In the same test module, add test
   `test_from_uri_subprotocols_filters_empty_segments`: arrange nothing,
   act `WsEndpointConfig::from_uri("ws://localhost:8080/path?subprotocols=json,,protobuf,").unwrap()`,
   assert `cfg.subprotocols == vec!["json", "protobuf"]` (matching the adjacent WS-007 tests' style).

**Tests:**
- `ws_metadata_marks_subprotocols_optional_with_empty_default`: metadata() built → find `subprotocols` option → `required == false` AND `default_value == Some("")`. Command: `cargo test -p camel-component-ws ws_metadata_marks_subprotocols_optional_with_empty_default`. Expected: FAILS before step 1 (`required == true`, `default_value == None`), PASSES after.
- `test_from_uri_subprotocols_filters_empty_segments`: URI `ws://localhost:8080/path?subprotocols=json,,protobuf,` → from_uri → subprotocols == `["json", "protobuf"]`. Command: `cargo test -p camel-component-ws test_from_uri_subprotocols_filters_empty_segments`. Expected: PASSES immediately (regression lock — runtime parsing is unchanged; the `filter(|s| !s.is_empty())` at config.rs:526-531 already exists).
- Existing WS-007 tests (`test_from_uri_subprotocols_empty_when_not_specified`, `test_from_uri_parses_subprotocols`, `test_from_uri_subprotocols_trims_whitespace`) must still pass unchanged. Command: `cargo test -p camel-component-ws subprotocols`. Expected: all pass, no edits to those tests.

**Acceptance:**
- `cargo test -p camel-component-ws` exits 0 (whole crate).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `git diff` shows ONLY the attribute reformat + the two new tests in `crates/components/camel-ws/src/config.rs`.

- [x] 1.1

## camel-lint (rule behavior lock)

### Task 2.1: lint stays silent on optional-with-default option; required option still reports

**Spec:** owns scenario "plain ws URI lints without missing-required-option":
the silence is proved twice — at the source (Task 1.1's metadata assertion:
`required == false`, `default_value == Some("")`) and at the lint consumer
(the stub-catalog tests below, since `camel-lint` has no
`camel-component-ws` dependency).

**Files:**
- `crates/camel-lint/src/rules/ruriknown_tests.rs` (modified)

**Steps:**
1. At the end of `ruriknown_tests.rs`, add test
   `ws_plain_uri_with_optional_default_option_is_silent`: build
   `StubCatalog::empty().with("direct", ComponentMetadata::minimal("direct")).with("ws", meta_with_options("ws", vec![UriOption::new("subprotocols", "Comma-separated WebSocket subprotocols", OptionKind::String).with_default("")]))`,
   source `"id: r1\nfrom: direct:start\nsteps:\n  - to: ws://localhost:8080/path\n"`,
   run `analyze`, assert `ruriknown_only(&diags).is_empty()` (message includes `{:?}` of the diags).
2. Below it, add test
   `ws_required_option_still_reports_while_optional_default_absent_is_silent`:
   same catalog but the `ws` entry gets a second option
   `UriOption::new("brokerPath", "required path", OptionKind::String).required()`
   after the `subprotocols` entry; same source; assert
   `count_subcode(&diags, UriKnownSubCode::MissingRequiredOption) == 1`;
   find that diagnostic and assert its `message` contains `"brokerPath"`
   and does NOT contain `"subprotocols"` (assert over all ruriknown diags:
   none whose message contains `"subprotocols"`).
3. Do not modify `ruriknown.rs`, the engine, or any other test. Reuse the
   existing helpers (`meta_with_options`, `analyze`, `ruriknown_only`,
   `count_subcode`) — no new imports beyond what the file already has.

**Tests:**
- `ws_plain_uri_with_optional_default_option_is_silent`: ws catalog with only optional+default `subprotocols` → plain ws URI → zero RUriKnown diagnostics. Command: `cargo test -p camel-lint ws_plain_uri_with_optional_default_option_is_silent`. Expected: PASSES immediately (regression lock — `ruriknown.rs:365-377` only fires on `canon.required`; proves the predicate is not weakened by the upstream metadata fix).
- `ws_required_option_still_reports_while_optional_default_absent_is_silent`: ws catalog with optional+default `subprotocols` AND required `brokerPath` → plain ws URI → exactly one MissingRequiredOption naming `brokerPath`, none naming `subprotocols`. Command: `cargo test -p camel-lint ws_required_option_still_reports_while_optional_default_absent_is_silent`. Expected: PASSES immediately (regression lock).
- Existing `missing_required_option` test must still pass. Command: `cargo test -p camel-lint missing_required_option`. Expected: pass, untouched.

**Acceptance:**
- `cargo test -p camel-lint` exits 0 (whole crate).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-lint --all-targets -- -D warnings` exits 0.
- `git diff` shows ONLY the two new tests appended in `crates/camel-lint/src/rules/ruriknown_tests.rs`.

- [x] 2.1

## docs (ws-soap URI table)

### Task 3.1: document the `subprotocols` URI option

**Files:**
- `docs/src/components/ws-soap.md` (modified)

**Steps:**
1. In the "WebSocket URI" parameter table (after the `tlsKey` row, ~line 79),
   append exactly one row, matching the table's column layout
   (`| Parameter | Default | Description |`):
   `` | `subprotocols` | empty (none requested) | Comma-separated WebSocket subprotocols sent as `Sec-WebSocket-Protocol` on client connect | ``
2. Change nothing else in the file (no prose around the table, no other
   sections).

**Tests:** (none — prose/table-only change; verified by inspection)
- Command: `grep -c "subprotocols" docs/src/components/ws-soap.md`. Expected: `1` (the new row; the token appears nowhere else in the file before this change).

**Acceptance:**
- The table has the new row between `tlsKey` and the table end, well-formed markdown (3 columns, leading/trailing pipes).
- `git diff docs/src/components/ws-soap.md` shows exactly one added line.

- [x] 3.1

## Verification (mission gates)

### Task 4.1: run the mission gate table and the local registry sweep

**Files:** none (verification only)

**Steps:**
0. Precondition: all commands require the Nix devShell — wrap ad-hoc ones
   in `nix develop -c bash -c '<command>'` unless `$IN_NIX_SHELL` is
   already set (AGENTS.md DEV ENVIRONMENT). The gate sweep unit must set
   `--working-directory` explicitly (transient units do not inherit the
   caller's cwd or devShell) and enter `nix develop` inside the unit.
1. Run, in order, from the worktree with
   `CARGO_TARGET_DIR=/home/shared/tmp/ws-subprotocols-default/target` and
   `TMPDIR=/home/shared/tmp` set, recording each exit code:
   `cargo test -p camel-component-ws`; `cargo test -p camel-lint`;
   `cargo test -p camel-endpoint-macros`;
   `cargo clippy -p camel-component-ws -p camel-lint -p camel-endpoint-macros --all-targets -- -D warnings`;
   `cargo fmt --check --all`;
   `cargo xtask lint-unwrap`; `cargo xtask lint-test-sleep`;
   `openspec validate ws-subprotocols-default --type change --json`.
   (Mission order writes `-p camel-ws`; the actual package name is
   `camel-component-ws` — recorded here and in the park report.)
2. Check `df -h /home/shared` ≥ 55 G available, then run the sweep as a
   transient user unit that carries its own environment (a transient unit
   does NOT inherit the caller's cwd or devShell):
   `systemd-run --user --unit=gates-ws-subprotocols-default --collect --wait --working-directory=/home/shared/rust-camel-worktrees/ws-subprotocols-default --setenv=CARGO_TARGET_DIR=/home/shared/tmp/ws-subprotocols-default/target --setenv=TMPDIR=/home/shared/tmp nix develop -c bash scripts/gates-local.sh`
   The `--wait` client blocks and prints the unit's exit status — record
   THAT status as the gate result. `journalctl` is for progress output
   only: a successful transient unit's exit code may never appear in the
   journal, so never infer or reconstruct the result from journal/unit
   state. If the client's result is lost (turn interrupted, client
   killed), RERUN the gate in a new unit; do not guess. Do NOT detach and
   end the turn.
3. If any gate fails for a reason unrelated to this change, reproduce it in
   a separate scratch worktree cut at the `main` revision (NOT the main
   checkout — AGENTS.md forbids building there), and only if it reproduces
   file a bd follow-up from the repo root and record the exemption in the
   park report; otherwise fix and re-run.

**Tests:** (none — this task IS the gate table)

**Acceptance:**
- Every gate above exits 0 (or carries an explicitly recorded pre-existing-failure exemption with a bd id).
- Gate table with exit codes appears in the park report.

- [x] 4.1
