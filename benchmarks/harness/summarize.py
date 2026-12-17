#!/usr/bin/env python3
r"""Build a deterministic run.json record + summary.md from a harness run dir.

Reads the REAL run.sh output layout — FLAT cell dirs (run.sh does
`cell_safe="${cell//\//_}"`):

    $RUN_DIR/<scenario>_<contender>/m2-summary.json   (protocol B p99 latency)
    $RUN_DIR/<scenario>_<contender>/m3-summary.json   (throughput)
    $RUN_DIR/<scenario>_<contender>/m4-summary.json   (RSS delta)
    $RUN_DIR/<scenario>_<contender>/samples.txt       (m1 cold-start raw)
    $RUN_DIR/m2-round-<r>/<scenario>/<contender>/     (protocol B p99
        m2-summary.json / m2-summary.txt                latency, per
                                                       round; identity
                                                       from the path)
    $RUN_DIR/m2-round-<r>/<scenario>_<contender>/     (protocol A p99
        protocol-a-summary.txt                          latency, per
                                                       round; flat
                                                       cell_safe dir;
                                                       BENCH_MEASURE_A_RESULT
                                                       sentinel; identity
                                                       via longest-prefix
                                                       split)

m3/m4 cell identity comes from each summary JSON's own `cell` field
(slash form `scenario/contender`) — never from parsing dir names. m2
summaries (parse-protocol-b output) carry no `cell` field and m1 dirs
have no summary, so those dir names are split by longest
`scenario + "_"` prefix against the scenario set anchored by the
sibling summaries' `cell` fields (a pure m1 run falls back to meta's
`scenarios` field — legacy metas' `subset`). A run dir that resolves
to 0 cells is a LOUD error — never a silent empty record.

There is no m1 summary JSON: m1 medians are computed here from the raw
samples. Ratio math is delegated to `bench-loadgen aggregate-ratios
--json` (single bootstrap implementation; this module does NO bootstrap
math, and normalizes the binary's cell-dir-basename
numerator/denominator vocabulary to the bare contender names pinned in
SCHEMA.md), and canonical input digests are delegated to
`bench-loadgen payload-digest` (both shell-outs are loud on failure,
with the command prefix overridable via BENCH_AGGREGATE_RATIOS_BIN /
BENCH_PAYLOAD_DIGEST_BIN). A scenario without a canonical payload
contract records `input_sha256: null` (see `input_sha256`).

Three modes (see `main`):

- summarize (default): `--run-dir <raw> --meta <json> --out-dir <dir>`
  builds run.json + summary.md into out-dir.
- publish: `--publish --run-dir <summarized>` copies a validated,
  COMPLETE record dir (must contain run.json) into records/<run_id>/
  and rebuilds records/index.json (SCHEMA.md object shape, date
  ascending, same-date ties by run_id sequence). Completeness is
  fail-closed (spec: fail-closed complete-record publish): every
  `expected_cells` identity must have m1 data, plus m2 data where the
  scenario's warm concept applies — any gap prints each
  scenario/contender/metric line to stderr and exits 1 (a cell with
  n>0 records behind `status=failed insufficient-samples` counts as
  PRESENT m2 data — `m2_attempted_cells`; that status shape is LEGACY,
  pre-adaptive-window run dirs only; a valid ATTEMPTED m2 cell —
  status/reason/rounds, no latency fields, see `m2_cell_present` —
  counts as PRESENT too). On success it prints a
  `present m2 <P>/<T>: <M> measured, <A> attempted` split line. A
  duplicate run_id with different content is refused; identical
  content is a no-op success.
- check: `--check <records-dir>` cross-checks index.json against the
  run dirs (every run dir must have an index entry, every entry must
  resolve to a run dir, and each entry's date/era/git_commit must
  match its run.json — any mismatch exits 1 naming the offender), then
  guards the digest-pinned runner: any record whose `container_digest`
  is not a pinned digest reference (`sha256:<64hex>` or
  `<repo>@sha256:<64hex>`), is not a string or null (type hole), or is
  empty/null while `host_provenance.containerized` is true, exits 1
  naming the record. Finally it regenerates every summary.md from its
  sibling run.json and diffs — any mismatch (hand-edited summary)
  exits 1 naming the file. A nonexistent records dir is an error
  (exit 1), never a silent green. Zero run.json files with an empty
  index is a green no-op.

Contract: benchmarks/records/SCHEMA.md (run.json v2, index.json v1).
Stdlib only.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

SCHEMA_VERSION = 2
INDEX_SCHEMA_VERSION = 1
ALLOWED_RECORDS_FILES = frozenset({"index.json", "SCHEMA.md"})

# benchmarks/harness/summarize.py -> benchmarks/records
DEFAULT_RECORDS_DIR = Path(__file__).resolve().parent.parent / "records"

# metric -> (summary filename, round-values key, unit)
_SUMMARY_METRICS = {
    "m2": ("m2-summary.json", "round_p99s_ns", "ns"),
    "m3": ("m3-summary.json", "per_round_means", "msgs/s"),
    "m4": ("m4-summary.json", "delta_distribution", "KiB"),
}

_RUN_DIR_TS = re.compile(r"^(\d{4})(\d{2})(\d{2})T")

DEFAULT_AGGREGATE_RATIOS = (
    "cargo run -p bench-loadgen --bin bench-loadgen -- aggregate-ratios"
)
DEFAULT_PAYLOAD_DIGEST = (
    "cargo run -p bench-loadgen --bin bench-loadgen -- payload-digest"
)

# Ratio pairing rule (pinned in SCHEMA.md): the numerator contender is
# `rust-camel-lib` whenever the scenario measured it, else the
# alphabetically first contender.
PREFERRED_NUMERATOR = "rust-camel-lib"

# Warm-applicability vocabulary (spec: fail-closed complete-record
# publish). `startup-minimal` is cold-only — warm absence there is
# `n/a` by design, never a completeness gap.
WARM_APPLICABLE = {
    "http-server",
    "t2-json",
    "split-aggregate",
    "t2-realistic-eip",
    "xsd-validation-bridge",
    "xslt-bridge",
}

# Publishable ATTEMPTED m2 cell statuses (run.json schema_version 2,
# additive one-way extension of the v1 measured shape). Status comes
# from the NATIVE run.sh-written m2-summary.json field when present
# (bd rc-audm.7) and ONLY otherwise from exact harness-written
# evidence — see `classify_m2_attempt`; the publisher re-validates
# either shape.
ATTEMPT_STATUSES = ("unconverged", "attempted-timeout")

# Attempt-evidence sentinels, verbatim harness-written lines (the
# artifact format is the contract):
# - protocol-a-summary.txt: a `warmup failed-stability: <reason>`
#   diagnostic + the failed status line (BOTH must appear — unconverged
#   warmup). EVERY reason classifies `unconverged` because each is a
#   warmup failure: the cell attempted m2 and produced no measurement.
#   Historical runs emit `MessageBoundUnconverged` (pre-benchwarmup
#   Protocol A); future benchwarmup runs emit `TimeBoundUnconverged`
#   (trailing window drifted at the wall-clock deadline) or
#   `InsufficientSamples` (deadline expired before one complete
#   comparison window). Policy (rc-audm.8): InsufficientSamples is an
#   incomplete-window warmup failure, so it classifies unconverged/
#   attempted — never a measured cell, never a plain gap.
# - exit-codes.txt: the probe timed out before any BENCH_LATENCY
#   record (attempted-timeout).
_UNCONVERGED_MARKERS = (
    "warmup failed-stability: MessageBoundUnconverged",
    "warmup failed-stability: TimeBoundUnconverged",
    "warmup failed-stability: InsufficientSamples",
)
_UNCONVERGED_STATUS = "status=failed reason=measure-a-error"
_ATTEMPT_TIMEOUT_MARKER = "# probe reason: no BENCH_LATENCY within 30s timeout"

# Registered contender roster, mirroring run.sh SCENARIO_ARTIFACT_SET:
# full scenarios measure 8 contenders; bridge scenarios
# (xsd-validation-bridge, xslt-bridge) measure 6 — core 4 + node 2
# (YAML variants add no bridge-tax signal).
BRIDGE_SCENARIOS = {"xsd-validation-bridge", "xslt-bridge"}
FULL_CONTENDERS = (
    "camel-quarkus-dsl-native",
    "camel-quarkus-yaml-native",
    "camel-standalone-dsl",
    "camel-standalone-yaml",
    "node-fastify",
    "node-native",
    "rust-camel-cli",
    "rust-camel-lib",
)
BRIDGE_CONTENDERS = (
    "camel-quarkus-dsl-native",
    "camel-standalone-dsl",
    "node-fastify",
    "node-native",
    "rust-camel-cli",
    "rust-camel-lib",
)

# Pairing model (benchmarks/harness/CONTEXT.md §3): Pair A = embedded
# runtime, no route-file parsing; Pair B = YAML route parsed at
# runtime. Comparisons are valid WITHIN a pair only. DEGENERATE-PAIR
# RULE (e_opus fixture-shape ruling, mission 98 item 3): a pair
# reduced to one measured cell in a scenario is reported
# unpaired/context-only — the cell is excluded from ratio computation
# as numerator AND denominator, never promoted to a cross-pair
# comparison. Bridge scenarios (BRIDGE_CONTENDERS above) measure Pair
# A's three cells but Pair B's rust-camel-cli ONLY (the YAML JVM
# variants add no bridge-tax signal), which makes the bridge cli cell
# the canonical degenerate case.
PAIR_A = ("camel-quarkus-dsl-native", "camel-standalone-dsl", "rust-camel-lib")
PAIR_B = ("camel-quarkus-yaml-native", "camel-standalone-yaml", "rust-camel-cli")
PAIR_OF = {contender: "A" for contender in PAIR_A}
PAIR_OF.update({contender: "B" for contender in PAIR_B})

# rc-u034 reference contender (http-server only): one extra axum-bare
# cell per reference scenario, registered OUTSIDE the Pair A/B roster
# (run.sh resolves it in resolve_all_cells, never in
# resolve_bridge_scenario_cells, which has no reference keys). Contract
# (rc-2k33 three-file note): run.sh REFERENCE_CONTENDERS is the bash
# projection of this mapping; test_roster_mirror_no_drift guards
# equality between them.
HTTP_REFERENCE_CONTENDERS = {"http-server": ("axum-bare",)}

# Era-3 m3/m4 contender exclusion (e_opus ruling D5, bd rc-h42s6,
# benchmarks/audits/era3-rerun-manifest-2026-09.md gate 6): the node
# family does NOT enter m3/m4 this era — the D1 parser fixture is a
# declared confound for m2 protocol-A ONLY. For http-server cells,
# NEW records' m3/m4 evidence therefore carries no node-fastify /
# node-native summaries. The m1/m2 roster (FULL_CONTENDERS /
# BRIDGE_CONTENDERS above, persisted as `expected_cells`) KEEPS the
# node identities: completeness gates m1 (+ m2) only, so no node
# m3/m4 absence can ever gap a NEW record, and era-2 records — whose
# persisted expected_cells governs validation — stay valid untouched.
# The roster/completeness machinery never derives per-metric m3/m4
# expectations, so this constant needs no consumer there; it exists as
# the python projection paired with run.sh M3_EXCLUDED_CONTENDERS
# (applied in m3_measure only), equality drift-guarded by
# test_summarize.py::test_roster_mirror_no_drift.
M3_M4_EXCLUDED_CONTENDERS = ("node-fastify", "node-native")

# run.sh m2_measure_protocol_b writes one dir per round:
# <run>/m2-round-<r>/<scenario>/<contender>/{m2-summary.json,.txt}
_M2_ROUND_DIR = re.compile(r"m2-round-(\d+)")

# Protocol-A summary (run.sh m2_measure_protocol_a mirrors
# bench-loadgen measure-a stdout into
# m2-round-<r>/<scenario>_<contender>/protocol-a-summary.txt). The
# machine-readable sentinel carries the same round_p99s_ns field the
# protocol-B merge machinery consumes:
#   BENCH_MEASURE_A_RESULT rounds=1 median_p50_ns=… median_p99_ns=… \
#       round_p99s_ns=[…] round_bca_lo_ns=[…] round_bca_hi_ns=[…]
_MEASURE_A_SENTINEL = re.compile(r"^BENCH_MEASURE_A_RESULT\b.*$", re.MULTILINE)
_MEASURE_A_ROUND_P99S = re.compile(r"\bround_p99s_ns=\[([^\]]*)\]")


def _warn(msg):
    print(f"warning: {msg}", file=sys.stderr)


def round_values(values, where):
    """Coerce summary round values to floats, preserving order.

    Non-numeric entries are skipped with a stderr warning naming the
    cell context (`where`) — never silently dropped, never coerced to
    a poisoning 0.0 in the median.
    """
    out = []
    for v in values:
        try:
            out.append(float(v))
        except (TypeError, ValueError):
            _warn(f"{where}: skipping non-numeric round value {v!r}")
    return out


# Margin evidence (bd rc-o9rwn): the largest both-sided neighbor
# gap among non-flagged era-2 cells is 9.5% of the median (run-1
# http-server m2 node-fastify, n=4); the weakest between-modes flag
# gap is 26.3% (run-1 t2-realistic-eip m2 node-native). The
# threshold sits in the empty gulf between the two populations.
_ISOLATED_MEDIAN_REL_GAP = 0.20


def _resolved_median_isolated(cell):
    """Stored flag wins; pre-field records compute it from their own
    round_values (m4 stays metric-gated False, mirroring
    _summary_cell). Missing must never render as not-flagged (e_opus
    ruling 2026-09-25: unknown is not false)."""
    if "median_isolated" in cell:
        return cell["median_isolated"]
    if cell.get("metric") == "m4" or "round_values" not in cell:
        return False
    return _median_isolated(cell["round_values"])


def _resolved_degenerate(ratio):
    """Stored flag wins; pre-field records recompute from their own
    bounds (exact f64 equality, mirroring the publish-time check)."""
    if "degenerate" in ratio:
        return ratio["degenerate"]
    return ratio["ci_lo"] == ratio["point"] or ratio["ci_hi"] == ratio["point"]


def _median_isolated(values):
    """True when the median falls in a sparse gap of its own sample.

    A small-n round sample can be bimodal (two tight tick-rate
    clusters); the order-statistics median then lands in the empty
    gap between the modes and represents neither. True iff n >= 3,
    median > 0, and the median's nearest sorted neighbors on BOTH
    sides are more than _ISOLATED_MEDIAN_REL_GAP of the median away
    (for even n the neighbors are the middle pair — the median is
    their mean; a median shared by another sample never flags —
    ties at the median give a zero gap). A true marker, not a mode
    detector: one-sided gaps (median AT a mode) and gradual spreads
    never flag.
    """
    if len(values) < 3:
        return False
    ordered = sorted(values)
    median = statistics.median(ordered)
    if median <= 0:
        return False
    mid = len(ordered) // 2
    lo, hi = (
        (ordered[mid - 1], ordered[mid + 1])
        if len(ordered) % 2
        else (ordered[mid - 1], ordered[mid])
    )
    return (
        (median - lo) / median > _ISOLATED_MEDIAN_REL_GAP
        and (hi - median) / median > _ISOLATED_MEDIAN_REL_GAP
    )


def input_sha256(scenario, payload_class):
    """Canonical input digest via `bench-loadgen payload-digest`.

    The binary spec is env-overridable (BENCH_PAYLOAD_DIGEST_BIN, same
    shape as BENCH_AGGREGATE_RATIOS_BIN). A non-zero exit whose stderr
    contains `unknown scenario` means the scenario has no canonical
    payload contract (its measurement input is not a canonical body):
    returns None — recorded as `input_sha256: null` — after a stderr
    warning. Every OTHER failure (binary missing, any other error) is
    LOUD: a RuntimeError naming scenario/class propagates — there is
    deliberately NO fallback to hashing the on-disk summary artifact,
    which would silently fake a canonical input digest.
    """
    spec = os.environ.get("BENCH_PAYLOAD_DIGEST_BIN", DEFAULT_PAYLOAD_DIGEST)
    # Both `--key=value` and `--key value` are accepted by the
    # binary's parser (cli.rs `parse_flags`); use the canonical
    # documented `--key=value` form.
    argv = shlex.split(spec) + [
        f"--scenario={scenario}", f"--payload-class={payload_class}",
    ]
    try:
        proc = subprocess.run(argv, capture_output=True, text=True)
    except OSError as e:
        raise RuntimeError(
            f"payload-digest unavailable for {scenario}/{payload_class}: {e}"
        ) from e
    if proc.returncode != 0:
        if "unknown scenario" in proc.stderr:
            _warn(
                "input_sha256: no canonical payload contract "
                f"for scenario {scenario}"
            )
            return None
        raise RuntimeError(
            f"payload-digest failed for {scenario}/{payload_class} "
            f"(rc={proc.returncode}): {proc.stderr.strip()}"
        )
    digest = proc.stdout.strip()
    if not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise RuntimeError(
            f"payload-digest for {scenario}/{payload_class} printed "
            f"unexpected output: {digest!r} (want one lowercase hex line)"
        )
    return f"sha256:{digest}"


def _cached_input_sha256(cache, scenario, payload_class):
    """Memoized [`input_sha256`] — one payload-digest subprocess per
    (scenario, payload-class) pair, not per cell (every cell of a
    scenario shares the same canonical input, so the first cell pays
    the subprocess and the rest reuse the result)."""
    key = (scenario, payload_class)
    if key not in cache:
        cache[key] = input_sha256(scenario, payload_class)
    return cache[key]


def _m1_samples(path):
    """Startup-ms values from a measure_once samples.txt.

    Each measured line is `<elapsed_ms> <rss_kb>` (run.sh
    measure_once). Wrapper-launched cells write the literal `null` in
    the rss column (time -v measured the wrapper, not the contender)
    — only the first column is read here, so `null` is naturally
    tolerated. Any line whose first token is not numeric (headers,
    warnings) is skipped explicitly; the median is computed by the
    caller.
    """
    values = []
    for line in Path(path).read_text(encoding="utf-8").splitlines():
        tokens = line.split()
        if not tokens:
            continue
        try:
            values.append(float(tokens[0]))
        except ValueError:
            continue  # non-numeric line: skip explicitly
    return values


def _split_flat_dir(name, scenarios):
    """(scenario, contender) for a flat `<scenario>_<contender>` dir
    name, split by longest `scenario + "_"` prefix so contenders
    containing `_` and scenario names are never confused. No match is
    a loud ValueError, never a guess."""
    matches = [s for s in scenarios if name.startswith(s + "_")]
    if not matches:
        raise ValueError(
            f"flat cell dir {name!r}: no scenario prefix match "
            f"(known scenarios: {sorted(scenarios)})"
        )
    scenario = max(matches, key=len)
    return scenario, name[len(scenario) + 1:]


def load_cells(run_dir, meta=None):
    """Per-cell measurements from a run dir (unsorted list of cell dicts).

    The REAL run.sh layout is FLAT: every metric artifact lives in a
    `<scenario>_<contender>/` cell dir at the run root. m3/m4 cell
    identity comes from each summary JSON's `cell` field (slash form)
    — never from parsing dir names; those `cell` fields also anchor
    the scenario set used to split the m2 and m1 dir names (m2
    summaries carry no `cell` field, m1 dirs have no summary). A pure
    m1 run (no summaries anywhere) resolves its scenarios from meta's
    `subset` field (comma-joined scenario names, the index.json
    vocabulary); an unresolvable dir is a loud ValueError. Cells whose
    summary reports failure (`status != "ok"`, or m2
    `is_invalidated`) are skipped — no medians over partial data; a
    cell with empty/all-malformed round values is skipped with a
    stderr warning naming it. A run dir that resolves to 0 cells
    raises naming the run dir — never a silent empty record. Canonical
    input digests are memoized per (scenario, payload_class) within
    this call.
    """
    run_dir = Path(run_dir)
    dirs = sorted(p for p in run_dir.iterdir() if p.is_dir())
    # Pass 1: parse every summary once; m3/m4 `cell` fields anchor the
    # scenario vocabulary for the m1/m2 dir-name splits.
    parsed = {}  # dir name -> {metric: summary object}
    scenarios = set()
    for entry in dirs:
        for metric, (fname, _, _) in sorted(_SUMMARY_METRICS.items()):
            path = entry / fname
            if not path.is_file():
                continue
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
            except (json.JSONDecodeError, UnicodeDecodeError):
                _warn(f"{entry.name}/{fname}: unparseable summary; skipping")
                continue
            parsed.setdefault(entry.name, {})[metric] = data
            if metric in ("m3", "m4"):
                cell = data.get("cell")
                if isinstance(cell, str):
                    scenario = cell.partition("/")[0]
                    if scenario:
                        scenarios.add(scenario)
    # Merge meta's declared scenarios into the vocabulary UNCONDITIONALLY,
    # not just as a fallback: in a full-metric run only http-server carries
    # m3/m4 summaries, so the summary-anchored vocabulary alone is
    # {http-server} and the m1 flat-dir split raises on the first
    # non-http cell (2026-09-03 run 20260903T084658Z). The meta's
    # scenario list is the run's declared roster — authoritative.
    if meta is not None and (
        meta.get("scenarios") or meta.get("subset")
    ):
        # Vocabulary from meta's `scenarios` (legacy metas: `subset`) —
        # the declared roster, authoritative over dir-name anchoring.
        raw = str(meta.get("scenarios") or meta.get("subset"))
        scenarios = {s.strip() for s in raw.split(",") if s.strip()}
    # Pass 2: emit cells (identity from `cell` fields; m1/m2 via
    # longest-prefix split).
    digest_cache = {}
    cells = []
    for entry in dirs:
        for metric, data in sorted(parsed.get(entry.name, {}).items()):
            cell = _summary_cell(entry, metric, data, scenarios, digest_cache)
            if cell is not None:
                cells.append(cell)
        if (entry / "samples.txt").is_file():
            cell = _m1_cell(entry, scenarios, digest_cache)
            if cell is not None:
                cells.append(cell)
    if not cells:
        raise ValueError(
            f"run dir {run_dir}: resolved 0 measurement cells (no "
            "ok-status m2/m3/m4 summaries with usable values, no "
            "numeric m1 samples) — refusing to emit an empty record"
        )
    return cells


def _summary_cell(entry, metric, data, scenarios, digest_cache):
    """One m2/m3/m4 cell dict from a parsed summary, or None.

    m3/m4 identity comes from the summary's `cell` field; m2
    (parse-protocol-b output) has none, so its dir name is split
    against the run's scenario set. Failure statuses and empty round
    values skip the cell (the latter with a warning); the 0-cell
    guard in [`load_cells`] catches total loss.
    """
    fname, values_key, unit = _SUMMARY_METRICS[metric]
    cell_field = data.get("cell")
    if metric in ("m3", "m4"):
        if not (isinstance(cell_field, str) and "/" in cell_field):
            _warn(
                f"{entry.name}/{fname}: missing or malformed `cell` "
                f"field ({cell_field!r}); skipping"
            )
            return None
        scenario, _, contender = cell_field.partition("/")
        if not scenario or not contender:
            _warn(
                f"{entry.name}/{fname}: malformed `cell` field "
                f"{cell_field!r}; skipping"
            )
            return None
    else:  # m2: no `cell` field in parse-protocol-b output
        scenario, contender = _split_flat_dir(entry.name, scenarios)
    cell_id = f"{scenario}/{contender}/{metric}"
    if data.get("status", "ok") != "ok":
        return None
    if data.get("is_invalidated", False):
        return None
    raw = data.get(values_key)
    values = round_values(raw, cell_id) if isinstance(raw, list) else []
    if not values:
        _warn(f"cell {cell_id}: empty or all-malformed values; skipping")
        return None
    return {
        "scenario": scenario,
        "contender": contender,
        "variant": "default",
        "payload_class": "shared",
        "metric": metric,
        "round_values": values,
        "median": float(statistics.median(values)),
        # m4 `delta_distribution` is a distribution series, not
        # rounds; near-zero medians make the relative gaps
        # quantization noise (r_glm finding 1, bd rc-o9rwn).
        "median_isolated": (
            False if metric == "m4" else _median_isolated(values)
        ),
        "unit": unit,
        "input_sha256": _cached_input_sha256(digest_cache, scenario, "shared"),
    }


def _m1_cell(entry, scenarios, digest_cache):
    """m1 cell from `<scenario>_<contender>/samples.txt`.

    The scenario vocabulary comes from sibling summaries' `cell`
    fields (or meta's `scenarios` for pure m1 runs — see
    [`load_cells`]); the dir name is split by longest prefix so
    contenders containing `_` are never confused with scenario names.
    No match: loud ValueError.
    """
    scenario, contender = _split_flat_dir(entry.name, scenarios)
    values = _m1_samples(entry / "samples.txt")
    if not values:
        _warn(f"cell {scenario}/{contender}/m1: no numeric samples; skipping")
        return None
    return {
        "scenario": scenario,
        "contender": contender,
        "variant": "default",
        "payload_class": "shared",
        "metric": "m1",
        "round_values": values,
        "median": float(statistics.median(values)),
        "median_isolated": _median_isolated(values),
        "unit": "ms",
        "input_sha256": _cached_input_sha256(digest_cache, scenario, "shared"),
    }


def _m2_txt_attempted_with_data(path):
    """True when an m2-summary.txt reports a FAILED sample-count check
    over real records (`status=failed reason=insufficient-samples` with
    observed>0 — run.sh writes the .txt INSTEAD of the .json on that
    path). LEGACY (pre-adaptive-window run dirs only; the harness now extends the sampling window for slow-ticking cells): the old fixed window under-counted slow-ticking
    cells: n>0 records with a failed sample-count status are healthy
    data, counted as PRESENT m2 evidence, while observed=0 stays a
    genuine gap."""
    try:
        first = Path(path).read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError):
        return False
    if not first:
        return False
    fields = dict(
        token.split("=", 1)
        for token in first[0].split()
        if "=" in token
    )
    if fields.get("status") != "failed":
        return False
    if fields.get("reason") != "insufficient-samples":
        return False
    try:
        return int(fields.get("observed", "0")) > 0
    except ValueError:
        return False


def _protocol_a_round_p99s(path, identity):
    """Round p99 values (ns) from a protocol-A summary's
    BENCH_MEASURE_A_RESULT sentinel line, or None when the sentinel is
    missing/unparseable — loud warn, the completeness gap stays
    (never a silent pass, never a poisoning partial value)."""
    try:
        text = Path(path).read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as e:
        _warn(f"cell {identity}/m2: unreadable protocol-a summary "
              f"({e}); leaving gap")
        return None
    sentinel = _MEASURE_A_SENTINEL.search(text)
    if not sentinel:
        status = ""
        failed = re.search(r"\bstatus=\S+", text)
        if failed:
            status = f" ({failed.group(0)})"
        _warn(f"cell {identity}/m2: no BENCH_MEASURE_A_RESULT sentinel "
              f"in {Path(path).name}{status}; leaving gap")
        return None
    # A file carrying both a sentinel and a failure status means run.sh
    # appended status=failed AFTER a partial sentinel print — treat the
    # round as failed, never harvest it (docstring contract).
    if re.search(r"\bstatus=\S+", text):
        _warn(f"cell {identity}/m2: sentinel present but status= line "
              f"also in {Path(path).name}; leaving gap")
        return None
    raw = _MEASURE_A_ROUND_P99S.search(sentinel.group(0))
    if not raw:
        _warn(f"cell {identity}/m2: sentinel lacks round_p99s_ns; "
              "leaving gap")
        return None
    vals = round_values(
        [v.strip() for v in raw.group(1).split(",") if v.strip()],
        f"{identity}/m2",
    )
    if not vals:
        _warn(f"cell {identity}/m2: empty or all-malformed "
              "round_p99s_ns; leaving gap")
        return None
    return vals


def _attempt_reason_line(text, marker):
    """First line containing `marker` (stripped), or None."""
    for line in text.splitlines():
        if marker in line:
            return line.strip()
    return None


def classify_m2_attempt(cell_round_dirs, identity):
    """Classify harness-written attempt evidence for one m2 cell.

    `cell_round_dirs` lists every existing round directory of the cell
    (nested and flat walk layouts alike); `identity` is the
    `<scenario>/<contender>` name used in warnings. Rules — exact
    substrings, never guesses:

    - `unconverged`: some round dir's protocol-a-summary.txt contains
      BOTH a `warmup failed-stability: <reason>` line (reason is
      `MessageBoundUnconverged` on historical runs, or
      `TimeBoundUnconverged` / `InsufficientSamples` on future
      benchwarmup runs — every reason is a warmup failure) AND
      `status=failed reason=measure-a-error`; reason is the exact
      status=failed line.
    - `attempted-timeout`: some round dir's exit-codes.txt contains
      `# probe reason: no BENCH_LATENCY within 30s timeout`; reason is
      that exact line.

    Returns `{"status": ..., "reason": ...}` for exactly one matched
    status, else None (the cell stays absent/MISSING). Fail-closed:
    both statuses across rounds (conflict), or evidence files matching
    neither rule (malformed/unrecognized), warn loudly naming the cell
    identity and artifact paths and return None — no publishable
    unknown status exists. Round dirs with no evidence files at all
    return None silently (a plain gap; the publish gate names it).
    """
    found = {}  # status -> (reason, artifact path); first match wins
    evidence = []
    for rdir in sorted(Path(p) for p in cell_round_dirs):
        ppath = rdir / "protocol-a-summary.txt"
        if ppath.is_file():
            evidence.append(ppath)
            try:
                text = ppath.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                text = ""
            if (
                "unconverged" not in found
                and _UNCONVERGED_STATUS in text
                and any(m in text for m in _UNCONVERGED_MARKERS)
            ):
                found["unconverged"] = (
                    _attempt_reason_line(text, _UNCONVERGED_STATUS),
                    ppath,
                )
        epath = rdir / "exit-codes.txt"
        if epath.is_file():
            evidence.append(epath)
            try:
                text = epath.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                text = ""
            if (
                "attempted-timeout" not in found
                and _ATTEMPT_TIMEOUT_MARKER in text
            ):
                found["attempted-timeout"] = (
                    _attempt_reason_line(text, _ATTEMPT_TIMEOUT_MARKER),
                    epath,
                )
    if len(found) > 1:
        artifacts = ", ".join(
            str(found[status][1])
            for status in ATTEMPT_STATUSES
            if status in found
        )
        _warn(
            f"cell {identity}/m2: conflicting attempt evidence "
            f"({' + '.join(sorted(found))}) in {artifacts}; leaving gap"
        )
        return None
    if found:
        status, (reason, _) = next(iter(found.items()))
        return {"status": status, "reason": reason}
    if evidence:
        _warn(
            f"cell {identity}/m2: attempt evidence matches no known "
            f"status in {', '.join(str(p) for p in evidence)}; "
            "leaving gap"
        )
    return None


def _native_m2_attempt_status(path):
    """Native ATTEMPTED status from a run.sh-written m2-summary.json
    (bd rc-audm.7). run.sh emits `{"status": <attempted-status>,
    "reason": <...>}` at measurement time when warmup unconverges
    (protocol A) or the first-success probe times out (protocol B);
    the summarizer PREFERs this field over deriving the same verdict
    from evidence artifacts. Returns `{"status", "reason"}` only for a
    parseable JSON object whose status is in ATTEMPT_STATUSES with a
    nonempty string reason — anything else (missing file, unparseable,
    unknown status, empty reason) returns None and the caller falls
    back to artifact derivation, keeping pre-native run dirs working.
    """
    try:
        data = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError):
        return None
    if not isinstance(data, dict):
        return None
    status = data.get("status")
    reason = data.get("reason")
    if status not in ATTEMPT_STATUSES:
        return None
    if not isinstance(reason, str) or not reason:
        return None
    return {"status": status, "reason": reason}


def _load_m2_round_cells(run_dir, digest_cache, scenarios):
    r"""(m2 cells, attempted identities) from the REAL per-round m2
    layout run.sh writes for BOTH protocols:

        <run>/m2-round-<r>/<scenario>/<contender>/m2-summary.json
        <run>/m2-round-<r>/<scenario>/<contender>/m2-summary.txt
            (protocol B — nested, identity from the path)
        <run>/m2-round-<r>/<scenario>_<contender>/protocol-a-summary.txt
            (protocol A — FLAT, run.sh writes
             cell_safe="${cell//\//_}"; identity via longest-prefix
             split against `scenarios`, round p99s parsed from the
             BENCH_MEASURE_A_RESULT sentinel)

    Each round's summary contributes its round_p99s_ns; rounds merge
    in round-index order into ONE cell's round_values per identity
    (median over the merged values), through the same `values` map
    regardless of protocol. Failure statuses and invalidated rounds
    contribute nothing (warn, no medians over partial data); a cell
    whose only evidence is an insufficient-samples .txt with observed>0
    (LEGACY shape — pre-adaptive-window run dirs only)
    is recorded in the attempted identities instead (see
    [`_m2_txt_attempted_with_data`]); a flat protocol-A dir without a
    parseable sentinel warns and stays a gap.

    Returns (measured m2 cells, LEGACY attempted identities,
    ATTEMPTED m2 cells). Every warm-applicable identity with at least
    one round dir in either layout but zero parsed summaries gets an
    attempted verdict: a native `status` field in the round's
    m2-summary.json (run.sh rc-audm.7) wins; otherwise the on-disk
    evidence is classified (`classify_m2_attempt`, the fallback for
    run dirs that predate the native field). A non-None verdict
    appends an attempted cell `{scenario, contender, metric: "m2",
    status, reason, rounds}` — NO latency fields.
    Measured identities keep today's shape; attempt evidence is
    ignored for them.
    """
    run_dir = Path(run_dir)
    rounds = []
    for entry in sorted(run_dir.iterdir()):
        match = _M2_ROUND_DIR.fullmatch(entry.name)
        if entry.is_dir() and match:
            rounds.append((int(match.group(1)), entry))
    rounds.sort()
    values = {}  # identity -> merged round p99s
    attempted = set()
    round_dirs = {}  # identity -> [round dir Paths, walk order]
    native_attempts = {}  # identity -> {"status", "reason"}; first wins
    for _, rdir in rounds:
        sdirs = sorted(p for p in rdir.iterdir() if p.is_dir())
        for sdir in sdirs:
            cdirs = sorted(p for p in sdir.iterdir() if p.is_dir())
            if not cdirs:
                # First-level dir with no contender children: a FLAT
                # protocol-A cell dir. Split, parse the sentinel, feed
                # the same values map — rounds merge identically.
                try:
                    scenario, contender = _split_flat_dir(
                        sdir.name, scenarios
                    )
                except ValueError as e:
                    _warn(
                        f"{sdir.relative_to(run_dir)}: {e}; "
                        "skipping (leaving gap)"
                    )
                    continue
                identity = f"{scenario}/{contender}"
                round_dirs.setdefault(identity, []).append(sdir)
                native = _native_m2_attempt_status(
                    sdir / "m2-summary.json"
                )
                if native is not None:
                    native_attempts.setdefault(identity, native)
                vals = _protocol_a_round_p99s(
                    sdir / "protocol-a-summary.txt", identity
                )
                if vals:
                    values.setdefault(identity, []).extend(vals)
                continue
            for cdir in cdirs:
                identity = f"{sdir.name}/{cdir.name}"
                round_dirs.setdefault(identity, []).append(cdir)
                data = None
                jpath = cdir / "m2-summary.json"
                if jpath.is_file():
                    try:
                        data = json.loads(
                            jpath.read_text(encoding="utf-8")
                        )
                    except (json.JSONDecodeError, UnicodeDecodeError):
                        _warn(
                            f"{cdir.relative_to(run_dir)}/m2-summary.json:"
                            " unparseable summary; skipping"
                        )
                native = _native_m2_attempt_status(jpath)
                if native is not None:
                    # Native attempted status (run.sh rc-audm.7):
                    # preferred over the generic status checks and the
                    # artifact derivation below.
                    native_attempts.setdefault(identity, native)
                elif isinstance(data, dict):
                    if data.get("status", "ok") != "ok":
                        _warn(f"cell {identity}/m2: status "
                              f"{data.get('status')!r}; skipping round")
                    elif data.get("is_invalidated", False):
                        _warn(f"cell {identity}/m2: invalidated; "
                              "skipping round")
                    else:
                        raw = data.get("round_p99s_ns")
                        vals = (
                            round_values(raw, f"{identity}/m2")
                            if isinstance(raw, list)
                            else []
                        )
                        if vals:
                            values.setdefault(identity, []).extend(vals)
                        else:
                            _warn(f"cell {identity}/m2: empty or "
                                  "all-malformed round values; skipping "
                                  "round")
                tpath = cdir / "m2-summary.txt"
                if tpath.is_file() and _m2_txt_attempted_with_data(tpath):
                    attempted.add(identity)
    cells = []
    for identity in sorted(values):
        scenario, _, contender = identity.partition("/")
        vals = values[identity]
        cells.append({
            "scenario": scenario,
            "contender": contender,
            "variant": "default",
            "payload_class": "shared",
            "metric": "m2",
            "round_values": vals,
            "median": float(statistics.median(vals)),
            "median_isolated": _median_isolated(vals),
            "unit": "ns",
            "input_sha256": _cached_input_sha256(
                digest_cache, scenario, "shared"
            ),
        })
    # Attempted cells: warm-applicable identities with round dirs but
    # zero parsed summaries get their status from the native
    # m2-summary.json field when present (run.sh rc-audm.7), else from
    # the evidence artifacts (`classify_m2_attempt` — fallback for run
    # dirs that predate the native field). Measured identities (in
    # `values`) keep today's shape — either source is ignored.
    attempt_cells = []
    for identity, rdirs in sorted(round_dirs.items()):
        if identity in values:
            continue
        if identity.partition("/")[0] not in WARM_APPLICABLE:
            continue
        verdict = native_attempts.get(identity)
        if verdict is None:
            verdict = classify_m2_attempt(rdirs, identity)
        if verdict is None:
            continue
        scenario, _, contender = identity.partition("/")
        attempt_cells.append({
            "scenario": scenario,
            "contender": contender,
            "metric": "m2",
            "status": verdict["status"],
            "reason": verdict["reason"],
            "rounds": len(rdirs),
        })
    return cells, sorted(attempted), attempt_cells


def _meta_scenarios(meta):
    """Scenario name list from meta's `scenarios` field (legacy metas:
    `subset`). A meta without either cannot pin the expected roster —
    a loud ValueError, never a silently vacuous roster."""
    raw = meta.get("scenarios") or meta.get("subset")
    scenarios = (
        [s.strip() for s in str(raw).split(",") if s.strip()]
        if raw
        else []
    )
    if not scenarios:
        raise ValueError(
            "meta must set `scenarios` (or legacy `subset`) so the "
            "expected-cell roster can be derived; without it record "
            "completeness cannot be checked"
        )
    return scenarios


def expected_roster(scenarios):
    """Sorted `<scenario>/<contender>` identities for the scenario set.

    Mirrors the harness asymmetry (run.sh SCENARIO_ARTIFACT_SET): full
    scenarios expect FULL_CONTENDERS (8), bridge scenarios expect
    BRIDGE_CONTENDERS (6: core 4 + node 2); reference scenarios
    additionally expect their HTTP_REFERENCE_CONTENDERS cell (currently
    only http-server → axum-bare): 5×8 + 2×6 + 1 reference = 53.
    Identities — not a count — so the publisher can name a missing cell
    even when every cell of a scenario is absent.
    """
    identities = []
    for scenario in scenarios:
        contenders = (
            BRIDGE_CONTENDERS
            if scenario in BRIDGE_SCENARIOS
            else FULL_CONTENDERS
        )
        contenders += HTTP_REFERENCE_CONTENDERS.get(scenario, ())
        identities.extend(f"{scenario}/{c}" for c in contenders)
    return sorted(identities)


def _run_date(run_dir, meta):
    """(ISO date, YYYYMMDD) derived from the run dir name, meta fallback."""
    match = _RUN_DIR_TS.match(Path(run_dir).name)
    if match:
        y, m, d = match.groups()
        return f"{y}-{m}-{d}", f"{y}{m}{d}"
    iso = meta.get("date")
    if iso:
        compact = iso[:10].replace("-", "")
        return iso[:10], compact
    raise ValueError(
        f"cannot derive run date from run dir {Path(run_dir).name!r}; "
        "set meta.date (ISO-8601)"
    )


def build_record(run_dir, meta):
    """Assemble the run.json object per benchmarks/records/SCHEMA.md.

    `meta` supplies git_commit, container_digest, era, protocol,
    host_provenance (plus optional date). `run_id` is REQUIRED for
    new runs (the launch timestamp, emitted by run-all.sh). Legacy
    metas may still carry `run_seq`, from which a
    `<YYYYMMDD>-v<N>` id is composed. The expected-cell roster is
    derived from meta's `scenarios` (legacy `subset`) and persisted as
    `expected_cells`; m2 evidence is harvested from the per-round
    layout (protocol B nested dirs; protocol A flat cell dirs — see
    [`_load_m2_round_cells`]) and
    insufficient-samples-with-data cells (LEGACY shape,
    pre-adaptive-window run dirs only) are persisted as
    `m2_attempted_cells`. Warm-applicable m2 identities whose evidence
    classifies (unconverged / attempted-timeout sentinels, see
    `classify_m2_attempt`) enter `cells` as ATTEMPTED cells
    (status/reason/rounds, no latency fields; schema_version 2).
    Completeness is NOT judged here — publish
    fails closed on gaps; summarize stays usable on partial/smoke
    runs. Ratios are NOT computed here — main() fills them via
    compute_ratios so the builder stays subprocess-free and
    deterministic.
    """
    date, compact = _run_date(run_dir, meta)
    run_id = meta.get("run_id")
    if run_id is None:
        run_seq = meta.get("run_seq")
        if run_seq is None:
            raise ValueError(
                "meta must set run_id (or run_seq to compose "
                "<YYYYMMDD>-v<N>); no default sequence fallback"
            )
        run_id = f"{compact}-v{run_seq}"
    digest_cache = {}
    scenarios = set(_meta_scenarios(meta))
    m2_cells, m2_attempted, m2_attempt_cells = _load_m2_round_cells(
        run_dir, digest_cache, scenarios
    )
    try:
        cells = load_cells(run_dir, meta)
    except ValueError:
        # A pure-m2 run dir holds no flat m1/m3/m4 evidence at all —
        # the nested m2 walk above IS the record content. Any other
        # 0-cell run dir stays a loud error (never an empty record).
        if not m2_cells and not m2_attempted and not m2_attempt_cells:
            raise
        cells = []
    roster = expected_roster(sorted(scenarios))
    # Attempted cells carry status/reason/rounds instead of the
    # measured latency fields, so the sort key falls back to "" for
    # the shape-only variant/payload_class keys.
    cells = sorted(
        cells + m2_cells + m2_attempt_cells,
        key=lambda c: (
            c["scenario"],
            c["contender"],
            c.get("variant", ""),
            c.get("payload_class", ""),
            c["metric"],
        ),
    )
    return {
        "schema_version": SCHEMA_VERSION,
        "run_id": run_id,
        "era": str(meta["era"]),
        "date": date,
        "git_commit": meta["git_commit"],
        "container_digest": meta.get("container_digest"),
        "host_provenance": meta["host_provenance"],
        "protocol": meta["protocol"],
        "cells": cells,
        "expected_cells": roster,
        "m2_attempted_cells": m2_attempted,
        "ratios": [],
    }


def _aggregate_ratios_argv():
    spec = os.environ.get("BENCH_AGGREGATE_RATIOS_BIN", DEFAULT_AGGREGATE_RATIOS)
    return shlex.split(spec)


def degenerate_pair_contenders(contenders):
    """Contenders excluded from ratios by the DEGENERATE-PAIR RULE.

    `contenders` are the ratio-eligible contender names of ONE
    scenario (the m3 cells compute_ratios enumerates). A contender is
    degenerate when it belongs to Pair A/B (PAIR_OF) and its pair
    contributes fewer than two cells there: it is reported
    unpaired/context-only and never enters a ratio as numerator or
    denominator. Contenders outside the A/B roster (node family,
    axum-bare reference) are never degenerate — the rule governs pair
    membership, not roster size.
    """
    names = set(contenders)
    pair_counts = {}
    for contender in names:
        pair = PAIR_OF.get(contender)
        if pair is not None:
            pair_counts[pair] = pair_counts.get(pair, 0) + 1
    return {
        contender
        for contender in names
        if PAIR_OF.get(contender) is not None
        and pair_counts[PAIR_OF[contender]] < 2
    }


def _ratio_row(row, scenario, numerator, denominator):
    """One aggregate-ratios JSON row normalized to SCHEMA vocabulary.

    The live binary reports numerator/denominator as CELL-DIR
    basenames (`<scenario>_<contender>`, e.g.
    `http-server_rust-camel-lib`); run.json's `ratios` speak bare
    contender names (SCHEMA.md). The names are overwritten with the
    contenders chosen here, and if the binary reported the pair in
    the opposite direction the values are mirrored with them —
    ratio(A,B) = 1/ratio(B,A), and the CI bounds swap under
    inversion. Values are guaranteed positive: the binary rejects
    non-positive per-round means before any math runs. All other
    fields (e.g. `method`) pass through verbatim.

    `degenerate` is RECOMPUTED from the FINAL (post-mirror) values
    rather than trusted from the binary: inversion preserves exact
    equality (both sides of the collapse go through the same 1/x), so
    the flag survives mirroring by construction and always matches
    what the published values show — including legacy rows that lack
    the field entirely.
    """
    num_dir = f"{scenario}_{numerator}"
    den_dir = f"{scenario}_{denominator}"
    got = str(row.get("numerator", ""))
    out = dict(row)
    if got == den_dir:
        out["point"] = 1.0 / row["point"]
        out["ci_lo"] = 1.0 / row["ci_hi"]
        out["ci_hi"] = 1.0 / row["ci_lo"]
    elif got != num_dir:
        raise RuntimeError(
            f"aggregate-ratios returned unexpected numerator {got!r}; "
            f"expected {num_dir!r} or {den_dir!r}"
        )
    out["numerator"] = numerator
    out["denominator"] = denominator
    out["degenerate"] = (
        out["ci_lo"] == out["point"] or out["ci_hi"] == out["point"]
    )
    return out


def compute_ratios(record, run_dir=None):
    """Ratio rows via `bench-loadgen aggregate-ratios --json` (no local math).

    Per scenario, the numerator is `rust-camel-lib` when that contender
    was measured (pairing rule pinned in SCHEMA.md), else the
    alphabetically first contender; it is paired against each remaining
    contender in alphabetical order — after DEGENERATE-PAIR-RULE
    exclusion (`degenerate_pair_contenders`: a contender whose pair has
    no other measured cell in the scenario is context-only and never
    enters a ratio). The binary receives the FLAT cell
    dirs (`<run_dir>/<scenario>_<contender>/m3-summary.json`); it
    needs `measurement_order.json` at the run root (provenance
    validation) and prints a single JSON object per invocation whose
    numerator/denominator are cell-dir basenames — [`_ratio_row`]
    normalizes those to the bare contender names. Rows are sorted by
    (numerator, denominator, metric).
    """
    if run_dir is None:
        raise ValueError("compute_ratios needs run_dir to locate m3-summary.json")
    base_argv = _aggregate_ratios_argv()
    cells = [c for c in record["cells"] if c["metric"] == "m3"]
    ratios = []
    for scenario in sorted({c["scenario"] for c in cells}):
        contenders = sorted(
            c["contender"] for c in cells if c["scenario"] == scenario
        )
        # DEGENERATE-PAIR RULE (see PAIR_OF): a lone-pair cell is
        # context-only — never numerator, never denominator. Hoisted
        # once per scenario (same set emit_summary labels unpaired).
        degenerate = degenerate_pair_contenders(contenders)
        pairable = [c for c in contenders if c not in degenerate]
        if not pairable:
            # Every measured cell of this scenario is a lone-pair cell:
            # no valid ratio exists — context-only, skip the scenario.
            continue
        numerator = (
            PREFERRED_NUMERATOR
            if PREFERRED_NUMERATOR in pairable
            else pairable[0]
        )
        for denominator in pairable:
            if denominator == numerator:
                continue
            argv = base_argv + [
                str(Path(run_dir) / f"{scenario}_{numerator}" / "m3-summary.json"),
                str(Path(run_dir) / f"{scenario}_{denominator}" / "m3-summary.json"),
                "--json",
            ]
            proc = subprocess.run(
                argv, capture_output=True, text=True, check=True
            )
            parsed = json.loads(proc.stdout)
            for row in (parsed if isinstance(parsed, list) else [parsed]):
                ratios.append(
                    _ratio_row(row, scenario, numerator, denominator)
                )
    ratios.sort(key=lambda r: (r["numerator"], r["denominator"], r["metric"]))
    return ratios


def _dump(record):
    return json.dumps(record, sort_keys=True, indent=2) + "\n"


def emit_json(record, out_dir):
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    path = out_dir / "run.json"
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(_dump(record))
    return path


def _fmt(value):
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        return repr(float(value))
    return str(value)


def emit_summary(record, out_dir):
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    lines = [
        f"# Run {record['run_id']}",
        "",
        f"- date: {record['date']}",
        f"- era: {record['era']}",
        f"- git_commit: {record['git_commit']}",
        "",
    ]
    by_metric = {}
    for cell in record["cells"]:
        by_metric.setdefault(cell["metric"], []).append(cell)
    for metric in sorted(by_metric):
        rows = sorted(
            by_metric[metric],
            key=lambda c: (c["scenario"], c["contender"]),
        )
        # Measured rows carry a median. Valid attempted cells render
        # in the attempted section below. A cell with neither (an
        # invalid hand-built shape) renders nowhere here — publish
        # rejects it, so it never reaches a published summary.
        measured = [
            c for c in rows if "status" not in c and "median" in c
        ]
        attempted = [c for c in rows if "status" in c]
        if measured:
            lines.append(
                f"## Metric {metric} ({measured[0].get('unit', '')})"
            )
            lines.append("")
            lines.append(
                "| scenario | contender | median | median_isolated |"
            )
            lines.append("| --- | --- | --- | --- |")
            for c in measured:
                lines.append(
                    f"| {c['scenario']} | {c['contender']}"
                    f" | {_fmt(c['median'])}"
                    # Pre-field shapes: compute from the cell's own
                    # round_values (never '-' for computable unknowns).
                    f" | {'true' if _resolved_median_isolated(c) else '-'} |"
                )
            lines.append("")
            if any(_resolved_median_isolated(c) for c in measured):
                lines += [
                    "- `median_isolated: true` median falls in a sparse"
                    " gap of its own round sample (small-n multimodal"
                    " rounds) — it represents no cluster; consult"
                    " `round_values` or re-run; see SCHEMA.md"
                    ' "`median_isolated`".',
                    "",
                ]
        if attempted:
            # ATTEMPTED cells (schema_version 2): no numeric columns —
            # identity, derived status and the exact sentinel reason
            # line, sorted by scenario/contender after the measured
            # rows of this metric. Status/reason via .get: invalid
            # hand-built shapes render, publish rejects them.
            lines.append(f"## Metric {metric} attempted")
            lines.append("")
            lines.append("| cell | metric | status | reason |")
            lines.append("| --- | --- | --- | --- |")
            for c in attempted:
                lines.append(
                    f"| {c['scenario']}/{c['contender']} | {metric}"
                    f" | attempted ({c.get('status', '')})"
                    f" | {c.get('reason', '')} |"
                )
            lines.append("")
    # DEGENERATE-PAIR RULE (e_opus fixture-shape ruling item 3; see
    # PAIR_OF): a measured cell whose pair has no other measured cell
    # in the scenario is reported unpaired (context-only) so no reader
    # mistakes it for a ratio participant. Same m3 enumeration as
    # compute_ratios, so the label set matches the exclusion set.
    unpaired = []
    for scenario in sorted({
        c["scenario"] for c in record["cells"] if c["metric"] == "m3"
    }):
        contenders = sorted(
            c["contender"]
            for c in record["cells"]
            if c["metric"] == "m3" and c["scenario"] == scenario
        )
        for contender in sorted(degenerate_pair_contenders(contenders)):
            unpaired.append((scenario, contender, PAIR_OF[contender]))
    if unpaired:
        lines += [
            "## Unpaired (context-only)",
            "",
            "Sole measured cell of its pair in the scenario"
            " (DEGENERATE-PAIR RULE): excluded from every ratio.",
            "",
            "| scenario | contender | pair |",
            "| --- | --- | --- |",
        ]
        lines += [
            f"| {scenario} | {contender} | {pair} |"
            for scenario, contender, pair in unpaired
        ]
        lines.append("")
    if record["ratios"]:
        lines.append("## Ratios")
        lines.append("")
        lines.append(
            "| numerator | denominator | metric | point | ci_lo | ci_hi"
            " | degenerate | method |"
        )
        lines.append("| --- | --- | --- | --- | --- | --- | --- | --- |")
        for r in record["ratios"]:
            lines.append(
                "| {numerator} | {denominator} | {metric} | {point}"
                " | {ci_lo} | {ci_hi} | {degenerate} | {method} |".format(
                    numerator=r["numerator"],
                    denominator=r["denominator"],
                    metric=r["metric"],
                    point=_fmt(r["point"]),
                    ci_lo=_fmt(r["ci_lo"]),
                    ci_hi=_fmt(r["ci_hi"]),
                    # Pre-field rows: recompute from the row's own
                    # bounds (never '-' for computable unknowns).
                    degenerate="true" if _resolved_degenerate(r) else "-",
                    method=r["method"],
                )
            )
        lines.append("")
    # Reader caveat (papal review finding C): rust-camel-cli warm medians
    # are the interpreted-YAML + embedded-script-engine per-tick cost —
    # categorically different from the compiled-lib path. Emit whenever a
    # cli cell appears so no reader mis-reads it as "rust-camel is slow".
    if any(c["contender"] == "rust-camel-cli" for c in record["cells"]):
        lines += [
            "## Reading the rust-camel-cli rows",
            "",
            "- warm (m2) medians for `rust-camel-cli` measure the",
            "  interpreted-YAML route + embedded script-engine cost per",
            "  exchange — the authoring-layer tax — not the compiled",
            "  engine. Compare against `rust-camel-lib` for the engine",
            "  itself.",
            "",
        ]
    path = out_dir / "summary.md"
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))
    return path


def _run_id_seq(run_id):
    """Numeric sequence of a `<YYYYMMDD>-v<N>` run_id, -1 otherwise.

    Sorting same-date ties by this sequence (v2 before v10) is what
    plain lexicographic order would invert.
    """
    match = re.fullmatch(r"\d{8}-v(\d+)", str(run_id))
    return int(match.group(1)) if match else -1


def sort_index_entries(runs):
    """SCHEMA.md index order: date ascending, same-date ties by
    run_id sequence (then run_id for total determinism)."""
    return sorted(
        runs,
        key=lambda e: (
            e["date"],
            _run_id_seq(e.get("run_id", "")),
            e.get("run_id", ""),
        ),
    )


def load_index(records_dir):
    """Load records/index.json; seed the v1 object when absent."""
    path = Path(records_dir) / "index.json"
    if not path.is_file():
        return {"index_schema_version": INDEX_SCHEMA_VERSION, "runs": []}
    index = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(index, dict) or not isinstance(index.get("runs"), list):
        raise ValueError(
            f"{path}: index must be an object with a 'runs' array "
            f"(index_schema_version {INDEX_SCHEMA_VERSION})"
        )
    return index


def index_entry(record):
    """Index entry for a run.json object (SCHEMA.md `index.json`).

    `scenarios` is derived from the cells' scenario names
    (comma-joined, sorted); `path` is relative to records/ and points
    at the run DIRECTORY. (The field was `subset` pre-2026-08-31;
    renamed with the named-subset retirement — the index was empty,
    so no back-compat shim is needed.)
    """
    scenarios = sorted({c["scenario"] for c in record.get("cells", [])})
    return {
        "run_id": record["run_id"],
        "date": record["date"],
        "era": str(record["era"]),
        "git_commit": record["git_commit"],
        "scenarios": ",".join(scenarios),
        "path": f"{record['run_id']}/",
    }


def _dir_snapshot(path):
    """{relative name: bytes} for every file under path (recursive)."""
    path = Path(path)
    return {
        str(p.relative_to(path)): p.read_bytes()
        for p in sorted(path.rglob("*"))
        if p.is_file()
    }


def m2_cell_present(cell: dict) -> bool:
    """Valid m2 cell shape (schema_version 2): MEASURED or ATTEMPTED.

    MEASURED — `round_values`, `median` and `unit` all present and no
    `status` field (identical to the v1 shape). ATTEMPTED — `status`
    in ATTEMPT_STATUSES, a nonempty string `reason`, a positive
    integer `rounds` count (bools excluded), and NO latency fields.
    Everything else — unknown status, empty/missing reason, status
    mixed with latency fields, missing/non-positive/boolean rounds, a
    bare {scenario, contender, metric} cell — is invalid and counts
    as MISSING (the publish gate fails closed on it).
    """
    if not isinstance(cell, dict):
        return False
    latency = ("round_values", "median", "unit")
    has_latency = any(key in cell for key in latency)
    if "status" not in cell:
        return all(key in cell for key in latency)
    if cell.get("status") not in ATTEMPT_STATUSES or has_latency:
        return False
    reason = cell.get("reason")
    rounds = cell.get("rounds")
    return (
        isinstance(reason, str)
        and bool(reason)
        and isinstance(rounds, int)
        and not isinstance(rounds, bool)
        and rounds > 0
    )


def _m2_presence_state(identity, m2_cells, legacy_attempted):
    """m2 presence verdict for one roster identity:
    `"measured"` | `"attempted"` | `None`.

    measured — a valid MEASURED m2 cell exists (measured wins; attempt
    evidence and the legacy list are ignored). attempted — no measured
    cell, but a valid ATTEMPTED m2 cell exists or the identity is in
    the LEGACY `m2_attempted_cells` list. None — no present m2
    evidence at all (a completeness gap for warm-applicable
    scenarios). Invalid cell shapes are skipped by [`m2_cell_present`],
    never counted. Shared by `completeness_gaps` and
    `_m2_presence_counts` (bd rc-u047) so the two walks cannot drift.
    """
    present = [
        cell for cell in m2_cells if m2_cell_present(cell)
    ]
    if any("status" not in cell for cell in present):
        return "measured"
    if present or identity in legacy_attempted:
        return "attempted"
    return None


def completeness_gaps(record):
    """Missing `<scenario>/<contender>/<metric>` names vs the roster.

    A record is COMPLETE iff every expected cell (run.json
    `expected_cells`) has m1 data, plus m2 data when the scenario's
    warm concept applies (WARM_APPLICABLE; `startup-minimal` is
    cold-only — n/a). A wholly absent cell yields its m1 line (and its
    m2 line for warm scenarios): validation runs against the EXPECTED
    roster, so a fully missing scenario still has every cell named.
    An m2 identity is present iff one of its m2 cells has a valid
    shape (see [`m2_cell_present`]) or the identity is listed in
    `m2_attempted_cells` (n>0 records behind a failed sample-count
    status — LEGACY shape, pre-adaptive-window run dirs only). An
    invalid attempted shape (unknown status, empty reason, status
    mixed with latency fields) counts as MISSING. Returns the gap
    names in roster order (deterministic).
    """
    expected = record.get("expected_cells") or []
    attempted = set(record.get("m2_attempted_cells") or [])
    observed = {}  # identity -> {metric: [cell, ...]}
    for cell in record.get("cells", []):
        scenario = cell.get("scenario")
        contender = cell.get("contender")
        if not scenario or not contender:
            continue
        key = f"{scenario}/{contender}"
        observed.setdefault(key, {}).setdefault(
            cell.get("metric"), []
        ).append(cell)
    gaps = []
    for identity in expected:
        scenario = str(identity).partition("/")[0]
        metrics = observed.get(identity, {})
        if "m1" not in metrics:
            gaps.append(f"{identity}/m1")
        if (
            scenario in WARM_APPLICABLE
            and _m2_presence_state(
                identity, metrics.get("m2", []), attempted
            )
            is None
        ):
            gaps.append(f"{identity}/m2")
    return gaps


def _m2_presence_counts(record):
    """(total, measured, attempted) over the warm-applicable roster.

    total counts every `expected_cells` identity whose scenario is
    warm-applicable (WARM_APPLICABLE). measured counts identities
    present through a valid MEASURED m2 cell (attempt evidence is
    ignored — measured wins); attempted counts those present through
    a valid ATTEMPTED m2 cell or the LEGACY `m2_attempted_cells`
    list. On a publishable (complete) record,
    measured + attempted == total.
    """
    expected = record.get("expected_cells") or []
    legacy = set(record.get("m2_attempted_cells") or [])
    m2_by_identity = {}
    for cell in record.get("cells", []):
        if cell.get("metric") != "m2":
            continue
        identity = f"{cell.get('scenario')}/{cell.get('contender')}"
        m2_by_identity.setdefault(identity, []).append(cell)
    total = measured = attempted = 0
    for identity in expected:
        if str(identity).partition("/")[0] not in WARM_APPLICABLE:
            continue
        total += 1
        state = _m2_presence_state(
            identity, m2_by_identity.get(identity, []), legacy
        )
        if state == "measured":
            measured += 1
        elif state == "attempted":
            attempted += 1
    return total, measured, attempted


def _print_m2_split(record):
    """Success-output split line: present warm-applicable m2 cells,
    measured vs attempted."""
    total, measured, attempted = _m2_presence_counts(record)
    print(
        f"present m2 {measured + attempted}/{total}: "
        f"{measured} measured, {attempted} attempted"
    )


def publish_run(record_dir, records_dir):
    """Copy a summarized record dir into records/ and rebuild the index.

    The source must be a VALIDATED run dir (contains run.json with the
    SCHEMA.md identity fields) AND complete against its
    `expected_cells` roster (see [`completeness_gaps`]) — incomplete
    records exit 1 naming every missing scenario/contender/metric; a
    missing or malformed roster is a malformed record (exit 2). A
    duplicate run_id with different content is refused (exit 2);
    identical content is a no-op success (exit 0) that also reconciles
    a missing index entry. Returns the process exit code.
    """
    record_dir = Path(record_dir)
    records_dir = Path(records_dir)
    run_json = record_dir / "run.json"
    if not run_json.is_file():
        print(
            f"error: {run_json}: not a summarized run dir (no run.json); "
            "run summarize mode first",
            file=sys.stderr,
        )
        return 2
    try:
        record = json.loads(run_json.read_text(encoding="utf-8"))
    except json.JSONDecodeError as e:
        print(f"error: {run_json}: invalid JSON ({e})", file=sys.stderr)
        return 2
    for key in ("run_id", "date", "era", "git_commit"):
        if key not in record:
            print(f"error: {run_json}: missing {key!r}", file=sys.stderr)
            return 2
    run_id = record["run_id"]
    roster = record.get("expected_cells")
    if not isinstance(roster, list) or not all(
        isinstance(identity, str) and "/" in identity
        for identity in roster
    ):
        print(
            f"error: {run_json}: missing or malformed 'expected_cells' "
            "roster (sorted scenario/contender identities); re-run "
            "summarize on the raw run dir",
            file=sys.stderr,
        )
        return 2
    gaps = completeness_gaps(record)
    if gaps:
        print(
            f"error: refusing to publish incomplete record {run_id}: "
            f"{len(gaps)} missing cell metric(s) against the expected "
            "roster:",
            file=sys.stderr,
        )
        for gap in gaps:
            print(f"error:   missing {gap}", file=sys.stderr)
        return 1
    dest = records_dir / run_id
    if dest.exists():
        if _dir_snapshot(dest) != _dir_snapshot(record_dir):
            print(
                f"error: refusing to publish run {run_id}: {dest} exists "
                "with different content",
                file=sys.stderr,
            )
            return 2
        # Identical content: no-op success, but reconcile a missing
        # index entry (hand-deleted or drifted) so the index stays
        # authoritative over the run dirs.
        index = load_index(records_dir)
        if any(r.get("run_id") == run_id for r in index["runs"]):
            print(f"already published, identical: {dest}")
            _print_m2_split(record)
            return 0
        entry = index_entry(record)
        runs = [r for r in index["runs"] if r.get("run_id") != run_id]
        runs.append(entry)
        index["runs"] = sort_index_entries(runs)
        with open(
            records_dir / "index.json", "w", encoding="utf-8", newline="\n"
        ) as f:
            f.write(_dump(index))
        print(f"already published, identical: {dest}")
        _print_m2_split(record)
        print(f"reconciled missing index entry for {run_id}")
        return 0
    records_dir.mkdir(parents=True, exist_ok=True)
    shutil.copytree(record_dir, dest)
    index = load_index(records_dir)
    entry = index_entry(record)
    runs = [r for r in index["runs"] if r.get("run_id") != run_id]
    runs.append(entry)
    index["runs"] = sort_index_entries(runs)
    with open(
        records_dir / "index.json", "w", encoding="utf-8", newline="\n"
    ) as f:
        f.write(_dump(index))
    print(f"published {dest}")
    _print_m2_split(record)
    print(f"updated {records_dir / 'index.json'}")
    return 0


def _index_dir_orphans(records_dir, run_dirs, index):
    """Orphan descriptions from the index<->run-dirs cross-check.

    Every run dir (contains run.json) must have an index entry whose
    path matches it, and every index entry's path must resolve to a
    run dir. Returns a list of human-readable orphan descriptions
    (empty when the two sides are consistent).
    """
    index_paths = {str(e.get("path", "")).rstrip("/") for e in index["runs"]}
    orphans = []
    for run_dir in run_dirs:
        if run_dir.name not in index_paths:
            orphans.append(f"run dir {run_dir.name}/ has no index entry")
    dir_names = {d.name for d in run_dirs}
    for entry in index["runs"]:
        name = str(entry.get("path", "")).rstrip("/")
        if name not in dir_names:
            orphans.append(f"index entry {name!r} has no run dir")
    return orphans


def check_records(records_dir):
    """Verify records/ consistency: index<->dirs, digest pinning,
    index<->run.json identity, and summary<->run.json.

