# Tasks: user-telemetry-contract

## Design and documentation

### Task 1.1: Author ADR-0108 user-defined telemetry

**Files:**
- `docs/adr/0108-user-defined-telemetry.md` (new)

**Steps:**
1. Resolve the next free ADR number from `main` ONCE and publish the approved path; never recompute it in later tests. Run, from the repo root:
   ```
   set -euo pipefail
   mkdir -p /home/shared/tmp/user-telemetry-contract
   APPROVED_FILE=/home/shared/tmp/user-telemetry-contract/approved-adr-path.txt
   if [ ! -f "$APPROVED_FILE" ]; then
     MAX=$(git -C /home/kenny/dev/rust-camel ls-tree --name-only main:docs/adr/ | grep -E '^[0-9]{4}-' | sort | tail -1 | cut -d- -f1)
     NEXT=$(printf '%04d' $((10#$MAX + 1)))
     if git -C /home/kenny/dev/rust-camel ls-tree --name-only main:docs/adr/ | grep -qE "^${NEXT}-"; then echo "next ADR number $NEXT is taken" >&2; exit 1; fi
     printf 'docs/adr/%s-user-defined-telemetry.md\n' "$NEXT" > "$APPROVED_FILE"
   fi
   cat "$APPROVED_FILE"
   ```
   Confirm the highest number on main is `0107`, so the approved path is `docs/adr/0108-user-defined-telemetry.md`. If `0108` is taken on main, stop before editing: record the chosen next free number, update the `ADR-0108`/`0108-user-defined-telemetry.md` references in `proposal.md`, `design.md`, and this `tasks.md` through a new plan bless (the conductor re-runs the plan gate with the renumbered artifacts), then publish that path. Task 1.1 and Task 1.3 both read `approved-adr-path.txt` and stop if it is missing; neither recomputes the next free number from live main. Never rename an existing ADR. Record the mapping `ADR-0100 (ticket label) -> resolved ADR number` in the ADR, the task report, and the park report.
2. Create the resolved ADR file in English with `ste-writing` rules: active voice, short sentences, no em-dashes, no semicolons in prose, no banned slop verbs (`leverage`, `utilize`, `facilitate`, `ensure`, `prior to`), and no runnable `rust` fenced code blocks (use `text` for any block) so `mdbook test` stays green.
3. Write the header block with the resolved number:
   - `# ADR-0108: User-defined telemetry (route span attributes and config-declared metric instruments)` (in the fallback case, the resolved number in place of `0108`).
   - `- Date: 2026-12-27`
   - `- Status: Proposed (2026-12-27). Flips to Accepted on owner or master merge to main.`
   - `- Source: bd rc-hf9ah (parent epic rc-e6324), e_opus ruling 2026-11-15, OpenSpec change user-telemetry-contract.`
   - `- Amends: none`
   - `- Cross-refs:` relative Markdown links to `0032-exchange-data-trust-boundary.md`, `0041-component-metadata-capabilities-schema.md`, `0066-metrics-collector-binding-and-lifetime.md`, `0090-pre-1.0-compatibility-policy.md`, `0091-rust-style-policy.md`.
   - One sentence recording the ticket-label mapping: the ticket names ADR-0100, but `0100-confined-json-schema-reference-resolution.md` already holds that number. This record is ADR-0108 (or the resolved next free number).
