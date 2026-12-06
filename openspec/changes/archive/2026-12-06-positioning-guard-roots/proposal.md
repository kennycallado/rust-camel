# Proposal: positioning-guard-roots

## Why

The repo-wide positioning guard `crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs`
(mission 675, bd rc-y7wug, ADR-0046) walks only `crates/` and `docs/src/`.
bd rc-0m11p documents the blind surfaces: `examples/**`, `docs/adr/**`
(injected into the book by `scripts/mdbook-adrs.py`), `site/**`, `fuzz/**`,
and root `*.md`. A claim literal that lands in any of them renders on a
public surface (crates.io READMEs, the mdbook site, the ADR book) and
contradicts ADR-0046 without the guard noticing.

Probe on this branch (2026-12-06, base 5ce27a979): zero hits across all four
directories and all root `*.md` files. The extension lands green; the change
adds the coverage so it stays green.

## What Changes

- Extend the walk roots to `examples`, `docs/adr`, `site`, `fuzz`.
- Scan repo-root `*.md` files (including `README.md` — see design.md for the
  exemption analysis; the order's fallback rule applies because no other guard
  covers README and no documented exemption exists).
- Keep the walk fail-closed (traversal/read errors panic) and the prune list
  at `target`/`.git` — no widening is needed (probe found no `site/node_modules`,
  no `fuzz/target`, no `examples/**/target`; the name-based `target` prune
  already covers future build dirs at any depth).
- Add a non-vacuity test: a tempdir fixture tree with a planted hit under each
  new root shape asserts the walker reports it; a control tree with no hits
  asserts an empty result.
- Do NOT change the needle set, the allowlist entries, or the assertion
  message contract.

Affected crates: `camel-cli` (one test file only, no `src/` changes).
Bd: rc-0m11p.

## Acceptance criteria

- `cargo test -p camel-cli --test no_module_doc_claims_apache_camel` green,
  with the new non-vacuity test present and demonstrated red-first.
- Probe-verified zero hits on the extended roots (recorded in design.md).
- `cargo clippy -p camel-cli --all-targets -- -D warnings`, `cargo fmt --check --all`,
  and `bash scripts/gates-local.sh` exit 0.
- `openspec validate positioning-guard-roots --type change --json` clean.

## Risk budget

Test-only change under `skip_specs: true` (a guard's coverage root is tooling;
the durable contract is ADR-0046 plus this test). Risk: a widened walk recursing
into a build directory and slowing the test — mitigated by the existing
`target` prune and the probe-measured 544 files (~3.9 MB) across the new roots.
Out of bounds: allowlisting any source file, narrowing a root to dodge a hit,
weakening the assertion message.
