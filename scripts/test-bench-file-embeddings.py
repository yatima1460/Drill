#!/usr/bin/env python3
"""Exercise the local benchmark's fixture, ranking, and metric contracts."""

import argparse
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
import runpy
import tempfile
from types import SimpleNamespace
import unittest


BENCH = runpy.run_path(str(Path(__file__).with_name("bench-file-embeddings.py")))
Query = BENCH["Query"]
Hit = BENCH["Hit"]
Lexical = BENCH["Lexical"]


def vector(x, y):
    return BENCH["normalize"]([x, y] + [0] * (BENCH["DIMENSIONS"] - 2))


class BenchmarkTests(unittest.TestCase):
    def test_resolves_input_paths_and_rejects_directories(self):
        parser = argparse.ArgumentParser()
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            model = directory / "model.gguf"
            model.touch()
            args = SimpleNamespace(model=directory / "unused" / ".." / model.name)
            BENCH["resolve_input_paths"](parser, args, ("model",))
            self.assertEqual(args.model, model.resolve())

            args.model = directory
            with redirect_stderr(StringIO()) as errors, self.assertRaises(SystemExit) as failure:
                BENCH["resolve_input_paths"](parser, args, ("model",))
            self.assertEqual(failure.exception.code, 2)
            self.assertIn("--model does not name a local file", errors.getvalue())

    def test_reads_quoted_empty_labels_and_rejects_external_paths(self):
        with tempfile.TemporaryDirectory() as temporary:
            corpus = Path(temporary) / "corpus.txt"
            queries = Path(temporary) / "queries.tsv"
            corpus.write_text("plans/Reimbursement.csv\n", encoding="utf-8")
            queries.write_text(
                'split\tgroup\tquery\texpected\n'
                'dev\tno_answer\tRailway\t""\n'
                'holdout\texact\tReimbursement.csv\tplans/Reimbursement.csv\n',
                encoding="utf-8",
            )
            files, cases = BENCH["load_inputs"](corpus, queries)
            self.assertEqual(files, {"plans/Reimbursement.csv"})
            self.assertEqual(cases[0].expected, frozenset())
            self.assertEqual(cases[1].expected, frozenset(files))
            corpus.write_text("../escape\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "invalid fixture path"):
                BENCH["load_inputs"](corpus, queries)

    def test_native_transcript_keeps_arrivals_and_stable_match_classes(self):
        transcript = (
            "0\t10\tpartial\tdir/b.txt\n"
            "0\t20\tprefix\tdir/c.txt\n"
            "0\t30\tpartial\tdir/a.txt\n"
            "0\t40\texact\tdir/d.txt\n"
            "0\t50\tdone\n"
            "1\t30\tdone\n"
        )
        first, second = BENCH["parse_baseline"](transcript, 2)
        self.assertEqual(first.arrivals[0], Hit(10, "partial", "dir/b.txt"))
        self.assertEqual(first.ranked(), ["dir/d.txt", "dir/c.txt", "dir/b.txt", "dir/a.txt"])
        self.assertEqual(second, Lexical([], 30))
        with self.assertRaisesRegex(ValueError, "omitted completion"):
            BENCH["parse_baseline"](transcript.removesuffix("1\t30\tdone\n"), 2)

    def test_cosine_reranking_keeps_directories_and_stably_breaks_ties(self):
        index = {"a.txt": vector(2, 0), "b.txt": vector(4, 0), "c.txt": vector(0, 3)}
        query = vector(7, 0)
        self.assertEqual(query.typecode, "f")
        self.assertEqual(query.itemsize, 4)
        self.assertEqual(BENCH["rerank"](["dir", "b.txt", "a.txt"], query, index), ["b.txt", "a.txt", "dir"])
        self.assertEqual(BENCH["semantic_candidates"](query, index), [("a.txt", 1), ("b.txt", 1), ("c.txt", 0)])
        self.assertEqual(BENCH["semantic_candidates"](query, index, {"a.txt"}), [("b.txt", 1), ("c.txt", 0)])
        with self.assertRaisesRegex(ValueError, "nonzero"):
            vector(0, 0)

    def test_hybrid_preserves_native_explicit_and_exact_queries(self):
        exact = Lexical([Hit(30, "exact", "a.txt"), Hit(15, "partial", "b.txt")], 40)
        paths = exact.ranked()
        self.assertEqual(BENCH["hybrid_candidates"]("a.txt", exact, paths, None, {}), (paths, []))
        missing = Lexical([], 40)
        for query in (" regex:no-match", "glob:*.wav", "fuzzy:zzz", "no*match"):
            self.assertEqual(BENCH["hybrid_candidates"](query, missing, [], None, {}), ([], []))

    def test_hybrid_expands_only_small_lexical_pools_and_preserves_tail(self):
        paths = [f"file-{i}.txt" for i in range(30)]
        lexical = Lexical([Hit(i, "partial", path) for i, path in enumerate(paths)], 40)
        index = {path: vector(1, 0) for path in paths}
        index[paths[0]] = vector(0, 1)
        index["other.txt"] = vector(1, 0)
        primary, extra = BENCH["hybrid_candidates"]("plain", lexical, paths, vector(1, 0), index)
        self.assertEqual(primary, [*paths[1:24], paths[0], *paths[24:]])
        self.assertEqual(extra, [])
        small_paths = paths[:4]
        primary, extra = BENCH["hybrid_candidates"]("plain", lexical, small_paths, vector(1, 0), index)
        self.assertEqual(len(extra), 10)
        self.assertTrue(set(primary).isdisjoint(path for path, _ in extra))

    def test_dev_threshold_optimizes_recall_and_abstention(self):
        queries = [Query("dev", "paraphrase", "expense record", frozenset({"budget.txt"})),
                   Query("dev", "no_answer", "football arena", frozenset())]
        candidates = [([], [("budget.txt", .70)]), ([], [("garden.txt", .60)])]
        chosen, _ = BENCH["select_threshold"](queries, candidates)
        self.assertEqual(chosen, .65)
        self.assertEqual(BENCH["select_threshold"](queries, [([], []), ([], [])])[0], 1.01)
        with self.assertRaisesRegex(ValueError, "development queries only"):
            BENCH["select_threshold"]([Query("holdout", "exact", "budget.txt", frozenset({"budget.txt"}))],
                                      [candidates[0]])

    def test_metrics_and_latency_summary_definitions(self):
        relevant = frozenset({"r1", "r2"})
        paths = ["x", "r1", "z", "q", "u", "r2"]
        self.assertEqual(BENCH["accuracy"](paths, relevant), {"recall_at_5": .5, "top_1": False, "mrr_at_10": .5})
        self.assertEqual(BENCH["accuracy"](["x"], frozenset()), {"false_positive": True})
        self.assertEqual(BENCH["distribution"]([3, None, 1, 6, 2]),
                         {"count": 4, "min_ns": 1, "p50_ns": 2, "p95_ns": 6, "max_ns": 6})

    def test_background_is_repeatable_and_nested(self):
        background = BENCH["background_files"]
        self.assertEqual(len(background(1000)), 1000)
        self.assertLess(background(10), background(1000))
        self.assertTrue(all(path.startswith("synthetic-background/") for path in background(10)))


if __name__ == "__main__":
    unittest.main()
