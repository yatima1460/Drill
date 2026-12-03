#!/usr/bin/env python3
"""Compare lexical and Nomic folder hints with ordinary macOS Drill traversal."""

import argparse
from contextlib import contextmanager
from dataclasses import dataclass
from heapq import nsmallest
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path, PurePosixPath
import platform
import random
import runpy
import subprocess
from tempfile import TemporaryDirectory
from threading import Thread
from time import perf_counter_ns
from unicodedata import category, normalize
from urllib.parse import urlencode


RELAY = runpy.run_path(str(Path(__file__).with_name("local-semantic-relay.py")))
BENCH = RELAY["BENCH"]
DEBOUNCE_NS = 250_000_000
SEED = 827661
FIXTURE_MTIME = 1_767_225_600
SCAN_METRICS = ("first_hit_ns", "target_ns", "done_ns", "target_arrival")
HINT_CONDITIONS = ("lexical", "nomic", "oracle")
CONDITIONS = ("ordinary", *HINT_CONDITIONS)
PAIRED_COMPARISONS = (
    ("lexical", "ordinary"), ("nomic", "ordinary"), ("oracle", "ordinary"), ("nomic", "lexical"),
)


@dataclass(frozen=True)
class Task:
    query: str
    target: str

    @property
    def folder(self):
        return str(PurePosixPath(self.target).parent)


DEMO_TASKS = (
    Task("electricity statement", "Personal/Home/Electricity Statements/Electricity_Statement_2026-03.pdf"),
    Task("hotel reservation", "Personal/Travel/Kyoto_Hotel_Reservation.pdf"),
    Task("dental treatment", "Personal/Health/Dental_Treatment_Estimate.xlsx"),
    Task("board meeting minutes", "Personal/Community/Board_Meeting_Minutes_2026-04-18.pdf"),
    Task("2026 forecast", "Work/Atlas/Finance/Atlas_Q1_2026_Forecast.xlsx"),
    Task("homepage wireframes", "Work/Atlas/Design/Atlas_Homepage_Wireframes.fig"),
    Task("refund receipt", "Work/Meridian/Support/MER-4817_customer_refund_receipt.pdf"),
    Task("database backup", "Work/Meridian/Engineering/Database_Backup_Retention.md"),
)
# Targets and distractor locations are fixed before ranking or timing.
LARGE_TASKS = (
    Task("city permit", "Permits/City Permit 2026.pdf"),
    Task("rail timetable", "Rail Trips/Rail Timetable Summer.pdf"),
    Task("dental estimate", "Dental Care/Dental Estimate June.pdf"),
    Task("garden layout", "Garden Plans/Garden Layout Revised.pdf"),
    Task("salary statement", "Payroll Records/Salary Statement March.pdf"),
    Task("rental agreement", "Apartment Leasing/Rental Agreement 2026.pdf"),
    Task("meeting transcript", "Council Meeting Notes/Meeting Transcript April.txt"),
    Task("certificate renewal", "Network Security Operations/Certificate Renewal Schedule.md"),
)
LARGE_FOLDERS = (
    "Permits", "Photos", "Recipes", "Receipts", "Rail Trips", "Music Logs", "Dental Care",
    "Garden Plans", "School Notes", "Office Assets", "Volunteer Work", "Insurance Forms",
    "Payroll Records", "Equipment Manuals", "Apartment Leasing", "Household Accounts",
    "Training Materials", "Neighborhood Events", "Supplier Agreements", "Council Meeting Notes",
    "Architecture Drawings", "Product Launch Planning", "Network Security Operations",
    "Customer Service Administration",
)


def large_files(files_per_folder):
    rng = random.Random(SEED)
    subjects = ("budget", "schedule", "reference", "checklist", "agenda", "notes", "report", "inventory")
    extensions = ("pdf", "txt", "md", "png", "xlsx", "csv", "docx")
    paths = {f"{folder}/{rng.choice(subjects)}-{rng.randrange(2020, 2027)}-"
             f"{number:04d}.{rng.choice(extensions)}"
             for folder in LARGE_FOLDERS for number in range(files_per_folder)}
    for task in LARGE_TASKS:
        paths.add(task.target)
        position = LARGE_FOLDERS.index(task.folder)
        for offset, label in ((5, "Old"), (11, "Sample"), (17, "Draft")):
            folder = LARGE_FOLDERS[(position + offset) % len(LARGE_FOLDERS)]
            paths.add(f"{folder}/{task.query.title()} {label}.pdf")
    return sorted(paths)