Guards, all exit 1 naming the offender on failure:
    1. A nonexistent records dir is an error, never a silent green.
    2. Cross-check index.json against the run dirs — every run dir
       (contains run.json) must have an index entry with a matching
       path, and every index entry's path must resolve to a run dir.
    3. Digest-pinned runner: a record whose `container_digest` is
       not a pinned digest reference (`sha256:<64hex>` or
       `<repo>@sha256:<64hex>`), is not a string or null (type
       hole), or is empty/null while
       `host_provenance.containerized` is true, is rejected —
       mutable tags, malformed references, malformed types, and
       digest-less containerized runs never pass the guard.
    4. Each index entry's date/era/git_commit must equal the values
       in the entry's run.json.
    5. Regenerate every summary.md from its sibling run.json and
       byte-diff (hand-edited summaries are forbidden).
    A records dir with zero run.json files and an empty index is a
    green no-op (exit 0). Returns the process exit code.
    """
    records_dir = Path(records_dir)
    if not records_dir.is_dir():
        print(f"error: records dir not found: {records_dir}", file=sys.stderr)
        return 1
    run_dirs = []
    for entry in sorted(records_dir.iterdir()):
        if entry.is_dir():
            if not (entry / "run.json").is_file():
                print(
                    f"error: unexpected directory without run.json in records/: {entry.name}/",
                    file=sys.stderr,
                )
                return 1
            run_dirs.append(entry)
        elif entry.name not in ALLOWED_RECORDS_FILES:
            print(
                f"error: unexpected top-level file in records/: {entry.name}",
                file=sys.stderr,
            )
            return 1
    index = load_index(records_dir)
    orphans = _index_dir_orphans(records_dir, run_dirs, index)
    if orphans:
        for name in orphans:
            print(f"error: index/dir mismatch: {name}", file=sys.stderr)
        return 1
    if not run_dirs:
        print("check: no published run.json files; nothing to verify")
        return 0
    index_by_path = {
        str(e.get("path", "")).rstrip("/"): e for e in index["runs"]
    }
    problems = []
    with tempfile.TemporaryDirectory() as tmp:
        for run_dir in run_dirs:
            try:
                record = json.loads(
                    (run_dir / "run.json").read_text(encoding="utf-8")
                )
            except Exception as e:
                problems.append(
                    f"{run_dir}/run.json: cannot parse record ({e})"
                )
                continue
            name = str(record.get("run_id") or run_dir.name)
            # Identity: the index entry must agree with run.json.
            entry = index_by_path.get(run_dir.name, {})
            for field in ("date", "era", "git_commit"):
                if entry.get(field) != record.get(field):
                    problems.append(
                        f"index entry {name}: {field} "
                        f"{entry.get(field)!r} != run.json "
                        f"{record.get(field)!r}"
                    )
            # Digest-pinned runner (mutable tags and malformed
            # references forbidden; the field itself must be a string
            # or null — any other JSON type is a malformed record,
            # not an acceptable digest).
            digest = record.get("container_digest")
            containerized = bool(
                (record.get("host_provenance") or {}).get("containerized")
            )
            if digest is not None and not isinstance(digest, str):
                problems.append(
                    f"record {name}: container_digest must be a string "
                    f"or null, got {type(digest).__name__}"
                )
            elif isinstance(digest, str) and not re.fullmatch(
                r"(?:sha256:[0-9a-f]{64}|[^@]+@sha256:[0-9a-f]{64})",
                digest,
            ):
                problems.append(
                    f"record {name}: container_digest is a mutable tag "
                    f"or malformed reference ({digest!r}); record the "
                    "pinned sha256 digest"
                )
            elif containerized and not digest:
                problems.append(
                    f"record {name}: containerized run has an empty "
                    "container_digest; record the pinned sha256 digest"
                )
            try:
                out = Path(tmp) / run_dir.name
                emit_summary(record, out)
                generated = (out / "summary.md").read_bytes()
            except Exception as e:
                problems.append(
                    f"{run_dir}/run.json: cannot regenerate summary ({e})"
                )
                continue
            published = run_dir / "summary.md"
            if not published.is_file() or published.read_bytes() != generated:
                problems.append(
                    "summary does not match run.json "
                    f"(hand-edited?): {published}"
                )
    if problems:
        for name in problems:
            print(f"error: {name}", file=sys.stderr)
        return 1
    print(f"check: {len(run_dirs)} summaries match their run.json")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=(
            "Build run.json + summary.md from a harness run dir; "
            "publish records and guard generated summaries."
        )
    )
    parser.add_argument(
        "--run-dir",
        help="run output directory (summarize) or summarized record "
        "dir containing run.json (publish)",
    )
    parser.add_argument("--meta", help="meta JSON path (summarize mode)")
    parser.add_argument(
        "--out-dir", help="record output directory (summarize mode)"
    )
    parser.add_argument(
        "--publish",
        action="store_true",
        help="publish a summarized record dir into --records-dir",
    )
    parser.add_argument(
        "--records-dir",
        type=Path,
        default=DEFAULT_RECORDS_DIR,
        help="records directory for --publish "
        f"(default: {DEFAULT_RECORDS_DIR})",
    )
    parser.add_argument(
        "--check",
        type=Path,
        metavar="RECORDS_DIR",
        help="verify every summary.md regenerates from its run.json",
    )
    args = parser.parse_args(argv)

    if args.check is not None:
        return check_records(args.check)
    if args.publish:
        if args.run_dir is None:
            parser.error(
                "--publish requires --run-dir (summarized record dir)"
            )
        return publish_run(args.run_dir, args.records_dir)
    if args.run_dir is None or args.meta is None or args.out_dir is None:
        parser.error(
            "summarize mode requires --run-dir, --meta and --out-dir "
            "(or use --publish / --check)"
        )

    try:
        meta = json.loads(Path(args.meta).read_text(encoding="utf-8"))
        record = build_record(args.run_dir, meta)
        record["ratios"] = compute_ratios(record, run_dir=args.run_dir)
    except (ValueError, RuntimeError, OSError, subprocess.CalledProcessError) as e:
        # Loud, non-zero, no empty record emitted (0-cell run dirs,
        # unresolvable cell dirs, bad meta, delegation-binary
        # failures) — a traceback adds nothing.
        print(f"error: {e}", file=sys.stderr)
        return 1
    run_json = emit_json(record, args.out_dir)
    summary_md = emit_summary(record, args.out_dir)
    print(f"wrote {run_json}")
    print(f"wrote {summary_md}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