4. Write `## Context`: users want spans and metrics from routes and from Rust code. The engine owns the span tree and the label sets. The `metric` step and `[[observability.metrics.instruments]]` already landed on main (`openspec/specs/user-telemetry-metrics/spec.md`). `trace.attributes` exists nowhere in code. Rust extension authors already have `Exchange.otel_context` plus the global tracer and meter providers. State that this ADR names the contract; runtime implementation follows in separate missions.
5. Write `## Decision` with five numbered subsections and cite the three delta specs as the normative source for exact declaration grammar, error variants, and error fields:
   - **1. Route-level `trace.attributes` enrich the root span.** Static operator configuration; dotted lowercase namespaces; scalar values; caps (16 entries, 64-character key, 256-character string value); engine-reserved keys `messaging.system`, `route_id`, `correlation_id`, `step_index`, `duration_ms`, `camel.expression.class`, `camel.expression.position`, `exception.*`. Attributes attach at root-span close on `Completed`, `Stopped`, and `Failed` outcomes. Cancellation and panic keep the span guard ending the span. No user span name, no scope step, no span events, no duration attribute. Write-only: they do not steer behaviour. Environment placeholder `${env:}` resolution is trusted configuration. Residual `${` or `#{` in a value fails route load. Block-shape errors use `CamelError::RouteError`. Semantic errors use `CamelError::TraceAttribute(TraceAttributeError)`. Sampling and `exclude_routes` see the same creation attributes as before. Engine-owned `correlation_id` stays exchange-derived and capped.
   - **2. Configuration-declared closed-label instruments.** Counters and histograms only. Gauges rejected because concurrent exchanges make last-writer-wins meaningless. Label value sets fixed at load. State these exact sentences for the layering, registration, and switch rules:
     - "A selected profile replaces the default `instruments` array."
     - "The main file replaces an included `instruments` array when both declare it."
     - "An included array survives when the main file declares none."
     - "Resolved declarations register on the context metrics handle before routes are added."
     - "The switch gates only the built-in exchange count, duration, and component-operations families."
     - "The error family is never gated."
     - "Ungated build info, uptime, and route state keep their existing behaviour."
     - "A declared user instrument still registers and records while `enabled = false`."
     The declaration carries name (`app_` namespace), kind, unit (`seconds`/`bytes`/`1`), labels (at most five, at most 32 values each), and optional histogram buckets (at most 20). Load fails with `ConfigInstrumentError` at `CamelConfig::validate` and `ConfigError::Message` at public loaders. Cite `openspec/changes/user-telemetry-contract/specs/metrics-configuration/spec.md` for the exact grammar, caps, and error fields.
   - **3. Route `metric` step references.** A step binding a declared name binds each declared label either to a literal value from the declared set or to one exchange source (`header` or `property`, omitting `values`). The automatic `route` label is appended from the compiling route id to context references only. State these exact sentences for the two failure modes:
     - "An exchange value outside the declared set maps to `other` at emission."
     - "A literal value outside the declared set fails route load with `MetricStepError::ValueNotInDeclaredSet`."
     Redeclaration and kind mismatch also fail route load. An inline literal `other` is legal. A projection value list rejects a duplicate or explicit `other` with `MetricStepError::DuplicateValue`. Cite `openspec/changes/user-telemetry-contract/specs/component-metrics-emission/spec.md` for the exact error fields.
   - **4. Closed-set rule gains a fourth source.** Values declared in configuration, validated at load (context declarations at config load, inline steps at route load), recognised by `lint-metric-labels`. The lint proves the declaration and the automatic `route` label separately from the compiling route id. It keeps default-deny, and the existing `user_metrics` annotation contract stays until a later delta.
   - **5. Rust extension authors (documenting only).** `Exchange.otel_context` plus `opentelemetry::global::{tracer, meter}` works only with an active OTel service (`--otel`). `PrometheusService` does not see global OTel instruments. OTLP export waits up to an undocumented 10 s (`rc-uob0o`). The docs update is Follow-up E from Task 1.2.
6. Write `## Consequences` with `### Easier` and `### Harder` subsections: richer root spans without a second span tree; bounded dashboard cardinality; one declaration feeds both backends; harder parts are the new route DSL surface, the lint proof, and the documented Rust escape hatch.
7. Write `## Alternatives considered` and reject each: gauges (last-writer-wins across concurrent exchanges), user span names and span events and a scope step (the engine owns the tree), open label sets (ADR-0032 cardinality), a duration attribute (duration is span timestamps), a Rust-level recording API (deferred; extension authors use the documented global path).
8. Write `## What this ADR does not claim`: no runtime change in this change; the delta specs carry the normative contract; the Rust extension path is documented only; no compatibility shim exists (ADR-0090); follow-up code follows ADR-0091 new-code norms.
9. Touch no file other than the resolved ADR file.