def normalized_text(text):
    text = normalize("NFKD", text).casefold()
    return "".join(char for char in text if not category(char).startswith("M"))


def tokens(text):
    return frozenset("".join(char if char.isalnum() else " " for char in text).split())


def build_lexical_index(folders):
    index = {}
    for path in folders:
        normalized = normalized_text(path)
        index[path] = (tokens(normalized), normalized)
    return index


def rank_lexical(query, index):
    query_tokens = tokens(normalized_text(query))

    def candidates():
        for path, (path_tokens, normalized) in index.items():
            overlap = len(query_tokens & path_tokens)
            if overlap:
                yield (-overlap, normalized, path)

    return [path for _, _, path in nsmallest(RELAY["RESULT_LIMIT"], candidates())]


@contextmanager
def start_relay(port, index):
    with ThreadingHTTPServer(("127.0.0.1", 0), RELAY["SearchHandler"]) as server:
        server.search = lambda query: RELAY["rank_folders"](port, query, index)
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield server.server_port
        finally:
            server.shutdown()
            thread.join()


def request_folders(port, query, index):
    route = "/search?" + urlencode({"q": query})
    status, folders = BENCH["request"](port, route)
    if (status != 200 or not isinstance(folders, list)
            or not all(isinstance(folder, str) and folder in index for folder in folders)
            or len(folders) > RELAY["RESULT_LIMIT"] or len(set(folders)) != len(folders)):
        raise ValueError(f"invalid folder ranking for {query!r}: {status}, {folders!r}")
    return folders


def timed_ranking(rank, task):
    started = perf_counter_ns()
    folders = rank(task.query)
    elapsed = perf_counter_ns() - started
    return ranking_result(folders, task.folder, elapsed)


def ranking_result(folders, target_folder, elapsed_ns=None):
    target_rank = folders.index(target_folder) + 1 if target_folder in folders else None
    status = "applied"
    if elapsed_ns is not None and elapsed_ns >= DEBOUNCE_NS:
        status = "late"
    elif not folders:
        status = "empty"
    return {
        "ranker_ns": elapsed_ns,
        "ranked_folders": folders,
        "target_folder_rank": target_rank,
        "hint_status": status,
    }


def scan(baseline, root, query_file, hints_file=None):
    args = [baseline, root, query_file]
    if hints_file is not None:
        args.append(hints_file)
    result = subprocess.run(args, capture_output=True, check=True, text=True, encoding="utf-8", timeout=120)
    return BENCH["parse_baseline"](result.stdout, 1)[0]


def scan_metrics(result, task):
    hits = {(hit.path, hit.kind) for hit in result.arrivals}
    target = [(position, hit.elapsed_ns) for position, hit in enumerate(result.arrivals, 1)
              if hit.path == task.target]
    if len(hits) != len(result.arrivals) or len(target) != 1:
        raise ValueError(f"missing or duplicate target, or duplicate stream hits for {task.query!r}: {task.target}")
    position, elapsed = target[0]
    return hits, {"first_hit_ns": result.arrivals[0].elapsed_ns, "target_ns": elapsed,
                  "done_ns": result.done_ns, "target_arrival": position}


def distribution(values, *, positions=False):
    summary = BENCH["distribution"](values)
    if positions:
        return {key.removesuffix("_ns"): value for key, value in summary.items()}
    return summary


