# Tasks: delivery-completion-adr

## Phase 1: Author ADR-0110 delivery completion semantics

Single phase. The spec bless closed at
`sha256:b6b0d50ac11b649c66b3198e8f6e102106f3769ee414e7805a6572f26d921df8`
(proposal.md, design.md, .openspec.yaml). This plan authors the ADR and verifies
scope and gates. `design.md` has no `Phases` section; this single `## Phase 1`
group is the whole delivery.

Selected ADR number rule (used by every task and test): read the `docs/adr/`
list from three refs with explicit status checks: worktree `HEAD`, local `main`,
and `$(git merge-base HEAD main)`. Compute `maxp` as the highest four-digit
`NNNN-` prefix over those three lists. Select `N = max(110, maxp + 1)`, format
it as four digits (`num`, for example `0110`), and set the selected path to
`docs/adr/<num>-delivery-completion-semantics.md`. Check the local filesystem
separately for a collision on that number. On the current tree, the highest
prefix on the three refs is `0109`, so the selected number is `0110` and the
path is `docs/adr/0110-delivery-completion-semantics.md`. Use the selected
number and path everywhere below. Task 1.1 records the selected number. Tasks
1.2 and 1.3 pass that recorded value as `num` (the commands below set
`num=0110`, the value recorded on the current tree; substitute the recorded
value if Task 1.1 selected another number). Downstream checks never recompute
the number and never renumber. If a collision appears during verification, a
collision check fails and the conductor is told; the recorded number stays
unchanged.

Spec link decision (recorded in this plan per ruling §3): `scripts/mdbook-adrs.py`
injects each ADR as chapter path `adr/<file>` under `docs/book`. A Markdown link
`../../openspec/specs/delivery-completion-semantics/spec.md` from the published
page would resolve to a path under `docs/openspec/`, which is absent. The ADR therefore
names the spec by inline code path
`openspec/specs/delivery-completion-semantics/spec.md` and not by a Markdown
link. Task 1.2 still confirms that the source-tree target
`docs/adr/../../openspec/specs/delivery-completion-semantics/spec.md` exists.

### Documentation

#### Task 1.1: Select and verify the free ADR number

**Files:**
- None modified. Read-only verification; record the selected number and path in
  the task output.

**Steps:**
1. From the worktree root, capture the three ref lists and check each exit
   status, then compute the selection:

   ```bash
   cd /home/shared/rust-camel-worktrees/delivery-completion-adr
   head_list=$(git ls-tree --name-only HEAD -- docs/adr/) || exit 1
   main_list=$(git ls-tree --name-only main -- docs/adr/) || exit 1
   base=$(git merge-base HEAD main) || exit 1
   base_list=$(git ls-tree --name-only "$base" -- docs/adr/) || exit 1
   maxp=$( { printf '%s\n' "$head_list" "$main_list" "$base_list"; } | sed -n 's#^.*/\([0-9]\{4\}\)-.*#\1#p' | sort -n | tail -1 )
   N=$((10#$maxp + 1)); [ "$N" -ge 110 ] || N=110
   num=$(printf '%04d' "$N")
   echo "base=$base maxp=$maxp num=$num path=docs/adr/$num-delivery-completion-semantics.md"
   ```

2. Record `base` (expected `6d135eb38`), `maxp` (expected `0109`), `num`
   (expected `0110`), and the selected path. Record whether `num` equals
   `0110`. When `num` differs from `0110`, Task 1.2 adds a
   `- Ticket label mapping:` metadata line naming ADR-0110 as the ticket label.
   When `num` is `0110`, no mapping line is added.
3. Check locally that `docs/adr/` has no file whose name starts with `$num-`,
   and that no file `docs/adr/$num-delivery-completion-semantics.md` exists.
   Confirm no second file matches `^[0-9]{4}-delivery-completion-semantics\.md$`.
   Confirm the four cross-reference ADR files exist:
   `docs/adr/0024-pipeline-outcome-replaces-camel-error-stopped.md`,
   `docs/adr/0027-mqtt-component-3-1-1-per-endpoint-connections.md`,
   `docs/adr/0066-metrics-collector-binding-and-lifetime.md`,
   `docs/adr/0090-pre-1.0-compatibility-policy.md`.

