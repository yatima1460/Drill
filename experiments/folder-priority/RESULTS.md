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

macOS 27.2.1, 12 default workers, warm filesystem caches, one unreported warmup per query per condition, and seven measured repetitions in shuffled blocks. The holdout was authored independently before running the comparisons. All conditions returned identical paths and match tiers in every block. The experiment measures native arrival, excluding UI polling, display sorting, rendering, and the 250 ms typing debounce. All model calls finished inside that debounce in both runs. The table shows nearest-rank p50, which uses the lower middle sample when the count is even.

| Fixture | Condition | Target folders in top 8 | Target first | Target position p50 | Paired target time p50 vs. ordinary |
| --- | --- | ---: | ---: | ---: | ---: |
| 129 files | Ordinary | — | 42/56 | 1 | — |
| | Folder words | 1/8 | 42/56 | 1 | <0.01 ms |
| | Nomic | 6/8 | 42/56 | 1 | −0.01 ms |
| | Known target folder | 8/8 | 42/56 | 1 | −0.03 ms |
| 50,024 files | Ordinary | — | 3/56 | 3 | — |
| | Folder words | 4/8 | 9/56 | 2 | −0.43 ms |
| | Nomic | 7/8 | 22/56 | 2 | −1.20 ms |
| | Known target folder | 8/8 | 17/56 | 2 | −3.67 ms |
| 104,180 files | Ordinary | — | 0/70 | 3 | — |
| | Folder words | 3/10 | 0/70 | 2 | −0.50 ms |
| | Nomic | 6/10 | 2/70 | 3 | −7.56 ms |
| | Known target folder | 10/10 | 14/70 | 2 | −21.06 ms |

On the holdout, query ranking p50 was 0.023 ms for folder words and 10.952 ms for Nomic with its loopback relay. At the 95th percentile, those costs were 0.049 ms and 12.566 ms. Nomic took about 208 ms to start and 630 ms to prepare the holdout's 64 folder vectors. The paired p50 for completion time changed by at most 0.13 ms across the comparisons against ordinary traversal. In this run, Nomic and folder words were within 0.01 ms of each other in paired native target latency at p50 on the holdout. In the first run, Nomic led by 0.11 ms at p50. With the midpoint of the two middle samples as the median, Nomic saved 4.26 ms versus ordinary traversal on the holdout in the second run and 4.20 ms in the first.

The first run produced the same holdout p50 positions and top-eight counts. Native target-first counts for Nomic were 23/56 and 0/70 on the two larger fixtures in that run. More accurate model hints did not consistently put the result on top. The known target folder moved the right file into first place in 14 of 70 holdout runs in both runs. Concurrent directory scanning and where the entry sits in the directory can still determine which result arrives first. Filesystem order, displayed rank and user-visible latency need their own tests before changing the product.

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