def summaries(samples):
    scan_summary = {}
    for metric in SCAN_METRICS:
        positions = metric == "target_arrival"
        measured = {name: [sample[name][metric] for sample in samples] for name in CONDITIONS}
        summary = {name: distribution(values, positions=positions) for name, values in measured.items()}
        for treatment, control in PAIRED_COMPARISONS:
            deltas = [treated - baseline for treated, baseline in zip(measured[treatment], measured[control])]
            summary[f"{treatment}_minus_{control}"] = distribution(deltas, positions=positions)
            summary[f"{treatment}_lower_than_{control}_pairs"] = sum(delta < 0 for delta in deltas)
        scan_summary[metric] = summary

    rank_summary = {}
    for name in HINT_CONDITIONS:
        rankings = [sample["rankings"][name] for sample in samples]
        rank_summary[name] = {
            "ranker_ns": distribution(row["ranker_ns"] for row in rankings),
            "target_folder_rank": distribution((row["target_folder_rank"] for row in rankings), positions=True),
            "target_folder_top_eight": sum(row["target_folder_rank"] is not None for row in rankings),
            "applied_target_folder_top_eight": sum(
                row["hint_status"] == "applied" and row["target_folder_rank"] is not None for row in rankings
            ),
            "hint_status": {status: sum(row["hint_status"] == status for row in rankings)
                            for status in ("applied", "empty", "late")},
        }
    return {"scan": scan_summary, "rankings": rank_summary}


def compare(args, rankers, root, work, tasks):
    query_file, hints_file = work / "query.txt", work / "hints.txt"
    rows = [{"query": task.query, "target": task.target, "samples": []} for task in tasks]
    reference_hits = {}
    rng = random.Random(SEED)
    for repeat in range(args.repeats + 1):
        # Repeat zero warms the conditions and both rankers for each query.
        order = list(range(len(tasks)))
        rng.shuffle(order)
        for i in order:
            task = tasks[i]
            query_file.write_text(task.query + "\n", encoding="utf-8")
            rank_order = list(rankers)
            rng.shuffle(rank_order)
            rankings = {name: timed_ranking(rankers[name], task) for name in rank_order}
            rankings["oracle"] = ranking_result([task.folder], task.folder)
            run_order = list(CONDITIONS)
            rng.shuffle(run_order)
            sample = {"repeat": repeat, "rank_order": rank_order, "scan_order": run_order, "rankings": rankings}
            for name in run_order:
                active_hints = None
                ranking = rankings.get(name)
                if ranking is not None and ranking["hint_status"] == "applied":
                    hints_file.write_text("\t".join(ranking["ranked_folders"]) + "\n", encoding="utf-8")
                    active_hints = hints_file
                result = scan(args.baseline, root, query_file, active_hints)
                hits, sample[name] = scan_metrics(result, task)
                if hits != reference_hits.setdefault(i, hits):
                    raise ValueError(f"complete path and match-tier set changed for {task.query!r} ({name})")
            if repeat:
                rows[i]["samples"].append(sample)
    for i, row in enumerate(rows):
        row.update(summaries(row["samples"]), matches=len(reference_hits[i]))
    return rows


def run_fixture(args, model_port, work, name, paths, tasks):
    if missing := {task.target for task in tasks} - set(paths):
        raise ValueError(f"{name} fixture is missing targets: {sorted(missing)}")
    root = work / name
    BENCH["materialize"](root, paths)
    if name != "demo":
        # Ordinary priority orders sibling paths by length, mtime and pathname.
        # Fix mtime so fixture creation timing cannot influence that order.
        for child in root.iterdir():
            os.utime(child, (FIXTURE_MTIME, FIXTURE_MTIME))
    started = perf_counter_ns()
    index = RELAY["build_folder_index"](model_port, paths)
    build_ns = perf_counter_ns() - started
    started = perf_counter_ns()
    lexical_index = build_lexical_index(index)
    lexical_build_ns = perf_counter_ns() - started
    print(f"{name}: {len(paths)} files, {len(index)} indexed folders, {len(tasks)} queries", flush=True)
    with start_relay(model_port, index) as relay_port:
        rankers = {"lexical": lambda query: rank_lexical(query, lexical_index),
                   "nomic": lambda query: request_folders(relay_port, query, index)}
        rows = compare(args, rankers, root, work, tasks)
    samples = [sample for row in rows for sample in row["samples"]]
    report = {"files": len(paths), "indexed_folders": len(index),
              "index_build_ns": {"lexical": lexical_build_ns, "nomic": build_ns},
              "complete_match_sets_equal": True, "summary": summaries(samples), "queries": rows}
    if name == "large":
        report["ordinary_sibling_priority"] = sorted(index, key=lambda folder: (len(folder), folder))
    return report