**Tests:**
- `adr-number-selection-free-on-three-refs`:
  - setup: worktree at base `6d135eb38` plus the spec-bless commit
    `d2121bf49`; local `main` at `adefcec76` or later.
  - action: read the `docs/adr/` tree from `HEAD`, `main`, and the merge-base
    with each `git ls-tree` exit status checked, compute the selection, and
    confirm the selected number is absent on all three ref lists and on the
    local filesystem; confirm no second same-slug ADR and the four
    cross-reference files exist.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && head_list=$(git ls-tree --name-only HEAD -- docs/adr/) && main_list=$(git ls-tree --name-only main -- docs/adr/) && base=$(git merge-base HEAD main) && base_list=$(git ls-tree --name-only "$base" -- docs/adr/) && maxp=$( { printf '%s\n' "$head_list" "$main_list" "$base_list"; } | sed -n 's#^.*/\([0-9]\{4\}\)-.*#\1#p' | sort -n | tail -1 ) && N=$((10#$maxp + 1)) && { [ "$N" -ge 110 ] || N=110; } && num=$(printf '%04d' "$N") && ! printf '%s\n' "$head_list" "$main_list" "$base_list" | grep -qE "/$num-" && ! ls docs/adr/ | grep -qE "^$num-" && test ! -e "docs/adr/$num-delivery-completion-semantics.md" && test "$(ls docs/adr/ | grep -cE '^[0-9]{4}-delivery-completion-semantics\.md$')" -eq 0 && test -f docs/adr/0024-pipeline-outcome-replaces-camel-error-stopped.md && test -f docs/adr/0027-mqtt-component-3-1-1-per-endpoint-connections.md && test -f docs/adr/0066-metrics-collector-binding-and-lifetime.md && test -f docs/adr/0090-pre-1.0-compatibility-policy.md`
  - assert: exits 0 (the selected number is free on the three ref lists and
    locally, no same-slug ADR exists yet, and the four cross-reference files
    exist).
  - expected: passes now; fails if the selection rule finds a collision that
    leaves no free number.

**Acceptance:**
- The task output records `base`, `maxp`, `num`, the selected path, and whether
  `num` equals `0110`.
- The `adr-number-selection-free-on-three-refs` command exits 0.
- When `num` differs from `0110`, the output states that Task 1.2 must add the
  `- Ticket label mapping:` metadata line. When `num` equals `0110`, the output
  states that no mapping line is added.
- No `Governance mapping` line is required or allowed in the ADR.

- [x] 1.1

#### Task 1.2: Write the ADR file

**Files:**
- `docs/adr/0110-delivery-completion-semantics.md` (new; or
  `docs/adr/<num>-delivery-completion-semantics.md` for the number selected in
  Task 1.1)

**Steps:**
1. Read `openspec/changes/delivery-completion-adr/design.md` in full,
   `docs/adr/0108-user-defined-telemetry.md` and
   `docs/adr/0109-file-path-race-accepted-residual.md` for header and section
   style, and `openspec/specs/delivery-completion-semantics/spec.md` for the
   requirement names and the capability matrix table.
2. Collision check before writing. Run
   `main_list=$(git ls-tree --name-only main -- docs/adr/)` and check its exit
   status before searching it. Confirm no entry in `$main_list` matches
   `/$num-` or ends with `delivery-completion-semantics.md`. List `docs/adr/`
   locally and confirm no
   entry matches `^$num-` or ends with `delivery-completion-semantics.md`, and
   confirm `docs/adr/$num-delivery-completion-semantics.md` is absent. If a
   collision exists, stop and report it to the conductor; do not renumber.
   Then create the selected path from Task 1.1 using the recorded number
   unchanged. Do not recompute or renumber it. The first line is
   `# ADR-<num>: Delivery and publication completion semantics (stage model, confirmation, uncertainty, and capability matrix)`
   where `<num>` is the selected four-digit number. If a collision on the
   recorded path appears during verification, report it to the conductor and
   stop; do not renumber.
3. Add the header bullet list, matching ADR-0108 and ADR-0109 style:
   - `- Date: 2026-12-31`
   - `- Status: Proposed (2026-12-31). Flips to Accepted on owner or master merge to main.`
   - `- Source: bd rc-4v76j (discovered from rc-h06p3), e_opus ruling 2026-12-27, OpenSpec change delivery-completion-adr.`
   - `- Amends: none`
   - `- Cross-refs: [ADR-0024](0024-pipeline-outcome-replaces-camel-error-stopped.md), [ADR-0027](0027-mqtt-component-3-1-1-per-endpoint-connections.md), [ADR-0066](0066-metrics-collector-binding-and-lifetime.md), [ADR-0090](0090-pre-1.0-compatibility-policy.md)`
   Add a `- Ticket label mapping:` line only when Task 1.1 selected a number
   other than `0110`, naming ADR-0110 as the ticket label (ADR-0108 style). Do
   not add a `Governance mapping` line in any case.
4. Write `## Context` as two or three short paragraphs. Name the four
   components (MQTT, RabbitMQ, JMS, Kafka). State that they had no shared
   completion vocabulary. State that the archived change
   `delivery-completion-contract` (mission 844, 2026-12-27) recorded the
   contract in `openspec/specs/delivery-completion-semantics/spec.md`. State
   that e_opus approved the ADR topic in the 2026-12-27 ruling. State that this
   ADR records the decision and changes no runtime behavior.
5. Write `## Decision`. Its opening paragraph names the normative spec by
   inline code path `` `openspec/specs/delivery-completion-semantics/spec.md` ``
   and not by a Markdown link (see the spec link decision in the Phase 1
   preamble). State that the spec is the normative source for every rule,
   option name, default, and bound, and that this ADR records the decision.
   Then write these subsections with these exact headings, matching design.md
   items 1 to 8:
   - `### 1. Five-stage completion vocabulary`: cite the requirement name
     `Delivery completion stage vocabulary`. Define S0 accepted or queued, S1
     broker-acknowledged or confirmed, S2 delivered or consumed, S3
     route-succeeded, and S4 acked or committed. Split S4 into S4-requested and
     S4-completed. State that evidence and outcome are separate and that a
     component claims only the stage its protocol observed. Define S3 as a
     route `Ok` under ADR-0024 (`Completed`, `Stopped`, or a handled error),
     independent of producer confirmation and consumer settlement. State that
     a JMS provider send return is not S1 and that Kafka `acks=0` is S0. State
     that a Kafka `commit_async()` return of `Ok(())` proves S4-requested only,
     not broker settlement, and that a closed channel returns `Err`. State that
     a successful `commit()` proves S4-completed.
   - `### 2. Per-protocol completion rules`: write four subsections headed
     `#### MQTT`, `#### RabbitMQ`, `#### JMS`, and `#### Kafka`. Each names
     the producer success stage and the consumer settlement point. Cite the
     requirement names: `MQTT producer completion semantics`,
     `RabbitMQ producer completion semantics`,
     `JMS producer completion semantics`,
     `Kafka producer completion semantics`,
     `MQTT consumer settlement semantics`,
     `RabbitMQ consumer settlement semantics`,
     `JMS consumer settlement semantics`, and
     `Kafka consumer settlement semantics`.
   - `### 3. Uncertainty and duplicates`: cite the requirement name
     `Failure uncertainty and duplicate contract`. State the three
     classifications (not delivered, confirmed, unknown). State that a RabbitMQ
     `basic.return` or `Nack` is an explicit negative verdict. State that no
     component retries a publish at route level, that redelivery is conditional
     per protocol, and that deduplication is the route's responsibility. Do not
     list the duplicate signals here; subsection 4 owns them.
   - `### 4. Observable signals`: cite the requirement name
     `Observable signals contract` and ADR-0066. Name the gated
     `camel_component_operations_total` family: MQTT and RabbitMQ at `publish`
     and `consume`, Kafka at `produce` and `consume`. State that JMS emits no
     operations family today and that the ADR records that gap as
     implementation evidence, not an exemption and not an absence of error
     signals. State that the error family (`camel_errors_total`) stays
     observable when the component switch is off. Name the duplicate signals
     per protocol: MQTT `CamelMqttDuplicate`, RabbitMQ `rabbitmq.redelivered`,
     JMS the same `JMSMessageID` visible only when `mapJmsHeaders=true`, and
     Kafka topic, partition, and offset with no duplicate flag. Name pending
     and confirmed metrics as absent in all four components.
   - `### 5. Timeouts, cancellation, and shutdown`: cite the requirement name
     `Timeouts cancellation and shutdown contract`. Add one short note per
     protocol stating what each bound proves, without repeating numeric
     defaults (the copied matrix and the spec carry the numbers): MQTT has one
     confirmed QoS 1 and QoS 2 deadline covering permit acquisition, request
     channel admission, and confirmation from call entry; a permit acquisition
     failure means not sent, a failure at or after the request-channel
     admission attempt means delivery unknown, and a matching PUBACK or PUBCOMP
     before the deadline confirms delivery. RabbitMQ `confirmTimeout` bounds
     InOut lane admission and the confirm wait; a pre-publish admission timeout
     means not delivered, a post-publish confirm timeout means delivery
     unknown, and `Nack` or `basic.return` is an explicit negative verdict; a
     `replyTimeout` expiry after request confirmation leaves the request
     S1-confirmed and only the reply unknown. Kafka queue rejection before
     enqueue means not sent, delivery-report timeout after enqueue means
     delivery unknown, the producer permit wait has no bound, and
     `commitTimeoutMs` bounds the commit drain inside the task while the outer
     stop join bound can preempt it. JMS has no settlement deadline, caller
     rejection means not sent, and a post-attempt transport error means
     delivery unknown. State that a cancelled in-flight publish after admission
     leaves delivery unknown.
   - `### 6. Capability matrix summary`: cite the requirement name
     `Backend capability matrix`. Reproduce the capability matrix table from
     the spec **byte for byte**, including the header
     `| Capability | MQTT | RabbitMQ | JMS | Kafka |`, the separator, and all
     twelve data rows. Copy the block with
     `sed -n '/^| Capability | MQTT/,/^$/p' openspec/specs/delivery-completion-semantics/spec.md`.
     Leave one blank line before and after the table, and put no text between
     the table and the blank line. After the table, add one short paragraph:
     Kafka typed defaults are overridable through a named-broker
     `rdkafka_config` entry, except reserved keys; the completion contract
     covers `acks`, `message.timeout.ms`, `enable.auto.commit`, and
     `enable.idempotence`; re-enabling broker auto-commit invalidates the
     route-gated commit and replay rules; the spec is the authority if a cell
     and the spec differ.
   - `### 7. No generic guarantee`: state that the decision forbids collapsing
     protocol differences into one generic publish or consume completion
     guarantee.
   - `### 8. Rule for new components`: state that any new component must state
     its stage mapping, its absent signals, and its completion and uncertainty
     rules in this vocabulary.
6. Write `## Consequences` with `### Easier` and `### Harder` subsections, two
   or three bullets each.
7. Write `## Alternatives considered` with three bullets: a single generic
   completion guarantee is rejected because it cannot express MQTT opt-in
   confirmation, JMS provider-only return, or Kafka `acks` levels without
   lying; silent default changes for parity are rejected under ADR-0090;
   promising pending or confirmed metrics is rejected because no component
   emits them.
8. Write `## What this ADR does not claim`: no runtime behavior change in this
   change; the spec carries the normative rules and the ADR does not restate
   every rule; no default change; no pending or confirmed metrics exist; JMS
   does not emit the operations family yet; component gaps belong to the
   per-component follow-up slices.
9. Prose rules (load the `ste-writing` skill): short active sentences, no
   em-dash, no semicolons in prose (table rows copied from the spec excepted),
   expanded contractions, and none of the words `leverage`, `utilize`,
   `facilitate`, `ensure`, `prior to`, `seamless`, `robust`, `powerful`, or
   `it is important to note`. Cite requirement names, not scenario titles. Do
   not quote the stale scenario title `MQTT and JMS current absence is evidence not exemption`.
   Use inline code spans only. Add no fenced code block anywhere, because
   `mdbook test` compiles an untagged fence as Rust.
10. Spec link checks: the ADR must contain the inline code path
    `` `openspec/specs/delivery-completion-semantics/spec.md` ``, must not
    contain the relative link `](../../openspec/`, and the source-tree target
    `docs/adr/../../openspec/specs/delivery-completion-semantics/spec.md` must
    exist. This is the ruling §3 fallback, recorded in the Phase 1 preamble.
11. Run the six tests below. If `adr-selected-file-exists` fails, report the
    failure to the conductor.

**Tests:**
- `adr-collision-check`:
  - setup: run in Bash from the worktree root; `num` is the number recorded by
    Task 1.1 (`0110` on the current tree; substitute the recorded value if it
    differs).
  - action: confirm current `main` has no ADR with the recorded number prefix
    or the same slug, the worktree has exactly one same-slug ADR, the
    destination is the only file with the recorded number prefix, and no other
    same-slug file exists.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && num=0110 && adr="docs/adr/$num-delivery-completion-semantics.md" && test -s "$adr" && main_list=$(git ls-tree --name-only main -- docs/adr/) && ! printf '%s\n' "$main_list" | grep -qE "/$num-" && ! printf '%s\n' "$main_list" | grep -q 'delivery-completion-semantics\.md$' && test "$(ls docs/adr/ | grep -cE '^[0-9]{4}-delivery-completion-semantics\.md$')" -eq 1 && test "$(ls docs/adr/ | grep -E "^$num-" | grep -vF "$(basename "$adr")" | wc -l)" -eq 0`
  - assert: exits 0 (destination present, no main collision, no conflicting
    worktree file).
  - expected: fails before Task 1.2 (destination absent); passes after
    Task 1.2.
- `adr-selected-file-exists`:
  - setup: run in Bash from the worktree root; `num` is the number recorded by
    Task 1.1 (`0110` on the current tree; substitute the recorded value if it
    differs).
  - action: use the recorded number `num`, confirm the exact selected file
    exists and is non-empty, and confirm no second file matches the same slug.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && num=0110 && f="docs/adr/$num-delivery-completion-semantics.md" && test -s "$f" && test "$(ls docs/adr/ | grep -cE '^[0-9]{4}-delivery-completion-semantics\.md$')" -eq 1`
  - assert: exits 0 (exactly one non-empty selected ADR file, no second
    same-slug file).
  - expected: fails before Task 1.2; passes after Task 1.2.
- `adr-structure-and-metadata`:
  - setup: run in Bash from the worktree root; selected ADR file written.
  - action: use the recorded `num` and path; check title, exact header bullets,
    section headings, cross-reference links, the inline-code spec path, absence
    of the relative link, source-tree spec target, and absence of fences.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && num=0110 && f="docs/adr/$num-delivery-completion-semantics.md" && test -s "$f" && grep -q "^# ADR-$num: Delivery and publication completion semantics" "$f" && grep -Fqx -- '- Date: 2026-12-31' "$f" && grep -Fqx -- '- Status: Proposed (2026-12-31). Flips to Accepted on owner or master merge to main.' "$f" && grep -Fqx -- '- Source: bd rc-4v76j (discovered from rc-h06p3), e_opus ruling 2026-12-27, OpenSpec change delivery-completion-adr.' "$f" && grep -Fqx -- '- Amends: none' "$f" && grep -qx '## Context' "$f" && grep -qx '## Decision' "$f" && grep -Fqx '### 1. Five-stage completion vocabulary' "$f" && grep -Fqx '### 2. Per-protocol completion rules' "$f" && grep -qx '#### MQTT' "$f" && grep -qx '#### RabbitMQ' "$f" && grep -qx '#### JMS' "$f" && grep -qx '#### Kafka' "$f" && grep -Fqx '### 3. Uncertainty and duplicates' "$f" && grep -Fqx '### 4. Observable signals' "$f" && grep -Fqx '### 5. Timeouts, cancellation, and shutdown' "$f" && grep -Fqx '### 6. Capability matrix summary' "$f" && grep -Fqx '### 7. No generic guarantee' "$f" && grep -Fqx '### 8. Rule for new components' "$f" && grep -qx '## Consequences' "$f" && grep -qx '### Easier' "$f" && grep -qx '### Harder' "$f" && grep -qx '## Alternatives considered' "$f" && grep -qx '## What this ADR does not claim' "$f" && grep -Fq '[ADR-0024](0024-pipeline-outcome-replaces-camel-error-stopped.md)' "$f" && grep -Fq '[ADR-0027](0027-mqtt-component-3-1-1-per-endpoint-connections.md)' "$f" && grep -Fq '[ADR-0066](0066-metrics-collector-binding-and-lifetime.md)' "$f" && grep -Fq '[ADR-0090](0090-pre-1.0-compatibility-policy.md)' "$f" && grep -qE '`openspec/specs/delivery-completion-semantics/spec.md`' "$f" && ! grep -Fq '](../../openspec/' "$f" && test -f "$(dirname "$f")/../../openspec/specs/delivery-completion-semantics/spec.md" && ! grep -q '^```' "$f"`
  - assert: exits 0 (required headings, exact metadata, cross-reference links,
    inline-code spec path, no relative spec link, source target resolves, no
    fenced block).
  - expected: fails before Task 1.2; passes after Task 1.2.
- `adr-matrix-matches-spec`:
  - setup: run in Bash from the worktree root (uses process substitution);
    ADR table written by step 5.6.
  - action: use the recorded path and diff the ADR matrix block against the
    spec matrix block.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && num=0110 && f="docs/adr/$num-delivery-completion-semantics.md" && test -s "$f" && diff <(sed -n '/^| Capability | MQTT/,/^$/p' openspec/specs/delivery-completion-semantics/spec.md) <(sed -n '/^| Capability | MQTT/,/^$/p' "$f")`
  - assert: exits 0 with empty output (header, separator, and all twelve rows
    byte-identical to the spec table).
  - expected: fails before Task 1.2; passes after Task 1.2.
- `adr-requirement-citations`:
  - setup: run in Bash from the worktree root; ADR decision subsections
    written.
  - action: use the recorded path and check every named normative requirement
    appears in the ADR.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && num=0110 && f="docs/adr/$num-delivery-completion-semantics.md" && test -s "$f" && for r in 'Delivery completion stage vocabulary' 'MQTT producer completion semantics' 'RabbitMQ producer completion semantics' 'JMS producer completion semantics' 'Kafka producer completion semantics' 'MQTT consumer settlement semantics' 'RabbitMQ consumer settlement semantics' 'JMS consumer settlement semantics' 'Kafka consumer settlement semantics' 'Failure uncertainty and duplicate contract' 'Observable signals contract' 'Timeouts cancellation and shutdown contract' 'Backend capability matrix'; do grep -qF "$r" "$f" || { echo "missing: $r"; exit 1; }; done`
  - assert: exits 0 (all thirteen requirement names present).
  - expected: fails before Task 1.2; passes after Task 1.2.
- `adr-prose-rules`:
  - setup: run in Bash from the worktree root; selected ADR file written in
    STE.
  - action: use the recorded path, require the file exists, then scan for
    em-dash, slop markers, non-table semicolons, and the stale scenario title.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && num=0110 && f="docs/adr/$num-delivery-completion-semantics.md" && test -s "$f" && ! grep -qE '—|leverage|utilize|facilitate|ensure|prior to|seamless|robust|powerful|it is important to note' "$f" && ! grep -vE '^\|' "$f" | grep -q ';' && ! grep -qF 'MQTT and JMS current absence is evidence not exemption' "$f"`
  - assert: exits 0 (file exists; no em-dash, no slop marker, no semicolon
    outside table rows, no stale scenario title).
  - expected: fails before Task 1.2 (file absent); passes after Task 1.2.

**Acceptance:**
- `docs/adr/<num>-delivery-completion-semantics.md` (with `<num>` from
  Task 1.1; `0110` on the current tree) exists with the title, header bullets
  (plus `- Ticket label mapping:` only when `num` differs from `0110`), and the
  sections and headings required by steps 2 to 8.
- `adr-collision-check`, `adr-selected-file-exists`,
  `adr-structure-and-metadata`, `adr-matrix-matches-spec`,
  `adr-requirement-citations`, and `adr-prose-rules` each exit 0.
- The ADR carries the inline code path
  `` `openspec/specs/delivery-completion-semantics/spec.md` ``, carries no
  `](../../openspec/` link, and the source target
  `docs/adr/../../openspec/specs/delivery-completion-semantics/spec.md` exists.
- The ADR has no fenced code block and no `Governance mapping` line.

- [x] 1.2

#### Task 1.3: Run the changed-path scope check

**Files:**
- None modified. Read-only verification; record the path list in the task
  output.

**Steps:**
1. From the worktree root, use the number recorded by Task 1.1 unchanged
   (`num=0110` on the current tree; substitute the recorded value if it
   differs). Set `adr=docs/adr/$num-delivery-completion-semantics.md`. Do not
   recompute the number.
2. List the changed and untracked paths with explicit `&&` checks on each Git
   command:
   `base=$(git merge-base HEAD main) && A=$(git diff --name-only --no-renames "$base") && B=$(git diff --name-only --no-renames) && C=$(git ls-files --others --exclude-standard) && printf '%s\n%s\n%s\n' "$A" "$B" "$C" | sed '/^$/d' | sort -u`.
3. Confirm every listed path is exactly `$adr` or starts with
   `openspec/changes/delivery-completion-adr/`. Confirm `$adr` appears exactly
   in the list and no second ADR with the same slug exists.
4. Confirm no listed path ends in `.rs`, and no listed path is `Cargo.toml`,
   `Cargo.lock`, or `flake.nix`.

**Tests:**
- `changed-paths-allowlist`:
  - setup: run in Bash from the worktree root; Task 1.2 ADR file written;
    changes may be committed or uncommitted.
  - action: use the recorded `num` and path, recheck that current `main` holds
    no ADR with the recorded number or the `delivery-completion-semantics.md`
    slug and that the worktree holds exactly one same-slug ADR (the exact
    destination) and no other file with the recorded number prefix. Then
    collect the merge-base diff, working-tree diff, and untracked files with
    Git errors fatal, reject any path that is neither the exact selected ADR
    path nor under `openspec/changes/delivery-completion-adr/`, and require the
    exact selected ADR path.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && num=0110 && adr="docs/adr/$num-delivery-completion-semantics.md" && base=$(git merge-base HEAD main) && main_list=$(git ls-tree --name-only main -- docs/adr/) && ! printf '%s\n' "$main_list" | grep -qE "/$num-" && ! printf '%s\n' "$main_list" | grep -q 'delivery-completion-semantics\.md$' && test -s "$adr" && test "$(ls docs/adr/ | grep -cE '^[0-9]{4}-delivery-completion-semantics\.md$')" -eq 1 && test "$(ls docs/adr/ | grep -E "^$num-" | grep -vF "$(basename "$adr")" | wc -l)" -eq 0 && A=$(git diff --name-only --no-renames "$base") && B=$(git diff --name-only --no-renames) && C=$(git ls-files --others --exclude-standard) && paths=$(printf '%s\n%s\n%s\n' "$A" "$B" "$C" | sed '/^$/d' | sort -u) && bad=$(printf '%s\n' "$paths" | awk -v a="$adr" '$0 != a && index($0, "openspec/changes/delivery-completion-adr/") != 1') && test -z "$bad" && printf '%s\n' "$paths" | grep -Fqx "$adr"`
  - assert: exits 0 (allowlist satisfied with the exact selected ADR path
    only, one same-slug ADR, and change-directory prefix).
  - expected: fails if any path outside the allowlist appears, a second
    same-slug ADR exists, or a Git command fails; passes after Task 1.2.
- `scope-check-no-rust-or-manifest`:
  - setup: run in Bash from the worktree root; same as
    `changed-paths-allowlist`.
  - action: confirm no Rust source, Cargo manifest, lockfile, or flake path is
    in the union, with Git errors fatal.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && base=$(git merge-base HEAD main) && A=$(git diff --name-only --no-renames "$base") && B=$(git diff --name-only --no-renames) && C=$(git ls-files --others --exclude-standard) && paths=$(printf '%s\n%s\n%s\n' "$A" "$B" "$C" | sed '/^$/d' | sort -u) && ! printf '%s\n' "$paths" | grep -qE '\.rs$|Cargo\.toml$|Cargo\.lock$|flake\.nix$'`
  - assert: exits 0 (no `.rs`, `Cargo.toml`, `Cargo.lock`, or `flake.nix`
    path changed).
  - expected: passes after Task 1.2.

**Acceptance:**
- `changed-paths-allowlist` exits 0.
- `scope-check-no-rust-or-manifest` exits 0.
- The task output lists the union paths and marks each one as the selected ADR
  path or a change-directory path.

- [x] 1.3

#### Task 1.4: Run the documentation gates

**Files:**
- None modified. Verification only.

**Steps:**
1. Run this one copyable setup block from the worktree root in Bash. It runs
   in a Bash subshell with `set -euo pipefail`, aborts if the initial `cd`
   fails, enters Nix only when `IN_NIX_SHELL` is unset, exports
   `CARGO_TARGET_DIR` and `TMPDIR`, clears inherited gate selectors, prints
   each gate's exit status, and returns nonzero if any gate fails. The
   `openspec validate --strict` gate runs before the registry sweep, so a
   `skip_specs` rejection stops before the sweep starts:

   ```bash
   bash -c '
   set -euo pipefail
   cd /home/shared/rust-camel-worktrees/delivery-completion-adr
   export CARGO_TARGET_DIR=/home/shared/tmp/delivery-completion-adr/target
   export TMPDIR=/home/shared/tmp
   unset GATES_ONLY GATES_SKIP GATES_LANES GATES_REQUIRE_INFRA
   run() { if [ -n "${IN_NIX_SHELL:-}" ]; then "$@"; else nix develop -c "$@"; fi; }
   fail=0
   gate() {
     local name="$1"; shift
     local rc=0
     run "$@" || rc=$?
     echo "$name exit=$rc"
     [ "$rc" -eq 0 ] || fail=1
   }
   gate lint-doc-links cargo xtask lint-doc-links
   gate lint-ignore cargo xtask lint-ignore
   gate mdbook-test bash -c "cd docs && mdbook test"
   gate openspec-validate-strict openspec validate delivery-completion-adr --type change --strict --json
   if [ "$fail" -ne 0 ]; then exit 1; fi
   gate gates-local bash scripts/gates-local.sh
   exit "$fail"
   '
   ```

   Run `bash scripts/gates-local.sh` in the foreground with a large timeout, or
   as a transient
   `systemd-run --user --unit=gates-delivery-completion-adr --collect` unit
   polled inside the same turn. Record the summary counts (`passed:`,
   `failed:`, `skipped:`, `ran:`) and the exit code.
2. If the `openspec validate --strict` gate fails because the tool rejects
   `skip_specs`, stop and report `blocked: scope-stop` to the conductor. Do not
   add a delta spec and do not start the registry sweep.
3. Record the N/A items precisely:
   - The standalone `cargo xtask lint-context-citations` invocation is N/A
     because `CONTEXT-MAP.md` is unchanged. Confirm with
     `git diff --name-only "$(git merge-base HEAD main)" -- CONTEXT-MAP.md`
     printing nothing. The `scripts/gates-local.sh` sweep still runs its own
     `lint-context-citations` registry step, and that step must exit 0.
   - Crate integration lanes are N/A because Task 1.3 shows no crate path is
     touched, so no lane row applies.
   - Do not mark any registry check N/A. `scripts/gates-local.sh` runs the
     registry gates, including `fmt check`, `clippy`, and the xtask lints, and
     every executed gate must exit 0.
4. Do not run `git push`, merge, archive, or bd commands.

**Tests:**
- `gate-lint-doc-links`:
  - setup: run in Bash from the worktree root inside the Task 1.4 setup;
    Task 1.2 ADR in the worktree.
  - action: run the doc-link lint inside the Nix-when-needed wrapper, print
    its exit status, and return it.
  - command:
    `bash -c 'cd /home/shared/rust-camel-worktrees/delivery-completion-adr && export CARGO_TARGET_DIR=/home/shared/tmp/delivery-completion-adr/target TMPDIR=/home/shared/tmp && unset GATES_ONLY GATES_SKIP GATES_LANES GATES_REQUIRE_INFRA && run() { if [ -n "${IN_NIX_SHELL:-}" ]; then "$@"; else nix develop -c "$@"; fi; }; run cargo xtask lint-doc-links; rc=$?; echo "lint-doc-links exit=$rc"; exit $rc'`
  - assert: exits 0 and prints `lint-doc-links exit=0`.
  - expected: passes after Task 1.2 (no `docs/src` page changes).
- `gate-lint-ignore`:
  - setup: same setup as `gate-lint-doc-links`.
  - action: run the ignore lint inside the wrapper, print its exit status, and
    return it.
  - command:
    `bash -c 'cd /home/shared/rust-camel-worktrees/delivery-completion-adr && export CARGO_TARGET_DIR=/home/shared/tmp/delivery-completion-adr/target TMPDIR=/home/shared/tmp && unset GATES_ONLY GATES_SKIP GATES_LANES GATES_REQUIRE_INFRA && run() { if [ -n "${IN_NIX_SHELL:-}" ]; then "$@"; else nix develop -c "$@"; fi; }; run cargo xtask lint-ignore; rc=$?; echo "lint-ignore exit=$rc"; exit $rc'`
  - assert: exits 0 and prints `lint-ignore exit=0`.
  - expected: passes after Task 1.2.
- `gate-mdbook-test`:
  - setup: same setup as `gate-lint-doc-links`; Task 1.2 ADR in the worktree
    (`docs/**` changed).
  - action: run `mdbook test` in a `docs` subshell inside the wrapper, print
    the exit status, and return it.
  - command:
    `bash -c 'cd /home/shared/rust-camel-worktrees/delivery-completion-adr && export CARGO_TARGET_DIR=/home/shared/tmp/delivery-completion-adr/target TMPDIR=/home/shared/tmp && unset GATES_ONLY GATES_SKIP GATES_LANES GATES_REQUIRE_INFRA && run() { if [ -n "${IN_NIX_SHELL:-}" ]; then "$@"; else nix develop -c "$@"; fi; }; run bash -c "cd docs && mdbook test"; rc=$?; echo "mdbook-test exit=$rc"; exit $rc'`
  - assert: exits 0 and prints `mdbook-test exit=0` (the ADR has no Rust
    fenced block).
  - expected: passes after Task 1.2.
- `gate-openspec-validate-strict`:
  - setup: same setup as `gate-lint-doc-links`; change dir with proposal,
    design, tasks, `.bless.json`, and `skip_specs: true`.
  - action: strict validation of the change inside the wrapper, print the exit
    status, and return it.
  - command:
    `bash -c 'cd /home/shared/rust-camel-worktrees/delivery-completion-adr && export CARGO_TARGET_DIR=/home/shared/tmp/delivery-completion-adr/target TMPDIR=/home/shared/tmp && unset GATES_ONLY GATES_SKIP GATES_LANES GATES_REQUIRE_INFRA && run() { if [ -n "${IN_NIX_SHELL:-}" ]; then "$@"; else nix develop -c "$@"; fi; }; run openspec validate delivery-completion-adr --type change --strict --json; rc=$?; echo "openspec-validate-strict exit=$rc"; exit $rc'`
  - assert: exits 0 with `"valid": true` and `"failed": 0`; a `skip_specs`
    rejection is reported as `blocked: scope-stop`, not fixed by adding a
    delta.
  - expected: passes before and after Task 1.2.
- `gate-context-citations-na`:
  - setup: run in Bash from the worktree root; Task 1.2 ADR in the worktree.
  - action: confirm `CONTEXT-MAP.md` is untouched, so the standalone
    `lint-context-citations` invocation is N/A.
  - command:
    `cd /home/shared/rust-camel-worktrees/delivery-completion-adr && base=$(git merge-base HEAD main) && ! git diff --name-only "$base" -- CONTEXT-MAP.md | grep -q .`
  - assert: exits 0 (`CONTEXT-MAP.md` not in the diff).
  - expected: passes after Task 1.2.
- `gate-gates-local`:
  - setup: same setup as `gate-lint-doc-links`; Task 1.2 ADR in the worktree.
  - action: run the AGENTS.md quality-gate registry sweep with cleared gate
    selectors inside the wrapper, print the exit status, and return it.
  - command:
    `bash -c 'cd /home/shared/rust-camel-worktrees/delivery-completion-adr && export CARGO_TARGET_DIR=/home/shared/tmp/delivery-completion-adr/target TMPDIR=/home/shared/tmp && unset GATES_ONLY GATES_SKIP GATES_LANES GATES_REQUIRE_INFRA && run() { if [ -n "${IN_NIX_SHELL:-}" ]; then "$@"; else nix develop -c "$@"; fi; }; run bash scripts/gates-local.sh; rc=$?; echo "gates-local exit=$rc"; exit $rc'`
  - assert: exits 0 and prints `gates-local exit=0`; the output records
    passed, failed, skipped, and ran counts and the default-skipped gate names.
  - expected: passes after Task 1.2 (registry gates, including Rust `fmt check`
    and `clippy`, run on unchanged source).

**Acceptance:**
- The task output records an exit code for each gate.
- `cargo xtask lint-doc-links`, `cargo xtask lint-ignore`,
  `(cd docs && mdbook test)`,
  `openspec validate delivery-completion-adr --type change --strict --json`,
  and `bash scripts/gates-local.sh` each exit 0.
- `gate-context-citations-na` exits 0. The standalone
  `lint-context-citations` invocation is recorded N/A because `CONTEXT-MAP.md`
  is unchanged; the registry `lint-context-citations` step runs inside
  `scripts/gates-local.sh` and exits 0.
- Crate integration lanes are recorded N/A because no crate is touched. No
  registry check is marked N/A.
- The output records the `gates-local.sh` passed, failed, skipped, and ran
  counts and the default-skipped gate names.

- [x] 1.4
