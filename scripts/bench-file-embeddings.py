#!/usr/bin/env python3
"""Compare Drill's filename search with local embeddings on synthetic filenames."""

import argparse
from array import array
from collections import defaultdict
from contextlib import closing, contextmanager
import csv
from dataclasses import dataclass
import hashlib
from http.client import HTTPConnection
import json
from math import ceil, isfinite, sqrt
from operator import mul
import os
from pathlib import Path, PurePosixPath
import platform
import random
import socket
from statistics import mean
import subprocess
import tempfile
from time import perf_counter_ns, sleep


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_INPUTS = ROOT / "experiments/file-embeddings"
LM_STUDIO = Path.home() / ".lmstudio"
DEFAULT_SERVER = LM_STUDIO / "extensions/backends/llama.cpp-mac-arm64-apple-metal-advsimd-2.83.0/llama-server"
DEFAULT_MODEL = LM_STUDIO / ".internal/bundled-models/nomic-ai/nomic-embed-text-v1.5-GGUF/nomic-embed-text-v1.5.Q4_K_M.gguf"
DIMENSIONS = 768
SEED = 635055
GROUPS = ("exact", "partial", "typo", "paraphrase", "explicit", "no_answer")
LEXICAL_ORDER = {"exact": 0, "prefix": 1, "partial": 2}
METHODS = ("drill", "rerank", "semantic", "hybrid")
THRESHOLDS = (0.25, 0.35, 0.45, 0.55, 0.65, 0.75, 0.85, 1.01)
RESULT_LIMIT = 10
HYBRID_RERANK_LIMIT = 24
HYBRID_EXPANSION_LIMIT = 5


@dataclass(frozen=True)
class Query:
    split: str
    group: str
    text: str
    expected: frozenset[str]


@dataclass(frozen=True)
class Hit:
    elapsed_ns: int
    kind: str
    path: str


@dataclass(frozen=True)
class Lexical:
    arrivals: list[Hit]
    done_ns: int

    def ranked(self):
        return [hit.path for hit in sorted(self.arrivals, key=lambda hit: LEXICAL_ORDER[hit.kind])]


def fixture_path(value):
    path = PurePosixPath(value)
    if (not path.parts or path.is_absolute() or ".." in path.parts
            or str(path) != value or any(char in value for char in "\x00\t\n\r|\\")):
        raise ValueError(f"invalid fixture path: {value!r}")
    return value


def load_corpus(corpus_path):
    entries = [fixture_path(line) for line in corpus_path.read_text(encoding="utf-8").splitlines() if line]
    corpus = set(entries)
    if not corpus or len(entries) != len(corpus):
        raise ValueError("corpus must contain unique files")
    return corpus


def load_inputs(corpus_path, queries_path):
    corpus = load_corpus(corpus_path)
    with queries_path.open(encoding="utf-8", newline="") as source:
        rows = list(csv.reader(source, delimiter="\t", strict=True))
    if not rows or rows[0] != ["split", "group", "query", "expected"]:
        raise ValueError("query TSV must have columns split, group, query, expected")
    queries = []
    for number, fields in enumerate(rows[1:], 2):
        if len(fields) != 4:
            raise ValueError(f"invalid query TSV row {number}")
        split, group, query, relevant = fields
        expected = frozenset(fixture_path(path) for path in relevant.split("|")) if relevant else frozenset()
        if (split not in {"dev", "holdout"} or group not in GROUPS or not query.strip()
                or any(char in query for char in "\x00\n\r")
                or (group == "no_answer") != (not expected) or not expected <= corpus):
            raise ValueError(f"invalid split, group, query, or relevance labels in TSV row {number}")
        queries.append(Query(split, group, query, expected))
    if {query.split for query in queries} != {"dev", "holdout"}:
        raise ValueError("query TSV must contain development and holdout queries")
    return corpus, queries


def background_files(count):
    subjects = (
        "budget", "commission", "payroll", "benefits", "invoice", "forecast", "inventory",
        "garden", "meal", "training", "travel", "camera", "music", "maintenance",
        "biology", "privacy", "security", "shipping", "warehouse", "vacation",
        "school", "architecture", "network", "revenue", "insurance", "recipe",
    )
    descriptors = (
        "summary", "plan", "draft", "schedule", "checklist", "template", "notes",
        "receipts", "review", "archive", "sample", "policy", "handbook", "photos",
        "report", "analysis", "tracking", "allocation", "reference", "ledger",
    )
    extensions = ("pdf", "txt", "md", "png", "xlsx", "csv", "docx")
    rng = random.Random(SEED)
    return {
        f"synthetic-background/{number % 19:02d}/{rng.choice(subjects)}-"
        f"{rng.choice(descriptors)}-{rng.choice(range(2019, 2027))}-"
        f"{number:04d}.{rng.choice(extensions)}"
        for number in range(count)
    }


