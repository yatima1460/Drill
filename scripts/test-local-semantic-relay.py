#!/usr/bin/env python3
"""Check the folder relay offline, or set DRILL_TEST_REAL_MODEL=1 for a local Nomic smoke test."""

from contextlib import redirect_stdout
from io import StringIO
import os
from pathlib import Path
import runpy
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
from urllib.parse import urlencode


RELAY_SCRIPT = Path(__file__).with_name("local-semantic-relay.py")
RELAY = runpy.run_path(str(RELAY_SCRIPT))
BENCH = RELAY["BENCH"]
SearchHandler = RELAY["SearchHandler"]
ELECTRICITY_FOLDER = "Personal/Home/Electricity Statements"
CURRENT_STATEMENT = f"{ELECTRICITY_FOLDER}/Electricity_Statement_2026-03.pdf"
ARCHIVED_STATEMENT = "Personal/Archive/Electricity_Statement_2021-03.pdf"


class RelayTests(unittest.TestCase):
    def setUp(self):
        self.handler = SearchHandler.__new__(SearchHandler)
        self.handler.headers = {"Host": "127.0.0.1:12345"}
        self.handler.server = SimpleNamespace(server_address=("127.0.0.1", 12345), search=Mock())
        self.handler.reply = Mock()

    def test_decodes_query_and_answers_with_ordered_folders(self):
        paths = [ELECTRICITY_FOLDER, "Work/Atlas/Design"]
        self.handler.server.search.return_value = paths
        self.handler.path = "/search?q=March+power%20bill"
        with redirect_stdout(StringIO()) as log:
            self.handler.do_GET()
        self.handler.server.search.assert_called_once_with("March power bill")
        self.handler.reply.assert_called_once_with(200, paths)
        self.assertEqual(log.getvalue(), f"Semantic top folder: {paths[0]}\n")

    def test_blank_query_returns_no_results_without_requesting_an_embedding(self):
        self.handler.path = "/search?q=%20"
        self.handler.do_GET()
        self.handler.reply.assert_called_once_with(200, [])
        self.handler.server.search.assert_not_called()

    def test_rejects_bad_requests_without_requesting_an_embedding(self):
        for path, status in (("/unspecified?q=x", 404), ("/search", 400), ("/search?q=x&q=y", 400),
                             (f"/search?q={'x' * 2049}", 400)):
            with self.subTest(path=path):
                self.handler.path = path
                self.handler.do_GET()
                self.assertEqual(self.handler.reply.call_args.args[0], status)
        self.handler.headers["Host"] = "foreign.example:12345"
        self.handler.path = "/search?q=x"
        self.handler.do_GET()
        self.assertEqual(self.handler.reply.call_args.args[0], 400)
        self.handler.server.search.assert_not_called()

    def test_backend_failure_returns_json_error(self):
        self.handler.path = "/search?q=x"
        self.handler.server.search.side_effect = TimeoutError
        self.handler.do_GET()
        self.handler.reply.assert_called_once_with(502, {"error": "local embedding request failed"})

    def test_publishes_only_the_ready_port(self):
        with TemporaryDirectory() as temporary:
            workspace = Path(temporary)
            path = workspace / "port"
            RELAY["publish_port"](path, 12345)
            self.assertEqual(path.read_text(encoding="ascii"), "12345\n")
            self.assertEqual(list(workspace.iterdir()), [path])


class FolderIndexTests(unittest.TestCase):
    def test_uses_distinct_full_folder_paths_as_embedding_documents(self):
        paths = [
            "Parent_One/Shared/First_filename.pdf",
            "Parent_One/Shared/Second_filename.txt",
            "Parent-Two/Shared/Third_filename.pdf",
            "Top-level.txt",
        ]
        encode = Mock(return_value=[[1], [2], [3], [4]])
        with patch.dict(BENCH, encode=encode):
            index = RELAY["build_folder_index"](12345, paths)
        encode.assert_called_once_with(12345, "search_document: ", [
            "Parent Two", "Parent Two / Shared", "Parent One", "Parent One / Shared",
        ])
        self.assertEqual(index, {
            "Parent-Two": [1], "Parent-Two/Shared": [2], "Parent_One": [3], "Parent_One/Shared": [4],
        })

    def test_fixture_yields_ranked_directories_from_offline_embeddings(self):
        paths = RELAY["fixture_files"]()
        self.assertIn(CURRENT_STATEMENT, paths)
        self.assertIn(ARCHIVED_STATEMENT, paths)

        def encode(port, prefix, texts):
            self.assertLessEqual(len(texts), RELAY["BATCH_SIZE"])
            if prefix == "search_query: ":
                self.assertEqual(texts, ["electricity statement"])
                return [(1, 0)]
            self.assertEqual(prefix, "search_document: ")
            return [(1, 0) if text == "Personal / Home / Electricity Statements" else (0, 1)
                    for text in texts]

        with patch.dict(BENCH, encode=encode):
            index = RELAY["build_folder_index"](12345, paths)
            ranked = RELAY["rank_folders"](12345, "electricity statement", index)

        self.assertEqual(ranked[0], ELECTRICITY_FOLDER)
        self.assertEqual(len(ranked), RELAY["RESULT_LIMIT"])
        self.assertEqual(len(set(ranked)), len(ranked))
        with TemporaryDirectory() as temporary:
            root = Path(temporary) / "files"
            BENCH["materialize"](root, paths)
            self.assertTrue((root / CURRENT_STATEMENT).is_file())
            self.assertTrue((root / ARCHIVED_STATEMENT).is_file())
            self.assertTrue(all((root / path).is_dir() for path in index))


@unittest.skipUnless(os.environ.get("DRILL_TEST_REAL_MODEL") == "1", "requires the local Nomic model")
class LocalNomicTests(unittest.TestCase):
    def test_offline_relay_ranks_directories_for_different_queries(self):
        with TemporaryDirectory() as temporary:
            workspace = Path(temporary)
            port_file = workspace / "port"
            log_path = workspace / "relay.log"
            with log_path.open("wb") as log:
                relay = subprocess.Popen([sys.executable, RELAY_SCRIPT, "--workspace", workspace],
                                         stdout=log, stderr=subprocess.STDOUT)
                try:
                    deadline = monotonic() + 100
                    while not port_file.exists() and relay.poll() is None and monotonic() < deadline:
                        sleep(0.025)
                    self.assertTrue(port_file.exists(), log_path.read_text(encoding="utf-8"))
                    port = int(port_file.read_text(encoding="ascii"))
                    for query, folder in [("electricity statement", ELECTRICITY_FOLDER),
                                          ("travel plans", "Personal/Travel")]:
                        with self.subTest(query=query):
                            route = "/search?" + urlencode({"q": query})
                            status, paths = BENCH["request"](port, route, timeout=10)
                            self.assertEqual(status, 200)
                            self.assertEqual(paths[0], folder)
                            self.assertEqual(len(paths), RELAY["RESULT_LIMIT"])
                            self.assertEqual(len(set(paths)), len(paths))
                            root = workspace / "files"
                            for path in paths:
                                self.assertFalse(Path(path).is_absolute())
                                self.assertNotIn("..", Path(path).parts)
                                self.assertTrue((root / path).is_dir())
                finally:
                    relay.terminate()
                    try:
                        relay.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        relay.kill()
                        relay.wait()
            self.assertFalse(port_file.exists())


if __name__ == "__main__":
    unittest.main()
