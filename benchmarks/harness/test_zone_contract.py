"""Tests enforcing the benchmarks/ level-1 Zone contract and README vocabulary."""
import os
import pathlib
import re
import subprocess
import unittest

HARNESS_DIR = pathlib.Path(__file__).resolve().parent
BENCHMARKS_DIR = HARNESS_DIR.parent
REPO_ROOT = BENCHMARKS_DIR.parent
README_MD = BENCHMARKS_DIR / "README.md"

CANONICAL_LEVEL1_ENTRIES = frozenset({
    "README.md",
    ".gitignore",
    "bench",
    "audits",
    "attic",
    "contenders",
    "harness",
    "records",
    "runner",
    "scenarios",
    "docs-investigation-strategy.md",
})

IGNORED_WORKING_ENTRIES = frozenset({".cache", "results", "__pycache__"})

FORBIDDEN_README_TOKENS = re.compile(
    r"\b(m[1-4]|M[1-4]|T2j|T-family|paired|bootstrap)\b"
)


class ZoneContractTest(unittest.TestCase):
    """Guard the comparative suite directory layout and README terminology."""

    def test_benchmarks_level1_entries_match_zone_contract(self):
        proc = subprocess.run(
            ["git", "-C", str(REPO_ROOT), "ls-files", "--", "benchmarks"],
            capture_output=True,
            text=True,
            check=True,
            timeout=30,
        )
        tracked = set()
        for line in proc.stdout.splitlines():
            rel = line.strip()
            if not rel:
                continue
            parts = pathlib.PurePosixPath(rel).parts
            if len(parts) >= 2 and parts[0] == "benchmarks":
                tracked.add(parts[1])

        working = set(os.listdir(BENCHMARKS_DIR)) - IGNORED_WORKING_ENTRIES

        self.assertEqual(tracked, CANONICAL_LEVEL1_ENTRIES)
        self.assertEqual(working, CANONICAL_LEVEL1_ENTRIES)
        self.assertTrue(
            (BENCHMARKS_DIR / "audits" / "docs-m4-memory-deltas.md").is_file(),
            "docs-m4-memory-deltas.md must live under benchmarks/audits/",
        )

    def test_readme_public_terminology_confinement(self):
        lines = README_MD.read_text(encoding="utf-8").splitlines()
        offenders = []
        for lineno, line in enumerate(lines, 1):
            if "harness/CONTEXT.md" in line:
                continue
            if "## Guards" in line:
                offenders.append(f"line {lineno}: forbidden heading '## Guards'")
            for match in FORBIDDEN_README_TOKENS.finditer(line):
                offenders.append(
                    f"line {lineno}: forbidden technical token {match.group(0)!r}"
                )
        self.assertEqual(offenders, [], "\n".join(offenders))


if __name__ == "__main__":
    unittest.main()
