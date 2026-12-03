#!/usr/bin/env python3
"""Check the folder-priority benchmark's fixtures and paired comparison."""

from collections import Counter
from pathlib import Path, PurePosixPath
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

    def test_holdout_has_fixed_targets_and_distinct_distractor_folders(self):
        fixture = runpy.run_path(str(Path(__file__).with_name("folder-priority-holdout.py")))["fixture"]
        paths, cases = fixture(3)
        self.assertEqual((paths, cases), fixture(3))
        self.assertEqual(paths, sorted(set(paths)))
        self.assertEqual(len(cases), 10)
        self.assertEqual(len({target for _, target in cases}), len(cases))
        background = Counter(PurePosixPath(path).parent for path in paths
                             if not any(query in PurePosixPath(path).name.casefold() for query, _ in cases))
        self.assertEqual(len(background), 50)
        self.assertEqual(set(background.values()), {3})
        self.assertEqual(len({folder.parts[0] for folder in background}), 10)
        for query, target in cases:
            matches = [path for path in paths if query in PurePosixPath(path).name.casefold()]
            self.assertIn(target, matches)
            self.assertEqual(len(matches), 3)
            self.assertEqual(len({PurePosixPath(path).parent for path in matches}), 3)

    def test_lexical_rank_normalizes_tokens_and_abstains_without_overlap(self):
        rank = RUNNER["rank_lexical"]
        build = RUNNER["build_lexical_index"]
        folders = ["Others/Résumés", "Café-Records/Résumés", "CAFE_Copies", "Cafeteria"]
        index = build(reversed(folders))
        self.assertEqual(set(index), set(folders))
        self.assertEqual(rank("résumés / CAFÉ / CAFE", index),
                         ["Café-Records/Résumés", "CAFE_Copies", "Others/Résumés"])
        self.assertEqual(rank("ＣＡＦＥ", index), ["Café-Records/Résumés", "CAFE_Copies"])
        self.assertEqual(rank("caf", index), [])
        self.assertEqual(rank(" / ", index), [])

    def test_lexical_rank_limits_tied_candidates_in_deterministic_order(self):
        rank = RUNNER["rank_lexical"]
        build = RUNNER["build_lexical_index"]
        folders = [f"Area/Report {number:02d}" for number in range(10)]
        for folder_order in (folders, list(reversed(folders))):
            self.assertEqual(rank("report", build(folder_order)), folders[:8])
        self.assertEqual(rank("café", build(["café", "cafe", "Cafe"])), ["Cafe", "cafe", "café"])

    def test_nomic_requires_a_complete_ranking(self):
        request = RUNNER["request_folders"]
        folders = [f"Area/Folder {number}" for number in range(10)]
        for available, returned in ((folders, folders[:8]), (folders[:3], folders[:3])):
            with patch.dict(BENCH, {"request": lambda *_: (200, returned)}):
                self.assertEqual(request(1, "query", available), returned)
        for truncated in ([], folders[:7]):
            with patch.dict(BENCH, {"request": lambda *_: (200, truncated)}):
                with self.assertRaisesRegex(ValueError, "invalid folder ranking"):
                    request(1, "query", folders)

    def test_ranker_deadline_and_abstention(self):
        timed = RUNNER["timed_ranking"]
        deadline = RUNNER["DEBOUNCE_NS"]
        for timing, folders, expected in ((deadline - 1, [TASK.folder], "applied"),
                                           (deadline, [TASK.folder], "late"),
                                           (1, [], "empty")):
            with self.subTest(timing=timing, folders=folders), patch.dict(timed.__globals__):
                timed.__globals__["perf_counter_ns"] = iter((0, timing)).__next__
                ranking = timed(lambda _: folders, TASK)
                self.assertEqual(ranking["hint_status"], expected)
                self.assertEqual(ranking["ranker_ns"], timing)
                self.assertEqual(ranking["target_folder_rank"], 1 if folders else None)

    def test_each_paired_scan_compares_all_tiers_and_reports_native_arrival(self):
        compare = RUNNER["compare"]
        namespace = compare.__globals__
        rankers = {"nomic": lambda _: [TASK.folder], "lexical": lambda _: ["other"]}
        args = SimpleNamespace(baseline=Path("benchmark"), repeats=2)
        with TemporaryDirectory() as temporary, patch.dict(namespace):
            work = Path(temporary)

            def scan(_baseline, _root, query_file, hints_file):
                self.assertEqual(query_file.read_text(), "target\n")
                if hints_file is None:
                    return result(9, 20)
                if hints_file.read_text() == "other\n":
                    return result(5, 21)
                self.assertEqual(hints_file.read_text(), "folder\n")
                return result(2, 22, target_first=True)

            namespace["scan"] = scan
            row, = compare(args, rankers, work, work, [TASK])
            self.assertEqual(len(row["samples"]), 2)
            self.assertEqual(row["matches"], 2)
            for sample in row["samples"]:
                self.assertCountEqual(sample["scan_order"], ["ordinary", "lexical", "nomic", "oracle"])
                self.assertCountEqual(sample["rank_order"], ["lexical", "nomic"])
            self.assertEqual(row["scan"]["target_ns"]["nomic_minus_ordinary"]["p50_ns"], -7)
            self.assertEqual(row["scan"]["target_ns"]["nomic_minus_lexical"]["p50_ns"], -3)
            self.assertEqual(row["scan"]["target_arrival"]["oracle_minus_ordinary"]["p50"], -1)
            self.assertEqual(row["scan"]["done_ns"]["nomic_lower_than_ordinary_pairs"], 0)
            self.assertEqual(row["rankings"]["nomic"]["applied_target_folder_top_eight"], 2)

            namespace["scan"] = lambda _, __, ___, hint: result(9, 20, "exact" if hint else "partial")
            with self.assertRaisesRegex(ValueError, "complete path and match-tier set changed"):
                compare(args, rankers, work, work, [TASK])

    def test_late_and_empty_rankings_scan_without_hints(self):
        compare = RUNNER["compare"]
        namespace = compare.__globals__
        deadline = RUNNER["DEBOUNCE_NS"]
        args = SimpleNamespace(baseline=Path("benchmark"), repeats=1)
        rankers = {"nomic": lambda _: [TASK.folder], "lexical": lambda _: []}
        with TemporaryDirectory() as temporary, patch.dict(namespace):
            work = Path(temporary)
            namespace["timed_ranking"] = lambda rank, task: RUNNER["ranking_result"](
                rank(task.query), task.folder, deadline if rank is rankers["nomic"] else 1
            )
            hint_payloads = []

            def scan(_baseline, _root, _query_file, hints_file):
                hint_payloads.append(hints_file.read_text() if hints_file else None)
                return result(9, 20)

            namespace["scan"] = scan
            row, = compare(args, rankers, work, work, [TASK])
            self.assertCountEqual(hint_payloads, [None] * 6 + ["folder\n"] * 2)
            self.assertEqual(row["rankings"]["nomic"]["target_folder_top_eight"], 1)
            self.assertEqual(row["rankings"]["nomic"]["applied_target_folder_top_eight"], 0)
            self.assertEqual(row["rankings"]["nomic"]["hint_status"]["late"], 1)
            self.assertEqual(row["rankings"]["lexical"]["hint_status"]["empty"], 1)


if __name__ == "__main__":
    unittest.main()
