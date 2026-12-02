#!/usr/bin/env python3
"""Serve local semantic search for Drill's synthetic filename fixture."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import runpy
import signal
from tempfile import NamedTemporaryFile, TemporaryDirectory
from urllib.parse import parse_qs, urlsplit


BENCH = runpy.run_path(str(Path(__file__).with_name("bench-file-embeddings.py")))
RESULT_LIMIT = 8
QUERY_LIMIT = 2048
BATCH_SIZE = 8


class SearchHandler(BaseHTTPRequestHandler):
    def setup(self):
        self.request.settimeout(5)
        super().setup()

    def do_GET(self):
        host, port = self.server.server_address
        if self.headers.get("Host") != f"{host}:{port}":
            self.reply(400, {"error": "invalid host"})
            return
        try:
            target = urlsplit(self.path)
            values = parse_qs(target.query, keep_blank_values=True, max_num_fields=4).get("q", [])
        except ValueError:
            self.reply(400, {"error": "invalid URL"})
            return
        if target.path != "/search":
            self.reply(404, {"error": "unknown route"})
            return
        if len(values) != 1 or len(values[0]) > QUERY_LIMIT:
            self.reply(400, {"error": "expected one q parameter up to 2048 characters"})
            return
        query = values[0].strip()
        try:
            paths = self.server.search(query) if query else []
        except (OSError, ValueError, RuntimeError):
            self.reply(502, {"error": "local embedding request failed"})
            return
        self.reply(200, paths)
        if paths:
            print(f"Semantic top result: {paths[0]}", flush=True)

    def reply(self, status, value):
        body = json.dumps(value).encode("utf-8")
        try:
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError, TimeoutError):
            pass

    def log_message(self, format, *args):
        pass


def publish_port(path, port):
    with NamedTemporaryFile(mode="w", encoding="ascii", dir=path.parent, delete=False) as temporary:
        staging = Path(temporary.name)
        try:
            temporary.write(f"{port}\n")
            temporary.close()
            staging.replace(path)
        finally:
            staging.unlink(missing_ok=True)


def serve(workspace, server, model):
    port_file = workspace / "port"
    if port_file.exists() or port_file.is_symlink():
        raise FileExistsError(port_file)
    paths = sorted(BENCH["load_corpus"](BENCH["DEFAULT_INPUTS"] / "corpus.txt"))
    BENCH["materialize"](workspace / "files", paths)

    with TemporaryDirectory(prefix="drill-semantic-model-") as temporary:
        with BENCH["start_server"](server, model, Path(temporary) / "server.log") as (port, _, _):
            index = BENCH["build_index"](port, paths, BATCH_SIZE)

            def search(query):
                vector, = BENCH["encode"](port, "search_query: ", [query])
                return [path for path, _ in BENCH["semantic_candidates"](vector, index, limit=RESULT_LIMIT)]

            with ThreadingHTTPServer(("127.0.0.1", 0), SearchHandler) as relay:
                relay.search = search
                try:
                    publish_port(port_file, relay.server_port)
                    relay.serve_forever()
                finally:
                    port_file.unlink(missing_ok=True)


def terminate(signum, _frame):
    raise SystemExit(128 + signum)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, required=True, help="existing private temporary directory")
    parser.add_argument("--server", type=Path, default=BENCH["DEFAULT_SERVER"])
    parser.add_argument("--model", type=Path, default=BENCH["DEFAULT_MODEL"])
    args = parser.parse_args()
    if not args.workspace.is_dir():
        parser.error("--workspace must name an existing directory")
    for name in ("server", "model"):
        path = getattr(args, name).expanduser().resolve()
        if not path.is_file():
            parser.error(f"--{name} does not name a local file: {path}")
        setattr(args, name, path)
    signal.signal(signal.SIGTERM, terminate)
    try:
        serve(args.workspace, args.server, args.model)
    except KeyboardInterrupt:
        raise SystemExit(130) from None
    except (OSError, ValueError, RuntimeError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
