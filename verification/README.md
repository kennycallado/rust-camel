# `camel-verification` (Verus Pilot 1 — ADR-0107)

Workspace-excluded formal verification crate (`publish = false`) implementing **ADR-0107 Pilot 1** over the extracted **ADR-0018** pure synchronous route lifecycle replay and compaction core (`camel_core::lifecycle_replay_core` and `camel_core::RouteRuntimeAggregate`).

No publishable workspace crate depends on `vstd` or contains `verus!` blocks (preserving ADR-0055 publishability, `cargo clippy --workspace --all-features`, `cargo-mutants`, and `sccache`).

## Scope and Theorems

`verification/src/lib.rs` defines pure integer-tagged models and verified `exec` functions mirroring `crates/camel-core/src/lifecycle/domain/{replay,route_runtime,runtime_event}.rs`, and proves two unbounded theorem groups:

1. **Theorem 1 — Replay Domain Invariant and Unbounded Compaction Equivalence:**
   - `lemma_replay_domain_invariant`: inductively proves `dom(routes) == dom(statuses) == recovered` and status-label parity at every replay step over arbitrary `Seq<ModelEvent>`.
   - `lemma_compaction_replay_equivalence`: proves that for any unbounded `entries: Seq<(u64, ModelEvent)>` with strictly ascending sequence numbers, `spec_replay_log(spec_events(spec_compact_entries(entries))) == spec_replay_log(spec_events(entries))` on projected `(routes, statuses, recovered)` (excluding raw retained journal entries and command-id dedup state).
2. **Theorem 2 — Live-versus-Replay State and Version Parity:**
   - `lemma_live_single_step_replay_parity`: proves single-step parity from arbitrary `(state, version: u64)` — symbolically covering `u64::MAX` saturation, `Stopping`, idempotent zero-bump no-ops, two-phase `BeginStart`/`ConfirmStart`, `Fail`, and terminal `Remove` (`None` on replay).
   - `lemma_live_sequence_replay_parity`: inductively proves multi-generation parity over arbitrary sequences of `Register` and live steps (with terminal `Remove` requiring a subsequent `Register` to start a fresh generation at `(Registered, 0)`).

`verification/tests/differential_oracle.rs` compiles `camel-verification`'s verified `exec` functions under Verus ghost-erasure and differentially tests them against `camel-core` (`default-features = false`) across `30,000` generated `proptest` cases (`10,000` per property with `FileFailurePersistence::Off`) plus a 70-cell deterministic `u64::MAX` boundary matrix.

## Local Commands

Always run verification commands from a feature worktree (never build in the main checkout):

```bash
# Run formal Verus proofs (isolated Nix toolchain, no sccache)
nix develop .#verus -c cargo verus verify --manifest-path verification/Cargo.toml

# Run differential proptest oracle under the Verus toolchain (rustc 1.100.1)
nix develop .#verus -c cargo test --manifest-path verification/Cargo.toml

# Run differential proptest oracle under the workspace default Rust toolchain
nix develop -c env CARGO_TARGET_DIR="$PWD/verification/target" \
  cargo test --manifest-path verification/Cargo.toml

# Check verification lockfile hygiene without mutating verification/Cargo.lock
nix develop .#verus -c cargo metadata --locked --format-version 1 \
  --manifest-path verification/Cargo.toml > /dev/null
```

## Version-Pin Lockstep

All five Verus toolchain pins MUST move together in a single change (ADR-0107 §4, mechanically enforced in `.github/workflows/assurance-monthly.yml`):

| Pin | Current Value | Authoritative Locations |
| --- | --- | --- |
| Verus release | `0.2026.12.20.7c69201` | `flake.nix` (`verusVersion`), `.github/workflows/assurance-monthly.yml` (`VERUS_VERSION`), archive `version.json` (`.verus.version`) |
| Rust toolchain (`rustc-dev`, `llvm-tools`) | `1.100.1` | `flake.nix` (`verusRustVersion`), `.github/workflows/assurance-monthly.yml` (`VERUS_RUST_VERSION`), archive `version.json` (`.verus.toolchain`) |
| Z3 solver | `4.16.0` | `flake.nix` (`verusZ3Version`, asserted == `pkgs.z3.version`), `.github/workflows/assurance-monthly.yml` (`VERUS_Z3_VERSION`), bundled `z3 --version` |
| `vstd` crate | `=0.0.0-2026-12-20-0236` | `verification/Cargo.toml` (`vstd`), `.github/workflows/assurance-monthly.yml` (`VERUS_VSTD_VERSION`) |
| Release archive SHA-256 (`x86_64-linux`) | `eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365` | `flake.nix` (`verusSources.x86_64-linux.sha256`), `.github/workflows/assurance-monthly.yml` (`VERUS_X86_LINUX_SHA256`) |

