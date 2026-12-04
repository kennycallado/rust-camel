# Design: cli-positioning

bd: rc-72m5g. ADR-0046 + epic rc-ca8z define the positioning this change
enforces in shipped metadata: rust-camel is a distinct cloud-native runtime
with EIP vocabulary compatibility only; Apache Camel is design inspiration,
not an affiliation.

## Decisions

### D1 — Replacement strings (fixed, from the mission order)

- `camel-cli` description and `about`: `Command-line interface for the
  rust-camel runtime`
- `camel-platform-kubernetes` description: `Kubernetes platform integration
  for rust-camel`
- Root README disclaimer (one sentence, near the intro, not a legal essay):
  `rust-camel is an independent project; Apache Camel is a trademark of the
  Apache Software Foundation, and this project is not affiliated with or
  endorsed by the ASF.`
- `crates/camel-cli/README.md:3` becomes `Command-line interface for the
  rust-camel runtime.` (the tagline keeps its period).
- The root README line lands as one paragraph, no heading, between the
  status blockquote and the `---` that closes the intro.

No official/unofficial label in either direction; non-affiliation is stated
once, factually. `grep -ci official README.md` stays 0 (today 0). Reviewers
refuse overclaims.

### D2 — README `camel new` excerpt: regenerate, never hand-edit

The duplicated tagline at `crates/camel-cli/README.md:39` sits inside a
hand-maintained help excerpt. The drift (a tagline the binary never prints,
an invented `camel new <NAME>` header, missing `-h/--help` rows) is already
recorded in `docs/audits/modules/camel-cli-quality-2026-08-05.md:97` —
local, unversioned audit evidence (gitignored; absent in CI).

Rule: after the `about` fix builds, run the real binary and paste its
verbatim `camel new --help` output into the fenced block, replacing the
stale excerpt entirely. The capturing invocation uses the same feature
profile as the declared camel-cli lane:
`cargo run -p camel-cli --no-default-features --features flavor-regular,exec -- new --help`.

The regenerated excerpt carries no tagline at all: `camel new --help` prints
only the subcommand's own about, so its output is identical before and after
the top-level `about` fix (pre-change capture in probe-help-output.md).

### D3 — Regression test design (rule-based, executes the binary)

File: `crates/camel-cli/tests/help_positioning_test.rs` (new; the crate has
no existing README/help-consistency test — probe: grep over
`crates/camel-cli/tests/` finds none).

Test `help_and_metadata_do_not_claim_apache_camel`:

Setup: none. Action:
`std::process::Command::new(env!("CARGO_BIN_EXE_camel")).arg("--help").output().expect("camel --help must spawn")`.

Assertions, in this order; each `assert!` prints the offending text:

1. `output.status.success()` (print stderr on failure)
2. `String::from_utf8_lossy(&output.stdout)` contains `rust-camel`
3. the same stdout does not contain `Apache Camel in Rust`
4. `env!("CARGO_PKG_DESCRIPTION")` contains `rust-camel`
5. `env!("CARGO_PKG_DESCRIPTION")` does not contain `Apache Camel`

Assertions 4–5 govern a one-line identity string, where any "Apache Camel"
mention reads as affiliation; assertion 3 is narrower because top-level help
also lists subcommand docs, which may legitimately use compatibility
vocabulary (ADR-0046).

Red-before run for one target:

```
cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test help_positioning_test
```

Red-before property: on unmodified `main`, assertions 2–5 fail (the old
about string is in `--help`; the old description has no `rust-camel`) — the
test is red by construction. Mission captures both states as evidence
(probe-help-output.md).

Probe (grep sweep, design-time): no golden files, doc tests, scripts, or
other tests pin the old strings; the only in-repo occurrences are the five
in-scope sites, the three out-of-scope crates noted below, and this change's
own artifacts. No hidden coupling.

### D4 — Out-of-scope occurrences (explicit)

The same claim survives in `camel-dataformat-protobuf/src/lib.rs:1`,
`camel-language-js/src/lib.rs:1`, and
`camel-platform-kubernetes/{README.md:3,README.md:7,src/lib.rs:1}`. The
mission order fixes six edits, no more; the kubernetes edit is Cargo.toml:7
only. Tracked as bd `rc-e7ev1` (bug, p2, discovered-from rc-72m5g), which
also records the stale Usage block at `crates/camel-cli/README.md:13-27`
(real command tree: 11 subcommands plus `help`, and `-h/-V`). This change
does not touch them; until rc-e7ev1 lands, the kubernetes crate's manifest
description and its README disagree — accepted for this slice.

### D5 — Verification of the non-test criteria

- k8s description: `git grep -n 'Apache Camel' --
  crates/platforms/camel-platform-kubernetes/Cargo.toml` prints nothing.
- excerpt byte-identity (exit 1 on the current tree; must be 0 after):

```
diff <(camel new --help) <(awk '/^## `camel new`/{f=1} f && /^```bash$/{g=1; next} g && /^```$/{exit} g' crates/camel-cli/README.md)
```

- root README: `grep -cF 'rust-camel is an independent project; Apache
  Camel is a trademark of the Apache Software Foundation, and this project
  is not affiliated with or endorsed by the ASF.' README.md` gives 1;
  `grep -ci official README.md` gives 0.

## Risks / trade-offs

- crates.io keeps the wrong published description until the owner's next
  patch release — accepted by the order; no version bump, no publish.
- The excerpt regeneration depends on the feature profile used to run
  `--help`; the profile is pinned to the declared lane (D2) so CI and README
  agree.
- The test pins the rule, not the wording (D3) — avoids future churn while
  still making the claim impossible to reintroduce silently.

## Testing

- New: `crates/camel-cli/tests/help_positioning_test.rs` (one test, both
  assertions above). Red on main, green after the edits.
- Lane (from AGENTS.md COMPONENT LANES): `cargo test -p camel-cli
  --no-default-features --features flavor-regular,exec --no-fail-fast`.
- Gates: per mission order — fmt, build, AGENTS.md clippy registry, the
  camel-cli lane, `cargo test --workspace --lib`, `bash
  scripts/gates-local.sh` (transient systemd-run unit, polled in-turn),
  `openspec validate cli-positioning --type change --json`.

## Phases

Single-phase. Six string edits + one test file; no meaningful ordering
constraints beyond "fix strings, then regenerate excerpt from the fixed
binary". One task block.