def materialize(root, paths):
    root.mkdir()
    for relative in paths:
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.touch(exist_ok=False)


def parse_baseline(output, count):
    hits = [[] for _ in range(count)]
    done = [None] * count
    for line in output.splitlines():
        index_text, elapsed_text, kind, *path_fields = line.split("\t")
        index, elapsed = int(index_text), int(elapsed_text)
        if (not 0 <= index < count or elapsed < 0 or done[index] is not None
                or (hits[index] and elapsed < hits[index][-1].elapsed_ns)):
            raise ValueError(f"invalid baseline event: {line!r}")
        if kind == "done" and not path_fields:
            done[index] = elapsed
        elif kind in LEXICAL_ORDER and len(path_fields) == 1:
            hits[index].append(Hit(elapsed, kind, fixture_path(path_fields[0])))
        else:
            raise ValueError(f"invalid baseline event: {line!r}")
    if any(elapsed is None for elapsed in done):
        raise ValueError("baseline adapter omitted completion events")
    return [Lexical(arrivals, elapsed) for arrivals, elapsed in zip(hits, done)]


def run_baseline(baseline, root, order, queries, query_file):
    query_file.write_text("".join(f"{queries[index].text}\n" for index in order), encoding="utf-8")
    result = subprocess.run([baseline, root, query_file], capture_output=True, check=True,
                            text=True, encoding="utf-8", timeout=120)
    return dict(zip(order, parse_baseline(result.stdout, len(order))))


def request(port, route, payload=None, timeout=60):
    with closing(HTTPConnection("127.0.0.1", port, timeout=timeout)) as client:
        if payload is None:
            client.request("GET", route)
        else:
            client.request("POST", route, json.dumps(payload), {"Content-Type": "application/json"})
        result = client.getresponse()
        body = result.read()
        return result.status, json.loads(body)


@contextmanager
def start_server(server, model, log_path):
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    args = [server, "--model", model, "--host", "127.0.0.1", "--port", str(port),
            "--embedding", "--pooling", "mean", "--no-webui", "--gpu-layers", "all",
            "--offline", "--parallel", "1"]
    environment = {name: value for name, value in os.environ.items() if not name.startswith("LLAMA_ARG_")}
    with log_path.open("wb") as log:
        started = perf_counter_ns()
        child = subprocess.Popen(args, stdout=log, stderr=subprocess.STDOUT, env=environment)
        try:
            deadline = started + 90_000_000_000
            while perf_counter_ns() < deadline and child.poll() is None:
                try:
                    status, payload = request(port, "/health", timeout=1)
                    if status == 200 and payload.get("status") == "ok" and child.poll() is None:
                        break
                except (OSError, ValueError):
                    pass
                sleep(0.025)
            else:
                excerpt = log_path.read_text(encoding="utf-8", errors="replace")[-4000:]
                raise RuntimeError(f"local llama-server did not become healthy:\n{excerpt}")
            yield port, child.pid, perf_counter_ns() - started
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()


def normalize(values):
    if len(values) != DIMENSIONS:
        raise ValueError(f"expected {DIMENSIONS} embedding dimensions, received {len(values)}")
    magnitude = sqrt(sum(value * value for value in values))
    if not isfinite(magnitude) or magnitude == 0:
        raise ValueError("embedding must have a finite nonzero norm")
    return array("f", (value / magnitude for value in values))


def encode(port, prefix, texts):
    status, payload = request(port, "/v1/embeddings", {"input": [prefix + text for text in texts]})
    if status != 200:
        raise RuntimeError(f"local embedding request failed ({status}): {payload}")
    rows = sorted(payload["data"], key=lambda row: row["index"])
    if [row["index"] for row in rows] != list(range(len(texts))):
        raise ValueError("embedding response did not contain exactly one vector per input")
    return [normalize(row["embedding"]) for row in rows]