Note: upstream `cargo-verus` `0.2026.12.20.7c69201` does not implement `--version` (exits 2); use `verus --version`, `version.json`, `cargo verus --help >/dev/null`, and `cargo verus toolchain list` for CLI introspection.

## Proof-to-Code Counting Methodology

Non-blank, non-comment (`//`, `///`, `//!`, and `/* ... */`) lines in `verification/src/lib.rs` are classified by counting every line inside `spec fn`, `proof fn`, `ghost struct` / `impl View`, `requires`/`ensures`/`decreases`/`invariant` contracts, `proof { ... }` blocks, `broadcast use`, and `assert` statements, compared against pre-`#[cfg(test)]` non-blank, non-comment lines in `crates/camel-core/src/lifecycle/domain/{replay,route_runtime,runtime_event}.rs`:

```bash
python3 - <<'PY'
import re, pathlib

def strip_block_comments(text):
    out, i, n = [], 0, len(text)
    while i < n:
        if text[i:i+2] == "/*":
            j = text.find("*/", i + 2)
            j = n if j == -1 else j + 2
            out.append("\n" * text[i:j].count("\n"))
            i = j
        else:
            out.append(text[i])
            i += 1
    return "".join(out)

def count_non_test_code(path):
    n = 0
    for raw in strip_block_comments(pathlib.Path(path).read_text()).splitlines():
        s = raw.split("//", 1)[0].strip()
        if s == "#[cfg(test)]":
            break
        if s:
            n += 1
    return n

replay_loc = count_non_test_code("crates/camel-core/src/lifecycle/domain/replay.rs")
runtime_loc = count_non_test_code("crates/camel-core/src/lifecycle/domain/route_runtime.rs")
event_loc = count_non_test_code("crates/camel-core/src/lifecycle/domain/runtime_event.rs")
full_core = replay_loc + runtime_loc + event_loc

lines = strip_block_comments(pathlib.Path("verification/src/lib.rs").read_text()).splitlines()
cats = {"spec_fn": 0, "proof_fn": 0, "ghost_view": 0, "contract": 0, "proof_block": 0, "assert": 0, "exec_type": 0}
state, brace_depth = None, 0
for raw in lines:
    s = raw.split("//", 1)[0].strip()
    if not s:
        continue
    indent = len(raw) - len(raw.lstrip(" "))
    pre_depth = brace_depth
    brace_depth += s.count("{") - s.count("}")
    if state is not None:
        kind = state[0]
        if kind == "item":
            _, cat, base_indent, in_body = state
            cats[cat] += 1
            if not in_body and pre_depth == 1 and (s.startswith("{") or s.endswith("{")) and indent == base_indent:
                state = ("item", cat, base_indent, True)
            elif in_body and brace_depth == 1 and indent == base_indent and s.startswith("}"):
                state = None
            continue
        elif kind == "block":
            _, cat, target_depth = state
            cats[cat] += 1
            if brace_depth <= target_depth:
                state = None
            continue
        elif kind == "contract":
            _, target_depth = state
            if s == "{" and pre_depth == target_depth:
                cats["exec_type"] += 1
                state = None
                continue
            cats["contract"] += 1
            continue
    if pre_depth == 1:
        if re.match(r'^(pub\s+)?(open\s+|closed\s+)?spec\s+fn\b', s):
            cats["spec_fn"] += 1
            if not (brace_depth == 1 and s.endswith("}")):
                state = ("item", "spec_fn", indent, s.endswith("{") and brace_depth > 1)
            continue
        if re.match(r'^(pub\s+)?proof\s+fn\b', s):
            cats["proof_fn"] += 1
            if not (brace_depth == 1 and s.endswith("}")):
                state = ("item", "proof_fn", indent, s.endswith("{") and brace_depth > 1)
            continue
        if re.match(r'^(pub\s+)?ghost\s+struct\b', s) or re.match(r'^impl\s+View\s+for\b', s):
            cats["ghost_view"] += 1
            if brace_depth > 1:
                state = ("block", "ghost_view", 1)
            continue
        if re.match(r'^broadcast\s+use\b', s):
            cats["assert"] += 1
            continue
    if re.match(r'^(requires|ensures|decreases|invariant)\b', s):
        cats["contract"] += 1
        state = ("contract", pre_depth)
        continue
    if re.match(r'^let\s+ghost\b', s):
        cats["proof_block"] += 1
        continue
    if re.match(r'^proof\s*\{', s):
        cats["proof_block"] += 1
        if brace_depth > pre_depth:
            state = ("block", "proof_block", pre_depth)
        continue
    if re.match(r'^assert\b', s):
        cats["assert"] += 1
        if brace_depth > pre_depth:
            state = ("block", "assert", pre_depth)
        continue
    cats["exec_type"] += 1

proof_total = sum(v for k, v in cats.items() if k != "exec_type")
print(f"core: replay={replay_loc} route_runtime={runtime_loc} runtime_event={event_loc} full={full_core}")
print(f"proof_spec_contract={proof_total} exec_types={cats['exec_type']} breakdown={cats}")
print(f"ratios: vs_full={proof_total/full_core:.2f}:1 vs_replay={proof_total/replay_loc:.2f}:1 vs_60_est={proof_total/60:.2f}:1")
PY
```

