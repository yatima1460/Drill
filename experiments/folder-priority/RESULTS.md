# Can a folder name beat Nomic?

We tested one of the [RustProject Delusional Plan](https://github.com/yatima1460/RustProject/blob/2db591d5237f23a86b284e7bd760b8668c0c32a6/.agents/skills/delusional-plan/SKILL.md) prompts against Drill's native streaming search. The target was the file a person meant to find among several matches. The primary metric was its position in the result stream.

## Hypotheses

| Condition | Prediction | How we checked it |
| --- | --- | --- |
| Ordinary traversal | File and folder heuristics already surface some targets early. | Measure the same predeclared queries with the standard scheduler and no hints. |
| Folder words | If folder names contain query words, their overlap can guide the scanner with almost no query-time work. | Compute the top eight from folder names alone and abstain if none share a word. |
| Nomic | Embeddings can identify related folder names and move the known target forward more often. | Give Nomic the same candidate folders and compare both top-eight coverage and actual result arrival. |
| Known target folder | If the visitation order is the bottleneck, a perfect single hint will surface the target earlier. | Supply only the actual target folder. This is a diagnostic control that uses the answer. |

## Results on Apple Silicon

macOS 27.2.1, 12 default workers, warm filesystem caches, one unreported warmup per query per condition, and seven measured repetitions in shuffled blocks. The holdout was authored independently before running the comparisons. Every indexed directory in the two larger fixtures had the same modification time. All conditions returned identical paths and match tiers in every block.

The table shows the second run. Medians use the midpoint of the two middle samples. Time deltas pair scans within each block. Native arrival excludes display sorting, rendering, UI polling, and the 250 ms typing debounce. All measured Nomic query calls finished inside that debounce in both runs.

| Fixture | Condition | Target folders in top 8 | Target first | Median target position | Paired median target time vs. ordinary |
| --- | --- | ---: | ---: | ---: | ---: |
| 129 files | Ordinary | — | 42/56 | 1 | — |
| | Folder words | 1/8 | 42/56 | 1 | −0.03 ms |
| | Nomic | 6/8 | 42/56 | 1 | −0.03 ms |
| | Known target folder | 8/8 | 42/56 | 1 | −0.02 ms |
| 50,024 files | Ordinary | — | 2/56 | 2 | — |
| | Folder words | 4/8 | 12/56 | 2 | −0.19 ms |
| | Nomic | 7/8 | 25/56 | 2 | −1.02 ms |
| | Known target folder | 8/8 | 14/56 | 2 | −5.13 ms |
| 104,180 files | Ordinary | — | 0/70 | 3 | — |
| | Folder words | 3/10 | 0/70 | 2 | −0.52 ms |
| | Nomic | 6/10 | 3/70 | 3 | −6.12 ms |
| | Known target folder | 10/10 | 14/70 | 2 | −17.67 ms |

On the holdout, query ranking p50 was 0.033 ms for folder words and 11.185 ms for Nomic with its loopback relay. At the 95th percentile, those costs were 0.072 ms and 13.324 ms. Nomic took about 90 ms to start and 634 ms to prepare the holdout's 64 folder vectors in the second run. Paired median scan completion differed by at most 0.16 ms across comparisons against ordinary traversal in both runs. Compared directly with folder words, Nomic took 0.34 ms longer to deliver the target in the median paired scan in the first run and 0.03 ms longer in the second.

The two runs produced the same holdout median positions and top-eight counts. Nomic put the target first in 4 of 70 holdout scans in the first run and 3 of 70 in the second. The known target folder put the file first in 14 of 70 scans in both runs. Six holdout queries also matched a directory. For three of them, the target file's own parent could arrive as a result before the scanner opened it. Concurrent scanning can also let a different worker emit a result first. Higher folder recall alone had limited effect on the target file's position, and displayed rank remains unmeasured.

## Reproduce

Run this on macOS with a local `llama-server` that supports `--offline` and the Nomic Embed Text v1.5 Q4_K_M GGUF available on disk.

```sh
cargo build --locked --release -p drill-core --example embedding_baseline
python3 scripts/test-bench-folder-priority.py
python3 scripts/bench-folder-priority.py \
  --server "$LLAMA_SERVER" --model "$NOMIC_GGUF" \
  --baseline target/release/examples/embedding_baseline \
  --files-per-folder 2083 --repeats 7 --holdout \
  --output /tmp/drill-folder-rankers.json
```

The native adapter was built from `c6d4d69` and reused for all conditions. The model's SHA-256 is `d4e388894e09cf3816e8b0896d81d265b55e7a9fff9ab03fe8bf4ef5e11295ac`.
