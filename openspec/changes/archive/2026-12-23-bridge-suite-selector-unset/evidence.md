# Evidence: bridge-suite-selector-unset suite gating

Captured in worktree `/home/shared/rust-camel-worktrees/bridge-suite-selector-unset`
on branch `feature/bridge-suite-selector-unset` at HEAD `6952b7bd` (Task 5.1).
All commands ran with `CARGO_TARGET_DIR=/home/shared/tmp/bridge-suite-selector-unset/target`
and are prefixed with the all-four-selector unset environment:

```
env -u CAMEL_XML_BRIDGE_BINARY_PATH -u XML_BRIDGE_PATH -u CAMEL_CXF_BRIDGE_BINARY_PATH -u CXF_BRIDGE_PATH
```

## Step 1: All selectors unset and native binaries absent — all six suites skip

Setup preconditions (asserted before the runs):

```
[ ! -e bridges/xml/build/native/xml-bridge ]   # OK
[ ! -e bridges/cxf/build/native/cxf-bridge ]   # OK
```

Per suite — `env -u CAMEL_XML_BRIDGE_BINARY_PATH -u XML_BRIDGE_PATH -u CAMEL_CXF_BRIDGE_BINARY_PATH -u CXF_BRIDGE_PATH cargo test -p camel-test --features integration-tests --test <suite>`:

| Suite | Exit code | `SKIP <suite>:` lines | `grep -cE '^(test \|running [0-9]+ tests\|test result:)'` |
|---|---|---|---|
| `xml_bridge_xj_test` | 0 | 1 | 0 |
| `xml_bridge_xslt_test` | 0 | 1 | 0 |
| `xml_bridge_validator_test` | 0 | 1 | 0 |
| `xml_bridge_charset_probe_test` | 0 | 1 | 0 |
| `xml_bridge_xerces_diagnostics_test` | 0 | 1 | 0 |
| `cxf_test` | 0 | 1 | 0 |

Decisive stderr lines (exactly one per suite; zero libtest output in each transcript):

```
SKIP xml_bridge_xj_test: CAMEL_XML_BRIDGE_BINARY_PATH is not set and the worktree-native xml-bridge binary is absent. Provision with `cargo xtask build-xml-bridge`, then `export CAMEL_XML_BRIDGE_BINARY_PATH="$PWD/bridges/xml/build/native/xml-bridge"`; the suite skips only while no worktree-native build exists.
SKIP xml_bridge_xslt_test: CAMEL_XML_BRIDGE_BINARY_PATH is not set and the worktree-native xml-bridge binary is absent. Provision with `cargo xtask build-xml-bridge`, then `export CAMEL_XML_BRIDGE_BINARY_PATH="$PWD/bridges/xml/build/native/xml-bridge"`; the suite skips only while no worktree-native build exists.
SKIP xml_bridge_validator_test: CAMEL_XML_BRIDGE_BINARY_PATH is not set and the worktree-native xml-bridge binary is absent. Provision with `cargo xtask build-xml-bridge`, then `export CAMEL_XML_BRIDGE_BINARY_PATH="$PWD/bridges/xml/build/native/xml-bridge"`; the suite skips only while no worktree-native build exists.
SKIP xml_bridge_charset_probe_test: CAMEL_XML_BRIDGE_BINARY_PATH is not set and the worktree-native xml-bridge binary is absent. Provision with `cargo xtask build-xml-bridge`, then `export CAMEL_XML_BRIDGE_BINARY_PATH="$PWD/bridges/xml/build/native/xml-bridge"`; the suite skips only while no worktree-native build exists.
SKIP xml_bridge_xerces_diagnostics_test: CAMEL_XML_BRIDGE_BINARY_PATH is not set and the worktree-native xml-bridge binary is absent. Provision with `cargo xtask build-xml-bridge`, then `export CAMEL_XML_BRIDGE_BINARY_PATH="$PWD/bridges/xml/build/native/xml-bridge"`; the suite skips only while no worktree-native build exists.
SKIP cxf_test: CAMEL_CXF_BRIDGE_BINARY_PATH and CXF_BRIDGE_PATH are not set and the worktree-native cxf-bridge binary is absent. Provision with `cargo xtask build-cxf-bridge`, then `export CAMEL_CXF_BRIDGE_BINARY_PATH="$PWD/bridges/cxf/build/native/cxf-bridge"`; the suite skips only while no worktree-native build exists.
```

Each gate runs pre-main via `#[ctor]` and calls `std::process::exit(0)`, so no
libtest banner, `running N tests`, test lines, or `test result:` line appears
(the anchored grep prints 0 for every suite transcript).

