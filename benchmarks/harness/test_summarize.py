"""Tests for summarize.py — stdlib unittest, synthetic fixtures only."""
import contextlib
import io
import json
import os
import re
import sys
import shutil
import stat
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import summarize

META = {
    "era": "2",
    "git_commit": "a" * 40,
    "container_digest": None,
    "run_id": "20260905T150000Z",
    # Roster vocabulary for expected_cells (run-all.sh records the
    # ACTIVE scenario set; make_run measures exactly these two).
    "scenarios": "startup-minimal,t2-json",
    "protocol": {
        "rounds": 2,
        "duration_secs": 10.0,
        "warmup_secs": 2.0,
        "order_seed": 0,
    },
    "host_provenance": {
        "cpu_model": "test-cpu",
        "cores": 8,
        "kernel": "test-kernel",
        "containerized": False,
        "load": {
            "one": 0.1,
            "five": 0.2,
            "fifteen": 0.3,
        },
    },
}

# Goldens mirrored from payload.rs (change bench-missing-cells): the
# t2-json era-default 32 KiB canonical body and the split-aggregate
# canonical array. The validating stub prints these for `shared`, so
# assertions in this file pin the REAL binary contract, not a fantasy
# digest.
T2_JSON_SHARED_GOLDEN = (
    "a0db69e1146a29b0b25ca22435e51f39e271ecb1ac4ec1cee0ead3212eae10e9"
)
SPLIT_AGGREGATE_GOLDEN = (
    "123444b475c48473309ed966eb69896c6725429021a5a5d2e0eaa0a77a159316"
)
# Distinct marker for numeric (axis) classes so tests can tell the
# shared branch from the numeric branch of the stub.
STUB_NUMERIC_DIGEST_HEX = "cd" * 32

# Real era-2 record round_values pinned as regression fixtures
# (bd rc-o9rwn): run-1 t2-realistic-eip m2 node-native is bimodal
# with the published median 9337 in the gap between the ~6.8us and
# ~16.5us modes; run-2 is tight at the high mode; the run-1 cli
# vector's median sits AT the low mode (one-sided gap); the run-1
# fastify vector is a gradual spread.
RUN1_NODE_NATIVE_M2 = [6673, 6883, 9337, 16501, 16581]
RUN2_NODE_NATIVE_M2 = [16521, 16721, 16701, 16701, 16260]
RUN1_CLI_M2 = [91792, 92152, 99626, 311553, 327792]
RUN1_FASTIFY_M2 = [7094, 9818, 10870, 11261, 16852]


# Real era-1 run dir (git-tracked regression fixture): flat
# `<scenario>_<contender>/` cell dirs holding m3+m4 summaries with
# `cell` fields in slash form, NO samples.txt, plus measurement_order
# and provenance at the run root.
ERA1_FIXTURE = (
    Path(__file__).resolve().parent.parent
    / "attic" / "results-era-1" / "20260723T161422Z"
)


def make_run(root):
    r"""Synthetic run dir matching the REAL run.sh output layout.

    Every artifact lives in a FLAT `<scenario>_<contender>/` cell dir
    at the run root (run.sh does `cell_safe="${cell//\//_}"`). Two
    scenarios: `t2-json` (has a canonical payload contract — the
    stub returns a digest) and `startup-minimal` (no canonical payload
    contract — the stub fails with `unknown scenario`, so the cell
    records `input_sha256: null`).
    """
    run = root / "20260905T120000Z"
    for scenario, contenders in (
        ("t2-json", (
            ("rust-camel-lib", [100.0, 102.0]),
            ("camel-standalone-dsl", [50.0, 51.0]),
        )),
        ("startup-minimal", (("rust-camel-lib", [10.0, 11.0]),)),
    ):
        for contender, means in contenders:
            cell = run / f"{scenario}_{contender}"
            cell.mkdir(parents=True)
            (cell / "m3-summary.json").write_text(
                json.dumps({
                    "cell": f"{scenario}/{contender}",
                    "status": "ok",
                    "median_mean_msgs_per_sec": sum(means) / len(means),
                    "min_mean": min(means),
                    "max_mean": max(means),
                    "per_round_means": means,
                    "rounds": 2,
                    "duration_secs": 10.0,
                    "warmup_secs": 2.0,
                }),
                encoding="utf-8",
            )
    m1 = run / "t2-json_rust-camel-lib"
    (m1 / "samples.txt").write_text(
        "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
    )
    return run


def _protocol_a_summary(p99_ns):
    """protocol-a-summary.txt body in the REAL bench-loadgen shape
    (mirrors the on-disk shakeout evidence
    out/20260831T142601Z/20260831T142605Z/m2-round-3/
    http-server_rust-camel-lib/protocol-a-summary.txt, sentinel
    included)."""
    p95_ns = p99_ns + 40
    return (
        "warmup: stable p50_first=144221ns p50_second=147469ns\n"
        f"measure-a: round 0 n=10000 p50={p99_ns}ns p95={p95_ns}ns"
        f" p99={p99_ns}ns bca_lo={p99_ns}ns bca_hi={p95_ns}ns\n"
        f"BENCH_MEASURE_A_RESULT rounds=1 median_p50_ns={p99_ns}"
        f" median_p95_ns={p95_ns} median_p99_ns={p99_ns}"
        f" round_p99s_ns=[{p99_ns}] round_bca_lo_ns=[{p99_ns}]"
        f" round_bca_hi_ns=[{p95_ns}]\n"
    )


# Real attempt-evidence shapes (design bench-m2-attempted-status: the
# artifact format is the contract, replicated verbatim).
UNCONVERGED_EVIDENCE = (
    "measure-a: error: warmup failed-stability: "
    "MessageBoundUnconverged\n"
    "status=failed reason=measure-a-error\n"
)
UNCONVERGED_MALFORMED_EVIDENCE = (
    "measure-a: error: warmup failed-stability: "
    "MessageBoundUnconverged\n"
)
# Future benchwarmup Protocol A reasons (same artifact contract, new
# reason diagnostics — run.sh rc-audm.7 native field or these
# fallback sentinels). Every reason is a warmup failure and must
# classify unconverged/attempted.
TIME_BOUND_UNCONVERGED_EVIDENCE = (
    "measure-a: error: warmup failed-stability: "
    "TimeBoundUnconverged\n"
    "status=failed reason=measure-a-error\n"
)
INSUFFICIENT_SAMPLES_EVIDENCE = (
    "measure-a: error: warmup failed-stability: "
    "InsufficientSamples\n"
    "status=failed reason=measure-a-error\n"
)
PROBE_TIMEOUT_EVIDENCE = (
    "# probe reason: no BENCH_LATENCY within 30s timeout\n"
)


def make_full_roster_m2_run(root, run_id="20260906T010000Z"):
    r"""http-server,t2-json run: m1 for every roster identity, m2
    MEASURED for every warm cell except http-server/
    camel-standalone-dsl, whose FLAT round dirs
    m2-round-{0,1}/http-server_camel-standalone-dsl/ carry the real
    unconverged protocol-A sentinel lines and no m2-summary.json."""
    run = root / run_id
    roster = (
        "camel-quarkus-dsl-native", "camel-quarkus-yaml-native",
        "camel-standalone-dsl", "camel-standalone-yaml",
        "node-fastify", "node-native", "rust-camel-cli",
        "rust-camel-lib",
    )
    for scenario in ("http-server", "t2-json"):
        for contender in roster:
            cell = run / f"{scenario}_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
    for contender in roster:
        if contender == "camel-standalone-dsl":
            continue  # the attempted cell below
        for rnd in ("0", "1"):
            flat = run / f"m2-round-{rnd}" / f"http-server_{contender}"
            flat.mkdir(parents=True)
            (flat / "protocol-a-summary.txt").write_text(
                _protocol_a_summary(500), encoding="utf-8"
            )
            nested = run / f"m2-round-{rnd}" / "t2-json" / contender
            nested.mkdir(parents=True)
            (nested / "m2-summary.json").write_text(
                json.dumps({
                    "median_p99_ns": 400,
                    "round_p99s_ns": [400],
                    "total_samples": 700,
                    "malformed_records": 0,
                    "is_invalidated": False,
                }),
                encoding="utf-8",
            )
    for rnd in ("0", "1"):
        d = run / f"m2-round-{rnd}" / "http-server_camel-standalone-dsl"
        d.mkdir(parents=True)
        (d / "protocol-a-summary.txt").write_text(
            UNCONVERGED_EVIDENCE, encoding="utf-8"
        )
    return run


class SummarizeTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.run_dir = make_run(self.root)
        self.stub_digest = self._write_stub_digest()

    def _write_stub_digest(self):
        """Class-validating payload-digest stub mirroring the real
        bench-loadgen binary's contract (accepts both `--k v` and
        `--k=v` flag forms, like cli.rs `parse_flags`):

        - t2-json: `shared` -> era-default 32 KiB golden; numeric
          classes in the axis set (1024, 32768, 262144, 1048576)
          accepted; anything else rejected with rc=2 and
          `unknown payload class` on stderr.
        - split-aggregate: `shared` -> canonical array golden; any
          other class rejected rc=2.
        - any other scenario: rc=2 with `unknown scenario` on stderr
          (no canonical payload contract -> summarize.py records
          `input_sha256: null`).

        Every invocation appends a line to an `invocations` file next
        to the stub so tests can verify memoization (one subprocess
        per (scenario, payload-class) pair, not per cell).
        """
        stub = self.root / "stub-payload-digest.sh"
        stub.write_text(
            "#!/bin/sh\n"
            'scenario=""\n'
            'class=""\n'
            'prev=""\n'
            'for a in "$@"; do\n'
            '  if [ "$prev" = "--scenario" ]; then scenario="$a"; fi\n'
            '  if [ "$prev" = "--payload-class" ]; then class="$a"; fi\n'
            '  case "$a" in\n'
            '    --scenario=*) scenario="${a#--scenario=}";;\n'
            '    --payload-class=*) class="${a#--payload-class=}";;\n'
            '  esac\n'
            '  prev="$a"\n'
            "done\n"
            'echo x >> "$(dirname "$0")/invocations"\n'
            'case "$scenario" in\n'
            "  t2-json)\n"
            '    case "$class" in\n'
            "      shared)\n"
            "        echo " + T2_JSON_SHARED_GOLDEN + "\n"
            "        ;;\n"
            "      1024|32768|262144|1048576)\n"
            "        echo " + STUB_NUMERIC_DIGEST_HEX + "\n"
            "        ;;\n"
            "      *)\n"
            '        echo "payload-digest: unknown payload class '
            '\\"$class\\": t2-json classes are \\"shared\\" or byte '
            'sizes 1024, 32768, 262144, 1048576" >&2\n'
            "        exit 2\n"
            "        ;;\n"
            "    esac\n"
            "    ;;\n"
            "  split-aggregate)\n"
            '    case "$class" in\n'
            "      shared)\n"
            "        echo " + SPLIT_AGGREGATE_GOLDEN + "\n"
            "        ;;\n"
            "      *)\n"
            '        echo "payload-digest: unknown payload class '
            '\\"$class\\": split-aggregate classes are \\"shared\\"" >&2\n'
            "        exit 2\n"
            "        ;;\n"
            "    esac\n"
            "    ;;\n"
            "  *)\n"
            '    echo "payload-digest: unknown scenario \\"$scenario\\": '
            'payload-digest supports t2-json and split-aggregate" >&2\n'
            "    exit 2\n"
            "    ;;\n"
            "esac\n",
            encoding="utf-8",
        )
        stub.chmod(
            stub.stat().st_mode
            | stat.S_IXUSR
            | stat.S_IXGRP
            | stat.S_IXOTH
        )
        return stub

    def _record(self):
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            return summarize.build_record(self.run_dir, dict(META))

    def _make_stub(self, name, text):
        """Executable shell stub under the test tmp root."""
        stub = self.root / name
        stub.write_text(text, encoding="utf-8")
        stub.chmod(
            stub.stat().st_mode
            | stat.S_IXUSR
            | stat.S_IXGRP
            | stat.S_IXOTH
        )
        return stub

    def test_build_record_median(self):
        record = self._record()
        cell = next(
            c for c in record["cells"]
            if c["metric"] == "m3" and c["contender"] == "rust-camel-lib"
            and c["scenario"] == "t2-json"
        )
        self.assertEqual(cell["median"], 101.0)

    def test_determinism(self):
        out_a = self.root / "out-a"
        out_b = self.root / "out-b"
        summarize.emit_json(self._record(), out_a)
        summarize.emit_json(self._record(), out_b)
        self.assertEqual(
            (out_a / "run.json").read_bytes(),
            (out_b / "run.json").read_bytes(),
        )

    def test_schema_fields(self):
        record = self._record()
        for key in (
            "schema_version",
            "run_id",
            "era",
            "date",
            "git_commit",
            "container_digest",
            "host_provenance",
            "protocol",
            "cells",
            "expected_cells",
            "m2_attempted_cells",
            "ratios",
        ):
            self.assertIn(key, record)
        # run.json schema_version 2 (bench-m2-attempted-status: the
        # additive attempted-m2-cell shape); the index stays v1.
        self.assertEqual(record["schema_version"], 2)
        self.assertIsInstance(record["era"], str)
        # run_id comes straight from meta (launch timestamp; no
        # sequence composition for new runs).
        self.assertEqual(record["run_id"], "20260905T150000Z")
        # input_sha256 is the canonical INPUT digest (payload-digest),
        # not a hash of the summary artifact. Scenarios with a
        # canonical payload contract (t2-json) get the era-default
        # golden for `shared` (the 32 KiB body); the startup-minimal
        # m1 flat dir is t2-json-prefixed, so it gets the digest too.
        # startup-minimal cells record null.
        for cell in record["cells"]:
            if cell["scenario"] == "startup-minimal":
                self.assertIsNone(
                    cell["input_sha256"],
                    "scenario without canonical payload contract must be null",
                )
            else:
                self.assertEqual(
                    cell["input_sha256"],
                    f"sha256:{T2_JSON_SHARED_GOLDEN}",
                )

    def test_input_sha256_null_warns_for_unknown_contract(self):
        err = io.StringIO()
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            with contextlib.redirect_stderr(err):
                record = summarize.build_record(self.run_dir, dict(META))
        self.assertIn(
            "input_sha256: no canonical payload contract "
            "for scenario startup-minimal",
            err.getvalue(),
        )
        cell = next(
            c for c in record["cells"] if c["scenario"] == "startup-minimal"
        )
        self.assertIsNone(cell["input_sha256"])

    def test_t2_json_seam_input_sha256_is_era_default_golden(self):
        # The seam end-to-end at the contract level: a t2-json-shaped
        # run dir through build_record with the class-validating stub
        # records the REAL binary's era-default golden for
        # `shared` — the exact failure mode this guards against is
        # summarize.py passing a class the binary rejects, which
        # would crash build_record for every t2-json cell.
        record = self._record()
        t2_cells = [
            c for c in record["cells"] if c["scenario"] == "t2-json"
        ]
        self.assertTrue(t2_cells, "fixture must produce t2-json cells")
        for cell in t2_cells:
            self.assertEqual(
                cell["input_sha256"],
                f"sha256:{T2_JSON_SHARED_GOLDEN}",
                f"cell {cell['scenario']}/{cell['contender']}/"
                f"{cell['metric']} must carry the era-default golden",
            )

    def test_stub_rejects_invalid_payload_class(self):
        # The stub mimics the binary: an invalid class is rc=2 with
        # `unknown payload class` on stderr -> LOUD RuntimeError, not
        # a silent null.
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            with self.assertRaises(RuntimeError) as cm:
                summarize.input_sha256("t2-json", "garbage")
        self.assertIn("t2-json/garbage", str(cm.exception))
        self.assertIn("rc=2", str(cm.exception))
        self.assertIn("unknown payload class", str(cm.exception))
        with mock.patch.dict(os.environ, env):
            with self.assertRaises(RuntimeError) as cm:
                summarize.input_sha256("split-aggregate", "32768")
        self.assertIn("split-aggregate/32768", str(cm.exception))
        self.assertIn("unknown payload class", str(cm.exception))

    def test_stub_accepts_numeric_axis_class(self):
        # Numeric classes remain valid for t2-json (payload-size axis
        # runs); the stub answers from its numeric branch.
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            digest = summarize.input_sha256("t2-json", "32768")
        self.assertEqual(digest, f"sha256:{STUB_NUMERIC_DIGEST_HEX}")

    def test_payload_digest_memoized_per_pair(self):
        # One payload-digest subprocess per (scenario, payload-class)
        # pair: this fixture has 3 t2-json cells (2 m3 + 1 m1) and 1
        # startup-minimal cell -> exactly 2 invocations, not 4.
        self._record()
        invocations = self.root / "invocations"
        lines = invocations.read_text(encoding="utf-8").splitlines()
        self.assertEqual(
            len(lines),
            2,
            f"expected one digest subprocess per (scenario, class) "
            f"pair, got {len(lines)}",
        )

    def test_run_id_explicit_wins(self):
        meta = dict(META, run_id="20260905-v9")
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(self.run_dir, meta)
        self.assertEqual(record["run_id"], "20260905-v9")

    def test_run_id_required_legacy_run_seq_composes(self):
        meta = dict(META)
        del meta["run_id"]
        with mock.patch.dict(os.environ, {"BENCH_PAYLOAD_DIGEST_BIN": "true"}):
            with self.assertRaises(ValueError):
                summarize.build_record(self.run_dir, meta)
        # Legacy metas (pre-2026-08-31) carry run_seq instead; the
        # <YYYYMMDD>-v<N> composition still works for them.
        legacy = dict(meta, run_seq=5)
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(self.run_dir, legacy)
        self.assertEqual(record["run_id"], "20260905-v5")

    def test_round_values_coerces_floats_and_warns(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            vals = summarize.round_values([1, "2.5", "oops", 3], "s/c/m")
        self.assertEqual(repr(vals), "[1.0, 2.5, 3.0]")
        self.assertTrue(all(isinstance(v, float) for v in vals))
        self.assertIn("s/c/m: skipping non-numeric round value 'oops'", err.getvalue())

    def test_input_digest_loud_on_failure(self):
        # `false` exits nonzero with no `unknown scenario` in stderr
        # -> RuntimeError naming scenario/class.
        with mock.patch.dict(os.environ, {"BENCH_PAYLOAD_DIGEST_BIN": "false"}):
            with self.assertRaises(RuntimeError) as cm:
                summarize.input_sha256("t2-json", "shared")
        self.assertIn("t2-json/shared", str(cm.exception))

    def test_input_digest_loud_on_missing_binary(self):
        # A missing binary is NEVER forgiven as `null` — hard fail.
        with mock.patch.dict(
            os.environ,
            {"BENCH_PAYLOAD_DIGEST_BIN": str(self.root / "no-such-bin")},
        ):
            with self.assertRaises(RuntimeError) as cm:
                summarize.input_sha256("t2-json", "shared")
        self.assertIn("payload-digest unavailable", str(cm.exception))

    def test_input_digest_loud_on_other_nonzero_error(self):
        # Non-zero exit whose stderr does NOT say `unknown scenario`
        # (e.g. a broken build) is a hard fail, not a null.
        stub = self.root / "stub-digest-broken.sh"
        stub.write_text(
            "#!/bin/sh\necho 'error: could not parse Cargo.toml' >&2\nexit 3\n",
            encoding="utf-8",
        )
        stub.chmod(
            stub.stat().st_mode
            | stat.S_IXUSR
            | stat.S_IXGRP
            | stat.S_IXOTH
        )
        with mock.patch.dict(os.environ, {"BENCH_PAYLOAD_DIGEST_BIN": str(stub)}):
            with self.assertRaises(RuntimeError) as cm:
                summarize.input_sha256("t2-json", "shared")
        self.assertIn("rc=3", str(cm.exception))

    def test_m1_flat_dir_longest_prefix_split(self):
        run = self.root / "prefix-run"
        cell = run / "t2-json-ext_rust-camel-lib"
        cell.mkdir(parents=True)
        (cell / "m3-summary.json").write_text(
            json.dumps({
                "cell": "t2-json-ext/rust-camel-lib",
                "status": "ok",
                "per_round_means": [10.0],
                "rounds": 1,
            }),
            encoding="utf-8",
        )
        flat = run / "t2-json-ext_some_contender"
        flat.mkdir()
        (flat / "samples.txt").write_text("11 900\n", encoding="utf-8")
        with mock.patch.dict(
            os.environ, {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        ):
            cells = summarize.load_cells(run)
        m1 = next(c for c in cells if c["metric"] == "m1")
        self.assertEqual(m1["scenario"], "t2-json-ext")
        self.assertEqual(m1["contender"], "some_contender")

    def test_m1_flat_dir_no_prefix_match_is_loud(self):
        run = self.root / "orphan-run"
        run.mkdir()
        flat = run / "unknown-scenario_x"
        flat.mkdir()
        (flat / "samples.txt").write_text("11 900\n", encoding="utf-8")
        with self.assertRaises(ValueError):
            summarize.load_cells(run)

    @unittest.skipUnless(
        ERA1_FIXTURE.is_dir(), "era-1 fixture run dir not present"
    )
    def test_era1_fixture_shape_loads_cells(self):
        # Regression for the fantasy-layout bug: the REAL era-1 run dir
        # (flat dirs, m3+m4 summaries with `cell` fields, NO
        # samples.txt) must load >0 cells with the correct
        # scenario/contender split taken from the `cell` fields — the
        # old nested-dir reader resolved this shape to 0 cells
        # silently.
        run = shutil.copytree(ERA1_FIXTURE, self.root / "20260723T161422Z")
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, run_id="20260723-v4",
                          scenarios="http-server")
            )
        cells = record["cells"]
        self.assertGreater(len(cells), 0)
        # 6 contenders x (m3 + m4) = 12 cells, all http-server.
        self.assertEqual(len(cells), 12)
        self.assertTrue(all(c["scenario"] == "http-server" for c in cells))
        self.assertEqual(
            {c["contender"] for c in cells},
            {
                "camel-quarkus-dsl-native",
                "camel-quarkus-yaml-native",
                "camel-standalone-dsl",
                "camel-standalone-yaml",
                "rust-camel-cli",
                "rust-camel-lib",
            },
        )
        keys = {(c["scenario"], c["contender"], c["metric"]) for c in cells}
        self.assertIn(("http-server", "camel-standalone-dsl", "m3"), keys)
        self.assertIn(("http-server", "rust-camel-lib", "m4"), keys)
        # http-server has no canonical payload contract -> null digest.
        self.assertTrue(all(c["input_sha256"] is None for c in cells))

    def test_cell_identity_comes_from_cell_field_not_dir_name(self):
        run = self.root / "renamed-run"
        cell = run / "totally-renamed-dir"
        cell.mkdir(parents=True)
        (cell / "m3-summary.json").write_text(
            json.dumps({
                "cell": "t2-json/rust-camel-lib",
                "status": "ok",
                "per_round_means": [10.0, 20.0],
                "rounds": 2,
            }),
            encoding="utf-8",
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            cells = summarize.load_cells(run)
        self.assertEqual(len(cells), 1)
        self.assertEqual(cells[0]["scenario"], "t2-json")
        self.assertEqual(cells[0]["contender"], "rust-camel-lib")
        self.assertEqual(cells[0]["median"], 15.0)

    def test_pure_m1_run_resolves_from_meta_scenarios(self):
        run = self.root / "20260905T160000Z"
        for name in ("t2-json_rust-camel-lib", "startup-minimal_rust-camel-lib"):
            cell = run / name
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "12 900\n14 950\n", encoding="utf-8"
            )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        for meta in (
            dict(META, scenarios="t2-json,startup-minimal"),
            dict(META, subset="t2-json,startup-minimal"),  # legacy key
        ):
            with mock.patch.dict(os.environ, env):
                cells = summarize.load_cells(run, meta)
            self.assertEqual(
                {(c["scenario"], c["contender"], c["metric"]) for c in cells},
                {
                    ("t2-json", "rust-camel-lib", "m1"),
                    ("startup-minimal", "rust-camel-lib", "m1"),
                },
            )

    def test_m1_samples_tolerates_null_rss(self):
        # Wrapper-launched cells (see run.sh CELL_RSS_WRAPPER) write
        # `<ms> null`: time -v measured the wrapper, not the
        # contender. _m1_samples reads only the ms column.
        f = self.root / "null-rss-samples.txt"
        f.write_text("34 null\n36 null\n32 null\n", encoding="utf-8")
        self.assertEqual(summarize._m1_samples(f), [34.0, 36.0, 32.0])

    def test_expected_cells_roster_serialized(self):
        # run.json persists the roster as sorted IDENTITY strings
        # ("<scenario>/<contender>"), derived from meta.scenarios with
        # the harness asymmetry (full scenarios = 8 contenders).
        record = self._record()
        full = (
            "camel-quarkus-dsl-native", "camel-quarkus-yaml-native",
            "camel-standalone-dsl", "camel-standalone-yaml",
            "node-fastify", "node-native", "rust-camel-cli",
            "rust-camel-lib",
        )
        self.assertEqual(
            record["expected_cells"],
            sorted(
                f"{s}/{c}"
                for s in ("startup-minimal", "t2-json")
                for c in full
            ),
        )

    def test_expected_cells_bridge_roster_is_six(self):
        # Bridge scenarios (SCENARIO_ARTIFACT_SET=bridge) expect 6
        # cells: core 4 + node 2 — the YAML variants carry no
        # bridge-tax signal and must NOT be expected.
        run = self.root / "20260905T190000Z"
        cell = run / "xslt-bridge_rust-camel-lib"
        cell.mkdir(parents=True)
        (cell / "samples.txt").write_text(
            "20 900\n22 950\n", encoding="utf-8"
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="xslt-bridge",
                          run_id="20260905T190000Z")
            )
        self.assertEqual(record["expected_cells"], [
            "xslt-bridge/camel-quarkus-dsl-native",
            "xslt-bridge/camel-standalone-dsl",
            "xslt-bridge/node-fastify",
            "xslt-bridge/node-native",
            "xslt-bridge/rust-camel-cli",
            "xslt-bridge/rust-camel-lib",
        ])

    def test_roster_requires_scenarios_in_meta(self):
        # Without meta.scenarios (or legacy subset) the roster — and
        # therefore completeness — cannot be derived: loud refusal,
        # never a vacuous observed-cells roster.
        meta = dict(META)
        del meta["scenarios"]
        with self.assertRaises(ValueError) as cm:
            summarize.build_record(self.run_dir, meta)
        self.assertIn("scenarios", str(cm.exception))

    def test_m2_round_dirs_merge_into_one_cell(self):
        # The REAL m2 evidence layout (run.sh m2_measure_protocol_b):
        # <run>/m2-round-<r>/<scenario>/<contender>/m2-summary.json —
        # identity from the PATH, per-round p99s merged in round-index
        # order into one cell's round_values.
        run = self.root / "20260905T200000Z"
        for rnd, p99s in (("0", [100]), ("1", [300])):
            d = run / f"m2-round-{rnd}" / "t2-json" / "rust-camel-lib"
            d.mkdir(parents=True)
            (d / "m2-summary.json").write_text(
                json.dumps({
                    "median_p99_ns": p99s[0],
                    "round_p99s_ns": p99s,
                    "total_samples": 700,
                    "malformed_records": 0,
                    "is_invalidated": False,
                }),
                encoding="utf-8",
            )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="t2-json",
                          run_id="20260905T200000Z")
            )
        m2 = [c for c in record["cells"] if c["metric"] == "m2"]
        self.assertEqual(len(m2), 1)
        cell = m2[0]
        self.assertEqual(
            (cell["scenario"], cell["contender"]),
            ("t2-json", "rust-camel-lib"),
        )
        self.assertEqual(cell["round_values"], [100.0, 300.0])
        self.assertEqual(cell["median"], 200.0)
        self.assertEqual(cell["unit"], "ns")
        self.assertEqual(record["m2_attempted_cells"], [])

    def test_median_isolated_run1_regression(self):
        # Run-1 node-native m2 (bd rc-o9rwn): the published median
        # 9337 falls between the ~6.8us and ~16.5us modes — left gap
        # 2454/9337 = 26.3%, right gap 7164/9337 = 76.7%, both over
        # the 20% threshold.
        self.assertTrue(summarize._median_isolated(RUN1_NODE_NATIVE_M2))

    def test_median_not_isolated_run2_tight(self):
        # Run-2 node-native m2: tight at the high mode — max
        # within-sample neighbor gap ~1.1% and the median's right
        # neighbor equal (16701). No flag.
        self.assertFalse(
            summarize._median_isolated(RUN2_NODE_NATIVE_M2)
        )

    def test_median_not_isolated_one_sided_gap(self):
        # Run-1 cli m2: median 99626 sits AT the low mode — only the
        # right gap is large (left gap 7.5%); one-sided, not between
        # modes, so no flag.
        self.assertFalse(summarize._median_isolated(RUN1_CLI_M2))

    def test_median_not_isolated_gradual_spread(self):
        # Run-1 fastify m2: gradual spread — the median's nearest
        # gaps are 9.7% / 3.6%, both under the threshold.
        self.assertFalse(summarize._median_isolated(RUN1_FASTIFY_M2))

    def test_median_isolated_edge_guards(self):
        # n < 3: no neighbors to compare. All-equal: zero gaps — a
        # median shared by another sample never flags. Even-n
        # straddle: the middle pair is the neighbor pair — median
        # 11650, both gaps > 41% — flags. Zero-floor vector: the
        # median > 0 guard short-circuits (relative gaps would
        # divide by 0). All-negative: median < 0 — same guard.
        self.assertFalse(summarize._median_isolated([100, 100000]))
        self.assertFalse(summarize._median_isolated([5.0] * 5))
        self.assertTrue(
            summarize._median_isolated([6700, 6900, 16400, 16600])
        )
        self.assertFalse(summarize._median_isolated([0, 0, 0, 10, 10]))
        self.assertFalse(summarize._median_isolated([-3.0, -2.0, -1.0]))

    def test_median_isolated_threshold_pinned(self):
        # e_glm pre-park nit B: the record vectors alone only
        # constrain the threshold to (9.7%, 26.3%) — pin the value
        # and a straddling pair so a silent drift (e.g. 0.20 → 0.15)
        # fails here instead of silently contradicting SCHEMA.md's
        # ">20%".
        self.assertEqual(summarize._ISOLATED_MEDIAN_REL_GAP, 0.20)
        self.assertTrue(summarize._median_isolated([79, 100, 121]))
        self.assertFalse(summarize._median_isolated([81, 100, 119]))

    def test_m4_distribution_cells_never_flag(self):
        # r_glm round-1 finding (bd rc-o9rwn): the raw helper DOES
        # flag the sealed m4 vector [0, 0, 4, 8, 332] (median 4,
        # 100% relative gaps) — but those gaps are quantization
        # noise around a distribution-series floor, not a round
        # gap: the median sits inside the dominant low cluster
        # {0, 0, 4, 8}. The gate at `_summary_cell` therefore
        # hard-falses m4 cells (`delta_distribution` is a
        # distribution series, not rounds) while the same vector on
        # the per-round m3 site still flags — the restriction is
        # metric-gated, not value-gated.
        self.assertTrue(summarize._median_isolated([0, 0, 4, 8, 332]))
        run = self.root / "20260907T000000Z"
        m4_dir = run / "http-server_node-fastify"
        m4_dir.mkdir(parents=True)
        (m4_dir / "m4-summary.json").write_text(
            json.dumps({
                "cell": "http-server/node-fastify",
                "status": "ok",
                "delta_distribution": [0, 0, 4, 8, 332],
            }),
            encoding="utf-8",
        )
        m3_dir = run / "t2-json_rust-camel-lib"
        m3_dir.mkdir(parents=True)
        (m3_dir / "m3-summary.json").write_text(
            json.dumps({
                "cell": "t2-json/rust-camel-lib",
                "status": "ok",
                "per_round_means": [0, 0, 4, 8, 332],
            }),
            encoding="utf-8",
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="http-server,t2-json",
                          run_id="20260907T000000Z")
            )
        m4 = next(c for c in record["cells"] if c["metric"] == "m4")
        self.assertEqual(m4["median"], 4.0)
        self.assertFalse(m4["median_isolated"])
        m3 = next(c for c in record["cells"] if c["metric"] == "m3")
        self.assertEqual(m3["median"], 4.0)
        self.assertTrue(m3["median_isolated"])

    def test_cell_dicts_carry_median_isolated(self):
        # m2 merged site: run-1's round p99s (one per round dir)
        # merge into a cell whose dict flags the gap median.
        run = self.root / "20260905T220000Z"
        for rnd, p99 in enumerate(RUN1_NODE_NATIVE_M2):
            d = run / f"m2-round-{rnd}" / "t2-realistic-eip"
            d = d / "node-native"
            d.mkdir(parents=True)
            (d / "m2-summary.json").write_text(
                json.dumps({
                    "median_p99_ns": p99,
                    "round_p99s_ns": [p99],
                    "total_samples": 700,
                    "malformed_records": 0,
                    "is_invalidated": False,
                }),
                encoding="utf-8",
            )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="t2-realistic-eip",
                          run_id="20260905T220000Z")
            )
        cell = next(c for c in record["cells"] if c["metric"] == "m2")
        self.assertEqual(cell["median"], 9337.0)
        self.assertTrue(cell["median_isolated"])
        # m1 + generic m3/m4 sites: every measured cell carries the
        # key (False here — the fixture's samples/rounds are n=2).
        for c in self._record()["cells"]:
            self.assertIn("median_isolated", c)
            self.assertFalse(c["median_isolated"])

    def test_measured_table_isolated_column(self):
        # The Measured table mirrors Ratios `degenerate`: a flagged
        # cell renders `true`, unflagged and legacy (keyless) shapes
        # render `-`, and the footnote appears exactly once iff the
        # table has a flagged cell.
        record = self._record()
        m3 = sorted(
            (c for c in record["cells"] if c["metric"] == "m3"),
            key=lambda c: (c["scenario"], c["contender"]),
        )
        m3[0]["median_isolated"] = True
        out = self.root / "out-isolated-table"
        summarize.emit_summary(record, out)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        self.assertIn(
            "| scenario | contender | median | median_isolated |",
            summary,
        )
        self.assertIn(
            f"| {m3[0]['scenario']} | {m3[0]['contender']}"
            f" | {summarize._fmt(m3[0]['median'])} | true |",
            summary,
        )
        self.assertIn(
            f"| {m3[1]['scenario']} | {m3[1]['contender']}"
            f" | {summarize._fmt(m3[1]['median'])} | - |",
            summary,
        )
        self.assertEqual(summary.count("sparse gap"), 1)
        # No flagged cells: no footnote anywhere (the m1 table in
        # the fixture above already renders without one). A legacy
        # measured cell without the key still renders `-`.
        legacy = {
            "scenario": "legacy", "contender": "shape",
            "variant": "default", "payload_class": "shared",
            "metric": "m3", "round_values": [1.0], "median": 1.0,
            "unit": "ns",
        }
        record2 = self._record()
        record2["cells"].append(legacy)
        out2 = self.root / "out-isolated-plain"
        summarize.emit_summary(record2, out2)
        summary2 = (out2 / "summary.md").read_text(encoding="utf-8")
        self.assertNotIn("sparse gap", summary2)
        self.assertIn("| legacy | shape | 1.0 | - |", summary2)

    def test_m2_insufficient_samples_counts_as_attempted(self):
        # bd rc-tpig: run.sh writes m2-summary.txt (NOT .json) with
        # status=failed reason=insufficient-samples when the window
        # formula under-counts a slow-ticking cell. observed>0 means
        # healthy data — recorded as attempted, not dropped silently;
        # observed=0 is a genuine gap (no data).
        run = self.root / "20260905T210000Z"
        ok = run / "m2-round-0" / "split-aggregate" / "rust-camel-lib"
        ok.mkdir(parents=True)
        (ok / "m2-summary.json").write_text(
            json.dumps({"round_p99s_ns": [500], "is_invalidated": False}),
            encoding="utf-8",
        )
        slow = run / "m2-round-0" / "split-aggregate" / "rust-camel-cli"
        slow.mkdir(parents=True)
        (slow / "m2-summary.txt").write_text(
            "status=failed reason=insufficient-samples"
            " expected_min=300 observed=213\n",
            encoding="utf-8",
        )
        dead = run / "m2-round-0" / "split-aggregate" / "node-fastify"
        dead.mkdir(parents=True)
        (dead / "m2-summary.txt").write_text(
            "status=failed reason=insufficient-samples"
            " expected_min=300 observed=0\n",
            encoding="utf-8",
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="split-aggregate",
                          run_id="20260905T210000Z")
            )
        self.assertEqual(
            record["m2_attempted_cells"], ["split-aggregate/rust-camel-cli"]
        )
        keys = {
            (c["scenario"], c["contender"], c["metric"])
            for c in record["cells"]
        }
        self.assertIn(("split-aggregate", "rust-camel-lib", "m2"), keys)
        self.assertNotIn(
            ("split-aggregate", "rust-camel-cli", "m2"), keys
        )

    def test_protocol_a_sentinel_with_status_leaves_gap(self):
        # Task 2.8 review: a protocol-a summary carrying BOTH a printed
        # sentinel and an appended status=failed line must never harvest
        # (bench-consol-tick task 2.7 review guard) — regression test
        # for the fail-closed branch.
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        summary = Path(tmp.name) / "protocol-a-summary.txt"
        summary.write_text(
            "BENCH_MEASURE_A_RESULT rounds=1 median_p50_ns=1 "
            "median_p99_ns=2 round_p99s_ns=[100]\n"
            "status=failed reason=measure-a-error observed=5\n",
            encoding="utf-8",
        )
        with contextlib.redirect_stdout(io.StringIO()):
            got = summarize._protocol_a_round_p99s(summary, "http-server/x")
        self.assertIsNone(got)

    def test_protocol_a_merges_like_b(self):
        # Task 2.7.1: run.sh writes protocol-A (http-server) m2 cells
        # FLAT as m2-round-<r>/<scenario>_<contender>/ holding a TEXT
        # summary (BENCH_MEASURE_A_RESULT sentinel) — the REAL shakeout
        # layout, previously silently skipped. Rounds must merge into
        # the same run.json m2 fields the protocol-B equivalent
        # produces; a flat dir without a parseable sentinel warns and
        # stays a gap.
        run = self.root / "20260905T220000Z"
        for rnd, p99 in (("0", 100), ("1", 300)):
            flat = run / f"m2-round-{rnd}" / "http-server_rust-camel-lib"
            flat.mkdir(parents=True)
            (flat / "protocol-a-summary.txt").write_text(
                _protocol_a_summary(p99), encoding="utf-8"
            )
            nested = run / f"m2-round-{rnd}" / "t2-json" / "rust-camel-lib"
            nested.mkdir(parents=True)
            (nested / "m2-summary.json").write_text(
                json.dumps({
                    "median_p99_ns": p99,
                    "round_p99s_ns": [p99],
                    "total_samples": 700,
                    "malformed_records": 0,
                    "is_invalidated": False,
                }),
                encoding="utf-8",
            )
        # A failed protocol-A round (no sentinel): loud warn, gap stays.
        dead = run / "m2-round-0" / "http-server_node-fastify"
        dead.mkdir(parents=True)
        (dead / "protocol-a-summary.txt").write_text(
            "status=failed reason=launch-failed\n", encoding="utf-8"
        )
        err = io.StringIO()
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            with contextlib.redirect_stderr(err):
                record = summarize.build_record(
                    run, dict(META, scenarios="http-server,t2-json",
                              run_id="20260905T220000Z")
                )
        by_identity = {
            (c["scenario"], c["contender"]): c
            for c in record["cells"]
            if c["metric"] == "m2"
        }
        a_cell = by_identity[("http-server", "rust-camel-lib")]
        b_cell = by_identity[("t2-json", "rust-camel-lib")]
        self.assertEqual(a_cell["round_values"], [100.0, 300.0])
        self.assertEqual(a_cell["median"], 200.0)
        # Same merge contract as protocol B, field for field.
        for field in ("variant", "payload_class", "metric",
                      "round_values", "median", "unit"):
            self.assertEqual(a_cell[field], b_cell[field], field)
        # Failed protocol-A round: no cell, loud warn naming the gap.
        self.assertNotIn(("http-server", "node-fastify"), by_identity)
        self.assertIn("http-server/node-fastify/m2", err.getvalue())
        self.assertIn("sentinel", err.getvalue())
        self.assertEqual(record["m2_attempted_cells"], [])

    def test_m2_unconverged_cell_emits_status(self):
        run = make_full_roster_m2_run(self.root)
        meta_path = self.root / "meta.json"
        meta_path.write_text(
            json.dumps(dict(
                META,
                scenarios="http-server,t2-json",
                run_id="20260906T010000Z",
            )),
            encoding="utf-8",
        )
        out = self.root / "out"
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            rc = summarize.main([
                "--run-dir", str(run),
                "--meta", str(meta_path),
                "--out-dir", str(out),
            ])
        self.assertEqual(rc, 0)
        record = json.loads(
            (out / "run.json").read_text(encoding="utf-8")
        )
        self.assertEqual(record["schema_version"], 2)
        cell = next(
            c for c in record["cells"]
            if c["metric"] == "m2"
            and c["scenario"] == "http-server"
            and c["contender"] == "camel-standalone-dsl"
        )
        self.assertEqual(cell["status"], "unconverged")
        self.assertIn("measure-a-error", cell["reason"])
        self.assertEqual(cell["rounds"], 2)
        for latency in ("round_values", "median", "unit"):
            self.assertNotIn(latency, cell)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        self.assertIn("http-server/camel-standalone-dsl", summary)
        self.assertIn("attempted (unconverged)", summary)

    def test_m2_probe_timeout_cell_emits_status(self):
        run = self.root / "20260906T020000Z"
        bridge = (
            "camel-quarkus-dsl-native", "camel-standalone-dsl",
            "node-fastify", "node-native", "rust-camel-cli",
            "rust-camel-lib",
        )
        for contender in bridge:
            cell = run / f"xslt-bridge_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n20 900\n22 950\n", encoding="utf-8"
            )
        for rnd in ("0", "1"):
            d = run / f"m2-round-{rnd}" / "xslt-bridge" / "rust-camel-cli"
            d.mkdir(parents=True)
            (d / "exit-codes.txt").write_text(
                PROBE_TIMEOUT_EVIDENCE, encoding="utf-8"
            )
        meta_path = self.root / "meta-timeout.json"
        meta_path.write_text(
            json.dumps(dict(
                META,
                scenarios="xslt-bridge",
                run_id="20260906T020000Z",
            )),
            encoding="utf-8",
        )
        out = self.root / "out-timeout"
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            rc = summarize.main([
                "--run-dir", str(run),
                "--meta", str(meta_path),
                "--out-dir", str(out),
            ])
        self.assertEqual(rc, 0)
        record = json.loads(
            (out / "run.json").read_text(encoding="utf-8")
        )
        cell = next(
            c for c in record["cells"]
            if c["metric"] == "m2"
            and c["scenario"] == "xslt-bridge"
            and c["contender"] == "rust-camel-cli"
        )
        self.assertEqual(cell["status"], "attempted-timeout")
        self.assertEqual(
            cell["reason"],
            "# probe reason: no BENCH_LATENCY within 30s timeout",
        )
        self.assertEqual(cell["rounds"], 2)
        for latency in ("round_values", "median", "unit"):
            self.assertNotIn(latency, cell)

    def test_classify_m2_accepts_all_warmup_failure_reasons(self):
        # Classifier contract: historical MessageBoundUnconverged AND
        # future benchwarmup reasons (TimeBoundUnconverged,
        # InsufficientSamples) all classify unconverged with the exact
        # status=failed line as reason — each is a warmup failure.
        # A future reason WITHOUT the status line stays fail-closed
        # (None), same as the historical malformed shape.
        verdict = {
            "status": "unconverged",
            "reason": "status=failed reason=measure-a-error",
        }
        cases = (
            (UNCONVERGED_EVIDENCE, verdict),
            (TIME_BOUND_UNCONVERGED_EVIDENCE, verdict),
            (INSUFFICIENT_SAMPLES_EVIDENCE, verdict),
            (
                # Marker alone: no status invented (fail-closed).
                TIME_BOUND_UNCONVERGED_EVIDENCE.replace(
                    "status=failed reason=measure-a-error\n", ""
                ),
                None,
            ),
        )
        for i, (evidence, expected) in enumerate(cases):
            rdir = self.root / f"classify-{i}"
            rdir.mkdir()
            (rdir / "protocol-a-summary.txt").write_text(
                evidence, encoding="utf-8"
            )
            self.assertEqual(
                summarize.classify_m2_attempt([str(rdir)], "t2-json/x"),
                expected,
                f"round {i} misclassified",
            )

    def test_m2_future_reason_cells_emit_status(self):
        # Future benchwarmup Protocol A diagnostics: TimeBoundUnconverged
        # (round 0) and InsufficientSamples (round 1) both classify the
        # cell attempted (unconverged), not MISSING. InsufficientSamples
        # policy (rc-audm.8): an incomplete-window warmup failure is
        # attempted — never a measured cell, never a plain gap.
        run = self.root / "20260906T022000Z"
        for contender in ("rust-camel-lib", "camel-standalone-dsl"):
            cell = run / f"t2-json_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
        r0 = run / "m2-round-0" / "t2-json" / "camel-standalone-dsl"
        r0.mkdir(parents=True)
        (r0 / "protocol-a-summary.txt").write_text(
            TIME_BOUND_UNCONVERGED_EVIDENCE, encoding="utf-8"
        )
        r1 = run / "m2-round-1" / "t2-json" / "camel-standalone-dsl"
        r1.mkdir(parents=True)
        (r1 / "protocol-a-summary.txt").write_text(
            INSUFFICIENT_SAMPLES_EVIDENCE, encoding="utf-8"
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="t2-json",
                          run_id="20260906T022000Z")
            )
        cell = next(
            c for c in record["cells"]
            if c["metric"] == "m2"
            and c["scenario"] == "t2-json"
            and c["contender"] == "camel-standalone-dsl"
        )
        self.assertEqual(cell["status"], "unconverged")
        self.assertIn("measure-a-error", cell["reason"])
        self.assertEqual(cell["rounds"], 2)
        for latency in ("round_values", "median", "unit"):
            self.assertNotIn(latency, cell)

    def test_m2_native_status_preferred_over_derivation(self):
        # bd rc-audm.7: run.sh writes the attempted status NATIVELY
        # into m2-summary.json at measurement time. When that field is
        # present it wins — even over evidence artifacts that would
        # classify differently (here: unconverged sentinel vs native
        # attempted-timeout, a combination the derivation rules treat
        # as a conflict and fail closed on).
        run = self.root / "20260906T021000Z"
        for contender in ("rust-camel-lib", "camel-standalone-dsl"):
            cell = run / f"t2-json_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
        for rnd in ("0", "1"):
            d = run / f"m2-round-{rnd}" / "t2-json" / "rust-camel-lib"
            d.mkdir(parents=True)
            # Native field: written by run.sh on the probe-timeout path.
            (d / "m2-summary.json").write_text(
                json.dumps({
                    "status": "attempted-timeout",
                    "reason": "# probe reason: no BENCH_LATENCY"
                              " within 30s timeout",
                }),
                encoding="utf-8",
            )
            # Conflicting artifact evidence (would derive
            # `unconverged`): must be ignored when the native field
            # exists.
            (d / "protocol-a-summary.txt").write_text(
                UNCONVERGED_EVIDENCE, encoding="utf-8"
            )
        err = io.StringIO()
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            with contextlib.redirect_stderr(err):
                record = summarize.build_record(
                    run, dict(META, scenarios="t2-json",
                              run_id="20260906T021000Z")
                )
        cell = next(
            c for c in record["cells"]
            if c["metric"] == "m2" and c["contender"] == "rust-camel-lib"
        )
        self.assertEqual(cell["status"], "attempted-timeout")
        self.assertIn("30s timeout", cell["reason"])
        self.assertEqual(cell["rounds"], 2)
        # Native preference means no derivation ran: no
        # conflicting-evidence warning for this cell.
        self.assertNotIn(
            "conflicting attempt evidence", err.getvalue()
        )

    def test_m2_native_unconverged_status_in_flat_protocol_a_dir(self):
        # bd rc-audm.7: protocol-A (flat layout) cells carry the
        # native status in m2-round-<r>/<scenario>_<contender>/
        # m2-summary.json when warmup unconverges. The truncated
        # sentinel proves the verdict came from the native field, not
        # artifact derivation (which would fail closed on it).
        run = self.root / "20260906T022000Z"
        for contender in ("rust-camel-lib", "camel-standalone-dsl"):
            cell = run / f"http-server_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
        for rnd in ("0", "1"):
            d = (
                run / f"m2-round-{rnd}"
                / "http-server_camel-standalone-dsl"
            )
            d.mkdir(parents=True)
            (d / "m2-summary.json").write_text(
                json.dumps({
                    "status": "unconverged",
                    "reason": "status=failed reason=measure-a-error",
                }),
                encoding="utf-8",
            )
            (d / "protocol-a-summary.txt").write_text(
                UNCONVERGED_MALFORMED_EVIDENCE, encoding="utf-8"
            )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="http-server",
                          run_id="20260906T022000Z")
            )
        cell = next(
            c for c in record["cells"]
            if c["metric"] == "m2"
            and c["contender"] == "camel-standalone-dsl"
        )
        self.assertEqual(cell["status"], "unconverged")
        self.assertEqual(
            cell["reason"], "status=failed reason=measure-a-error"
        )
        self.assertEqual(cell["rounds"], 2)

    def test_native_m2_attempt_status_helper(self):
        # Helper contract: accept exactly a JSON object with a known
        # attempted status and a nonempty string reason; everything
        # else (missing file, unparseable, unknown status, missing or
        # empty reason, non-object) falls back to None.
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = Path(tmp.name)

        def write(body):
            p = base / "m2-summary.json"
            p.write_text(body, encoding="utf-8")
            return p

        ok = write('{"status": "attempted-timeout", "reason": "r"}')
        self.assertEqual(
            summarize._native_m2_attempt_status(ok),
            {"status": "attempted-timeout", "reason": "r"},
        )
        # Unknown status and measured-looking summaries: not native
        # attempts.
        self.assertIsNone(summarize._native_m2_attempt_status(
            write('{"status": "failed", "reason": "r"}')
        ))
        self.assertIsNone(summarize._native_m2_attempt_status(
            write('{"round_p99s_ns": [1], "is_invalidated": false}')
        ))
        # Empty / non-string reason: fail closed to the fallback.
        self.assertIsNone(summarize._native_m2_attempt_status(
            write('{"status": "unconverged", "reason": ""}')
        ))
        self.assertIsNone(summarize._native_m2_attempt_status(
            write('{"status": "unconverged"}')
        ))
        # Unparseable JSON and a missing file: None.
        self.assertIsNone(summarize._native_m2_attempt_status(
            write('{"status": "unconverged", "reason": "r"')
        ))
        self.assertIsNone(
            summarize._native_m2_attempt_status(base / "nope.json")
        )

    def test_m2_measured_wins_over_evidence(self):
        # One valid m2-summary.json (round 1) beats the unconverged
        # sentinel left in round 0: the cell is MEASURED, no status
        # key, attempt evidence ignored.
        run = self.root / "20260906T030000Z"
        for contender in ("rust-camel-lib", "camel-standalone-dsl"):
            cell = run / f"t2-json_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
        stale = run / "m2-round-0" / "t2-json" / "rust-camel-lib"
        stale.mkdir(parents=True)
        (stale / "protocol-a-summary.txt").write_text(
            UNCONVERGED_EVIDENCE, encoding="utf-8"
        )
        good = run / "m2-round-1" / "t2-json" / "rust-camel-lib"
        good.mkdir(parents=True)
        (good / "m2-summary.json").write_text(
            json.dumps({
                "median_p99_ns": 300,
                "round_p99s_ns": [300],
                "total_samples": 700,
                "malformed_records": 0,
                "is_invalidated": False,
            }),
            encoding="utf-8",
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run, dict(META, scenarios="t2-json",
                          run_id="20260906T030000Z")
            )
        cell = next(
            c for c in record["cells"]
            if c["metric"] == "m2" and c["contender"] == "rust-camel-lib"
        )
        self.assertEqual(cell["round_values"], [300.0])
        self.assertEqual(cell["median"], 300.0)
        self.assertNotIn("status", cell)

    def test_m2_conflicting_statuses_stay_missing(self):
        # Unconverged sentinel (round 0) + timeout exit-codes.txt
        # (round 1), no summary anywhere: fail-closed — cell stays
        # MISSING, loud warning names the cell.
        run = self.root / "20260906T040000Z"
        for contender in ("rust-camel-lib", "camel-standalone-dsl"):
            cell = run / f"t2-json_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
        r0 = run / "m2-round-0" / "t2-json" / "camel-standalone-dsl"
        r0.mkdir(parents=True)
        (r0 / "protocol-a-summary.txt").write_text(
            UNCONVERGED_EVIDENCE, encoding="utf-8"
        )
        r1 = run / "m2-round-1" / "t2-json" / "camel-standalone-dsl"
        r1.mkdir(parents=True)
        (r1 / "exit-codes.txt").write_text(
            PROBE_TIMEOUT_EVIDENCE, encoding="utf-8"
        )
        err = io.StringIO()
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            with contextlib.redirect_stderr(err):
                record = summarize.build_record(
                    run, dict(META, scenarios="t2-json",
                              run_id="20260906T040000Z")
                )
        m2 = {
            (c["scenario"], c["contender"])
            for c in record["cells"] if c["metric"] == "m2"
        }
        self.assertNotIn(("t2-json", "camel-standalone-dsl"), m2)
        self.assertIn("t2-json/camel-standalone-dsl", err.getvalue())

    def test_m2_malformed_evidence_stay_missing(self):
        # Truncated sentinel (missing the status=failed line): no
        # status may be invented — cell stays MISSING, warning names
        # the cell.
        run = self.root / "20260906T050000Z"
        for contender in ("rust-camel-lib", "camel-standalone-dsl"):
            cell = run / f"t2-json_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
        r0 = run / "m2-round-0" / "t2-json" / "camel-standalone-dsl"
        r0.mkdir(parents=True)
        (r0 / "protocol-a-summary.txt").write_text(
            UNCONVERGED_MALFORMED_EVIDENCE, encoding="utf-8"
        )
        err = io.StringIO()
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            with contextlib.redirect_stderr(err):
                record = summarize.build_record(
                    run, dict(META, scenarios="t2-json",
                              run_id="20260906T050000Z")
                )
        m2 = {
            (c["scenario"], c["contender"])
            for c in record["cells"] if c["metric"] == "m2"
        }
        self.assertNotIn(("t2-json", "camel-standalone-dsl"), m2)
        self.assertIn("t2-json/camel-standalone-dsl", err.getvalue())

    def test_summary_deterministic_with_attempted_cells(self):
        run = make_full_roster_m2_run(self.root)
        meta_path = self.root / "meta-det.json"
        meta_path.write_text(
            json.dumps(dict(
                META,
                scenarios="http-server,t2-json",
                run_id="20260906T010000Z",
            )),
            encoding="utf-8",
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        outs = []
        for name in ("out-det-a", "out-det-b"):
            out = self.root / name
            with mock.patch.dict(os.environ, env):
                rc = summarize.main([
                    "--run-dir", str(run),
                    "--meta", str(meta_path),
                    "--out-dir", str(out),
                ])
            self.assertEqual(rc, 0)
            outs.append(out)
        self.assertEqual(
            (outs[0] / "run.json").read_bytes(),
            (outs[1] / "run.json").read_bytes(),
        )
        self.assertEqual(
            (outs[0] / "summary.md").read_bytes(),
            (outs[1] / "summary.md").read_bytes(),
        )

    def test_roster_mirror_no_drift(self):
        # bd rc-2k33 (harness/CONTEXT.md §2 "Roster authored in three
        # places"): the 53-cell roster arithmetic (5×8 + 2×6 + 1
        # http-server/axum-bare reference cell) is INTENTIONALLY
        # hand-maintained in exactly THREE sources, each a different
        # projection of the same roster. This test is the guard: it
        # fails on any drift among them. The three sources:
        #
        #   1. run.sh — SCENARIO_ARTIFACT_SET (bridge asymmetry),
        #      PAIR_A/PAIR_B_CONTENDERS (affinity pairing),
        #      SCENARIO_M2_PROTOCOL (warm applicability),
        #      FAMILY_COMPLETENESS + the bridge resolver's add_cell
        #      registrations (contender sets), REFERENCE_CONTENDERS
        #      (rc-u034 reference projection);
        #   2. summarize.py — BRIDGE_SCENARIOS, FULL_CONTENDERS,
        #      BRIDGE_CONTENDERS, WARM_APPLICABLE,
        #      HTTP_REFERENCE_CONTENDERS;
        #   3. checks/warm-24.py — TICK_SCENARIOS, FULL_CONTENDERS.
        #
        # The run.sh SOURCE is grepped (never executed) and asserted
        # equal to the python projections.
        harness_dir = Path(__file__).resolve().parent
        run_sh_path = harness_dir / "run.sh"
        warm_24_path = harness_dir / "checks" / "warm-24.py"
        self.assertTrue(run_sh_path.is_file(), "roster source 1: run.sh")
        self.assertTrue(warm_24_path.is_file(),
                        "roster source 3: checks/warm-24.py")
        run_sh = run_sh_path.read_text(encoding="utf-8")

        def declare_block(name):
            match = re.search(
                rf"declare -A {name}=\((.*?)\n\)", run_sh, re.DOTALL
            )
            self.assertIsNotNone(match, f"run.sh: {name} not found")
            return match.group(1)

        # SCENARIO_ARTIFACT_SET declares only the bridge scenarios
        # (full is the bash default): keys == BRIDGE_SCENARIOS.
        bridge_keys = set(re.findall(
            r'\["([^"]+)"\]="bridge"',
            declare_block("SCENARIO_ARTIFACT_SET"),
        ))
        self.assertEqual(bridge_keys, set(summarize.BRIDGE_SCENARIOS))

        # Full set: PAIR_A_CONTENDERS + PAIR_B_CONTENDERS — 4 + 4,
        # disjoint, equal to FULL_CONTENDERS.
        pairs = []
        for pair in ("PAIR_A_CONTENDERS", "PAIR_B_CONTENDERS"):
            match = re.search(rf"declare -a {pair}=\(([^)]*)\)", run_sh)
            self.assertIsNotNone(match, f"run.sh: {pair} not found")
            pairs.append(match.group(1).split())
        self.assertEqual([len(members) for members in pairs], [4, 4])
        self.assertEqual(len(set(pairs[0]) & set(pairs[1])), 0)
        full = set(pairs[0]) | set(pairs[1])
        self.assertEqual(full, set(summarize.FULL_CONTENDERS))

        # WARM_APPLICABLE mirrors SCENARIO_M2_PROTOCOL (a new scenario
        # registered with a warm protocol but missing from
        # WARM_APPLICABLE would silently escape the m2 publish gate).
        # Mapping: value "A" → warm; value "B" → warm EXCEPT the
        # cold-only startup-minimal (protocol B but one-shot by design).
        proto = re.search(
            r'declare -A SCENARIO_M2_PROTOCOL=\((.*?)\n\)', run_sh,
            re.DOTALL,
        )
        self.assertIsNotNone(proto, "run.sh: SCENARIO_M2_PROTOCOL not found")
        entries = dict(re.findall(
            r'\["([^"]+)"\]="([AB-])"', proto.group(1)
        ))
        cold_only = {"startup-minimal"}
        warm_keys = {
            k for k, v in entries.items()
            if v == "A" or (v == "B" and k not in cold_only)
        }
        self.assertEqual(warm_keys, summarize.WARM_APPLICABLE)

        # checks/warm-24.py mirrors the same tuples — guard it too.
        import importlib.util
        spec = importlib.util.spec_from_file_location(
            "warm_24",
            Path(__file__).resolve().parent / "checks" / "warm-24.py",
        )
        assert spec is not None and spec.loader is not None
        warm_24 = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(warm_24)
        self.assertEqual(
            set(warm_24.TICK_SCENARIOS),
            set(summarize.WARM_APPLICABLE) - {"http-server",
                                             "xsd-validation-bridge",
                                             "xslt-bridge"},
        )
        self.assertEqual(
            tuple(sorted(warm_24.FULL_CONTENDERS)),
            tuple(sorted(summarize.FULL_CONTENDERS)),
        )

        # Bridge set: the literal add_cell contender names inside
        # resolve_bridge_scenario_cells + every registered
        # FAMILY_COMPLETENESS family == BRIDGE_CONTENDERS.
        resolver = re.search(
            r"resolve_bridge_scenario_cells\(\) \{(.*?)\n\}",
            run_sh, re.DOTALL,
        )
        self.assertIsNotNone(resolver, "run.sh: bridge resolver not found")
        bridge_cells = set(re.findall(
            r'add_cell "\$scenario" "([a-z0-9-]+)"', resolver.group(1)
        ))
        for members in re.findall(
            r'\["[^"]+"\]="([^"]*)"',
            declare_block("FAMILY_COMPLETENESS"),
        ):
            bridge_cells.update(members.split())
        self.assertEqual(bridge_cells, set(summarize.BRIDGE_CONTENDERS))
        # Bridge roster is the full roster minus the YAML pair.
        self.assertEqual(bridge_cells - full,
                         set(summarize.BRIDGE_CONTENDERS)
                         - set(summarize.FULL_CONTENDERS))

        # Reference contender (rc-u034): the REFERENCE_CONTENDERS
        # entries in run.sh must mirror summarize.HTTP_REFERENCE_
        # CONTENDERS exactly. Both sides are derived independently
        # (run.sh source grep vs python literal) — a single dict
        # equality guards both directions of the projection.
        reference = {}
        for scenario, member in re.findall(
            r'\["([^"]+)"\]="([^"]+)"',
            declare_block("REFERENCE_CONTENDERS"),
        ):
            reference.setdefault(scenario, set()).add(member)
        self.assertEqual(
            reference,
            {k: set(v) for k, v in
             summarize.HTTP_REFERENCE_CONTENDERS.items()},
        )

        # Era-3 m3/m4 exclusion (e_opus ruling D5, bd rc-h42s6,
        # era3-rerun-manifest gate 6): run.sh's plain scalar
        # M3_EXCLUDED_CONTENDERS (applied in m3_measure only) mirrors
        # summarize.M3_M4_EXCLUDED_CONTENDERS — the m3/m4-scoped
        # projection pair guarded here.
        excl = re.search(
            r'^M3_EXCLUDED_CONTENDERS="([^"]*)"', run_sh, re.MULTILINE
        )
        self.assertIsNotNone(
            excl, "run.sh: M3_EXCLUDED_CONTENDERS not found"
        )
        self.assertEqual(
            tuple(sorted(excl.group(1).split())),
            tuple(sorted(summarize.M3_M4_EXCLUDED_CONTENDERS)),
        )

        # The 53-cell arithmetic itself: the SCENARIO_M2_PROTOCOL keys
        # enumerate the 7 registered scenarios (5 full-set + 2 bridge,
        # per SCENARIO_ARTIFACT_SET); 5 × 8 + 2 × 6 = 52 expected
        # identities plus 1 reference cell (http-server/axum-bare, per
        # REFERENCE_CONTENDERS) = 53, and summarize.expected_roster
        # reproduces exactly that count from the same projections.
        all_scenarios = set(entries)
        self.assertEqual(len(all_scenarios), 7)
        self.assertEqual(all_scenarios - bridge_keys,
                         {"startup-minimal", "t2-json", "split-aggregate",
                          "t2-realistic-eip", "http-server"})
        self.assertEqual(
            5 * len(summarize.FULL_CONTENDERS)
            + 2 * len(summarize.BRIDGE_CONTENDERS)
            + 1,  # the http-server/axum-bare reference cell
            53,
        )
        self.assertEqual(
            len(summarize.expected_roster(sorted(all_scenarios))), 53
        )

    def test_reference_contender_http_only(self):
        # rc-u034: the reference contender is http-server-only —
        # expected_roster carries http-server/axum-bare for no other
        # active scenario, and run.sh never lists axum-bare inside the
        # Pair A/B rosters (it is an out-of-roster reference cell).
        scenarios = (
            "http-server", "t2-json", "split-aggregate",
            "t2-realistic-eip", "startup-minimal",
            "xsd-validation-bridge", "xslt-bridge",
        )
        for scenario in scenarios:
            roster = summarize.expected_roster([scenario])
            self.assertEqual(
                "http-server/axum-bare" in roster,
                scenario == "http-server",
                f"unexpected reference-cell membership for {scenario}",
            )
        run_sh = (Path(__file__).resolve().parent / "run.sh").read_text(
            encoding="utf-8"
        )
        for pair in ("PAIR_A_CONTENDERS", "PAIR_B_CONTENDERS"):
            match = re.search(rf"declare -a {pair}=\(([^)]*)\)", run_sh)
            self.assertIsNotNone(match, f"run.sh: {pair} not found")
            self.assertNotIn("axum-bare", match.group(1))

    def test_reference_registration_site_pinned(self):
        # rc-u034 registration site: REFERENCE_CONTENDERS is consumed
        # ONLY inside resolve_all_cells (>=1 reference in its body) —
        # resolve_bridge_scenario_cells has no reference keys by
        # contract (0 matches in its body). Same source-grep technique
        # as the bridge-set guard above.
        run_sh = (Path(__file__).resolve().parent / "run.sh").read_text(
            encoding="utf-8"
        )
        all_cells = re.search(
            r"resolve_all_cells\(\) \{(.*?)\n\}", run_sh, re.DOTALL
        )
        self.assertIsNotNone(all_cells, "run.sh: resolve_all_cells not found")
        self.assertGreaterEqual(
            len(re.findall("REFERENCE_CONTENDERS", all_cells.group(1))), 1
        )
        resolver = re.search(
            r"resolve_bridge_scenario_cells\(\) \{(.*?)\n\}",
            run_sh, re.DOTALL,
        )
        self.assertIsNotNone(resolver, "run.sh: bridge resolver not found")
        self.assertEqual(
            re.findall("REFERENCE_CONTENDERS", resolver.group(1)), []
        )

    def test_m3_exclusion_application_site_pinned(self):
        # Era-3 D5 exclusion (bd rc-h42s6, era3-rerun-manifest gate 6):
        # M3_EXCLUDED_CONTENDERS is defined ONCE and applied ONLY inside
        # m3_measure — the function that owns the m3/m4 measured set
        # (proto_cells). PROTOCOL_A_CELLS registration
        # (resolve_all_cells) must keep the node cells: m1/m2 protocol
        # A still measures them. Source-grep technique, same as the
        # reference-registration pin above.
        run_sh = (Path(__file__).resolve().parent / "run.sh").read_text(
            encoding="utf-8"
        )
        # Defined exactly once, as a plain scalar.
        self.assertEqual(
            len(re.findall(
                r'^M3_EXCLUDED_CONTENDERS="', run_sh, re.MULTILINE
            )),
            1,
        )
        # Referenced inside m3_measure, and the measured set is the
        # FILTERED proto_cells. PROTOCOL_A_CELLS is read exactly once
        # in the body — the filter itself — while every measurement /
        # aggregation loop iterates proto_cells (a PROTOCOL_A_CELLS
        # aggregation would emit bogus all-zero status=ok summaries
        # for excluded cells).
        start = run_sh.index("m3_measure() {")
        end = run_sh.index("run_m3_with_validation() {")
        m3_body = run_sh[start:end]
        self.assertGreaterEqual(
            len(re.findall(r"\bM3_EXCLUDED_CONTENDERS\b", m3_body)), 1
        )
        # The membership test must be wildcard-padded on BOTH ends —
        # a missing trailing * matches only the LAST set entry and
        # silently lets the others run m3/m4.
        self.assertIn(
            '[[ " $M3_EXCLUDED_CONTENDERS " == *" ${cell##*/} "* ]]',
            m3_body,
        )
        self.assertIn('"${proto_cells[@]}"', m3_body)
        # Raw-literal pin (spelling-independent): exactly ONE
        # PROTOCOL_A_CELLS array read may exist in the m3 body — the
        # filter. Any second read (different loop var, array copy)
        # escapes m3/m4 exclusion and fails this count.
        self.assertEqual(
            m3_body.count('"${PROTOCOL_A_CELLS[@]}"'), 1
        )
        self.assertEqual(
            m3_body.count('for cell in "${proto_cells[@]}"'), 3
        )
        # Cell registration never references the exclusion set.
        resolver = re.search(
            r"resolve_all_cells\(\) \{(.*?)\n\}", run_sh, re.DOTALL
        )
        self.assertIsNotNone(resolver, "run.sh: resolve_all_cells not found")
        self.assertEqual(
            re.findall(r"\bM3_EXCLUDED_CONTENDERS\b", resolver.group(1)), []
        )

    def test_full_roster_zero_gaps_with_flat_protocol_a_m2(self):
        # Task 2.7.1 acceptance: the canonical 53-cell roster (5 full
        # scenarios + 2 bridge scenarios + the http-server/axum-bare
        # reference cell) with http-server m2 in the REAL flat
        # protocol-A layout and every other warm cell nested
        # protocol-B — completeness reports ZERO gaps and --publish
        # exits 0 (before the fix http-server's 8 flat dirs were
        # silently skipped → 8 permanent m2 gaps).
        full = summarize.FULL_CONTENDERS
        bridge = summarize.BRIDGE_CONTENDERS
        # rc-u034: http-server carries one reference contender outside
        # the Pair A/B roster — its cell is part of the 53-cell roster,
        # so the fixtures below must emit it alongside the full set.
        http_full = full + summarize.HTTP_REFERENCE_CONTENDERS["http-server"]
        scenarios = (
            ("http-server", http_full),
            ("t2-json", full),
            ("split-aggregate", full),
            ("t2-realistic-eip", full),
            ("startup-minimal", full),
            ("xsd-validation-bridge", bridge),
            ("xslt-bridge", bridge),
        )
        run = self.root / "20260905T230000Z"
        for scenario, contenders in scenarios:
            for contender in contenders:
                cell = run / f"{scenario}_{contender}"
                cell.mkdir(parents=True)
                (cell / "samples.txt").write_text(
                    "startup-ms rss-kb\n12 900\n14 950\n",
                    encoding="utf-8",
                )
        # m2: http-server flat protocol-A (including its reference
        # cell); every other warm cell nested protocol-B.
        # startup-minimal is cold-only (no m2).
        for contender in http_full:
            flat = run / "m2-round-0" / f"http-server_{contender}"
            flat.mkdir(parents=True)
            (flat / "protocol-a-summary.txt").write_text(
                _protocol_a_summary(500), encoding="utf-8"
            )
        for scenario, contenders in scenarios:
            if scenario in ("http-server", "startup-minimal"):
                continue
            for contender in contenders:
                nested = run / "m2-round-0" / scenario / contender
                nested.mkdir(parents=True)
                (nested / "m2-summary.json").write_text(
                    json.dumps({
                        "median_p99_ns": 400,
                        "round_p99s_ns": [400],
                        "total_samples": 700,
                        "malformed_records": 0,
                        "is_invalidated": False,
                    }),
                    encoding="utf-8",
                )
        meta = dict(
            META,
            scenarios=",".join(s for s, _ in scenarios),
            run_id="20260905T230000Z",
        )
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(run, meta)
        self.assertEqual(len(record["expected_cells"]), 53)
        self.assertEqual(summarize.completeness_gaps(record), [])
        # End-to-end: the completed record publishes clean (exit 0).
        records = self.root / "records"
        records.mkdir()
        (records / "index.json").write_text(
            json.dumps({"index_schema_version": 1, "runs": []}) + "\n",
            encoding="utf-8",
        )
        source = self.root / "summarized-20260905T230000Z"
        summarize.emit_json(record, source)
        summarize.emit_summary(record, source)
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            with contextlib.redirect_stdout(io.StringIO()):
                rc = summarize.main([
                    "--publish",
                    "--run-dir", str(source),
                    "--records-dir", str(records),
                ])
        self.assertEqual(rc, 0)
        self.assertEqual(err.getvalue(), "")

    def _http_m3m4_run(self, run_id, node_m3m4):
        """http-server run dir: m1 + flat protocol-A m2 for the full
        roster (8 contenders + the axum-bare reference cell), plus
        m3/m4 summaries — for the node family too when `node_m3m4`
        (the era-2 shape), only for the D5-allowed cells otherwise
        (the era-3 NEW-record shape run.sh m3_measure produces)."""
        run = self.root / run_id
        http_full = (
            tuple(summarize.FULL_CONTENDERS)
            + summarize.HTTP_REFERENCE_CONTENDERS["http-server"]
        )
        for contender in http_full:
            cell = run / f"http-server_{contender}"
            cell.mkdir(parents=True)
            (cell / "samples.txt").write_text(
                "startup-ms rss-kb\n12 900\n14 950\n", encoding="utf-8"
            )
            flat = run / "m2-round-0" / f"http-server_{contender}"
            flat.mkdir(parents=True)
            (flat / "protocol-a-summary.txt").write_text(
                _protocol_a_summary(500), encoding="utf-8"
            )
            if (
                contender in summarize.M3_M4_EXCLUDED_CONTENDERS
                and not node_m3m4
            ):
                continue
            (cell / "m3-summary.json").write_text(
                json.dumps({
                    "cell": f"http-server/{contender}",
                    "status": "ok",
                    "median_mean_msgs_per_sec": 1000.0,
                    "min_mean": 900.0,
                    "max_mean": 1100.0,
                    "per_round_means": [900.0, 1100.0],
                    "rounds": 2,
                    "duration_secs": 10.0,
                    "warmup_secs": 2.0,
                }),
                encoding="utf-8",
            )
            (cell / "m4-summary.json").write_text(
                json.dumps({
                    "cell": f"http-server/{contender}",
                    "status": "ok",
                    "rss_initial_kib": 9000,
                    "rss_final_kib": 9012,
                    "rss_delta_kib": 12,
                    "rss_max_kib": 9100,
                    "representative_round": 0,
                    "measurement_window_secs": 10.0,
                    "interval_ms": 2000,
                    "delta_median": 12.0,
                    "delta_min": 10.0,
                    "delta_max": 14.0,
                    "delta_p25": 11.0,
                    "delta_p75": 13.0,
                    "delta_distribution": [10.0, 12.0, 14.0],
                    "rss_samples": [],
                }),
                encoding="utf-8",
            )
        return run

    def _m3m4_identities(self, record):
        return {
            (c["contender"], c["metric"])
            for c in record["cells"]
            if c["metric"] in ("m3", "m4")
        }

    def test_era3_new_record_node_m3_m4_absent_publishes_clean(self):
        # Era-3 D5 exclusion (bd rc-h42s6, era3-rerun-manifest gate 6):
        # a NEW http-server record's m3/m4 evidence carries NO
        # node-fastify/node-native cells (run.sh m3_measure filters
        # them), while m1/m2 keep the node cells. The completeness
        # machinery must publish that shape clean — no node m3/m4 gap
        # exists to demand — and must STILL demand node m1/m2: the
        # roster identities stay.
        run = self._http_m3m4_run("20260916T000000Z", node_m3m4=False)
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run,
                dict(META, era="3", scenarios="http-server",
                     run_id="20260916T000000Z"),
            )
        # The m1/m2-governed roster KEEPS the node identities.
        self.assertIn("http-server/node-fastify",
                      record["expected_cells"])
        self.assertIn("http-server/node-native",
                      record["expected_cells"])
        # Observed m3/m4 carry no node cells.
        m3m4 = self._m3m4_identities(record)
        self.assertNotIn(("node-fastify", "m3"), m3m4)
        self.assertNotIn(("node-native", "m4"), m3m4)
        self.assertNotIn(("node-fastify", "m4"), m3m4)
        self.assertNotIn(("node-native", "m3"), m3m4)
        # ZERO gaps: the machinery does not expect node m3/m4.
        self.assertEqual(summarize.completeness_gaps(record), [])
        # End-to-end: the record publishes clean (exit 0).
        records = self.root / "records-era3"
        records.mkdir()
        (records / "index.json").write_text(
            json.dumps({"index_schema_version": 1, "runs": []}) + "\n",
            encoding="utf-8",
        )
        source = self.root / "summarized-20260916T000000Z"
        summarize.emit_json(record, source)
        summarize.emit_summary(record, source)
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            with contextlib.redirect_stdout(io.StringIO()):
                rc = summarize.main([
                    "--publish",
                    "--run-dir", str(source),
                    "--records-dir", str(records),
                ])
        self.assertEqual(rc, 0)
        self.assertEqual(err.getvalue(), "")
        # Control: strip a node m1 cell from the record and the gap IS
        # named — the m1/m2 expectation keeps the node identities.
        stripped = dict(
            record,
            cells=[
                c for c in record["cells"]
                if not (c["contender"] == "node-fastify"
                        and c["metric"] == "m1")
            ],
        )
        self.assertEqual(
            summarize.completeness_gaps(stripped),
            ["http-server/node-fastify/m1"],
        )

    def test_era2_record_with_node_m3_m4_still_validates(self):
        # Era-2 sealed-record contract: era-2 MEASURED the node family
        # on m3/m4, and its persisted expected_cells governs validation
        # — the era-3 D5 exclusion must NOT retroactively invalidate
        # that shape. Completeness never derives per-metric m3/m4
        # expectations, so a record carrying node m3/m4 evidence stays
        # a clean, publishable record.
        run = self._http_m3m4_run("20260915T000000Z", node_m3m4=True)
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            record = summarize.build_record(
                run,
                dict(META, era="2", scenarios="http-server",
                     run_id="20260915T000000Z"),
            )
        m3m4 = self._m3m4_identities(record)
        self.assertIn(("node-fastify", "m3"), m3m4)
        self.assertIn(("node-native", "m4"), m3m4)
        self.assertEqual(summarize.completeness_gaps(record), [])

    def test_m2_presence_state_verdicts(self):
        # bd rc-u047: the shared identity→measured|attempted|None
        # helper behind completeness_gaps and _m2_presence_counts.
        # Invalid shapes never count; measured wins over every attempt
        # signal; the legacy list alone still counts as attempted.
        measured = {"scenario": "t2-json", "contender": "x",
                    "metric": "m2", "round_values": [1.0],
                    "median": 1.0, "unit": "ns"}
        attempted = {"scenario": "t2-json", "contender": "x",
                     "metric": "m2", "status": "unconverged",
                     "reason": "r", "rounds": 1}
        invalid = {"scenario": "t2-json", "contender": "x",
                   "metric": "m2", "status": "bogus", "reason": "r",
                   "rounds": 1}
        state = summarize._m2_presence_state
        self.assertEqual(state("t2-json/x", [measured], set()),
                         "measured")
        self.assertEqual(state("t2-json/x", [attempted], set()),
                         "attempted")
        self.assertEqual(state("t2-json/x", [], {"t2-json/x"}),
                         "attempted")
        # Measured wins over attempt evidence AND the legacy list.
        self.assertEqual(
            state("t2-json/x", [measured, attempted], {"t2-json/x"}),
            "measured",
        )
        # Invalid shapes are skipped, never counted.
        self.assertIsNone(state("t2-json/x", [invalid], set()))
        self.assertIsNone(state("t2-json/x", [], set()))

    def test_zero_cells_is_loud(self):
        run = self.root / "20260905T170000Z"
        (run / "http-server_some-contender").mkdir(parents=True)  # empty
        with self.assertRaises(ValueError) as cm:
            summarize.load_cells(run)
        self.assertIn("0 measurement cells", str(cm.exception))
        self.assertIn("20260905T170000Z", str(cm.exception))

    def test_zero_cells_cli_exits_nonzero(self):
        run = self.root / "20260905T180000Z"
        (run / "http-server_x").mkdir(parents=True)
        meta_path = self.root / "meta.json"
        meta_path.write_text(json.dumps(META), encoding="utf-8")
        out = self.root / "out"
        with mock.patch.dict(
            os.environ, {"BENCH_PAYLOAD_DIGEST_BIN": "true"}
        ):
            rc = summarize.main([
                "--run-dir", str(run),
                "--meta", str(meta_path),
                "--out-dir", str(out),
            ])
        self.assertEqual(rc, 1)
        self.assertFalse((out / "run.json").exists())

    def _ratio_stub(self, name, num_arg="na", den_arg="nd",
                    point=1.5, ci_lo=1.4, ci_hi=1.6):
        """aggregate-ratios stub speaking the REAL binary vocabulary:
        numerator/denominator are CELL-DIR basenames of the two input
        m3-summary.json paths (ratios.rs RatioReport `cell_dir`)."""
        return self._make_stub(
            name,
            "#!/bin/sh\n"
            'na=$(basename "$(dirname "$1")")\n'
            'nd=$(basename "$(dirname "$2")")\n'
            'printf \'{"numerator":"%s","denominator":"%s","metric":"m3",'
            f'"point":{point},"ci_lo":{ci_lo},"ci_hi":{ci_hi},'
            '"method":"bootstrap-paired"}\\n\' "$' + num_arg + '" "$'
            + den_arg + '"\n',
        )

    def test_ratio_delegation(self):
        # The stub echoes the CELL-DIR basenames it received as
        # numerator/denominator — exactly what the real binary prints
        # for the now-flat paths (`t2-json_rust-camel-lib`, not the
        # bare contender). compute_ratios must normalize that
        # vocabulary to the SCHEMA's bare contender names while
        # keeping the PAIRING DIRECTION: rust-camel-lib is numerator.
        stub = self._ratio_stub("stub-ratios.sh")
        record = self._record()
        env = {
            "BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest),
            "BENCH_AGGREGATE_RATIOS_BIN": str(stub),
        }
        with mock.patch.dict(os.environ, env):
            record["ratios"] = summarize.compute_ratios(
                record, run_dir=self.run_dir
            )
        # Pinned pairing rule + name normalization: numerator is the
        # bare contender name. The stub emits no `degenerate` key;
        # _ratio_row recomputes it from the final values (False here).
        self.assertEqual(
            record["ratios"],
            [{
                "numerator": "rust-camel-lib",
                "denominator": "camel-standalone-dsl",
                "metric": "m3",
                "point": 1.5,
                "ci_lo": 1.4,
                "ci_hi": 1.6,
                "degenerate": False,
                "method": "bootstrap-paired",
            }],
        )

    def test_ratio_mirrored_when_binary_flips_direction(self):
        # If the binary reports the pair in the opposite direction
        # (its numerator basename == our denominator cell dir), the
        # values must mirror with the names: ratio(A,B) = 1/ratio(B,A)
        # and the CI bounds swap under inversion.
        stub = self._ratio_stub(
            "stub-ratios-flipped.sh", num_arg="nd", den_arg="na",
            point=2.0, ci_lo=1.5, ci_hi=3.0,
        )
        record = self._record()
        env = {
            "BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest),
            "BENCH_AGGREGATE_RATIOS_BIN": str(stub),
        }
        with mock.patch.dict(os.environ, env):
            record["ratios"] = summarize.compute_ratios(
                record, run_dir=self.run_dir
            )
        row = record["ratios"][0]
        self.assertEqual(row["numerator"], "rust-camel-lib")
        self.assertEqual(row["denominator"], "camel-standalone-dsl")
        self.assertEqual(row["point"], 0.5)
        self.assertAlmostEqual(row["ci_lo"], 1.0 / 3.0)
        self.assertAlmostEqual(row["ci_hi"], 1.0 / 1.5)
        self.assertEqual(row["method"], "bootstrap-paired")

    def test_ratio_table_marks_degenerate(self):
        # A ratio whose published ci_hi equals its point exactly is
        # degenerate (zero-width side, run-2 m3 mechanism): the Ratios
        # table shows `true` in the dedicated column. Non-degenerate
        # rows AND legacy rows lacking the key show `-` (no crash).
        record = self._record()
        record["ratios"] = [
            {
                "numerator": "rust-camel-lib",
                "denominator": "node-fastify",
                "metric": "m3",
                "point": 4.401240447859682,
                "ci_lo": 4.371287095711903,
                "ci_hi": 4.401240447859682,
                "method": "bootstrap-paired",
                "degenerate": True,
            },
            {
                "numerator": "rust-camel-lib",
                "denominator": "node-native",
                "metric": "m3",
                "point": 2.0,
                "ci_lo": 1.9,
                "ci_hi": 2.1,
                "method": "bootstrap-paired",
                "degenerate": False,
            },
            {
                # Legacy row (pre-field record): the renderer just
                # shows `-`; recomputation lives in _ratio_row.
                "numerator": "rust-camel-lib",
                "denominator": "camel-standalone-dsl",
                "metric": "m3",
                "point": 1.5,
                "ci_lo": 1.4,
                "ci_hi": 1.6,
                "method": "bootstrap-paired",
            },
        ]
        out = self.root / "out-ratio-table"
        summarize.emit_summary(record, out)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        self.assertIn(
            "| numerator | denominator | metric | point | ci_lo | ci_hi"
            " | degenerate | method |",
            summary,
        )
        self.assertIn(
            "| --- | --- | --- | --- | --- | --- | --- | --- |",
            summary,
        )
        self.assertIn(
            "| rust-camel-lib | node-fastify | m3 | 4.401240447859682"
            " | 4.371287095711903 | 4.401240447859682 | true"
            " | bootstrap-paired |",
            summary,
        )
        self.assertIn(
            "| rust-camel-lib | node-native | m3 | 2.0 | 1.9 | 2.1"
            " | - | bootstrap-paired |",
            summary,
        )
        self.assertIn(
            "| rust-camel-lib | camel-standalone-dsl | m3 | 1.5 | 1.4"
            " | 1.6 | - | bootstrap-paired |",
            summary,
        )

    def test_ratio_row_mirror_preserves_degenerate(self):
        # The binary reported the pair INVERTED with a collapsed lower
        # bound (ci_lo == point pre-mirror). Mirroring inverts both
        # with the SAME 1/x, so the collapse moves to ci_hi: recomputed
        # from the FINAL (post-mirror) values, the flag must be True —
        # inversion preserves exact equality by construction.
        collapsed = 1.0 / 4.401240447859682
        raw = {
            "numerator": "http-server_node-fastify",
            "denominator": "http-server_rust-camel-lib",
            "metric": "m3",
            "point": collapsed,
            "ci_lo": collapsed,
            "ci_hi": 1.0 / 4.371287095711903,
            "method": "bootstrap-paired",
        }
        out = summarize._ratio_row(
            raw, "http-server", "rust-camel-lib", "node-fastify"
        )
        self.assertEqual(out["numerator"], "rust-camel-lib")
        self.assertEqual(out["denominator"], "node-fastify")
        self.assertEqual(out["ci_hi"], out["point"])
        self.assertIs(out["degenerate"], True)

    def test_known_ci_bounds_flow_to_run_json_and_summary(self):
        # Design exit "one ratio with known CI bounds flowing --json ->
        # run.json -> summary.md". Two crafted IDENTICAL per-round
        # arrays: the true paired ratio is exactly 1.0 and the
        # percentile bootstrap CI degenerates to [1.0, 1.0]; the stub
        # returns that true value while speaking the real binary's
        # cell-dir-basename vocabulary. The seam runs through main()
        # end-to-end (real argv parsing, real emit paths) without a
        # cargo dependency in the Python test env — the Rust side of
        # the contract is pinned by ratios.rs's own known-bounds
        # tests.
        run = self.root / "20260723T161422Z"  # era-1-shaped: no samples.txt
        for contender in ("rust-camel-lib", "camel-standalone-dsl"):
            cell = run / f"http-server_{contender}"
            cell.mkdir(parents=True)
            (cell / "m3-summary.json").write_text(
                json.dumps({
                    "cell": f"http-server/{contender}",
                    "status": "ok",
                    "per_round_means": [100.0, 100.0, 100.0],
                    "rounds": 3,
                }),
                encoding="utf-8",
            )
        stub = self._ratio_stub(
            "stub-ratios-one.sh", point=1.0, ci_lo=1.0, ci_hi=1.0
        )
        meta_path = self.root / "meta.json"
        meta_path.write_text(
            json.dumps(dict(META, run_id="20260723T161422Z")), encoding="utf-8"
        )
        out = self.root / "out"
        env = {
            "BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest),
            "BENCH_AGGREGATE_RATIOS_BIN": str(stub),
        }
        with mock.patch.dict(os.environ, env):
            rc = summarize.main([
                "--run-dir", str(run),
                "--meta", str(meta_path),
                "--out-dir", str(out),
            ])
        self.assertEqual(rc, 0)
        record = json.loads((out / "run.json").read_text(encoding="utf-8"))
        self.assertEqual(record["run_id"], "20260723T161422Z")
        self.assertEqual(len(record["ratios"]), 1)
        row = record["ratios"][0]
        self.assertEqual(row["numerator"], "rust-camel-lib")
        self.assertEqual(row["denominator"], "camel-standalone-dsl")
        self.assertEqual(row["point"], 1.0)
        self.assertEqual(row["ci_lo"], 1.0)
        self.assertEqual(row["ci_hi"], 1.0)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        # point == ci_lo == ci_hi == 1.0: the collapsed interval is
        # degenerate, so the table marks the row `true`.
        self.assertIn(
            "| rust-camel-lib | camel-standalone-dsl | m3"
            " | 1.0 | 1.0 | 1.0 | true | bootstrap-paired |",
            summary,
        )

    # ---- DEGENERATE-PAIR RULE (e_opus fixture-shape ruling item 3;
    # CONTEXT.md §3: comparisons are valid WITHIN Pair A/B only) ----

    def _bridge_m3_run(self, scenario="xsd-validation-bridge"):
        r"""Run dir measuring the six BRIDGE_CONTENDERS under one
        bridge scenario (m3 only): Pair A's three cells plus Pair B's
        LONE rust-camel-cli — the asymmetric matrix from the ruling."""
        run = self.root / "20260907T010000Z"
        for contender in summarize.BRIDGE_CONTENDERS:
            cell = run / f"{scenario}_{contender}"
            cell.mkdir(parents=True)
            (cell / "m3-summary.json").write_text(
                json.dumps({
                    "cell": f"{scenario}/{contender}",
                    "status": "ok",
                    "per_round_means": [100.0, 100.0],
                    "rounds": 2,
                }),
                encoding="utf-8",
            )
        return run

    def _ratio_record(self, run, scenarios):
        env = {"BENCH_PAYLOAD_DIGEST_BIN": str(self.stub_digest)}
        with mock.patch.dict(os.environ, env):
            return summarize.build_record(
                run, dict(META, scenarios=scenarios)
            )

    def test_bridge_lone_cli_cell_never_enters_ratios(self):
        # Bridge scenarios reduce Pair B to rust-camel-cli
        # (BRIDGE_CONTENDERS omits the YAML JVM variants). The
        # DEGENERATE-PAIR RULE bans its promotion into a ratio against
        # the Pair A numerator: excluded as numerator AND denominator,
        # in bare-name AND cell-dir form. Pair A and node-family rows
        # (both ≥2 cells) survive.
        run = self._bridge_m3_run()
        stub = self._ratio_stub("stub-ratios-bridge.sh")
        record = self._ratio_record(run, "xsd-validation-bridge")
        with mock.patch.dict(
            os.environ, {"BENCH_AGGREGATE_RATIOS_BIN": str(stub)}
        ):
            ratios = summarize.compute_ratios(record, run_dir=run)
        # Not a ratio participant under EITHER vocabulary.
        self.assertNotIn("rust-camel-cli", json.dumps(ratios))
        self.assertEqual(
            [(r["numerator"], r["denominator"]) for r in ratios],
            [
                ("rust-camel-lib", "camel-quarkus-dsl-native"),
                ("rust-camel-lib", "camel-standalone-dsl"),
                ("rust-camel-lib", "node-fastify"),
                ("rust-camel-lib", "node-native"),
            ],
        )

    def test_bridge_pair_a_ratios_still_computed(self):
        # Pair A keeps its WITHIN-pair comparisons for bridges: lib vs
        # standalone-dsl and lib vs quarkus-dsl-native must survive the
        # degenerate exclusion untouched.
        run = self._bridge_m3_run("xslt-bridge")
        stub = self._ratio_stub("stub-ratios-pair-a.sh")
        record = self._ratio_record(run, "xslt-bridge")
        with mock.patch.dict(
            os.environ, {"BENCH_AGGREGATE_RATIOS_BIN": str(stub)}
        ):
            ratios = summarize.compute_ratios(record, run_dir=run)
        pairs = {(r["numerator"], r["denominator"]) for r in ratios}
        self.assertTrue({
            ("rust-camel-lib", "camel-standalone-dsl"),
            ("rust-camel-lib", "camel-quarkus-dsl-native"),
        } <= pairs)

    def test_bridge_cli_labeled_unpaired_context_only(self):
        # The renderer flags the degenerate cell as unpaired
        # (context-only) so no reader mistakes it for a ratio
        # participant.
        run = self._bridge_m3_run()
        record = self._ratio_record(run, "xsd-validation-bridge")
        out = self.root / "out-unpaired"
        summarize.emit_summary(record, out)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        self.assertIn("## Unpaired (context-only)", summary)
        self.assertIn(
            "| xsd-validation-bridge | rust-camel-cli | B |", summary
        )

    def test_degenerate_pair_function_lone_cells(self):
        # The pairing function, constructed directly: a lone Pair B
        # cell degenerates among Pair A company; one lone cell PER pair
        # means BOTH degenerate; non-roster contenders (node family,
        # reference cells) are never degenerate.
        self.assertEqual(
            summarize.degenerate_pair_contenders([
                "camel-standalone-dsl", "rust-camel-lib", "rust-camel-cli",
            ]),
            {"rust-camel-cli"},
        )
        self.assertEqual(
            summarize.degenerate_pair_contenders(
                ["rust-camel-lib", "rust-camel-cli"]
            ),
            {"rust-camel-lib", "rust-camel-cli"},
        )
        self.assertEqual(
            summarize.degenerate_pair_contenders(["rust-camel-cli"]),
            {"rust-camel-cli"},
        )
        self.assertEqual(
            summarize.degenerate_pair_contenders(
                ["node-fastify", "axum-bare"]
            ),
            set(),
        )

    def test_synthetic_lone_pair_cell_excluded_and_labeled(self):
        # NON-bridge scenario with a synthetic single-cell pair:
        # t2-json measuring {rust-camel-cli, node-fastify, node-native}
        # — the cli is Pair B's only cell, so it is context-only while
        # the non-roster node pair still ratios. The numerator
        # fallback must also skip the degenerate cell (it would have
        # been a denominator of the alphabetically-first numerator
        # pre-rule).
        run = self.root / "20260907T020000Z"
        for contender in ("rust-camel-cli", "node-fastify", "node-native"):
            cell = run / f"t2-json_{contender}"
            cell.mkdir(parents=True)
            (cell / "m3-summary.json").write_text(
                json.dumps({
                    "cell": f"t2-json/{contender}",
                    "status": "ok",
                    "per_round_means": [100.0, 100.0],
                    "rounds": 2,
                }),
                encoding="utf-8",
            )
        stub = self._ratio_stub("stub-ratios-lone.sh")
        record = self._ratio_record(run, "t2-json")
        with mock.patch.dict(
            os.environ, {"BENCH_AGGREGATE_RATIOS_BIN": str(stub)}
        ):
            ratios = summarize.compute_ratios(record, run_dir=run)
        self.assertNotIn("rust-camel-cli", json.dumps(ratios))
        self.assertEqual(
            [(r["numerator"], r["denominator"]) for r in ratios],
            [("node-fastify", "node-native")],
        )
        out = self.root / "out-lone"
        summarize.emit_summary(record, out)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        self.assertIn("## Unpaired (context-only)", summary)
        self.assertIn("| t2-json | rust-camel-cli | B |", summary)

    def test_non_bridge_roster_never_degenerate(self):
        # Regression pin: in the full roster every pair contributes
        # >=2 cells, so the rule is a no-op — the full 7-denominator
        # ratio set (cli INCLUDED: Pair B has all three members there)
        # is identical to the pre-rule behavior. The bridge roster is
        # where the rule bites.
        self.assertEqual(
            summarize.degenerate_pair_contenders(
                summarize.FULL_CONTENDERS
            ),
            set(),
        )
        self.assertEqual(
            summarize.degenerate_pair_contenders(
                summarize.BRIDGE_CONTENDERS
            ),
            {"rust-camel-cli"},
        )
        run = self.root / "20260907T030000Z"
        for contender in summarize.FULL_CONTENDERS:
            cell = run / f"http-server_{contender}"
            cell.mkdir(parents=True)
            (cell / "m3-summary.json").write_text(
                json.dumps({
                    "cell": f"http-server/{contender}",
                    "status": "ok",
                    "per_round_means": [100.0, 100.0],
                    "rounds": 2,
                }),
                encoding="utf-8",
            )
        stub = self._ratio_stub("stub-ratios-full.sh")
        record = self._ratio_record(run, "http-server")
        with mock.patch.dict(
            os.environ, {"BENCH_AGGREGATE_RATIOS_BIN": str(stub)}
        ):
            ratios = summarize.compute_ratios(record, run_dir=run)
        self.assertEqual(
            [(r["numerator"], r["denominator"]) for r in ratios],
            [
                ("rust-camel-lib", name)
                for name in sorted(
                    set(summarize.FULL_CONTENDERS) - {"rust-camel-lib"}
                )
            ],
        )
        # Absence pin: a non-degenerate summary renders NO unpaired
        # section (the rule is a strict no-op on the full roster).
        out = self.root / "out-full"
        summarize.emit_summary(record, out)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        self.assertNotIn(
            "## Unpaired", summary,
            "full-roster summary must not render an unpaired section",
        )

    def test_all_lone_pair_scenario_no_ratios_no_crash(self):
        # Scenario whose ONLY measured m3 cell is a lone-pair cell:
        # no pairable contender exists — compute_ratios must return []
        # (not IndexError on the numerator fallback) and emit_summary
        # labels the cell unpaired.
        run = self.root / "20260907T040000Z"
        cell = run / "xsd-validation-bridge_rust-camel-cli"
        cell.mkdir(parents=True)
        (cell / "m3-summary.json").write_text(
            json.dumps({
                "cell": "xsd-validation-bridge/rust-camel-cli",
                "status": "ok",
                "per_round_means": [100.0, 100.0],
                "rounds": 2,
            }),
            encoding="utf-8",
        )
        stub = self._ratio_stub("stub-ratios-all-lone.sh")
        record = self._ratio_record(run, "xsd-validation-bridge")
        with mock.patch.dict(
            os.environ, {"BENCH_AGGREGATE_RATIOS_BIN": str(stub)}
        ):
            ratios = summarize.compute_ratios(record, run_dir=run)
        self.assertEqual(ratios, [])
        out = self.root / "out-all-lone"
        summarize.emit_summary(record, out)
        summary = (out / "summary.md").read_text(encoding="utf-8")
        self.assertIn("## Unpaired (context-only)", summary)
        self.assertIn(
            "| xsd-validation-bridge | rust-camel-cli | B |", summary
        )


