"""Regression tests for run.sh scenario auto-discovery (bd rc-dh7t).

Auto-discovery (bare `bench run --dry-run`, no --scenarios=) must SKIP
tracked-but-inactive scenario dirs — ones with no SCENARIO_MARKER
registered, e.g. multi-step — with a stderr notice, never abort.
The fail-loud marker check for EXPLICIT --scenarios= selection
(resolve_all_cells) is intentional and not covered here: reaching it
requires the full fixture wiring.

These tests execute the REAL discover_scenarios() body, extracted
verbatim from run.sh, against a synthetic SCENARIOS_DIR. The full
--dry-run path needs built fixtures and bridge binaries, so it is not
unit-testable in CI; discovery itself has no such prerequisite.
"""
import pathlib
import re
import shlex
import subprocess
import tempfile
import unittest

RUN_SH = pathlib.Path(__file__).resolve().parent / "run.sh"
RUN_ALL_SH = pathlib.Path(__file__).resolve().parent / "run-all.sh"
SCENARIOS_DIR = pathlib.Path(__file__).resolve().parent.parent / "scenarios"

SKIP_NOTICE = (
    "notice: skipping inactive scenario 'multi-step'"
    " (no marker registered)"
)


def discover_body():
    """Extract the discover_scenarios() function verbatim from run.sh."""
    match = re.search(
        r"^discover_scenarios\(\) \{.*?^\}$",
        RUN_SH.read_text(),
        re.S | re.M,
    )
    if match is None:
        raise AssertionError("discover_scenarios() not found in run.sh")
    return match.group(0)


class DiscoverScenariosTest(unittest.TestCase):
    """discover_scenarios() over a synthetic scenarios dir."""

    def run_discovery(self, scenario_names):
        """Run the extracted function against a temp scenarios dir.

        One active scenario (t2-json) gets a registered marker, as the
        real harness does; every other dir stays marker-less, matching
        the tracked-but-inactive multi-step situation.
        """
        with tempfile.TemporaryDirectory() as tmp:
            scenarios_dir = pathlib.Path(tmp) / "scenarios"
            for name in scenario_names:
                (scenarios_dir / name).mkdir(parents=True)
            script = "\n".join([
                "set -u",
                'declare -A SCENARIO_MARKER=(["t2-json"]='
                '"BENCH_ROUTE_READY bytes=45")',
                'SCENARIOS_FILTER=""',
                f"SCENARIOS_DIR={shlex.quote(str(scenarios_dir))}",
                discover_body(),
                "discover_scenarios",
                'printf \'RESOLVED=%s\\n\' "${SCENARIOS[*]}"',
                "",
            ])
            return subprocess.run(
                ["bash", "-c", script],
                capture_output=True,
                text=True,
                timeout=30,
            )

    def test_auto_discovery_skips_inactive_multi_step(self):
        """Inactive multi-step dir yields a notice, not an abort."""
        proc = self.run_discovery(["multi-step", "t2-json"])
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn(SKIP_NOTICE, proc.stderr)
        self.assertIn("RESOLVED=t2-json", proc.stdout)
        self.assertNotIn("multi-step", proc.stdout)

    def test_auto_discovery_all_inactive_fails_loud(self):
        """Skip must not silently produce an empty scenario matrix."""
        proc = self.run_discovery(["multi-step"])
        self.assertEqual(proc.returncode, 1)
        self.assertIn(SKIP_NOTICE, proc.stderr)
        self.assertIn("error: no scenarios found under", proc.stderr)



def real_marker_decls():
    """Extract declare -A SCENARIO_MARKER=(...) and standalone assignments from run.sh."""
    text = RUN_SH.read_text()
    block = re.search(
        r"^declare -A SCENARIO_MARKER=\(.*?^\)$",
        text,
        re.S | re.M,
    )
    if block is None:
        raise AssertionError("declare -A SCENARIO_MARKER block not found in run.sh")
    extras = re.findall(
        r"^SCENARIO_MARKER\[\"[^\"]+\"\]=.*$",
        text,
        re.M,
    )
    return "\n".join(["BENCH_PAYLOAD_BYTES=1024", block.group(0), *extras])


