#!/usr/bin/env python3
"""Check the folder-priority benchmark's fixtures and paired comparison."""

from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch


RUNNER = runpy.run_path(str(Path(__file__).with_name("bench-folder-priority.py")))
BENCH = RUNNER["BENCH"]
TASK = RUNNER["Task"]("target", "folder/target.txt")


def result(target_ns, done_ns, other_tier="partial", *, target_first=False):
    other = BENCH["Hit"](4, other_tier, "elsewhere/target.txt")
    target = BENCH["Hit"](target_ns, "prefix", TASK.target)
    hits = [target, other] if target_first else [other, target]
    return BENCH["Lexical"](hits, done_ns)


class FolderBenchmarkTests(unittest.TestCase):
    def test_large_fixture_spans_the_sibling_queue_and_keeps_distractors(self):
        paths = RUNNER["large_files"](3)
        folders = RUNNER["LARGE_FOLDERS"]
        tasks = RUNNER["LARGE_TASKS"]
        self.assertEqual(len(folders), 24)
        self.assertEqual(len(paths), 3 * len(folders) + 4 * len(tasks))
        order = sorted(folders, key=lambda folder: (len(folder), folder))
        ranks = {order.index(task.folder) for task in tasks}
        self.assertEqual(len(ranks), len(tasks))
        self.assertGreaterEqual(len([rank for rank in ranks if rank >= 12]), 3)
        self.assertGreaterEqual(len([rank for rank in ranks if rank < 12]), 3)
        for task in tasks:
            self.assertIn(task.target, paths)
            self.assertEqual(sum(task.query.title() in Path(path).name for path in paths), 4)

    def test_each_paired_scan_compares_all_tiers_and_reports_native_arrival(self):
        compare = RUNNER["compare"]
        namespace = compare.__globals__
        rankings = {"relay_ns": 15, "within_debounce": True, "ranked_folders": [TASK.folder],
                    "target_folder_rank": 1}
        args = SimpleNamespace(baseline=Path("benchmark"), repeats=2)
        with TemporaryDirectory() as temporary, patch.dict(namespace):
            work = Path(temporary)
            namespace["request_folders"] = lambda *_: rankings

            def scan(_baseline, _root, query_file, hints_file):
                self.assertEqual(query_file.read_text(), "target\n")
                if hints_file is None:
                    return result(9, 20)
                self.assertEqual(hints_file.read_text(), "folder\n")
                return result(2, 22, target_first=True)

            namespace["scan"] = scan
            row, = compare(args, 0, {}, work, work, [TASK])
            self.assertEqual(len(row["samples"]), 2)
            self.assertEqual(row["matches"], 2)
            self.assertEqual(row["scan"]["target_ns"]["hinted_minus_ordinary"]["p50_ns"], -7)
            self.assertEqual(row["scan"]["target_arrival"]["hinted_minus_ordinary"]["p50"], -1)
            self.assertEqual(row["scan"]["done_ns"]["hinted_lower_pairs"], 0)

            namespace["scan"] = lambda _, __, ___, hint: result(9, 20, "exact" if hint else "partial")
            with self.assertRaisesRegex(ValueError, "complete path and match-tier set changed"):
                compare(args, 0, {}, work, work, [TASK])


if __name__ == "__main__":
    unittest.main()