### Measured Breakdown (Final Post-Refactor `verification/src/lib.rs`)

- **Proof + spec + contract total:** `778` LOC (`spec_fn`: 269, `proof_fn`: 292, `ghost_view`: 28, `contract`: 123, `proof_block`: 65 [including `let ghost` bindings], `assert`/`broadcast`: 1)
- **Exec + model types:** `409` LOC (total non-blank, non-comment lines: `1187`)
- **Production pure core baselines (`crates/camel-core/src/lifecycle/domain/`):**
  - Full modeled pure core (`replay.rs` 130 + `route_runtime.rs` 241 + `runtime_event.rs` 28 = `399` LOC): **`1.95:1`** (`<= 6:1` PASS)
  - Extracted replay module alone (`replay.rs` = `130` LOC): **`5.98:1`** (`<= 6:1` PASS)
  - ADR-0107 pre-extraction illustrative estimate (`~60` LOC / `~360` lines, written before `rc-cp3ds.3` extracted `replay.rs` and excluding `route_runtime.rs`): **`12.97:1`** (reported transparently for auditability; the normative Gate 4 ratio `<= 6:1` is satisfied against both actual production baselines above)

## Local Pilot 1 Go/No-Go Scorecard

| Gate (ADR-0107) | Criterion | Local Measured Result | Status |
| --- | --- | --- | --- |
| Gate 1 — Runtime | `<30s` verification wall-clock (excluding dep download/build) | Run 1: `4.475s` (`4475 ms`), Run 2: `4.576s` (`4576 ms`), Run 3: `7.134s` (`7134 ms`) (`2.85s` standalone) | Local PASS |
| Gate 2 — Determinism | 3 consecutive runs, identical verdicts, `0 errors`, `0 rlimit` | All 3 forced re-verification runs (`cargo clean -p camel-verification` before each): `verification results:: 83 verified, 0 errors`, `0 rlimit` warnings | Local PASS (CI pending) |
| Gate 3 — Differential binding | `>= 10,000` generated sequences, 0 divergences, dual toolchain | `30,000` proptest cases (`10,000` x 3 properties) + 70-cell `u64::MAX` matrix passed in both `devShells.verus` (`17.35s`) and `devShells.default` (`16.13s`), `0` divergences, `0` `proptest-regressions` | Local PASS |
| Gate 4 — Maintenance cost | `<= 6:1` proof-to-code ratio and `<= 2` repair iterations per contract-preserving refactor | `1.95:1` vs `399` LOC modeled core (`5.98:1` vs `130` LOC `replay.rs`; `12.97:1` vs pre-extraction `60` LOC estimate); `0` repair iterations on scripted refactor drill | Local PASS |

### Gate 4 Scripted Contract-Preserving Refactor Drill

- **Before refactor:** `spec_apply_route_event` and `model_apply_route_event` computed version advancement inline, and `spec_state_from_event` / `model_state_from_event` matched each event variant in separate arms (`82 verified, 0 errors` in `2.65–2.70s`).
- **Contract-preserving refactor applied:** Extracted `spec_next_version(current_state: Option<ModelState>, current_version: u64, event: ModelEvent) -> u64` and `model_next_version(...) -> u64` from `spec_apply_route_event` / `model_apply_route_event`, and reordered/grouped the non-`RouteRegistered`/non-`RouteRemoved` match arms in `spec_state_from_event` / `model_state_from_event` without changing behavior or contracts.
- **Observed proof-repair iterations:** **`0`** (`0 <= 2`). Immediately after the refactor, `cargo verus verify` exited 0 with `verification results:: 83 verified, 0 errors` in `2.39s` (and `2.68–2.73s` across 3 consecutive clean re-verification runs), and all differential oracle tests passed under both toolchains.

### Post-Merge CI Gate 2 Notice

Local checks pass all four gates, but **CI Gate 2** (3 consecutive `workflow_dispatch` runs of `.github/workflows/assurance-monthly.yml` on `ubuntu-latest` producing identical `verus-proof` verdicts in `<30s` with zero `rlimit` exhaustion) executes **after merge to `main`** to finalize the Pilot 1 Go/No-Go verdict.