def resolve_meta_scenarios_body():
    """Extract the resolve_meta_scenarios() function verbatim from run-all.sh."""
    match = re.search(
        r"^resolve_meta_scenarios\(\) \{.*?^\}$",
        RUN_ALL_SH.read_text(),
        re.S | re.M,
    )
    if match is None:
        raise AssertionError("resolve_meta_scenarios() not found in run-all.sh")
    return match.group(0)


class RunAllMetaScenariosTest(unittest.TestCase):
    """run-all.sh META_SCENARIOS stays aligned with run.sh active discovery."""

    EXPECTED_ACTIVE = (
        "http-server,split-aggregate,startup-minimal,t2-json,"
        "t2-realistic-eip,xsd-validation-bridge,xslt-bridge"
    )

    def test_meta_scenarios_matches_active_discovery_including_t2_json(self):
        meta_script = "\n".join([
            "set -euo pipefail",
            resolve_meta_scenarios_body(),
            f"resolve_meta_scenarios {shlex.quote(str(RUN_SH))} {shlex.quote(str(SCENARIOS_DIR))}",
            "",
        ])
        meta_proc = subprocess.run(
            ["bash", "-c", meta_script],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(meta_proc.returncode, 0, meta_proc.stderr)

        discover_script = "\n".join([
            "set -u",
            real_marker_decls(),
            'SCENARIOS_FILTER=""',
            f"SCENARIOS_DIR={shlex.quote(str(SCENARIOS_DIR))}",
            discover_body(),
            "discover_scenarios",
            '(IFS=,; printf "%s\n" "${SCENARIOS[*]}")',
            "",
        ])
        disc_proc = subprocess.run(
            ["bash", "-c", discover_script],
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(disc_proc.returncode, 0, disc_proc.stderr)

        meta_out = meta_proc.stdout.strip()
        disc_out = disc_proc.stdout.strip()
        self.assertEqual(meta_out, disc_out)
        self.assertEqual(meta_out, self.EXPECTED_ACTIVE)
        self.assertNotIn("multi-step", meta_out)

    def test_meta_scenarios_fails_loud_when_only_inactive_dirs_exist(self):
        with tempfile.TemporaryDirectory() as tmp:
            scenarios_dir = pathlib.Path(tmp) / "scenarios"
            for name in ("multi-step", "spike-foo"):
                (scenarios_dir / name).mkdir(parents=True)
            script = "\n".join([
                "set -euo pipefail",
                resolve_meta_scenarios_body(),
                f"resolve_meta_scenarios {shlex.quote(str(RUN_SH))} {shlex.quote(str(scenarios_dir))}",
                "",
            ])
            proc = subprocess.run(
                ["bash", "-c", script],
                capture_output=True,
                text=True,
                timeout=30,
            )
        self.assertNotEqual(proc.returncode, 0)
        self.assertEqual(proc.stdout.strip(), "")
        self.assertIn("no active scenarios", proc.stderr)

    def test_meta_scenarios_follows_symlinked_scenario_dirs(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            target_dir = tmp_path / "external-t2-json"
            target_dir.mkdir()
            scenarios_dir = tmp_path / "scenarios"
            scenarios_dir.mkdir()
            (scenarios_dir / "t2-json").symlink_to(target_dir)
            (scenarios_dir / "multi-step").mkdir()

            meta_script = "\n".join([
                "set -euo pipefail",
                resolve_meta_scenarios_body(),
                f"resolve_meta_scenarios {shlex.quote(str(RUN_SH))} {shlex.quote(str(scenarios_dir))}",
                "",
            ])
            meta_proc = subprocess.run(
                ["bash", "-c", meta_script],
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(meta_proc.returncode, 0, meta_proc.stderr)

            discover_script = "\n".join([
                "set -u",
                real_marker_decls(),
                'SCENARIOS_FILTER=""',
                f"SCENARIOS_DIR={shlex.quote(str(scenarios_dir))}",
                discover_body(),
                "discover_scenarios",
                '(IFS=,; printf "%s\n" "${SCENARIOS[*]}")',
                "",
            ])
            disc_proc = subprocess.run(
                ["bash", "-c", discover_script],
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(disc_proc.returncode, 0, disc_proc.stderr)
            self.assertEqual(meta_proc.stdout.strip(), "t2-json")
            self.assertEqual(meta_proc.stdout.strip(), disc_proc.stdout.strip())

if __name__ == "__main__":
    unittest.main()