class DigestGuardCheckTest(unittest.TestCase):
    """`--check` rejects mutable/missing container digests (spec
    scenario "Digest recorded, tag rejected")."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.records = self.root / "records"
        self.records.mkdir()

    def _record_dir(self, container_digest, containerized=False):
        """One summarized record dir + its index entry, with the
        given digest/containerized flags; everything else valid."""
        record = {
            "schema_version": 1,
            "run_id": "20260905-v6",
            "era": "2",
            "date": "2026-09-05",
            "git_commit": "a" * 40,
            "container_digest": container_digest,
            "host_provenance": {
                "cpu_model": "test-cpu",
                "cores": 1,
                "kernel": "test-kernel",
                "containerized": containerized,
                "load": {"one": 0.0, "five": 0.0, "fifteen": 0.0},
            },
            "protocol": {
                "rounds": 1,
                "duration_secs": 1.0,
                "warmup_secs": 0.0,
                "order_seed": 0,
            },
            "cells": [{
                "scenario": "startup-minimal",
                "contender": "rust-camel-lib",
                "variant": "default",
                "payload_class": "shared",
                "metric": "m1",
                "round_values": [10.0, 12.0],
                "median": 11.0,
                "unit": "ms",
                "input_sha256": None,
            }],
            "ratios": [],
        }
        out = self.records / record["run_id"]
        summarize.emit_json(record, out)
        summarize.emit_summary(record, out)
        index = {
            "index_schema_version": 1,
            "runs": [summarize.index_entry(record)],
        }
        (self.records / "index.json").write_text(
            json.dumps(index) + "\n", encoding="utf-8"
        )
        return out

    def _check(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            rc = summarize.main(["--check", str(self.records)])
        return rc, err.getvalue()

    def test_digest_rejects_latest(self):
        # A record referencing the mutable newest tag must fail the
        # records guard, naming the record.
        self._record_dir("runner:latest", containerized=True)
        rc, err = self._check()
        self.assertEqual(rc, 1)
        self.assertIn("20260905-v6", err)
        self.assertIn("mutable tag", err)

    def test_digest_rejects_any_mutable_tag_shape(self):
        # The guard rejects ANY non-digest string, not just
        # `:latest` — a versioned tag like `benchmark-runner:era2`
        # floats exactly like `latest` and must never appear in a
        # record (same shape check the DIGEST file gets).
        self._record_dir("benchmark-runner:era2", containerized=True)
        rc, err = self._check()
        self.assertEqual(rc, 1)
        self.assertIn("20260905-v6", err)
        self.assertIn("mutable tag", err)

    def test_digest_null_rejected_when_containerized(self):
        # A containerized run without any digest is equally rejected.
        self._record_dir(None, containerized=True)
        rc, err = self._check()
        self.assertEqual(rc, 1)
        self.assertIn("20260905-v6", err)
        self.assertIn("empty container_digest", err)

    def test_digest_sha256_accepted_when_containerized(self):
        # Control: a pinned sha256 digest on a containerized run is
        # green — the guard has no false positive.
        self._record_dir("sha256:" + "b" * 64, containerized=True)
        rc, err = self._check()
        self.assertEqual(rc, 0, err)

    def test_digest_null_accepted_when_not_containerized(self):
        # Host (non-containerized) runs legitimately record null.
        self._record_dir(None, containerized=False)
        rc, err = self._check()
        self.assertEqual(rc, 0, err)

    def test_digest_non_string_rejected(self):
        # Type hole closed: a digest that is neither a string nor
        # null is a malformed record, rejected even when it would be
        # truthy (the old str-only endswith check let it slip through).
        self._record_dir(12345, containerized=False)
        rc, err = self._check()
        self.assertEqual(rc, 1)
        self.assertIn("20260905-v6", err)
        self.assertIn("container_digest must be a string or null", err)




class PreFieldShapeRenderingTest(unittest.TestCase):
    """e_opus ruling 2026-09-25: sealed pre-field records must render
    COMPUTED flags, never '-' for a computable unknown (unknown is not
    false). Canonical examples: run-1 20260903T084658Z bimodal node-native
    rounds and run-2 20260915T093128Z collapsed ci_hi == point ratio."""

    def _old_shape_cell(self):
        # No median_isolated key — exactly the sealed run-1 shape.
        return {
            "scenario": "t2-realistic-eip",
            "contender": "node-native",
            "metric": "m2",
            "unit": "us",
            "round_values": [6673, 6883, 9337, 16501, 16581],
            "median": 9337.0,
        }

    def _old_shape_ratio(self):
        # No degenerate key — exactly the sealed run-2 m3 shape.
        return {
            "numerator": "rust-camel-lib",
            "denominator": "node-fastify",
            "metric": "m3",
            "point": 4.401240447859682,
            "ci_lo": 4.371287,
            "ci_hi": 4.401240447859682,
            "method": "bootstrap-paired",
        }

    def test_resolver_computes_isolated_median_for_old_shape(self):
        self.assertTrue(
            summarize._resolved_median_isolated(self._old_shape_cell())
        )

    def test_resolver_stored_flag_wins_over_computation(self):
        cell = self._old_shape_cell()
        cell["median_isolated"] = False
        self.assertFalse(summarize._resolved_median_isolated(cell))

    def test_resolver_m4_old_shape_stays_false(self):
        cell = self._old_shape_cell()
        cell["metric"] = "m4"
        self.assertFalse(summarize._resolved_median_isolated(cell))

    def test_resolver_computes_degenerate_for_old_shape(self):
        self.assertTrue(
            summarize._resolved_degenerate(self._old_shape_ratio())
        )

    def test_resolver_stored_degenerate_wins(self):
        ratio = self._old_shape_ratio()
        ratio["degenerate"] = False
        self.assertFalse(summarize._resolved_degenerate(ratio))

    def test_emit_summary_renders_true_for_old_shapes(self):
        record = {
            "run_id": "t-oldshape",
            "date": "2026-09-03",
            "era": "2",
            "git_commit": "0" * 40,
            "cells": [self._old_shape_cell()],
            "ratios": [self._old_shape_ratio()],
        }
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            summarize.emit_summary(record, out)
            text = (out / "summary.md").read_text(encoding="utf-8")
        self.assertIn("| true |", text)  # median_isolated computed
        self.assertIn("true", text.split("## Ratios")[1])  # degenerate
        self.assertIn("`median_isolated: true`", text)  # footnote fired


class RecordsAllowlistCheckTest(unittest.TestCase):
    """check_records() fails closed on stray directories or top-level files."""

    def _run_check(self, records_dir):
        buf = io.StringIO()
        with contextlib.redirect_stderr(buf):
            rc = summarize.check_records(records_dir)
        return rc, buf.getvalue()

    def test_subdir_without_run_json_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            records_dir = Path(tmp) / "records"
            records_dir.mkdir()
            (records_dir / "index.json").write_text(
                json.dumps({"index_schema_version": 1, "runs": []}),
                encoding="utf-8",
            )
            stray = records_dir / "20261030T195324Z"
            stray.mkdir()
            (stray / "summary.md").write_text("# ad-hoc\n", encoding="utf-8")
            rc, err = self._run_check(records_dir)
        self.assertEqual(rc, 1)
        self.assertIn("20261030T195324Z", err)

    def test_unexpected_top_level_file_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            records_dir = Path(tmp) / "records"
            records_dir.mkdir()
            (records_dir / "index.json").write_text(
                json.dumps({"index_schema_version": 1, "runs": []}),
                encoding="utf-8",
            )
            (records_dir / "notes.md").write_text("stray\n", encoding="utf-8")
            rc, err = self._run_check(records_dir)
        self.assertEqual(rc, 1)
        self.assertIn("notes.md", err)

    def test_empty_index_without_schema_md_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            records_dir = Path(tmp) / "records"
            records_dir.mkdir()
            (records_dir / "index.json").write_text(
                json.dumps({"index_schema_version": 1, "runs": []}),
                encoding="utf-8",
            )
            rc, err = self._run_check(records_dir)
        self.assertEqual(rc, 0, err)


if __name__ == "__main__":
    unittest.main()