def build_index(port, paths, batch_size):
    index = {}
    for offset in range(0, len(paths), batch_size):
        batch = paths[offset:offset + batch_size]
        vectors = encode(port, "search_document: ", [PurePosixPath(path).name for path in batch])
        index.update(zip(batch, vectors))
    return index


def rss_bytes(pid):
    # ps reports KiB on macOS and Linux. It samples host process residency.
    result = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True,
                            text=True, check=True, timeout=5)
    return int(result.stdout.strip()) * 1024


def scores(vector, paths, index):
    return [(path, sum(map(mul, vector, index[path]))) for path in paths if path in index]


def rerank(paths, vector, index):
    values = dict(scores(vector, paths, index))
    return sorted(paths, key=lambda path: -values.get(path, float("-inf")))


def semantic_candidates(vector, index, excluded=frozenset(), *, limit=RESULT_LIMIT):
    candidates = scores(vector, (path for path in index if path not in excluded), index)
    return sorted(candidates, key=lambda pair: (-pair[1], pair[0]))[:limit]


def apply_threshold(candidates, threshold):
    return [path for path, score in candidates if score >= threshold]


def hybrid_bypass(query, lexical):
    text = query.lstrip()
    return (text.startswith(("fuzzy:", "glob:", "regex:")) or "*" in text
            or any(hit.kind == "exact" for hit in lexical.arrivals))


def hybrid_candidates(query, lexical, ordered, vector, index):
    if hybrid_bypass(query, lexical):
        return ordered, []
    reranked = rerank(ordered[:HYBRID_RERANK_LIMIT], vector, index) + ordered[HYBRID_RERANK_LIMIT:]
    additions = semantic_candidates(vector, index, set(ordered)) if len(ordered) < HYBRID_EXPANSION_LIMIT else []
    return reranked, additions


def hybrid_results(lexical, candidates, threshold):
    return lexical + apply_threshold(candidates, threshold)


def accuracy(paths, expected):
    if not expected:
        return {"false_positive": bool(paths)}
    recall = len(set(paths[:5]) & expected) / len(expected)
    first_relevant = next((rank for rank, path in enumerate(paths[:10], 1) if path in expected), None)
    return {"recall_at_5": recall, "top_1": bool(paths and paths[0] in expected),
            "mrr_at_10": 1 / first_relevant if first_relevant else 0.0}


def select_threshold(queries, candidates):
    if len(queries) != len(candidates) or any(query.split != "dev" for query in queries):
        raise ValueError("threshold calibration requires candidates for development queries only")
    objectives = []
    for threshold in THRESHOLDS:
        by_group = defaultdict(list)
        for query, (lexical, additions) in zip(queries, candidates):
            measured = accuracy(hybrid_results(lexical, additions, threshold), query.expected)
            score = 1 - measured["false_positive"] if not query.expected else measured["recall_at_5"]
            by_group[query.group].append(score)
        objectives.append({"threshold": threshold, "macro_score": mean(map(mean, by_group.values()))})
    best = max(objectives, key=lambda point: (point["macro_score"], point["threshold"]))
    return best["threshold"], objectives


def measure_query(port, query, lexical, index, threshold):
    started = perf_counter_ns()
    ordered = lexical.ranked()
    ordering_ns = perf_counter_ns() - started
    started = perf_counter_ns()
    vector, = encode(port, "search_query: ", [query.text])
    embedding_ns = perf_counter_ns() - started

    started = perf_counter_ns()
    reranked = rerank(ordered, vector, index)
    rerank_ns = perf_counter_ns() - started
    started = perf_counter_ns()
    semantic_scored = semantic_candidates(vector, index)
    semantic = [path for path, _ in semantic_scored]
    semantic_ns = perf_counter_ns() - started
    started = perf_counter_ns()
    hybrid_lexical, hybrid_semantic = hybrid_candidates(query.text, lexical, ordered, vector, index)
    hybrid = hybrid_results(hybrid_lexical, hybrid_semantic, threshold)
    hybrid_ns = perf_counter_ns() - started

    drill_ns = lexical.done_ns + ordering_ns
    first_relevant_ns = next((hit.elapsed_ns for hit in lexical.arrivals if hit.path in query.expected), None)
    latency = {
        "drill": drill_ns,
        "rerank": drill_ns + (embedding_ns + rerank_ns if ordered else 0),
        "semantic": embedding_ns + semantic_ns,
        "hybrid": drill_ns + hybrid_ns + (0 if hybrid_bypass(query.text, lexical) else embedding_ns),
    }
    methods = {}
    for method, paths in zip(METHODS, (ordered, reranked, semantic, hybrid)):
        methods[method] = {
            "hits": len(paths), "top_paths": paths[:RESULT_LIMIT], "final_ns": latency[method],
            **accuracy(paths, query.expected),
        }
    return {
        "lexical_first_hit_ns": lexical.arrivals[0].elapsed_ns if lexical.arrivals else None,
        "lexical_first_relevant_ns": first_relevant_ns,
        "lexical_done_ns": lexical.done_ns,
        "lexical_ordering_ns": ordering_ns,
        "query_encode_ns": embedding_ns,
        "rerank_ordering_ns": rerank_ns,
        "semantic_scoring_ns": semantic_ns,
        "semantic_top_scores": [score for _, score in semantic_scored],
        "hybrid_scoring_ns": hybrid_ns,
        "methods": methods,
    }