def run_benchmark(args):
    # Use the /tmp spelling for an explicit, visible search root on macOS.
    with TemporaryDirectory(prefix="drill-folder-priority-", dir="/tmp") as temporary:
        work = Path(temporary)
        with BENCH["start_server"](args.server, args.model, work / "model.log") as (port, _, startup_ns):
            fixtures = {
                "demo": run_fixture(args, port, work, "demo", RELAY["fixture_files"](), DEMO_TASKS),
                "large": run_fixture(args, port, work, "large", large_files(args.files_per_folder), LARGE_TASKS),
            }
            if args.holdout:
                holdout = runpy.run_path(str(Path(__file__).with_name("folder-priority-holdout.py")))
                paths, pairs = holdout["fixture"](args.files_per_folder)
                fixtures["holdout"] = run_fixture(args, port, work, "holdout", paths, [Task(*pair) for pair in pairs])
    return {
        "platform": {"system": platform.platform(), "python": platform.python_version(),
                     "logical_cpus": os.cpu_count(),
                     "worker_policy": "Drill defaults to available parallelism, clamped to 1–16"},
        "inputs": {"model": args.model.name, "model_sha256": BENCH["sha256_file"](args.model),
                   "server": str(args.server), "baseline": str(args.baseline),
                   "baseline_sha256": BENCH["sha256_file"](args.baseline), "repeats": args.repeats,
                   "seed": SEED, "debounce_ns": DEBOUNCE_NS, "hint_limit": RELAY["RESULT_LIMIT"],
                   "files_per_large_folder": args.files_per_folder},
        "model_startup_ns": startup_ns,
        "methodology": {
            "scan": "Native stream time starts before starting a search and excludes Python, model requests, "
                    "process launch, the app debounce, the Swift bridge, UI polling and rendering. Arrival position "
                    "is one based in the native stream. Every condition scans to completion with the same query.",
            "nomic": "Wall time of the request to the demo relay, including the offline Nomic query embedding "
                     "and folder ranking.",
            "lexical": "In-process query ranking uses the same relative folder paths as Nomic. Case-folded, "
                       "accent-stripped query and full path tokens split on non-alphanumerics. Candidates share "
                       "at least one distinct token and sort by decreasing overlap, then normalized path and "
                       "original path. The limit is eight.",
            "fallback": "The benchmark records the returned ranking and models the app's debounce cutoff. "
                        "A response at or after 250 ms or with no candidates starts an ordinary scan without "
                        "a hints argument. Ranking wall time is recorded separately from scan time.",
            "oracle": "Only the known target folder is supplied as a hint to measure scheduling with perfect "
                      "folder knowledge.",
            "index": "Nomic build time includes collecting relative folder paths and embedding them in batches. "
                     "Lexical build time tokenizes the same collected paths. Fixture creation and model process "
                     "startup are excluded from both measurements.",
            "sampling": "One unreported warmup per query per condition, then independently randomized query, "
                        "ranker and scan order in each repeat. The queries and targets were fixed in advance. "
                        "No application discovery cache is used. Percentiles use nearest rank.",
        },
        "fixtures": fixtures,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, default=BENCH["DEFAULT_SERVER"])
    parser.add_argument("--model", type=Path, default=BENCH["DEFAULT_MODEL"])
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--files-per-folder", type=int, default=2083)
    parser.add_argument("--repeats", type=int, default=7)
    parser.add_argument("--holdout", action="store_true", help="also run the independent holdout fixture")
    args = parser.parse_args()
    if args.files_per_folder < 1 or args.repeats < 1:
        parser.error("--files-per-folder and --repeats must be positive")
    for name in ("server", "model", "baseline"):
        path = getattr(args, name).expanduser().resolve()
        if not path.is_file():
            parser.error(f"--{name} does not name a local file: {path}")
        setattr(args, name, path)
    try:
        report = run_benchmark(args)
        args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