**Tests:**
- `adr-structure-and-citations`: setup: Task 1.1 written; approved ADR path published in `/home/shared/tmp/user-telemetry-contract/approved-adr-path.txt` and the resolved ADR file in place. action: read the saved approved ADR path, confirm its number is still free on main, and inspect the ADR headings, metadata, citations, required Decision content, and fences. command:
  ```bash
  set -euo pipefail
  ADR_FILE=$(cat /home/shared/tmp/user-telemetry-contract/approved-adr-path.txt)
  ADR_NUM=$(basename "$ADR_FILE" | cut -d- -f1)
  test -n "$ADR_NUM"
  test -f "$ADR_FILE"
  test "$(git -C /home/kenny/dev/rust-camel ls-tree --name-only main:docs/adr/ | grep -cE "^${ADR_NUM}-")" -eq 0
  grep -q "^# ADR-${ADR_NUM}:" "$ADR_FILE"
  grep -q '^- Status: Proposed' "$ADR_FILE"
  grep -q '^## Context$' "$ADR_FILE"
  grep -q '^## Decision$' "$ADR_FILE"
  grep -q '^## Consequences$' "$ADR_FILE"
  grep -q '^## Alternatives considered$' "$ADR_FILE"
  grep -q '0032-exchange-data-trust-boundary.md' "$ADR_FILE"
  grep -q '0090-pre-1.0-compatibility-policy.md' "$ADR_FILE"
  grep -q '0091-rust-style-policy.md' "$ADR_FILE"
  grep -q '0100-confined-json-schema-reference-resolution.md' "$ADR_FILE"
  grep -Fq 'A selected profile replaces the default `instruments` array.' "$ADR_FILE"
  grep -Fq 'The main file replaces an included `instruments` array when both declare it.' "$ADR_FILE"
  grep -Fq 'An included array survives when the main file declares none.' "$ADR_FILE"
  grep -Fq 'Resolved declarations register on the context metrics handle before routes are added.' "$ADR_FILE"
  grep -Fq 'The switch gates only the built-in exchange count, duration, and component-operations families.' "$ADR_FILE"
  grep -Fq 'The error family is never gated.' "$ADR_FILE"
  grep -Fq 'Ungated build info, uptime, and route state keep their existing behaviour.' "$ADR_FILE"
  grep -Fq 'A declared user instrument still registers and records while `enabled = false`.' "$ADR_FILE"
  grep -Fq 'An exchange value outside the declared set maps to `other` at emission.' "$ADR_FILE"
  grep -Fq 'A literal value outside the declared set fails route load with `MetricStepError::ValueNotInDeclaredSet`.' "$ADR_FILE"
  if grep -q '^```rust' "$ADR_FILE"; then echo "runnable rust fence" >&2; exit 1; fi
  ```
  assert: exits 0. expected: fails before Task 1.1 (file absent), passes after.
- `adr-ste-and-scope`: setup: Task 1.1 written. action: scan for banned slop markers (only grep exit 1 counts as clean) and confirm the fail-closed committed/index/worktree/untracked scope against the fork point, comparing NUL-delimited exact paths without renames. command:
  ```bash
  set -euo pipefail
  ADR_FILE=$(cat /home/shared/tmp/user-telemetry-contract/approved-adr-path.txt)
  set +e
  grep -niE '—|leverage|utilize|facilitate|ensure|prior to|seamless|robust|powerful|it is important to note' "$ADR_FILE"
  GREP_RC=$?
  set -e
  if [ "$GREP_RC" -gt 1 ]; then echo "ADR unreadable (grep rc=$GREP_RC)" >&2; exit 1; fi
  if [ "$GREP_RC" -eq 0 ]; then echo "slop markers found" >&2; exit 1; fi
  SCOPE_DIR=/home/shared/tmp/user-telemetry-contract/scope
  mkdir -p "$SCOPE_DIR"
  FORK=$(git merge-base HEAD main)
  git diff "$FORK" HEAD --name-only --no-renames -z > "$SCOPE_DIR/committed"
  git diff --cached --name-only --no-renames -z > "$SCOPE_DIR/index"
  git diff --name-only --no-renames -z > "$SCOPE_DIR/worktree"
  git ls-files --others --exclude-standard -z > "$SCOPE_DIR/untracked"
  python3 - "$ADR_FILE" "$SCOPE_DIR/committed" "$SCOPE_DIR/index" "$SCOPE_DIR/worktree" "$SCOPE_DIR/untracked" <<'PY'
  import pathlib, sys
  adr = sys.argv[1].encode()
  allowed_prefix = b"openspec/changes/user-telemetry-contract/"
  paths = []
  for f in sys.argv[2:]:
      paths += [p for p in pathlib.Path(f).read_bytes().split(b"\x00") if p]
  bad = [p.decode(errors="replace") for p in paths if p != adr and not p.startswith(allowed_prefix)]
  assert not bad, bad
  PY
  ```
  assert: exits 0. expected: passes after Task 1.1.

**Acceptance:**
- The resolved ADR file exists with the five Decision subsections, the citations, the layering/registration/switch statements, the projection-fallback vs literal-validation distinction, the delta-spec grammar citation, and the ADR-0100 mapping.
- `adr-structure-and-citations` and `adr-ste-and-scope` exit 0.
- No existing ADR was renamed and no file outside the allowed scope changed.
- If `0108` was taken on main, no reference edit was made under this bless and the conductor routed a new plan bless.

- [x] 1.1

### Task 1.2: File implementation follow-ups from design.md as bd issues

**Files:**
- none (bd issue tracker and scratch only; no repository files)

**Steps:**
1. Scratch directory is mission-scoped and survives task handoff: `/home/shared/tmp/user-telemetry-contract/bd-followups/`. Use two files: `baseline.txt` (source issues already linked to rc-hf9ah before filing) and `ids.tsv` (tab-separated lines: letter, exact title, issue id). The 2026-12-27 e_opus ruling (`.opencode/fleet/inbox/reference/ruling-eopus-rc-hf9ah-2026-12-27.md`) authorizes filing the implementation follow-ups with `discovered-from:rc-hf9ah` in STAGE 3/4; this supersedes the mission order's no-new-bd-tickets line for these follow-ups only.
2. Restart-safe filing, run from `/home/kenny/dev/rust-camel` with `set -euo pipefail` and `DIR=/home/shared/tmp/user-telemetry-contract/bd-followups`: (a) run `mkdir -p "$DIR"` first. The baseline is trusted only when `$DIR/baseline.done` exists. If `baseline.done` is absent, run the snapshot once into a temp file, validate the JSON list and every `r["id"]` string, move it to `$DIR/baseline.txt`, and only then create `$DIR/baseline.done`: `(cd /home/kenny/dev/rust-camel && bd dep list rc-hf9ah --direction up --type discovered-from --json) | python3 -c 'import json,sys; rows=json.load(sys.stdin); assert isinstance(rows, list) and all(isinstance(r.get("id"), str) for r in rows), rows; print("\n".join(sorted(r["id"] for r in rows)))' > "$DIR/baseline.tmp" && mv "$DIR/baseline.tmp" "$DIR/baseline.txt" && touch "$DIR/baseline.done"`. If the snapshot command fails, abort the task before any `bd create`: do not proceed to (b) without `$DIR/baseline.done`. Never overwrite an existing `baseline.done` pair. (b) For each letter A-F in order: if `ids.tsv` already has a line for that letter, skip it; otherwise load the unlimited issue list `(cd /home/kenny/dev/rust-camel && bd list --json --limit 0)` and validate it is a non-null JSON list before searching; if an open task with the exact title from steps 3-8 exists, fetch it with `bd show ID --json` and validate before reusing (status open, priority 2, issue_type task, dependency rc-hf9ah with type discovered-from); if valid, append its id to `ids.tsv`; if a title match fails validation, stop and report instead of duplicating; otherwise run `(cd /home/kenny/dev/rust-camel && bd create "$TITLE" --description "$DESC" -t task -p 2 --deps discovered-from:rc-hf9ah --json)` and append a tab-separated line of letter, title, and returned id immediately. Never reset `baseline.done`/`baseline.txt`. Do not close any issue. Do not create tickets that combine two follow-ups.
3. Follow-up A, exact title `Follow-up A: route trace DSL block and validation for trace.attributes`: description cites `openspec/changes/user-telemetry-contract/specs/trace-model/spec.md` requirement "Route-level trace attributes enrich the root span" scenarios "Duration key and expression syntax are rejected", "Environment placeholder resolves as trusted configuration", "Invalid attribute keys are rejected at load", and "Malformed attribute shapes fail as shape errors", plus the requirement clauses for block-shape versus semantic error surfaces (`CamelError::RouteError` vs `CamelError::TraceAttribute`), reserved-key precedence over key grammar, and the `trace.name`/`trace.scope`/`trace.events` rejection. Names `RouteDslRoute`/`RouteDefinition` (camel-dsl), the new `TraceAttributeError` plus `CamelError::TraceAttribute` (camel-api), `CamelError::RouteError` for shape errors, the DSL JSON schema and camel-lint copy, and the reserved keys `messaging.system`, `route_id`, `correlation_id`, `step_index`, `duration_ms`, `camel.expression.class`, `camel.expression.position`, `exception.*`.
4. Follow-up B, exact title `Follow-up B: attach route trace.attributes to the root span at close`: description cites the `trace-model` scenarios "Configured attributes appear on the root span at close", "Stopped outcome keeps configured attributes", "Failed pipeline still records configured attributes", "Cancelled or panicking execution ends the span", "Root span name and step spans are unchanged" (assert exported root name `{route_id}` and step names with `trace.attributes` present, plus the `trace.name`/`trace.scope`/`trace.events` load error through `CamelError::RouteError`), "Attributes do not change behaviour", "Excluded route exports no span with attributes", "Sampled parent wins over exclusion with attributes", "Tracing off keeps attributes inert", and the MODIFIED "No duration attribute on spans" scenarios "Step span omits duration_ms" (extend the existing test to assert the `camel_tracer` log field `duration_ms` is still recorded) and "Root span omits duration_ms with route attributes", plus the requirement clauses for write-only non-steering attributes, unchanged creation attributes and capped `correlation_id`, and unchanged sampler creation attributes. Names `TracedPipeline::call` and `finish_span_outcome` in `crates/camel-core/src/lifecycle/adapters/route_compiler.rs` and `SpanEndGuard` in `crates/camel-core/src/shared/observability/adapters/tracer.rs`.
5. Follow-up C, exact title `Follow-up C: lint-metric-labels proves configuration-declared closed sets and the automatic route label`: description cites `openspec/changes/user-telemetry-contract/specs/component-metrics-emission/spec.md` requirement "Label values are closed sets" scenarios "lint rejects raw label value", "literal passes", "enforcement scope", "configuration-declared closed set is proven by fixtures", "exchange-sourced route label fails the lint"; states that the existing `user_metrics` emission sites keep their annotation contract in this follow-up. Names `scripts/xtask/src/lint_metric_labels.rs`, positive and raw-expression negative fixtures, the separate proof of the automatic `route` label from the compiling route id at the context-reference resolution seam, default-deny, and keeping the existing `user_metrics` annotations.
6. Follow-up D, exact title `Follow-up D: later delta removing allow-open-label from the user_metrics emission sites`: description cites `crates/camel-api/src/user_metrics.rs` emission calls and `openspec/specs/user-telemetry-metrics/spec.md` requirement "Lint recognises the metric emission site"; states it is a MODIFIED delta to that requirement and depends on Follow-up C.
7. Follow-up E, exact title `Follow-up E: document route trace.attributes and the Rust extension path`: description cites `docs/src/services/tracing.md`, `docs/src/user-telemetry.md`, and `docs/src/configuration/schema.md` for `trace.attributes`, and the Rust extension author caveats (`--otel`, Prometheus blind spot, OTLP 10 s wait `rc-uob0o`).
8. Follow-up F, exact title `Follow-up F: regression tests for the metrics-configuration instrument scenarios`: description cites `openspec/changes/user-telemetry-contract/specs/metrics-configuration/spec.md` scenarios "profile replaces the default instruments array", "main file replaces an included instruments array", "included instruments array survives without a main override", "caps and value-set rules carry their fields", "metrics on, tracer off", "metrics off, tracer on", and "declared user instruments still record with the switch off"; and `openspec/changes/user-telemetry-contract/specs/component-metrics-emission/spec.md` scenarios "invalid declaration never becomes a closed-set source" (own the full scenario; existing `crates/camel-config/src/config_tests/metrics_instruments_tests.rs` and `crates/camel-api/src/user_metrics_tests.rs` `projection_source_and_values_are_validated` are partial evidence), "exchange selects a declared token or other, never raw text" (10 KB input on a context reference), "inline literal other is legal and an undeclared literal fails" (inline literal `other` emission), and "automatic route label comes from configuration" (hostile `route` header and inline instrument without the automatic label). Also cites the requirement clauses that public file and embedded loaders return `ConfigError::Message` text for invalid instruments and that an unknown `kind` fails at deserialization naming the accepted values. Assertions to add: the profile/main/include array replacements; `CamelConfig::from_file` diagnostics that echo the instrument name and rule for invalid instrument names and invalid label value sets (the existing test covers a counter with buckets only); the gauge deserialization error message asserting it names `counter` and `histogram`; config-level label name grammar and reserved label name assertions (`route`, `le`, `quantile`, `__*`); config-level histogram bucket boundary assertions (non-empty list, finite and positive entries, strictly increasing); exact-field cap assertions `TooManyLabels`/`TooManyValues`/`TooManyBuckets`/`EmptyValueSet`/`EmptyValue`/`DuplicateValue`/`DuplicateLabelName`/`BucketsOnCounter` at `CamelConfig::validate` not already asserted by `crates/camel-config/src/config_tests/metrics_instruments_tests.rs`, including the empty-string member case (`EmptyValue` for a non-empty value set containing `""`); the embedded loader (`CamelConfig::from_toml_value_with_env`) returning `ConfigError::Message` text escaping the instrument and rule; the negative lint assertion that an invalid declaration (empty set, empty member, duplicate value, explicit `other`, duplicate label name) cannot become a recognised lint source, run against Follow-up C's landed positive proof (C must land first); an inline literal `other` label emitted verbatim; a 10 KB exchange value on a context-reference projection mapping to `other`; a hostile `route` header never winning over the automatic `route` label and an inline instrument carrying no automatic `route` label; a Prometheus-on `metrics_on_tracer_off` assertion that built-in metric families export and no spans are created; the `metrics_off_tracer_on` extension with a processor-error exchange, `components = true` for an exercised component, and the ungated built-ins asserted unchanged; and the switch-off user-counter fixture asserting the counter record reaches the recording collector while `camel_exchanges_total`, `camel_exchange_duration_seconds`, and component-operations records stay absent. Names `crates/camel-config/src/config_tests/metrics_instruments_tests.rs`, `crates/camel-api/src/user_metrics_tests.rs`, and `crates/camel-core/src/shared/observability/adapters/tracer_tests.rs`.
9. Wire the blocking edges after all six exist: `C_ID` (letter C), `D_ID` (letter D), `F_ID` (letter F) read from `ids.tsv`. Run `(cd /home/kenny/dev/rust-camel && bd dep "$C_ID" --blocks "$D_ID")` and `(cd /home/kenny/dev/rust-camel && bd dep "$C_ID" --blocks "$F_ID")` (C blocks D and F). Re-running is safe: `bd dep add` on an existing edge is a no-op; if it errors because the edge exists, record that and continue.
10. Create the task-report coverage table from the module-level table below and verify it against the three delta specs. Do not edit any delta spec.

**Coverage matrix (each row has one owner):**

| Spec requirement / scenario | Owner |
| --- | --- |
| trace-model / Route-level trace attributes enrich the root span / Configured attributes appear on the root span at close | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Stopped outcome keeps configured attributes | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Failed pipeline still records configured attributes | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Cancelled or panicking execution ends the span | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Root span name and step spans are unchanged | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Attributes do not change behaviour | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Excluded route exports no span with attributes | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Sampled parent wins over exclusion with attributes | Follow-up B |
| trace-model / Route-level trace attributes enrich the root span / Duration key and expression syntax are rejected | Follow-up A |
| trace-model / Route-level trace attributes enrich the root span / Environment placeholder resolves as trusted configuration | Follow-up A |
| trace-model / Route-level trace attributes enrich the root span / Invalid attribute keys are rejected at load | Follow-up A |
| trace-model / Route-level trace attributes enrich the root span / Malformed attribute shapes fail as shape errors | Follow-up A |
| trace-model / Route-level trace attributes enrich the root span / Tracing off keeps attributes inert | Follow-up B |
| trace-model / No duration attribute on spans / Step span omits duration_ms | Follow-up B |
| trace-model / No duration attribute on spans / Root span omits duration_ms with route attributes | Follow-up B |
| trace-model requirement clauses: block-shape vs semantic error surfaces, reserved-key precedence, `trace.name`/`trace.scope`/`trace.events` rejection | Follow-up A |
| trace-model requirement clauses: write-only non-steering attributes, unchanged creation attributes and capped `correlation_id`, unchanged sampler creation attributes | Follow-up B |
| component-metrics-emission / Label values are closed sets / lint rejects raw label value | Follow-up C |
| component-metrics-emission / Label values are closed sets / literal passes | Follow-up C |
| component-metrics-emission / Label values are closed sets / enforcement scope | Follow-up C |
| component-metrics-emission / Label values are closed sets / configuration-declared closed set is proven by fixtures | Follow-up C |
| component-metrics-emission / Label values are closed sets / exchange-sourced route label fails the lint | Follow-up C |
| component-metrics-emission / Label values are closed sets / invalid declaration never becomes a closed-set source | Follow-up F |
| component-metrics-emission / Label values are closed sets / exchange selects a declared token or other, never raw text | Follow-up F |
| component-metrics-emission / Label values are closed sets / inline literal other is legal and an undeclared literal fails | Follow-up F |
| component-metrics-emission / Label values are closed sets / automatic route label comes from configuration | Follow-up F |
| component-metrics-emission requirement clauses: context declaration failure is `ConfigInstrumentError` at `CamelConfig::validate` / `metrics_instruments` | existing tests `name_must_use_the_app_prefix_and_must_not_carry_a_unit_suffix`, `duplicate_name_is_a_load_error`, `label_set_and_bucket_caps_are_enforced`, `configure_context_rejects_invalid_instruments_before_building_services` in `crates/camel-config/src/config_tests/metrics_instruments_tests.rs` |
| component-metrics-emission requirement clause: public file loader returns `ConfigError::Message` text | Follow-up F |
| component-metrics-emission requirement clause: public embedded loader returns `ConfigError::Message` text | Follow-up F |
| component-metrics-emission requirement clause: inline route-load validation (`DuplicateValue`, `ValueNotInDeclaredSet`, kind mismatch) | existing tests `projection_source_and_values_are_validated`, `literal_outside_the_declared_set_is_a_load_error`, and `redeclaration_with_a_different_kind_is_a_load_error` in `crates/camel-api/src/user_metrics_tests.rs` |
| metrics-configuration / The metrics table declares user instruments / counter and histogram declarations load | existing tests `metrics_instruments_table_loads`, `config_instrument_declares_a_counter_with_a_closed_set`, `config_instrument_declares_a_histogram_with_buckets` in `crates/camel-config/src/config_tests/metrics_instruments_tests.rs` |
| metrics-configuration / The metrics table declares user instruments / invalid instrument names are rejected at load | Follow-up F |
| metrics-configuration / The metrics table declares user instruments / gauge kind is not expressible | Follow-up F |
| metrics-configuration / The metrics table declares user instruments / caps and value-set rules carry their fields | Follow-up F |
| metrics-configuration / The metrics table declares user instruments / profile replaces the default instruments array | Follow-up F |
| metrics-configuration / The metrics table declares user instruments / main file replaces an included instruments array | Follow-up F |
| metrics-configuration / The metrics table declares user instruments / included instruments array survives without a main override | Follow-up F |
| metrics-configuration requirement clause: label name grammar and reserved label names (`route`, `le`, `quantile`, `__*`) at config load | Follow-up F |
| metrics-configuration requirement clause: histogram bucket boundary rules at config load (non-empty, positive, finite, strictly increasing) | Follow-up F |
| metrics-configuration requirement clause: resolved declarations register before routes are added | existing tests `configure_context_declares_instruments_into_the_handle` and `configure_context_rejects_invalid_instruments_before_building_services` in `crates/camel-config/src/config_tests/metrics_instruments_tests.rs` |
| metrics-configuration / Metrics enablement independent of tracing / metrics on, tracer off | Follow-up F |
| metrics-configuration / Metrics enablement independent of tracing / metrics off, tracer on | Follow-up F |
| metrics-configuration / Metrics enablement independent of tracing / declared user instruments still record with the switch off | Follow-up F |
| metrics-configuration / Metrics enablement independent of tracing / requirement clauses: levers govern only the three gated families, errors never gated, ungated built-ins unchanged | Follow-up F |

**Tests:**
- `bd-followups-linked`: setup: baseline in `/home/shared/tmp/user-telemetry-contract/bd-followups/baseline.txt`, six tickets recorded in `/home/shared/tmp/user-telemetry-contract/bd-followups/ids.tsv` with letters A-F. action: parse ids.tsv, each ticket's JSON, and the after-minus-before source-issue set. command:
  ```bash
  python3 - <<'PY'
  import json, pathlib, subprocess
  BASE_DIR = pathlib.Path("/home/shared/tmp/user-telemetry-contract/bd-followups")
  ROOT = "/home/kenny/dev/rust-camel"
  def bd(*args):
      out = subprocess.run(["bd", *args], cwd=ROOT, check=True, capture_output=True, text=True)
      return json.loads(out.stdout)
  assert BASE_DIR.joinpath("baseline.done").is_file(), "baseline was not validated/published"
  rows = [line.split("\t") for line in BASE_DIR.joinpath("ids.tsv").read_text().splitlines() if line.strip()]
  letters = [r[0] for r in rows]
  assert letters == ["A", "B", "C", "D", "E", "F"], letters
  ids = [r[2] for r in rows]
  assert len(set(ids)) == 6, ids
  for i in ids:
      d = bd("show", i, "--json")[0]
      assert d["status"] == "open", d["id"]
      assert d["priority"] == 2, d["id"]
      assert d["issue_type"] == "task", d["id"]
      assert any(x["id"] == "rc-hf9ah" and x.get("dependency_type") == "discovered-from" for x in d["dependencies"]), d["id"]
  up = bd("dep", "list", "rc-hf9ah", "--direction", "up", "--type", "discovered-from", "--json")
  after = {r["id"] for r in up}
  before = set(BASE_DIR.joinpath("baseline.txt").read_text().split())
  assert after - before == set(ids), (sorted(after - before), sorted(ids))
  assert before <= after, sorted(before - after)
  print("ok")
  PY
  ```
  assert: exits 0 with six distinct open p2 task tickets, each `discovered-from:rc-hf9ah`, and exactly six new source issues linked to rc-hf9ah. expected: fails before Task 1.2, passes after.
- `bd-followup-blocking-edges`: setup: ids A-F recorded and the blocking edges wired in Step 9. action: check C blocks D and C blocks F via `bd dep list --type blocks`. command:
  ```bash
  python3 - <<'PY'
  import json, pathlib, subprocess
  BASE_DIR = pathlib.Path("/home/shared/tmp/user-telemetry-contract/bd-followups")
  ids = {row.split("\t")[0]: row.split("\t")[2] for row in BASE_DIR.joinpath("ids.tsv").read_text().splitlines() if row.strip()}
  c_id, d_id, f_id = ids["C"], ids["D"], ids["F"]
  def blocks(target):
      out = subprocess.run(["bd", "dep", "list", target, "--type", "blocks", "--json"], cwd="/home/kenny/dev/rust-camel", check=True, capture_output=True, text=True)
      return {rec["id"] for rec in json.loads(out.stdout)}
  assert c_id in blocks(d_id), (c_id, blocks(d_id))
  assert c_id in blocks(f_id), (c_id, blocks(f_id))
  print("ok")
  PY
  ```
  assert: exits 0. expected: fails before Task 1.2, passes after.
- `bd-parents-stay-open`: setup: Task 1.2 complete. action: parse parent JSON status and stop on the first failure; rc-hf9ah must still be in progress. command:
  ```bash
  python3 - <<'PY'
  import json, subprocess
  def show(i):
      out = subprocess.run(["bd", "show", i, "--json"], cwd="/home/kenny/dev/rust-camel", check=True, capture_output=True, text=True)
      return json.loads(out.stdout)[0]
  p = show("rc-hf9ah")
  assert p["status"] == "in_progress", p["status"]
  e = show("rc-e6324")
  assert e["status"] != "closed", e["status"]
  print("ok")
  PY
  ```
  assert: exits 0. expected: passes after Task 1.2.

**Acceptance:**
- Six open bd task issues (p2) exist, each with `discovered-from:rc-hf9ah`; C blocks both D and F.
- The coverage matrix assigns every delta requirement clause and scenario to one owner (follow-up, or a named existing test).
- rc-hf9ah remains in_progress, rc-e6324 remains not closed, and no source issue other than A-F was newly linked to rc-hf9ah.
- `baseline.txt` and `ids.tsv` persist in the mission scratch dir; re-running the steps creates no duplicate tickets and loses no ids.

- [x] 1.2

### Task 1.3: Run documentation gates and diff-scope verification

**Files:**
- none (verification only). Repairs are limited to wording inside the resolved ADR file (`docs/adr/NNNN-user-defined-telemetry.md`). Never edit `proposal.md`, `design.md`, or the three delta specs in this task: a normative change or any other artifact defect is reported as `blocked: spec-reopen` (or a re-bless) instead of edited.

**Steps:**
1. From the worktree run `openspec validate user-telemetry-contract --type change --json` and confirm `"valid": true` and zero issues.
2. Run `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, and `cargo xtask lint-metric-labels`; all must exit 0.
3. Run `(cd docs && mdbook test)`; it must exit 0. If mdbook is absent from the shell, fail loudly and report the missing tool; do not skip silently.
4. Run `bash scripts/gates-local.sh` in the foreground (or as a transient `systemd-run --user --unit=gates-user-telemetry-contract --collect ...` unit polled in the same turn; never detached). It must exit 0. The script runs the full registry regardless of Rust changes and reports pass, fail, or skip per gate; record its actual per-gate results in the task report. Separately state that no workspace crate is touched, so no component lane is required.
5. Verify the diff scope with the fail-closed four-surface check (committed vs fork point, index, working tree, untracked; NUL-delimited exact paths, `--no-renames`), and use the approved ADR path from `/home/shared/tmp/user-telemetry-contract/approved-adr-path.txt`: require that approved path to be the only `docs/adr/NNNN-user-defined-telemetry.md` path in the branch surfaces and to exist on disk, check that `main` still has no ADR with that number (if `main` took it, stop before park and report to the conductor), and confirm only that ADR path and `openspec/changes/user-telemetry-contract/**` appear.