def distribution(values):
    ordered = sorted(value for value in values if value is not None)
    if not ordered:
        return {"count": 0}
    return {"count": len(ordered), "min_ns": ordered[0], "p50_ns": ordered[ceil(len(ordered) * .5) - 1],
            "p95_ns": ordered[ceil(len(ordered) * .95) - 1], "max_ns": ordered[-1]}


def summarize(rows):
    summary = {}
    for split in ("dev", "holdout"):
        groups = {}
        split_rows = [row for row in rows if row["split"] == split]
        for group in (*GROUPS, "all"):
            group_rows = [row for row in split_rows if group == "all" or row["group"] == group]
            samples = [sample for row in group_rows for sample in row["samples"]]
            if not samples:
                continue
            methods = {}
            for method in METHODS:
                results = [sample["methods"][method] for sample in samples]
                metrics = {}
                for name in ("recall_at_5", "top_1", "mrr_at_10", "false_positive"):
                    values = [result[name] for result in results if name in result]
                    if values:
                        metrics[name] = mean(values)
                methods[method] = {**metrics, "final_latency": distribution(row["final_ns"] for row in results)}
            groups[group] = {
                "queries": len(group_rows), "samples": len(samples), "methods": methods,
                "lexical_first_hit": distribution(sample["lexical_first_hit_ns"] for sample in samples),
                "lexical_first_relevant": distribution(sample["lexical_first_relevant_ns"] for sample in samples),
                "lexical_done": distribution(sample["lexical_done_ns"] for sample in samples),
                "query_encode": distribution(sample["query_encode_ns"] for sample in samples),
            }
        summary[split] = groups
    return summary


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def run_benchmark(args):
    entries, queries = load_inputs(args.corpus, args.queries)
    generated = background_files(args.background_count)
    if entries & generated:
        raise ValueError("labeled corpus collides with generated background files")
    paths = sorted(entries | generated)
    # Keep the filesystem corpus and server logs separate, and remove both at exit.
    with tempfile.TemporaryDirectory(prefix="drill-file-embeddings-") as temporary:
        work = Path(temporary)
        root = work / "corpus"
        materialize(root, paths)
        query_file = work / "queries.txt"
        with start_server(args.server, args.model, work / "server.log") as (port, pid, cold_ns):
            healthy_rss = rss_bytes(pid)
            started = perf_counter_ns()
            index = build_index(port, paths, args.batch_size)
            indexing_ns = perf_counter_ns() - started
            indexed_rss = rss_bytes(pid)
            dev_order = [i for i, query in enumerate(queries) if query.split == "dev"]
            dev_lexical = run_baseline(args.baseline, root, dev_order, queries, query_file)
            dev_candidates = []
            for i in dev_order:
                query = queries[i]
                lexical = dev_lexical[i]
                vector = None
                if not hybrid_bypass(query.text, lexical):
                    vector, = encode(port, "search_query: ", [query.text])
                dev_candidates.append(hybrid_candidates(query.text, lexical, lexical.ranked(), vector, index))
            threshold, objectives = select_threshold([queries[i] for i in dev_order], dev_candidates)

            rows = [{"split": query.split, "group": query.group, "query": query.text,
                     "expected": sorted(query.expected), "samples": []} for query in queries]
            rng = random.Random(SEED)
            order = list(range(len(queries)))
            rng.shuffle(order)
            run_baseline(args.baseline, root, order, queries, query_file)
            sample_orders = []
            for repeat in range(args.repeats):
                order = list(range(len(queries)))
                rng.shuffle(order)
                sample_orders.append(order)
                lexical_by_query = run_baseline(args.baseline, root, order, queries, query_file)
                for i in order:
                    sample = measure_query(port, queries[i], lexical_by_query[i], index, threshold)
                    rows[i]["samples"].append({"repeat": repeat, **sample})
            final_rss = rss_bytes(pid)

    return {
        "platform": {"system": platform.platform(), "python": platform.python_version()},
        "inputs": {"corpus_sha256": sha256_file(args.corpus), "queries_sha256": sha256_file(args.queries),
                   "labeled_files": len(entries), "background_files": len(generated),
                   "model_file": args.model.name, "model_file_bytes": args.model.stat().st_size,
                   "model_sha256": sha256_file(args.model), "baseline_sha256": sha256_file(args.baseline),
                   "server": str(args.server), "baseline": str(args.baseline), "seed": SEED,
                   "batch_size": args.batch_size, "repeats": args.repeats, "sample_orders_zero_based": sample_orders},
        "setup": {"fresh_server_to_healthy_ns": cold_ns, "build_vector_index_ns": indexing_ns,
                  "vector_dimensions": DIMENSIONS,
                  "packed_vector_payload_bytes": sum(len(v) * v.itemsize for v in index.values()),
                  "server_rss_bytes": {"healthy": healthy_rss, "indexed": indexed_rss, "final": final_rss}},
        "calibration": {"split": "dev", "threshold": threshold, "candidates": objectives,
                        "objective": "Mean across dev strata of recall@5 and no-answer true-negative rate. "
                                     "Ties favor the highest threshold. A cutoff of 1.01 disables semantic additions."},
        "methodology": {
            "documents": "Basenames with Nomic's search_document prefix. Queries use search_query.",
            "drill": "Stable exact, prefix, partial ordering retains native arrival order within each class.",
            "rerank": "Stable cosine ordering within Drill's lexical survivors. Directories lack vectors and sort last.",
            "semantic": "Scan all packed float32 vectors by cosine, sort by descending score and filepath, "
                        "and return up to 10 hits for every query.",
            "hybrid": "Preserve the Drill ranking for explicit syntax and exact matches. Otherwise rerank at most "
                      "the first 24 lexical hits. With fewer than 5 lexical hits, append up to 10 thresholded "
                      "semantic hits from a corpus scan.",
            "latency": "Warm final latencies sum measured serial components. The same query encoding sample is "
                       "reused where applicable. Native stream timestamps are measured inside the adapter. "
                       "Model encoding includes loopback HTTP, JSON, normalization and float32 conversion. "
                       "Scoring, ordering and threshold application run in Python.",
            "startup": "Fresh process spawn through first successful health poll, with an uncontrolled OS file cache.",
            "indexing": "Wall time for batched document encoding and vector dictionary creation after the corpus "
                        "exists and the model is healthy. Packed bytes exclude Python objects and filenames.",
            "rss": "Instantaneous llama-server process RSS from ps, converted from KiB to bytes. "
                   "These samples do not isolate Metal allocations or establish peak memory.",
            "metrics": "Average across repeat samples. Recall@5 uses the number of labeled relevant paths. "
                       "A no-answer false positive means any result was returned. Latency percentiles use nearest rank.",
        },
        "summary": summarize(rows),
        "queries": rows,
    }


def resolve_input_paths(parser, args, names):
    for name in names:
        path = getattr(args, name).expanduser().resolve()
        if not path.is_file():
            parser.error(f"--{name} does not name a local file: {path}")
        setattr(args, name, path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, default=DEFAULT_SERVER)
    parser.add_argument("--model", type=Path, default=DEFAULT_MODEL)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--corpus", type=Path, default=DEFAULT_INPUTS / "corpus.txt")
    parser.add_argument("--queries", type=Path, default=DEFAULT_INPUTS / "queries.tsv")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--background-count", type=int, default=1000)
    parser.add_argument("--batch-size", type=int, default=8)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.background_count < 0 or args.batch_size < 1 or args.repeats < 1:
        parser.error("batch size and repeats must be positive, and background count cannot be negative")
    resolve_input_paths(parser, args, ("server", "model", "baseline", "corpus", "queries"))
    try:
        report = run_benchmark(args)
        args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    except (OSError, ValueError, RuntimeError, csv.Error, subprocess.SubprocessError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
