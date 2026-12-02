#!/usr/bin/env python3
"""Measure Nomic folder hints against ordinary macOS Drill traversal."""

import argparse
from contextlib import contextmanager
from dataclasses import dataclass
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
from urllib.parse import urlencode


RELAY = runpy.run_path(str(Path(__file__).with_name("local-semantic-relay.py")))
BENCH = RELAY["BENCH"]
DEBOUNCE_NS = 250_000_000
SEED = 827661
FIXTURE_MTIME = 1_767_225_600
SCAN_METRICS = ("first_hit_ns", "target_ns", "done_ns", "target_arrival")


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


def request_folders(port, task, index):
    route = "/search?" + urlencode({"q": task.query})
    started = perf_counter_ns()
    status, folders = BENCH["request"](port, route)
    elapsed = perf_counter_ns() - started
    if (status != 200 or not isinstance(folders, list)
            or not all(isinstance(folder, str) and folder in index for folder in folders)
            or len(folders) != min(len(index), RELAY["RESULT_LIMIT"]) or len(set(folders)) != len(folders)):
        raise ValueError(f"invalid folder ranking for {task.query!r}: {status}, {folders!r}")
    return {
        "relay_ns": elapsed,
        "within_debounce": elapsed < DEBOUNCE_NS,
        "ranked_folders": folders,
        "target_folder_rank": folders.index(task.folder) + 1 if task.folder in folders else None,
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


def summaries(samples):
    metrics = {}
    for metric in SCAN_METRICS:
        ordinary = [sample["ordinary"][metric] for sample in samples]
        hinted = [sample["hinted"][metric] for sample in samples]
        deltas = [with_hints - without for without, with_hints in zip(ordinary, hinted)]
        metrics[metric] = {
            "ordinary": BENCH["distribution"](ordinary),
            "hinted": BENCH["distribution"](hinted),
            "hinted_minus_ordinary": BENCH["distribution"](deltas),
            "hinted_lower_pairs": sum(delta < 0 for delta in deltas),
        }
        if metric == "target_arrival":
            # Keep order statistics in result-position units.
            for name in ("ordinary", "hinted", "hinted_minus_ordinary"):
                metrics[metric][name] = {key.removesuffix("_ns"): value
                                         for key, value in metrics[metric][name].items()}
    return {"scan": metrics, "relay": BENCH["distribution"](sample["relay_ns"] for sample in samples),
            "within_debounce": sum(sample["within_debounce"] for sample in samples)}


def compare(args, relay_port, index, root, work, tasks):
    query_file, hints_file = work / "query.txt", work / "hints.txt"
    conditions = {"ordinary": None, "hinted": hints_file}
    rows = [{"query": task.query, "target": task.target, "samples": []} for task in tasks]
    reference_hits = {}
    rng = random.Random(SEED)
    for repeat in range(args.repeats + 1):
        # Repeat zero warms both conditions and the model for each query.
        order = list(range(len(tasks)))
        rng.shuffle(order)
        for i in order:
            task = tasks[i]
            query_file.write_text(task.query + "\n", encoding="utf-8")
            model = request_folders(relay_port, task, index)
            hints_file.write_text("\t".join(model["ranked_folders"]) + "\n", encoding="utf-8")
            run_order = list(conditions)
            rng.shuffle(run_order)
            sample = {"repeat": repeat, "first_condition": run_order[0], **model}
            for name in run_order:
                result = scan(args.baseline, root, query_file, conditions[name])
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
    if name == "large":
        # Ordinary priority orders sibling paths by length, mtime and pathname.
        # Fix mtime so fixture creation timing cannot influence that order.
        for child in root.iterdir():
            os.utime(child, (FIXTURE_MTIME, FIXTURE_MTIME))
    started = perf_counter_ns()
    index = RELAY["build_folder_index"](model_port, paths)
    build_ns = perf_counter_ns() - started
    print(f"{name}: {len(paths)} files, {len(index)} indexed folders, {len(tasks)} queries", flush=True)
    with start_relay(model_port, index) as relay_port:
        rows = compare(args, relay_port, index, root, work, tasks)
    samples = [sample for row in rows for sample in row["samples"]]
    report = {"files": len(paths), "indexed_folders": len(index), "index_build_ns": build_ns,
              "complete_match_sets_equal": True, "summary": summaries(samples), "queries": rows}
    if name == "large":
        report["ordinary_sibling_priority"] = sorted(index, key=lambda folder: (len(folder), folder))
    return report


def run_benchmark(args):
    # Use the /tmp spelling for an explicit, visible search root on macOS.
    with TemporaryDirectory(prefix="drill-folder-priority-", dir="/tmp") as temporary:
        work = Path(temporary)
        with BENCH["start_server"](args.server, args.model, work / "model.log") as (port, _, startup_ns):
            demo = run_fixture(args, port, work, "demo", RELAY["fixture_files"](), DEMO_TASKS)
            large = run_fixture(args, port, work, "large", large_files(args.files_per_folder), LARGE_TASKS)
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
                    "is one based in the native stream. Both conditions always scan to completion.",
            "relay": "Wall time of an HTTP request to the demo relay, including the offline Nomic query embedding "
                     "and folder ranking. The hinted scan always receives the returned paths before it starts. In "
                     "the app the request overlaps the 250 ms debounce and late hints are unavailable to that scan.",
            "index": "Wall time for building folder vectors in batches from the existing fixture path list. "
                     "Fixture creation and model process startup are measured separately or excluded.",
            "sampling": "One unreported warmup pair per query, then randomized query and condition order in "
                        "each repeat. The queries and targets were fixed in advance. No application discovery "
                        "cache is used. Percentiles use nearest rank and deltas are hinted minus ordinary.",
        },
        "fixtures": {"demo": demo, "large": large},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, default=BENCH["DEFAULT_SERVER"])
    parser.add_argument("--model", type=Path, default=BENCH["DEFAULT_MODEL"])
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--files-per-folder", type=int, default=2083)
    parser.add_argument("--repeats", type=int, default=7)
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
