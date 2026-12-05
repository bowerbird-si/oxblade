"""Small regressions for the opt-in Blade corpus harness."""

import copy
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch

RUNNER = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/corpus"))


class CorpusRunnerTest(unittest.TestCase):
    def test_baseline_does_not_hide_less_byte_coverage_or_more_errors(self):
        before = {"a": dict.fromkeys(RUNNER["COUNTS"], 0)}
        before["a"].update(commit="rev", files=10, clean=9, compared=5, matched=5)
        after = copy.deepcopy(before)
        after["a"].update(clean=10, compared=4, matched=3, mismatches=1)
        self.assertEqual(RUNNER["regressions"](before, after), [
            "a: compared 5 -> 4", "a: matched 5 -> 3", "a: mismatches 0 -> 1",
        ])
        self.assertEqual(RUNNER["regressions"](after, before), ["a: clean 10 -> 9"])
        self.assertEqual(RUNNER["regressions"](before, {}), ["a: project set changed"])

    def test_output_limits_and_wall_timeout_are_enforced_by_process(self):
        bounded = RUNNER["bounded"]
        with tempfile.TemporaryDirectory() as tmp, patch.dict(
            bounded.__globals__, OUTPUT_LIMIT=1024, WALL_SECONDS=0.25,
        ):
            overflowing = [sys.executable, "-c", "import os; os.write(1, b'x' * 2048)"]
            waiting = [sys.executable, "-c", "import time; time.sleep(60)"]
            clean = [sys.executable, "-c", "import os; os.write(1, b' A\\n')"]
            self.assertEqual(bounded(overflowing, tmp).status, "output_limit")
            self.assertEqual(bounded(waiting, tmp).status, "timeout")
            self.assertEqual(bounded(clean, tmp).out, b" A\n")

    def test_only_the_resolved_anonymous_view_is_invoked_as_a_component(self):
        context = RUNNER["view_context"]
        root = Path("packages/example/resources/views")
        component_dir = root / "components/badge"
        fallback = component_dir / "index.blade.php"
        exact = component_dir.with_suffix(".blade.php")
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            (stage / component_dir).mkdir(parents=True)
            (stage / fallback).touch()
            self.assertEqual(context(fallback, stage), (root, "badge"))
            (stage / exact).touch()
            self.assertEqual(context(exact, stage), (root, "badge"))
            self.assertEqual(context(fallback, stage), (root, ""))
