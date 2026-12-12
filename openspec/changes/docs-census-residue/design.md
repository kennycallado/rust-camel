# Design: docs-census-residue

## Item 1 — log-policy census (rc-n5d4l)

### The marker definition (read first, not invented)

The CONTEXT files define the census unit themselves:

- `crates/camel-cli/CONTEXT.md`: "each call site carries a `// log-policy: system-broken` annotation. Sites are cited by enclosing symbol. Line numbers are current-HEAD positions and are secondary to the symbol."
- `crates/camel-dsl/CONTEXT.md`: "every call site carries a `// log-policy: system-broken` annotation."
- `crates/camel-processor/CONTEXT.md` (mission 711 precedent): "The table is the full census of `// log-policy:` markers in `crates/camel-processor/src/` (`grep -rn "log-policy:" crates/camel-processor/src/`, 28 hits, bd `rc-zmj25`)."

Census command per crate is the grep above (the command bd `rc-n5d4l` prescribes). A "hit" is a marker line; a "site" is a hit that annotates a log call. Doc-comment mentions of the convention (`//!`/`///` lines) are counted in the raw hits but are not sites.

### camel-cli census

```
$ grep -rn "log-policy:" crates/camel-cli/src/
crates/camel-cli/src/commands/bench_instrument.rs:207:                // log-policy: system-broken
crates/camel-cli/src/commands/bench_instrument.rs:222:            // log-policy: system-broken
crates/camel-cli/src/commands/bench_instrument.rs:265:                // log-policy: system-broken
crates/camel-cli/src/commands/bench_instrument.rs:294:                    // log-policy: system-broken
crates/camel-cli/src/commands/bench_instrument.rs:378:        // log-policy: system-broken
crates/camel-cli/src/commands/bench_instrument.rs:394:        // log-policy: system-broken
crates/camel-cli/src/commands/errors.rs:8://! `error!` with `// log-policy: system-broken` annotation. The annotation
crates/camel-cli/src/commands/errors.rs:16:/// preceded by `// log-policy: system-broken`. This helper exists to
crates/camel-cli/src/commands/job/mod.rs:1476:            // log-policy: system-broken
crates/camel-cli/src/commands/job/mod.rs:1562:                // log-policy: system-broken
crates/camel-cli/src/commands/job/mod.rs:1719:            // log-policy: system-broken
crates/camel-cli/src/commands/job/mod.rs:1807:            // log-policy: system-broken
crates/camel-cli/src/commands/job/mod.rs:1815:        // log-policy: system-broken
crates/camel-cli/src/commands/run.rs:5://! file watcher, and shutdown. Each site carries a `// log-policy: …`
crates/camel-cli/src/commands/run.rs:264:            // log-policy: system-broken
crates/camel-cli/src/commands/run.rs:502:        // log-policy: system-broken
crates/camel-cli/src/commands/run.rs:575:                // log-policy: system-broken
crates/camel-cli/src/commands/run.rs:754:                    // log-policy: system-broken
crates/camel-cli/src/commands/run.rs:759:                                // log-policy: system-broken
crates/camel-cli/src/commands/run.rs:769:                                // log-policy: system-broken
crates/camel-cli/src/commands/run.rs:781:                    // log-policy: system-broken
crates/camel-cli/src/commands/test/scenario.rs:840:            // log-policy: system-broken
```

22 hits = **19 sites** + **3 doc-comment mentions** (`errors.rs:8`, `errors.rs:16`, `run.rs:5`). Every one of the 19 sites carries the explicit class `system-broken`, and every one annotates a `tracing::error!` call (verified per site; taxonomy letter **(d)** CLI/bootstrap/shutdown per ADR-0012 l.19). No ambiguous classification → no `unclassified` rows, no `rc-f62hz`-style follow-up needed for these sites.

Site → table-row mapping (Symbol column verified against source; Rule B of `lint-context-citations` validates backtick `fn` symbols via syn):

| Site (file:line) | Enclosing symbol | Log call | Old table row | Action |
|---|---|---|---|---|
| bench_instrument.rs:207 | `fn maybe_instrument_routes` | error! sentinel Log steps, BENCH_LATENCY_FILE unset | — | **new row** |
| bench_instrument.rs:222 | `fn maybe_instrument_routes` | error! cannot open BENCH_LATENCY_FILE | :99 (drifted) | update line |
| bench_instrument.rs:265 | `fn pair_wrap_defs` | error! sentinel without BENCH_LATENCY_MODE=route | — | **new row** |
| bench_instrument.rs:294 | `fn route_anchor_defs` | error! non-timer route carries sentinels | — | **new row** |
| bench_instrument.rs:378 | `fn inject_sentinel_anchored` | error! nested sentinel Log steps | — | **new row** |
| bench_instrument.rs:394 | `fn inject_sentinel_anchored` | error! invalid sentinel layout | — | **new row** |
| job/mod.rs:1476 | `async fn execute_job` | error! component cascade boot failed | :450 (drifted) | update line |
| job/mod.rs:1562 | `async fn execute_job` | error! job send apparatus failure | :639 (drifted) | update line |
| job/mod.rs:1719 | `async fn setup_booted_job` | error! failed to load job routes | :462 (drifted) | update line |
| job/mod.rs:1807 | `async fn setup_booted_job` | error! failed to add route | :558 (drifted) | update line |
| job/mod.rs:1815 | `async fn setup_booted_job` | error! CamelContext start failed | :578 (drifted) | update line |
| run.rs:264 | `async fn add_routes_fail_closed` | error! failed to add route | :367 (drifted; fn renamed) | update |
| run.rs:502 | `async fn drive_lifecycle` | error! CamelContext start failed | :415 (drifted; fn renamed) | update |
| run.rs:575 | `async fn drive_lifecycle` | error! file watcher failed | :469 (drifted; fn renamed) | update |
| run.rs:754 | `pub async fn run` | error! discovery: template materialization failed | :402 (header site) | update |
| run.rs:759 | `pub async fn run` | error! discovery detail (path/template/route) | — (was prose-merged) | **new row** |
| run.rs:769 | `pub async fn run` | error! discovery detail (path/template/error) | — (was prose-merged) | **new row** |
| run.rs:781 | `pub async fn run` | error! failed to discover routes | :402 (generic site) | update |
| test/scenario.rs:840 | `async fn run_scenario_full_boot` | error! scenario boot shutdown failed | — | **new row** |

Two structural corrections beyond line drift:

- **Drop the old `run.rs:513` BootHandle-teardown row.** No marker in the census; `grep -rn 'teardown\|BootHandle' crates/camel-cli/src/` finds no log site in `run.rs` — the shutdown errors the row described live in `camel-bundles` (`BootHandle::shutdown_with_deadline`), where the ADR-0069 boot-cascade move put them. The census is the authority: a site that no longer exists in the crate is not a row.
- **Drop the five cross-listed `camel-bundles` rows** (`crates/camel-bundles/src/lib.rs:306/329/103/111/123`). They are not `camel-cli` census hits (they cite another crate's source) and their anchors are stale against the `camel-bundles` census (markers now at lib.rs:146/155/170/188/447/460/494/…). Bundles is out of scope ("stop at these two"); the historical intro sentence pointing at `crates/camel-bundles/CONTEXT.md` stays, and the staleness goes to the follow-up bd.

Intro paragraph: count corrected to 19 sites / 22 hits (3 doc mentions), census command recorded (mission-711 preamble style), taxonomy paragraph unchanged (still true), "five former `camel run` sites moved" sentence reworded only where it claimed the table itself lists the bundles rows.

### camel-dsl census

```
$ grep -rn "log-policy:" crates/camel-dsl/src/
crates/camel-dsl/src/yaml.rs:193:            // log-policy: system-broken
crates/camel-dsl/src/yaml.rs:211:        // log-policy: system-broken
crates/camel-dsl/src/yaml.rs:2779:        // log-policy: system-broken
crates/camel-dsl/src/yaml.rs:2925:        // log-policy: system-broken
crates/camel-dsl/src/yaml.rs:2961:                    // log-policy: system-broken
```

5 hits = 5 sites, all `error!`, all class `system-broken`, all in `yaml.rs`. Table keeps its existing `File | Line | Category | Annotation` format:

| Site | Enclosing symbol | Old row | Action |
|---|---|---|---|
| yaml.rs:193 | `fn parse_yaml_to_declarative_inner` — YAML parse failure | ~101 (drifted) | update line |
| yaml.rs:211 | `fn extract_rest_blocks` — YAML parse failure | ~138 (drifted) | update line |
| yaml.rs:2779 | `fn load_from_file_with_env` — routes file load failure | ~1787 `load_from_file` (now delegates to load_from_file_with_env) | update |
| yaml.rs:2925 | `fn extract_rest_blocks_from_file_with_env` — routes file load failure | — | **new row** |
| yaml.rs:2961 | `fn extract_rest_blocks_from_file_with_env` — JSON parse failure | — | **new row** |

Intro count corrected three → five; the trailing note changes only its "illustrative" premise (numbers are now census positions; the durable-marker sentence and re-verify command stay).

### Census does not stop inside the two crates, but the change does

Verifying the cross-listed anchors surfaced `camel-bundles` markers (seven marker lines in lib.rs, no CONTEXT table — only a prose mention at `crates/camel-bundles/CONTEXT.md:161`), on top of the ~25-crate no-table gap already recorded in `rc-n5d4l`. Per the order ("If the census reaches further crates, stop at these two and file a follow-up"): **one** follow-up bd, `discovered-from: rc-n5d4l`, covering the bundles anchors staleness + the wider no-table census. No other crate's docs are touched.

## Item 2 — ADR-0093 TLS provider prose (rc-v7idy)

Landed evidence: `rc-2bofp` closed 2026-12-10, landed as `1f7bf14c9` ("feat(tls): install aws-lc-rs through one provider seam on native"; eleven ring surfaces flipped incl. `lettre`; 55 call sites moved onto the seam). ADR-0106 Decision 6 prescribes the replacements: "IMAP TLS uses rustls with the ring provider" → "IMAP TLS uses the process provider from the shared seam"; "`camel-cli` installs ring as the default at startup" → "`camel-cli` installs aws-lc-rs through the seam"; "IMAP and SMTP then use the same provider." Canonical spec `openspec/specs/mail-component/spec.md` ll.131-136 records the landed posture (seam provider = installed process default, else rustls aws-lc-rs default; SMTP resolves via lettre's provider selection honoring an installed process default). Verified source facts: `camel-cli/src/main.rs:170` calls `camel_component_api::tls_provider::install_process_default()`; `camel-mail/src/tls.rs:45-46` builds `ClientConfig::builder_with_provider(camel_component_api::tls_provider::crypto_provider())`; `crates/components/camel-mail/Cargo.toml` has no direct rustls/lettre feature entries (workspace deps only).

Line verdicts (edit only what the landing made false):

| ADR-0093 line | Current text (gist) | Verdict | Action |
|---|---|---|---|
| l.47 blockquote | superseded-in-part-by-ADR-0106 pointer | true | leave |
| l.49 | "IMAP TLS uses rustls with the ring provider" | **false** (Decision 6) | → "IMAP TLS uses the process provider from the shared seam" |
| l.49 | "SMTP (lettre) uses the process-default rustls provider and falls back to ring" | **false** (no `lettre/ring` feature post-flip; fallback target is now the aws-lc-rs feature default) | rewrite to the seam posture |
| ll.49-50 | "The component adds no aws-lc dependency edge" | **false in the original TLS dependency sense** (`1f7bf14c9` switched the inherited `lettre` and `tokio-rustls` provider features from ring to aws-lc-rs; the component still has no direct `aws-lc-rs` dependency) | → "The component uses aws-lc-rs through the workspace TLS dependencies." |
| ll.52-55 | lettre 0.11 no provider injection point (`build_rustls` reads `CryptoProvider::get_default()`) | still true: `lettre` 0.11.25 at landing and 0.11.26 at HEAD expose no provider or config injection point; `build_rustls` reads the installed default through `rustls_crypto::crypto_provider()`. | **leave**, reason recorded here and in the park |
| ll.55-56 | "The SMTP side therefore uses the process default provider and falls back to ring. `camel-cli` installs ring as the default at startup." | **false** (Decision 6: installs aws-lc-rs through the seam) | rewrite |
| l.57 | "A process that installs aws-lc as the default (for example through camel-grpc) can make the SMTP provider differ." | **false** (Decision 3: libraries never install; only binaries install through the seam — camel-grpc cannot install a process default anymore) | drop, replaced by the same-provider sentence |
| l.58 | "The IMAP side builds its own ring-only configuration and is not affected." | **false** (mail `tls.rs` builds through the seam provider) | rewrite |
| ll.59-60 | "The process-level fix is tracked in bd rc-2bofp." | **false** (landed) | → records the landing (date, bd, commit) |
| l.289 list item | "Under a non-ring process default provider, SMTP TLS follows that provider until bd rc-2bofp lands." | premise still true (the seam honors an installed process default); the "until rc-2bofp lands" tail is **false** | keep the behavior statement, drop the stale tail, cite the seam |
| Status line | amendments list | true (l.47 already records the supersede) | leave |

No decision text is reworded, re-opened, or added — STARTTLS/implicit-TLS/`allowCleartext`/`caFile` posture and header-class decisions are untouched (Decision 6 explicitly leaves them unchanged).

## Delivery

Single phase, two work items + one bd follow-up, executed by `@workers/w_fast` dispatches; reviewer `@reviewers/r_glm`; blessings `@experts/e_gpt` (fallback `@experts/e_glm`, per mission order). Gates per the order's list; no workspace build, no `gates-local.sh` (cannot move code).

Non-goals: no source/test/manifest/lockfile edits; no ADR-0106 edits; no archive/merge/push; bd closure is the master conductor's, not this session's.