**Tests:**
- `openspec-change-valid`: setup: all tasks applied. action: validate the change. command: `openspec validate user-telemetry-contract --type change --json`. assert: exits 0 with `"valid": true` and `"failed": 0`. expected: passes before and after.
- `doc-lints-and-mdbook`: setup: all tasks applied from the worktree root. action: run the documentation linters and mdbook test. command: `cargo xtask lint-doc-links && cargo xtask lint-context-citations && cargo xtask lint-metric-labels && (cd docs && mdbook test)`. assert: exits 0. expected: passes after Task 1.1.
- `diff-scope`: setup: all tasks applied. action: one fail-closed four-surface check with exact NUL-delimited paths and the resolved ADR path carried from the branch diff; stop if main took the resolved number. command:
  ```bash
  set -euo pipefail
  SCOPE_DIR=/home/shared/tmp/user-telemetry-contract/scope
  mkdir -p "$SCOPE_DIR"
  APPROVED=$(cat /home/shared/tmp/user-telemetry-contract/approved-adr-path.txt)
  FORK=$(git merge-base HEAD main)
  git diff "$FORK" HEAD --name-only --no-renames -z > "$SCOPE_DIR/committed"
  git diff --cached --name-only --no-renames -z > "$SCOPE_DIR/index"
  git diff --name-only --no-renames -z > "$SCOPE_DIR/worktree"
  git ls-files --others --exclude-standard -z > "$SCOPE_DIR/untracked"
  python3 - "$APPROVED" "$SCOPE_DIR/committed" "$SCOPE_DIR/index" "$SCOPE_DIR/worktree" "$SCOPE_DIR/untracked" <<'PY'
  import pathlib, re, subprocess, sys
  allowed_prefix = b"openspec/changes/user-telemetry-contract/"
  adr_re = re.compile(rb"^docs/adr/(\d{4})-user-defined-telemetry\.md$")
  adr = sys.argv[1].encode()
  paths = []
  for f in sys.argv[2:]:
      paths += [p for p in pathlib.Path(f).read_bytes().split(b"\x00") if p]
  adrs = sorted({p for p in paths if adr_re.match(p)})
  assert adrs == [adr], (adrs, adr)
  assert adr in paths, adr
  assert pathlib.Path(adr.decode()).is_file(), "approved ADR file missing at park"
  num = adr_re.match(adr).group(1).decode()
  main_files = subprocess.run(
      ["git", "-C", "/home/kenny/dev/rust-camel", "ls-tree", "--name-only", "main:docs/adr/"],
      check=True, capture_output=True, text=True).stdout.splitlines()
  assert not any(f.startswith(num + "-") for f in main_files), f"main took ADR {num}"
  bad = [p.decode(errors="replace") for p in paths if p != adr and not p.startswith(allowed_prefix)]
  assert not bad, bad
  print("ok", adr.decode())
  PY
  ```
  assert: exits 0. expected: passes after Task 1.1.
- `gates-local-green`: setup: all tasks applied. action: run the local gate sweep and read its exit code and per-gate report. command: `bash scripts/gates-local.sh`. assert: exits 0; the report lists actual pass/fail/skip per gate; no changed-crate lane is required because no Rust or manifest file changed. expected: passes after Task 1.1.

**Acceptance:**
- `openspec validate`, the three doc lints, `mdbook test`, and `bash scripts/gates-local.sh` all exit 0, with the gate sweep's actual per-gate results recorded.
- The four-surface scope check exits 0: only the resolved ADR and the change directory changed, the approved ADR file exists at park, and main has not taken the resolved ADR number.
- No frozen delta spec or companion artifact was edited in this task.

- [x] 1.3
