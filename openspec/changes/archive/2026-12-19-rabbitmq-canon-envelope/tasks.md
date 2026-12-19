# Tasks: rabbitmq-canon-envelope

Single phase. Spec-only change: the deliverable is the blessed delta spec
(`specs/rabbitmq-component/spec.md`, committed as `b0acdeb86`). No code,
docs, CI, or ADR files may change. Both tasks are READ-ONLY VERIFICATION:
if any check fails, STOP and report the exact delta passage (or git
output) and its source to the conductor — never edit, stage, or commit
anything. Run every command from the worktree root
`/home/shared/rust-camel-worktrees/rabbitmq-canon-envelope`. For every
git command in the Tests blocks: run it, assert exit code 0 FIRST, and
only then interpret its output (never pipe a git command whose failure
must be detected straight into `wc -l`).

Pinned artifacts and preflight (checked before Task 1.1 and before Task
1.2):
- `specs/rabbitmq-component/spec.md` is pinned to commit `b0acdeb86` and
  must remain byte-identical to it.
- `.bless.json` in the change dir carries `kind: "plan"` and
  `plan_commit` — the approved plan snapshot commit containing
  `design.md` and this `tasks.md`. Preflight assertions, each requiring
  exit code 0 FIRST: `git diff --name-only --no-renames
  "$plan_commit"..HEAD -- openspec/changes/rabbitmq-canon-envelope/design.md
  openspec/changes/rabbitmq-canon-envelope/tasks.md` has empty output;
  and `git status --porcelain --untracked-files=all` has empty output
  (the whole worktree is clean before work starts, so a pre-dirty path
  cannot hide behind an unchanged-status check).
- Every task repeats `git status --porcelain --untracked-files=all` at
  task end and requires empty output (no task-introduced change to any
  tracked or untracked file).

## openspec delta verification

### Task 1.1: Knob-check the final delta text against code and docs (read-only)

**Files:**
- `openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md` (read-only; pinned to `b0acdeb86`)
- `openspec/changes/rabbitmq-canon-envelope/design.md` and `tasks.md` (read-only; pinned to the plan snapshot)

**Steps:**
1. Verify the "Delivery envelope headers" requirement against `crates/components/camel-rabbitmq/src/headers.rs` (`RESERVED_HEADERS`, `DELIVERY_ENVELOPE_HEADERS`, `inbound`, `inbound_delivery`, `outbound`) and `docs/src/components/rabbitmq.md` ("Headers and properties" section): three envelope names, broker boolean flag, empty-string default exchange, publish-key-not-binding-pattern routing key, write-last spoof protection, outbound drop including route-set values, reply receipt stamping only `rabbitmq.redelivered`.
2. Verify the "TLS transport (amqps://)" requirement against `crates/components/camel-rabbitmq/src/tls.rs`, `src/connection.rs` (`try_from_broker_config`, `ConnectTransport`), and `docs/src/components/rabbitmq.md` ("TLS (amqps://)" section): scheme-only transport selection, additive `ca_cert` trust, boot validation over every broker with `server_name` precedence, CA reload at manager construction failing only on load/validation errors, replaced-valid-bundle acceptance, reconnect reuse from memory, server-auth-only scope.
3. Verify the "Connection management" provider statement against the workspace root `Cargo.toml` lapin line 220 (lapin selected with `default-features = false`, features `tokio`, `rustls--aws_lc_rs`, `rustls-native-certs`; the crate-level `crates/components/camel-rabbitmq/Cargo.toml` carries only the rationale comment and `lapin.workspace = true`) and `docs/adr/0106-tls-provider-policy.md`; verify the "Consumer start readiness" 60 s cap and readiness conditions against `src/consumer.rs` (`CONSUMER_START_BOUND`, start sequence) and the producer bounded-failure statement against `src/producer.rs` usage of `PUBLISH_DISCONNECTED_BOUND` (defined in `src/connection.rs:35`, 2 s).
4. Verify the "Request/reply over direct reply-to" statement (one shared confirm-enabled channel, `replyTimeout` bounds the post-confirm wait only, replier OUT/IN selection, conversion-failure silence, transient reply, `b-prime:rabbitmq:reply-publish`) against `src/producer.rs` (confirm then reply wait), `src/reply.rs`, and `docs/src/components/rabbitmq.md` ("Request/reply" section).
5. Verify the "Topology checks at consumer start" statement (passive check only when `autoDeclare=false`; active declare replaces it; always-durable exchange declare; default-exchange declare/bind skip) against `src/topology.rs`.
6. Verify the "Header and property mapping" requirement against `src/headers.rs`: the free-form outbound conversion writes valid AMQP header names as `LongString` (strings keep text, other JSON values serialize as JSON text), reserved-property precedence cannot be bypassed through the free-form path, and malformed reserved values drop without panicking.
7. Verify the "Option-phase alignment" requirement against `crates/components/camel-rabbitmq/src/metadata.rs`: `metadata_parity_p4_frozen` proves descriptor-name equality; additionally build an option-by-option mapping over the option set `P1_OPTIONS ∪ P2_OPTIONS ∪ P3_OPTIONS ∪ P4_OPTIONS` (from `src/config.rs`, the set `metadata_parity_p4_frozen` chains) with three columns — (a) the parser arm/field in `src/config.rs` or the endpoint parser that reads the option, (b) the runtime code that behaviorally uses it, (c) a named test whose assertion would fail if the option were ignored — and confirm every option has all three cells non-empty. Report the mapping with the task result.
8. Verify the "Docker integration tier activation" requirement against `crates/components/camel-rabbitmq/tests/common/mod.rs` and `tests/tls_e2e.rs`: both binary activation gates (`RABBITMQ_ITEST` unset → skip notice; set without docker → `infra-unavailable` panic; `RABBITMQ_TLS_ITEST` as the separate external TLS gate) AND the fixture lifecycle (starts one `rabbitmq:3.13-alpine` container with a mapped AMQP port, probes readiness with a real AMQP handshake, removes the container on teardown).
9. For the verbatim-copied requirements (URI scheme and broker resolution, Producer publish mapping, Consumer acknowledges only after route completion, Failure disposition defaults to reject without requeue, Reconnect safety for delivery tags, Publisher confirms are always enabled, Credential redaction, Health check, Metrics emission), confirm the delta text matches the archived source `openspec/changes/archive/2026-10-17-rabbitmq-component/specs/rabbitmq-component/spec.md` except for the recorded ms-unit normalization (`confirmTimeout=1s` → `confirmTimeout=1000`, which must NOT be reverted to the archived `s`-suffixed form; this is the sole exception in these copied blocks), and spot-check the option defaults against the `docs/src/components/rabbitmq.md` URI table.
10. Read-only outcome rule: if any step above finds a mismatch between the delta and its source, STOP. Report the exact delta passage, the exact source passage, and the file:line of both to the conductor. Do NOT edit the delta, design.md, tasks.md, or any other file; do NOT stage or commit.

