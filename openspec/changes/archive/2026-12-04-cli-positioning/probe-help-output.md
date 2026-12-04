# Probe log — 2026-12-04, pre-change build (worktree at main 9e7aca6c1)

Build: `cargo build -p camel-cli --no-default-features --features
flavor-regular,exec` → finished dev profile in 10m56s.
Binary: `/home/shared/tmp/cli-positioning/target/debug/camel`.

Captures below are verbatim stdout of the pre-change binary (re-verified
byte-identical by the spec-bless gate, e_glm 2026-12-04; capture sha256
a7ec94f8d269ddc39008dc41466e7fda2e4c70f7ab5de4f9204dc77ebe8da1a7 for the
top-level help).

## `camel --help` (pre-change, verbatim) — RED-BEFORE EVIDENCE

```
Command-line interface for Apache Camel in Rust

Usage: camel <COMMAND>

Commands:
  run      Start a Camel context from YAML route files
  journal  Inspect a runtime journal file
  new      Scaffold a new Camel project
  plugin   Manage WASM plugins (processors and beans)
  openapi  Generate OpenAPI document from REST route files
  lint     Lint a route file or directory tree against the production component catalog
  test     Run declarative mock tests from *.test.yaml documents
  job      Run one job from a *.job.yaml document with an `execute:` section
  lsp      Start Language Server Protocol server over stdio
  compile  Compile a single route/job document into a self-contained executable artifact (native Linux preview)
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version
```

Line 1 of the real capture carries the old about claim, and `rust-camel`
appears nowhere → the regression test (help must contain `rust-camel`, must
not contain `Apache Camel in Rust`) is red on unmodified main, as the order
requires. The pre-change binary exits 0 with empty stderr.

## `camel new --help` (pre-change, verbatim) — EXCERPT BASIS / DRIFT CONFIRMED

```
Scaffold a new Camel project

Usage: camel new [OPTIONS] <NAME>

Arguments:
  <NAME>  Project name and directory to create

Options:
      --template <TEMPLATE>      Template to use (available: basic) [default: basic]
      --force                    Overwrite files if the directory already exists
      --profile-layout <LAYOUT>  Profile layout: simple (`default` only) or env (`default`, `development`, `production`) [default: env] [possible values: simple, env]
  -h, --help                     Print help
```

`camel new --help` prints the subcommand's own about only — the top-level
`about` never appears in it, before or after the fix. The binary prints NO
standalone tagline line inside `camel new --help` — the
`crates/camel-cli/README.md:39` line "Command-line interface for Apache
Camel in Rust." is hand-inserted drift (matches the local, unversioned audit
evidence `docs/audits/modules/camel-cli-quality-2026-08-05.md:97`).
Regenerating the excerpt from real output (captured at the declared lane
profile) removes the duplicate and re-syncs the block with the binary.
