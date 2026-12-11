# Proposal: test-camel-toml-beans

## Why

`camel test` scenario mode cannot execute routes whose beans are declared in
`Camel.toml` as WASM plugins (bd **rc-apjnd**, telephony report): the FULL boot
(`camel-integration-test::boot_scenario`) passes `None` as the beans registry
to `configure_context_with_beans` and never consults `config.beans`, so every
`bean:` step that only `Camel.toml` declares fails at route-add with
`Bean not found: <name>` — while `camel run` boots the same project fine
because `run.rs` registers the `[beans.*]` WASM plugins between context
creation and route loading. The wiring that fixes `camel run` exists in
exactly one place (inline in `crates/camel-cli/src/commands/run.rs`); the
test tier has no access to it.

## What Changes

- Extract the `run.rs` WASM-bean loading block into a shared helper in
  **camel-bundles** (`bean_boot` module): plugin-name charset validation,
  `plugins_dir` validation (validator moved from camel-cli), canonical
  path-escape rejection, and the CWD/project-root trust model stay intact.
  `camel run` calls the helper and behaves byte-identically (same messages,
  same exit code) with one documented exception: the poisoned-registry-lock
  panic (exit 101) becomes a named error with the same message and exit 1.
- The FULL test boot (`boot_scenario`) builds the beans registry, passes it
  to `configure_context_with_beans`, and loads the document's nearest
  `Camel.toml` `[beans.*]` WASM plugins before route discovery. LEAN keeps
  refusing user beans (spec pin verbatim) and gains a pointed error when a
  route needs a bean that only `Camel.toml` declares.
- Loud feature gate: a build without the `wasm` feature booting a document
  whose `Camel.toml` declares beans fails closed naming the feature and the
  bean — never a silent `Bean not found` from the route compiler.
- Tier derivation: a scenario document whose route source invokes a bean
  derives the FULL boot even when every wired endpoint is `fake:` (the smoke
  path cannot exercise beans; silent non-coverage is the bug class here).
- Collision rule: LEAN stub beans and `Camel.toml` beans never share a
  registry (disjoint by tier construction); a LEAN stub with the same name as
  a `Camel.toml` bean wins by isolation — proven by test, no silent wasm load.
- New integration tests (feature-gated `wasm` + `integration-http`) using the
  checked-in `examples/wasm-bean-example/fixtures/text_utils.wasm` fixture.
- Spec delta in `mock-testkit`: one ADDED requirement; the LEAN
  "SHALL NOT load user beans" sentence stays verbatim.

Explicitly excluded: changing `camel run` behavior (including its no-wasm
`Bean not found` path — tracked separately as bd rc-gx691), stub-bean
semantics, tier policy for documents that do not touch beans, wasm guest
builds in tests.

## Acceptance criteria

- FULL scenario document + `Camel.toml` `[default.beans.*]` plugin resolves
  and runs the `bean:` step (red today with `Bean not found`, green after).
- LEAN document with the same `Camel.toml` still refuses user beans, with a
  pointed error naming the bean and the tier policy.
- `camel run` output and exit codes for bean failures are byte-identical
  (exception: poisoned-lock panic becomes exit 1, same message).
- No-wasm build booting a bean-declaring document fails loudly naming the
  feature and the bean; a no-full-boot build reports `infra-unavailable`
  for a bean-invoking document.
- Gates: camel-cli lane, explicit `--features wasm` test run, explicit
  no-wasm lane `cargo test -p camel-cli --no-default-features --features
  integration-http,itest-e2e --test test_camel_toml_beans` (runs the
  `#[cfg(not(feature = "wasm"))]` loud-rejection test), slim lane
  `cargo test -p camel-cli --no-default-features --features flavor-slim
  --test test_camel_toml_beans` (runs the no-full-boot
  `infra-unavailable` test), clippy `--features wasm`, workspace `--lib`,
  `gates-local.sh`, openspec validate, and the regenerated
  `default-deptree.txt` golden test. Each lane's evidence records the test
  names that ran, not just exit 0.

## Risk budget

Low: the extracted block moves verbatim with its validations; `boot_scenario`
changes are additive behind existing feature gates. Out of bounds: weakening
LEAN, growing the lean component set (ADR-0064), touching `.opencode/*`,
`.github/*`, `flake.nix`, or ADRs.

Affected crates: `camel-bundles`, `camel-cli`, `camel-integration-test`.
Bd: **rc-apjnd**.
