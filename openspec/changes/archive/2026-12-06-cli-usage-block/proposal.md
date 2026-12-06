# cli-usage-block

Update the stale `## Usage` block in `crates/camel-cli/README.md` to the real
`camel --help` output (10 subcommands plus help; `lint`, `test`, `job`, `lsp`,
`compile` were missing).

## Why

Trivial change — documentation only. The remaining scope of rc-e7ev1: the five
'Apache Camel Rust' claims it lists were already removed by mission 675
(9b7ec2e28 + 4010a1916) and the repo-wide guard test exists; only the README
block was still stale.

## What changes

- `crates/camel-cli/README.md`: replace the hand-written Usage block with the
  verbatim `camel --help` output captured from the built binary.

## Spec impact

None. `skip_specs: true`.

## Evidence

`/home/shared/tmp/cli-deptree-fixture/target/debug/camel --help` (built from
`fa02028de`, default `flavor-regular` profile).