**Tests:** (executable verification commands with expected outcomes; run from the worktree root)
- `delta_validates`: setup = worktree at the approved plan commit (preflight green) → run `openspec validate rabbitmq-canon-envelope --type change --json` → assert output JSON has `items[0].valid == true` and `items[0].issues == []`.
- `envelope_names_match_code`: setup = headers.rs checked out at base → run `grep -o 'rabbitmq\.\(redelivered\|exchange\|routingKey\)' crates/components/camel-rabbitmq/src/headers.rs | sort -u` → assert exactly the three envelope names appear and each also appears in the delta spec.
- `server_name_literal_matches`: setup = tls.rs checked out at base → run `grep -c 'remove tls.server_name\.' crates/components/camel-rabbitmq/src/tls.rs` → assert `1`; then compare the TLS diagnostic with normalization: take `SERVER_NAME_UNSUPPORTED_ERROR` from `src/tls.rs`, replace the `{broker}` placeholder with `<name>`, collapse whitespace runs to single spaces; take the quoted literal from the delta's TLS transport requirement (it wraps over three Markdown lines — join the wrapped lines into one string first), collapse whitespace the same way; assert exact string equality of the two normalized strings.
- `blessed_spec_untouched`: setup = branch history since `b0acdeb86` → run `git diff --name-only --no-renames b0acdeb86..HEAD -- openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md`; assert exit code 0 and empty output → assert `0` changed paths; run `git status --porcelain -- openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md`; assert exit code 0 and empty output.
- `no_task_introduced_changes`: at task end run `git status --porcelain --untracked-files=all`; assert exit code 0 and empty output (the preflight established the clean baseline, so end-of-task emptiness proves no task-introduced change anywhere in the worktree).

**Acceptance:**
- `openspec validate rabbitmq-canon-envelope --type change --json` returns `valid: true` with zero issues.
- Every behavioral statement in the delta traces to a source file listed in Steps 1-9, with zero unmatched statements; the option-by-option mapping from Step 7 has no empty cell.
- `specs/rabbitmq-component/spec.md` is byte-identical to `b0acdeb86`; end-of-task `git status --porcelain --untracked-files=all` is empty.
- No file was modified, staged, or created by this task.

- [x] 1.1