## Step 2: Set-but-invalid selector — hard failure, never a skip

Command:

```
env -u XML_BRIDGE_PATH -u CAMEL_CXF_BRIDGE_BINARY_PATH -u CXF_BRIDGE_PATH \
  CAMEL_XML_BRIDGE_BINARY_PATH=/nonexistent/xml-bridge \
  cargo test -p camel-test --features integration-tests --test xml_bridge_xslt_test
```

Exit code: 101 (non-zero). `grep -cE '^SKIP '` = 0; `grep -c '^SKIP xml_bridge_xslt_test:'` = 0.
Libtest summary line:

```
running 22 tests
test result: FAILED. 19 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s
```

Decisive panic text (variable and offending value present, 3 occurrences):

```
CAMEL_XML_BRIDGE_BINARY_PATH is set to "/nonexistent/xml-bridge", which is not an existing file. Provision with `cargo xtask build-xml-bridge`, then `export CAMEL_XML_BRIDGE_BINARY_PATH="$PWD/bridges/xml/build/native/xml-bridge"`.
```

A set-but-invalid selector suppresses the skip and fails hard in the require
helpers, naming `CAMEL_XML_BRIDGE_BINARY_PATH` and the quoted value
`"/nonexistent/xml-bridge"`.

## Step 3: Fake-binary plumbing proof — provisioned worktree never skips

Setup (both paths are gitignored, `bridges/*/build/`):

```
mkdir -p bridges/xml/build/native bridges/cxf/build/native
: > bridges/xml/build/native/xml-bridge
: > bridges/cxf/build/native/cxf-bridge
```

Per suite — `env -u CAMEL_XML_BRIDGE_BINARY_PATH -u XML_BRIDGE_PATH -u CAMEL_CXF_BRIDGE_BINARY_PATH -u CXF_BRIDGE_PATH cargo test -p camel-test --features integration-tests --test <suite>`:

| Suite | Exit code | `grep -c '^SKIP '` | `grep -c 'CAMEL_XML_BRIDGE_BINARY_PATH is not set'` | Observed test result |
|---|---|---|---|---|
| `xml_bridge_xslt_test` | 101 | 0 | 0 | `FAILED. 20 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s` |
| `xml_bridge_validator_test` | 101 | 0 | 0 | `FAILED. 19 passed; 16 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s` |
| `xml_bridge_charset_probe_test` | 101 | 0 | 0 | `FAILED. 19 passed; 8 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s` |
| `cxf_test` | 101 | 0 | 0 | `FAILED. 22 passed; 40 failed; 0 ignored; 0 measured; 0 filtered out; finished in 60.35s` |

No suite emitted a `SKIP` line or a `CAMEL_XML_BRIDGE_BINARY_PATH is not set`
panic (nor, for `cxf_test`, a `CAMEL_CXF_BRIDGE_BINARY_PATH is not set` panic).
The gate admitted every suite against the fake native binary; the charset-probe
suite — whose MODIFIED spec scenario this run evidences — and `cxf_test` both
proceeded rather than skipping. Cases then failed at the expected fake-binary
boundary (spawn of the empty file):

```
xslt:      bridge spawn failed: Permission denied (os error 13)
validator: Endpoint("XML bridge start failed: Bridge supervision error: bridge spawn failed: Permission denied (os error 13)")
charset:   bridge spawn failed: Permission denied (os error 13)
cxf:       Supervision("bridge spawn failed: Permission denied (os error 13)")
```

Cleanup and verification (gitignored paths, so `git status --short` cannot see
them):

```
rm bridges/xml/build/native/xml-bridge bridges/cxf/build/native/cxf-bridge
[ ! -e bridges/xml/build/native/xml-bridge ]   # OK
[ ! -e bridges/cxf/build/native/cxf-bridge ]   # OK
```

## Step 4: camel-test integration-test lane compile check

Command:

```
cargo test -p camel-test --features integration-tests --no-run
```

Exit code: 0. Decisive output:

```
Finished `test` profile [unoptimized] target(s) in 31.18s
```

No compile errors (0 `error` lines in the transcript).

## Environment facts

This worktree has no real native bridge binaries built
(`bridges/xml/build/native/xml-bridge` and `bridges/cxf/build/native/cxf-bridge`
absent, and the fake files from Step 3 removed). Full-green suite runs are
therefore N/A here; they are covered by the decision tests from Tasks 1.1 and
4.1 plus the Step 3 plumbing proof above. Raw transcripts were kept outside the
repository under `/tmp/nix-shell.11NqvU/opencode/ev{1,2,3,4}-*.log`.
