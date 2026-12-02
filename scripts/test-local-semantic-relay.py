#!/usr/bin/env python3
"""Check the fixture relay's request and readiness contracts."""

from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock


RELAY = runpy.run_path(str(Path(__file__).with_name("local-semantic-relay.py")))
SearchHandler = RELAY["SearchHandler"]


class RelayTests(unittest.TestCase):
    def setUp(self):
        self.handler = SearchHandler.__new__(SearchHandler)
        self.handler.headers = {"Host": "127.0.0.1:12345"}
        self.handler.server = SimpleNamespace(server_address=("127.0.0.1", 12345), search=Mock())
        self.handler.reply = Mock()

    def test_decodes_query_and_answers_with_ordered_fixture_paths(self):
        paths = ["Personal/Home/Electricity_Statement_2026-03.pdf", "Work/Atlas/Café Menu Layout.indd"]
        self.handler.server.search.return_value = paths
        self.handler.path = "/search?q=March+power%20bill"
        with redirect_stdout(StringIO()) as log:
            self.handler.do_GET()
        self.handler.server.search.assert_called_once_with("March power bill")
        self.handler.reply.assert_called_once_with(200, paths)
        self.assertEqual(log.getvalue(), f"Semantic top result: {paths[0]}\n")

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


if __name__ == "__main__":
    unittest.main()