### Task 1.2: Completeness inventory and no-touch guardrails (read-only)

**Files:**
- none modified (read-only verification; `specs/rabbitmq-component/spec.md` stays at `b0acdeb86`; `design.md` and `tasks.md` stay at the plan snapshot)

**Steps:**
1. Extract the requirement headings from the archived source `openspec/changes/archive/2026-10-17-rabbitmq-component/specs/rabbitmq-component/spec.md` and from the delta `openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md`; confirm all 16 archived requirement names appear verbatim in the delta and the only additions are `Delivery envelope headers` and `TLS transport (amqps://)`.
2. Compare the (requirement, scenario) heading pairs of both files. The delta-minus-archived set must be EXACTLY: the 2 rename targets — `component selects the workspace TLS provider` (Connection management) and `metadata parity holds for the frozen P4 set` (Option-phase alignment) — plus these 13 new scenarios, each under its named requirement: under `Delivery envelope headers`: `envelope written last is spoof-proof`, `default exchange surfaces the empty string`, `routing key is the publish key, not the binding pattern`, `forwarded publish drops the envelope`, `reply publish drops the envelope`, `envelope is rebuilt from the new delivery`; under `TLS transport (amqps://)`: `amqps never falls back to plaintext`, `server_name is rejected at boot`, `tls on an amqp URL is rejected`, `ca_cert load failure fails closed`, `custom CA trust is additive and survives reconnect`, `unknown tls key is rejected`; under `Topology checks at consumer start`: `default exchange declare and bind are skipped`. Correspondingly the archived-minus-delta set must be EXACTLY: `component-selected TLS stack adds no aws-lc edge` and `metadata parity holds at every phase exit`. All other 31 archived `(requirement, scenario)` heading pairs match verbatim. Totals: 18 requirements / 46 delta scenario blocks. Record the counts for the park report.
3. Run the four-way no-touch guardrail: (a) `git diff --name-only --no-renames 40d4dd021..HEAD`, (b) `git diff --cached --name-only --no-renames`, (c) `git diff --name-only --no-renames`, (d) `git ls-files --others --exclude-standard`. For each: assert exit code 0 FIRST, then require every output path to start with `openspec/changes/rabbitmq-canon-envelope/` (note: `design.md` and `tasks.md` legitimately appear — they are part of the change dir; the forbidden prefixes are `crates/`, `docs/`, `.github/`, `examples/`, `scripts/`, and any ADR path).
4. Run the final validation for the park record and keep the JSON output verbatim.

**Tests:** (executable verification commands with expected outcomes; run from the worktree root)
- `archived_requirement_names_survive`: setup = both spec files present → run `grep '^### Requirement:' openspec/changes/archive/2026-10-17-rabbitmq-component/specs/rabbitmq-component/spec.md` to extract the 16 headings, then for each heading `$h` run `grep -Fxc -- "$h" openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md` → assert `1` for each; run `grep -c '^### Requirement:' openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md` → assert `18`.
- `only_openspec_paths_changed`: setup = branch history since merge-base `40d4dd021` → for each of the four commands in Step 3, verify exit code 0 and that every output path starts with `openspec/changes/rabbitmq-canon-envelope/`.
- `scenario_inventory`: setup = both spec files present → run `grep -c '^#### Scenario:' openspec/changes/archive/2026-10-17-rabbitmq-component/specs/rabbitmq-component/spec.md` → assert `33`; run `grep -c '^#### Scenario:' openspec/changes/rabbitmq-canon-envelope/specs/rabbitmq-component/spec.md` → assert `46`; confirm via the Step-2 heading-pair diff that delta-minus-archived is exactly the 2 rename targets + the 13 named new scenarios, and archived-minus-delta is exactly the 2 rename sources.
- `no_task_introduced_changes`: same procedure as Task 1.1's test: at task end run `git status --porcelain --untracked-files=all`; assert exit code 0 and empty output.

**Acceptance:**
- All 16 archived requirement names survive verbatim; 31 archived scenario names survive verbatim with exactly the two sanctioned supersession renames; totals are 18 requirements / 46 scenarios; the delta-minus-archived and archived-minus-delta scenario sets match Step 2 exactly.
- All four git scope outputs (committed range, staged, unstaged, untracked) contain only `openspec/changes/rabbitmq-canon-envelope/**` paths.
- `specs/rabbitmq-component/spec.md` remains byte-identical to `b0acdeb86`; end-of-task `git status --porcelain --untracked-files=all` is empty.
- `openspec validate rabbitmq-canon-envelope --type change --json` returns `valid: true` with zero issues (recorded for the park).

- [x] 1.2
